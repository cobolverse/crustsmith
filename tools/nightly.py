#!/usr/bin/env python3
"""The nightly cross-tool run's bookkeeping: results, the board, the issues.

  nightly.py collect OUT --compiler C --start S --count N [--commit SHA]
      Reads a tools/cross-tool.sh (or tools/cobolc-fuzz.sh) output directory
      and writes OUT/results.json: counts per outcome and the kept failures,
      each with its signature and its reduced program.

  nightly.py board RESULTS.json... --out agreement.json [--previous FILE|URL]
                   [--run-url URL] [--date YYYY-MM-DD]
      Merges every compiler's results into agreement.json, the file the
      compiler agreement board on cobolverse.github.io reads, and carries the
      last 90 nights of history over from the previous board.

  nightly.py file agreement.json [--dry-run] [--max-new N]
      Files each reduced failure as an issue in the compiler's own repository,
      once: an issue carries a marker with a hash of the compiler and the
      failure's signature, and a failure whose marker is already on an open
      issue is only linked from the board. If the issue was closed and the
      failure is back, a new issue says so. gcobol's bugs go to GCC's Bugzilla,
      by hand, so they are never filed here. Needs $GH_TOKEN with issues:write
      on the target repositories; writes the issue links back into the board.

collect --levels and board --levels do the same for the optimization-level run
(.github/workflows/opt-levels.yml), where each compiler is compared with itself
at -O0: the counts are also kept per level, and the board is optlevels.json,
which crustsmith's own site shows.

Shell glue for crustsmith's workflow; the generator itself stays in Rust.
"""
import argparse
import datetime as dt
import hashlib
import json
import os
import re
import sys
import urllib.error
import urllib.request
from pathlib import Path

# Who owns each compiler, and how its row is produced.
COMPILERS = {
    "gnucobol": {  # the reference in the cross-tool run; only --levels tests it
        "label": "GnuCOBOL 3.2",
        "repo": None,  # not ours: its tracker is on SourceForge
        "home": "https://gnucobol.sourceforge.io/",
        "fuzzer": "crustsmith",
        "reference": None,
        "subset": False,
    },
    "gcobol": {
        "label": "gcobol 16",
        "repo": None,  # GCC Bugzilla: Daniel files these himself
        "home": "https://gcc.gnu.org/onlinedocs/gcobol/",
        "fuzzer": "crustsmith",
        "reference": "GnuCOBOL 3.2",
        "subset": False,
    },
    "cobol2rust": {
        "label": "cobol2rust",
        "repo": "cobolverse/cobol2rust",
        "fuzzer": "crustsmith",
        "reference": "GnuCOBOL 3.2",
        "subset": True,
    },
    "ferrobol": {
        "label": "ferrobol",
        "repo": "cobolverse/ferrobol",
        "fuzzer": "crustsmith",
        "reference": "GnuCOBOL 3.2",
        "subset": True,
    },
    "ourobol": {
        "label": "ourobol",
        "repo": "cobolverse/ourobol",
        "fuzzer": "crustsmith",
        "reference": "GnuCOBOL 3.2",
        "subset": True,
    },
    "cobolc": {
        "label": "cobolc",
        "repo": "cobolverse/cobolc",
        "fuzzer": "Csmith",
        "reference": "gcc -m32",
        "subset": False,
    },
}

# Outcome kinds, from crustsmith-diff and cobolc's tools/fuzz.sh, by what they mean.
AGREE = {"same", "OK"}
WRONG = {"DIFF", "CRASH", "BROKEN", "MISMATCH"}  # ran, and got it wrong
REJECT = {"REJECT", "CFAIL"}  # refused the program (a gap, for a subset compiler)
TIMEOUT = {"TIMEOUT"}
SKIP = {"skip", "SKIP"}  # the reference itself couldn't run it

# what "level" means for each compiler in the optimization-level run
LEVEL_KNOB = {
    "gnucobol": "cobc -O0, -O, -O2, -O3, -Os",
    "gcobol": "gcobol -O0 to -O3, -Os",
    "cobol2rust": "rustc opt-level 0 to 3, s, on the generated Rust",
    "ferrobol": "ferrobol -O0, -O1 (its bytecode optimizer)",
    "ourobol": "cc -O0 to -O3, -Os, on the generated C",
    "cobolc": "clang -O0 to -O3, -Os, ahead of cobolc",
}

HISTORY_NIGHTS = 90
LABEL = "cross-tool"
MARKER = re.compile(r"<!-- cross-tool-sig: ([0-9a-f]{16}) -->")
MAX_REPRO = 12000  # characters of reduced program that go into an issue


def read(p, limit=None):
    try:
        s = Path(p).read_text(errors="replace")
    except OSError:
        return None
    return s if limit is None or len(s) <= limit else s[:limit] + "\n... (cut)\n"


def lines(p):
    s = read(p)
    return None if s is None else len(s.splitlines())


def sig_key(compiler, sig):
    return hashlib.sha256(f"{compiler}\0{sig}".encode()).hexdigest()[:16]


# ---------------------------------------------------------------- collect

TALLY = re.compile(r"^\s+(\w+)\s+(\d+ \w+(?:, \d+ \w+)*)\s*$")
SEED_LINE = re.compile(r"^seed (\d+) (\w+): (\w+) ?(.*)$")  # crustsmith-diff
LEVEL_LINE = re.compile(r"^\s+(O[0-3s]) vs O0: (.*)$")  # --levels, both harnesses
FUZZ_LINE = re.compile(r"^([A-Z]+) (\d+) ?(.*)$")  # cobolc's fuzz.sh


def parse_log(text, compiler):
    """Counts per outcome kind, and the first detail line of each failing seed."""
    counts, details = {}, {}
    for ln in text.splitlines():
        m = TALLY.match(ln)
        if m and m.group(1) == compiler:
            for part in m.group(2).split(", "):
                k, v = part.split(" ", 1)[1], int(part.split(" ", 1)[0])
                counts[k] = counts.get(k, 0) + v
            continue
        m = SEED_LINE.match(ln)
        if m and m.group(2) == compiler:
            details[int(m.group(1))] = (m.group(3), m.group(4))
            continue
        m = FUZZ_LINE.match(ln)
        if compiler == "cobolc" and m:
            k, seed = m.group(1), int(m.group(2))
            counts[k] = counts.get(k, 0) + 1
            if k not in AGREE | SKIP:
                details[seed] = (k, m.group(3))
    return counts, details


def parse_levels(text):
    """Per level, how many programs did what: {"O2": {"same": 199, "DIFF": 1}}."""
    out = {}
    for ln in text.splitlines():
        m = LEVEL_LINE.match(ln)
        if m:
            out[m.group(1)] = {k: int(v) for v, k in (p.split(" ", 1) for p in m.group(2).split(", ") if p)}
    return out


def collect(args):
    out = Path(args.out)
    log = read(out / "diff.log") or ""
    counts, details = parse_log(log, args.compiler)
    failures = []
    for d in sorted(out.glob(f"{args.compiler}-*-seed*")):
        if not d.is_dir():
            continue
        seed = int(d.name.rsplit("seed", 1)[1])
        sig = (read(d / "sig.txt") or "").strip()
        prog = d / ("prog.c" if args.compiler == "cobolc" else "prog.cbl")
        red = d / ("creduce.min.c" if args.compiler == "cobolc" else "cobreduce.min.cbl")
        kind, detail = details.get(seed, (d.name.split("-")[1].upper(), ""))
        if args.compiler == "cobolc":
            detail = (read(d / "why.txt") or detail).strip()
        else:
            j = (read(d / "judge.log") or "").splitlines()
            if j:
                detail = j[0].split(": ", 1)[-1]
        entry = {
            "seed": seed,
            "kind": kind,
            "signature": sig or kind,
            "key": sig_key(args.compiler, sig or kind),
            "detail": detail[:2000],
            "lines": lines(prog),
            "reduced_lines": lines(red),
            "reduced": read(red, MAX_REPRO),
            "reduced_outcome": (read(d / "cobreduce.min.outcome") or "").strip().split(": ", 1)[-1][:2000] or None,
            "reduction_note": ((read(d / "cobreduce.log") or read(d / "creduce.log") or "").strip().splitlines() or [""])[-1][:300],
            "reference_out": read(d / "gnucobol.out", 4000),
            "compiler_out": read(d / f"{args.compiler}.out", 4000),
        }
        failures.append(entry)
    res = {
        "compiler": args.compiler,
        "commit": args.commit,
        "start": args.start,
        "count": args.count,
        "counts": counts,
        "failures": failures,
    }
    if args.levels:
        res["levels"] = parse_levels(log)
        res["note"] = args.note
    (out / "results.json").write_text(json.dumps(res, indent=1) + "\n")
    print(f"{args.compiler}: {counts}, {len(failures)} kept failure(s)")


# ---------------------------------------------------------------- board

def summarize(counts):
    def total(kinds):
        return sum(v for k, v in counts.items() if k in kinds)

    agree, wrong, rejected = total(AGREE), total(WRONG), total(REJECT)
    timeouts, skipped = total(TIMEOUT), total(SKIP)
    ran = sum(counts.values()) - skipped
    return {
        "programs": ran,
        "agree": agree,
        "wrong": wrong,
        "rejected": rejected,
        "timeout": timeouts,
        "skipped": skipped,
        "agreement": round(agree / ran, 4) if ran else None,
    }


def level_cell(counts):
    """One level against -O0. A program no level compiles was never compared."""
    ran = sum(v for k, v in counts.items() if k not in SKIP | {"REJECT"})
    same = counts.get("same", 0)
    return {"programs": ran, "same": same, "differ": ran - same}


def load_previous(src):
    if not src:
        return None
    try:
        if re.match(r"https?://", src):
            with urllib.request.urlopen(src, timeout=30) as r:
                return json.load(r)
        return json.loads(Path(src).read_text())
    except (OSError, ValueError, urllib.error.URLError) as e:
        print(f"nightly: no previous board ({e}); history starts tonight", file=sys.stderr)
        return None


def board(args):
    date = args.date or dt.datetime.now(dt.timezone.utc).date().isoformat()
    prev = load_previous(args.previous) or {}
    old_rows = {r["name"]: r for r in prev.get("compilers", [])}
    rows = []
    for f in args.results:
        res = json.loads(Path(f).read_text())
        name = res["compiler"]
        meta = COMPILERS[name]
        row = {
            "name": name,
            "label": meta["label"],
            "repo": meta["repo"],
            "fuzzer": meta["fuzzer"],
            "reference": meta["reference"],
            "subset": meta["subset"],
            "commit": res.get("commit"),
            "seeds": [res["start"], res["start"] + res["count"] - 1],
            "counts": res["counts"],
            **summarize(res["counts"]),
            "failures": [],
        }
        if args.levels:
            row["reference"] = "itself at -O0"
            row["knob"] = LEVEL_KNOB[name]
            row["note"] = res.get("note")
            row["levels"] = {k: level_cell(v) for k, v in res["levels"].items()}
        # issue links found on earlier nights stay attached to their signature
        known = {x["key"]: x.get("issue") for x in old_rows.get(name, {}).get("failures", [])}
        for x in res["failures"]:
            x = dict(x)
            x["issue"] = known.get(x["key"])
            row["failures"].append(x)
        rows.append(row)
    order = list(COMPILERS)
    rows.sort(key=lambda r: order.index(r["name"]))

    night = {"date": date, "run": args.run_url,
             "compilers": {r["name"]: {k: r[k] for k in ("programs", "agree", "wrong", "rejected", "agreement")}
                           for r in rows}}
    history = [h for h in prev.get("history", []) if h.get("date") != date]
    history.append(night)
    history = history[-HISTORY_NIGHTS:]

    doc = {
        "schema": 1,
        "generated": dt.datetime.now(dt.timezone.utc).replace(microsecond=0).isoformat(),
        "date": date,
        "run": args.run_url,
        "generator": "crustsmith " + (args.crustsmith_commit or "main"),
        "kind": "levels" if args.levels else "agreement",
        "compilers": rows,
        "history": history,
    }
    Path(args.out).write_text(json.dumps(doc, indent=1) + "\n")
    for r in rows:
        pct = "-" if r["agreement"] is None else f"{100 * r['agreement']:.1f}%"
        print(f"{r['name']:<11} {r['agree']}/{r['programs']} agree ({pct}), "
              f"{r['wrong']} wrong, {r['rejected']} rejected, {len(r['failures'])} kept")


# ---------------------------------------------------------------- file

class GitHub:
    def __init__(self, token, dry_run):
        self.token, self.dry_run = token, dry_run

    def call(self, method, path, body=None):
        req = urllib.request.Request(
            "https://api.github.com/" + path.lstrip("/"),
            method=method,
            data=None if body is None else json.dumps(body).encode(),
            headers={"Accept": "application/vnd.github+json",
                     "X-GitHub-Api-Version": "2022-11-28",
                     "User-Agent": "crustsmith-nightly"},
        )
        if self.token:
            req.add_header("Authorization", f"Bearer {self.token}")
        try:
            with urllib.request.urlopen(req, timeout=60) as r:
                data = r.read()
                return json.loads(data) if data else None
        except urllib.error.HTTPError as e:
            raise RuntimeError(f"{method} {path}: HTTP {e.code} {e.read()[:300]!r}") from None

    def issues_with_label(self, repo):
        """Every issue (open or closed) labelled cross-tool: key -> issue."""
        found, page = {}, 1
        while True:
            try:
                batch = self.call("GET", f"repos/{repo}/issues?labels={LABEL}&state=all&per_page=100&page={page}")
            except RuntimeError as e:
                print(f"nightly: can't list {repo}'s issues: {e}", file=sys.stderr)
                return found
            for it in batch:
                for key in MARKER.findall(it.get("body") or ""):
                    # an open issue wins over a closed one with the same key
                    if key not in found or it["state"] == "open":
                        found[key] = it
            if len(batch) < 100:
                return found
            page += 1

    def ensure_label(self, repo):
        if self.dry_run:
            return
        try:
            self.call("POST", f"repos/{repo}/labels",
                      {"name": LABEL, "color": "5319e7",
                       "description": "Found by crustsmith's nightly cross-tool fuzzing"})
        except RuntimeError as e:
            if "422" not in str(e):  # 422: it exists already
                raise


def strip_kind(kind, detail):
    first = (detail or "").splitlines()[0][:500] if detail else ""
    return first[len(kind) + 1:] if first.startswith(kind + " ") else first


def fence(lang, text):
    ticks = "```"
    while ticks in (text or ""):
        ticks += "`"
    return f"{ticks}{lang}\n{(text or '').rstrip()}\n{ticks}"


WHAT = {
    "DIFF": "wrong output",
    "MISMATCH": "wrong output",
    "CRASH": "crash",
    "BROKEN": "build failure",
    "CFAIL": "compile failure",
    "REJECT": "rejects a valid program",
}

# verbs that every crustsmith program has, so they say nothing in a title
BORING = {"DISPLAY", "STOP", "GOBACK", "EXIT", "MOVE"}
VERB = re.compile(r"^\s*(?:[A-Z0-9-]+\.\s+)?([A-Z][A-Z-]+)\b")


def topic(name, f):
    """A few words for the title: the verbs left in the reduced program, or
    the first line of cobolc's error."""
    text = f.get("reduced") or ""
    if name == "cobolc":
        if f["kind"] == "CFAIL" and f.get("detail"):
            return ": " + f["detail"].splitlines()[0][:90]
        return f" ({f['reduced_lines']}-line Csmith program)" if f.get("reduced_lines") else ""
    verbs = []
    proc = text.split("PROCEDURE DIVISION", 1)[-1]
    for ln in proc.splitlines():
        m = VERB.match(ln[7:] if len(ln) > 7 and ln[:6].strip().isdigit() else ln)
        if m and m.group(1) not in BORING and m.group(1) not in verbs and not m.group(1).startswith("END-"):
            verbs.append(m.group(1))
    if not verbs:
        return ""
    return " with " + ", ".join(verbs[:3])


def issue_text(row, f, doc, reopened_from=None):
    name, kind = row["name"], f["kind"]
    levels = doc.get("kind") == "levels"
    title = f"[{'opt-levels' if levels else 'cross-tool'}] {WHAT.get(kind, kind)}{topic(name, f)}"
    if levels:
        how = (f"The same program behaved differently at different optimization levels ({row['knob']}). "
               f"It is {row['fuzzer']} seed {f['seed']}. An optimizer may not change what a program prints, so "
               f"either a level miscompiles it or the generated code has undefined behaviour that -O0 forgives.")
        lang = "c" if name == "cobolc" else "cobol"
        repro = (f"Reproduce with crustsmith: `tools/cobolc-levels.sh COBOLC 1 {f['seed']} out`." if name == "cobolc" else
                 f"Reproduce with crustsmith: `crustsmith-diff --judge repro.cbl --compiler {name} --levels all`.")
    elif name == "cobolc":
        how = (f"Csmith {f['seed']} (csmith 2.3, default flags), built natively with "
               "`gcc -m32 -malign-double` and through cobolc, gave different results.")
        lang = "c"
        repro = ("Reproduce with cobolc's `tools/fuzz.sh 1 " f"{f['seed']}` (needs csmith, libcsmith-dev, "
                 "gcc-multilib), or on the reduced program below: build it natively and with `bin/c2cob`, "
                 "with `COBOLC_CPPFLAGS=\"-DCSMITH_MINIMAL -DNO_PRINTF -I tools/csmith -I /usr/include/csmith\"`.")
    else:
        how = (f"crustsmith seed {f['seed']} (`crustsmith-diff 1 {f['seed']} --compilers {name}`) "
               f"gave a different result from {row['reference']}, the reference.")
        lang = "cobol"
        repro = (f"Reproduce with crustsmith: `crustsmith-diff --judge repro.cbl --compiler {name}` "
                 "(GnuCOBOL 3.2 `cobc` on the PATH).")
    run = "optimization-level run" if levels else "cross-tool run"
    board_url = "https://cobolverse.github.io/crustsmith/#levels" if levels else "https://cobolverse.github.io/#agreement"
    parts = [
        f"crustsmith's nightly {run} found this on {doc['date']}.",
        "",
        how,
        "",
        f"**Outcome:** {kind}: {strip_kind(kind, f['detail'])}",
    ]
    if reopened_from:
        parts += ["", f"This came back after {reopened_from} was closed."]
    parts += ["", f"### Reduced program ({f['lines']} -> {f['reduced_lines']} lines)", "",
              fence(lang, f["reduced"])]
    if f.get("reduced_outcome"):
        parts += ["", "The reduced program's outcome: " + f["reduced_outcome"].splitlines()[0][:500] + "."]
    if name == "cobolc" and f.get("detail"):
        script = "cobolc-levels.sh" if levels else "fuzz.sh"
        parts += ["", f"{script}'s reason for the original program:", "", fence("", f["detail"])]
    parts += ["", repro, "",
              f"Compiler commit: `{row.get('commit') or 'main'}`. Generator: {doc['generator']}.",
              f"Run: {doc['run'] or '(local)'}" ,
              f"Board: {board_url}",
              "",
              f"_Filed automatically by crustsmith's nightly {run}; one issue per failure signature "
              f"(`{f['signature'][:120]}`). Close it when fixed: if the signature shows up again, the run opens a new issue._",
              f"<!-- cross-tool-sig: {f['key']} -->"]
    return title, "\n".join(parts)


def file_issues(args):
    doc = json.loads(Path(args.board).read_text())
    token = os.environ.get("GH_TOKEN") or os.environ.get("GITHUB_TOKEN")
    dry = args.dry_run or not token
    if not token and not args.dry_run:
        print("nightly: no $GH_TOKEN, so this is a dry run (nothing is filed)", file=sys.stderr)
    gh = GitHub(token, dry)
    report = []
    for row in doc["compilers"]:
        repo = row["repo"]
        if not repo:
            for f in row["failures"]:
                report.append(f"- {row['name']} seed {f['seed']}: {f['signature']} (not filed: "
                              f"report to {'GCC Bugzilla' if row['name'] == 'gcobol' else row['label'] + ' upstream'} by hand)")
            continue
        existing = gh.issues_with_label(repo)  # public repositories: a dry run can look too
        new = 0
        for f in row["failures"]:
            if f["kind"] in TIMEOUT:
                report.append(f"- {row['name']} seed {f['seed']}: TIMEOUT (slow, not filed)")
                continue
            if not f.get("reduced"):
                report.append(f"- {row['name']} seed {f['seed']}: {f['signature']} (not reduced, not filed)")
                continue
            it = existing.get(f["key"])
            if it and it["state"] == "open":
                f["issue"] = it["html_url"]
                report.append(f"- {row['name']} seed {f['seed']}: {f['signature']}: already open, {it['html_url']}")
                continue
            if new >= args.max_new:
                report.append(f"- {row['name']} seed {f['seed']}: {f['signature']} (over tonight's limit of {args.max_new} new issues)")
                continue
            title, body = issue_text(row, f, doc, reopened_from=it["html_url"] if it else None)
            if dry:
                report.append(f"- {row['name']} seed {f['seed']}: would file in {repo}: {title}")
                if args.show:
                    print(f"---- {repo}: {title}\n{body}\n")
                continue
            gh.ensure_label(repo)
            created = gh.call("POST", f"repos/{repo}/issues", {"title": title, "body": body, "labels": [LABEL]})
            f["issue"] = created["html_url"]
            new += 1
            report.append(f"- {row['name']} seed {f['seed']}: filed {created['html_url']}")
    Path(args.board).write_text(json.dumps(doc, indent=1) + "\n")
    text = "\n".join(report) or "- nothing to file"
    print(text)
    if args.summary:
        with open(args.summary, "a") as s:
            s.write(f"### Issues{' (dry run)' if dry else ''}\n\n{text}\n")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    c = sub.add_parser("collect")
    c.add_argument("out")
    c.add_argument("--compiler", required=True, choices=list(COMPILERS))
    c.add_argument("--start", type=int, required=True)
    c.add_argument("--count", type=int, required=True)
    c.add_argument("--commit")
    c.add_argument("--levels", action="store_true", help="an optimization-level run")
    c.add_argument("--note", help="why there are no results, for the board")
    b = sub.add_parser("board")
    b.add_argument("results", nargs="+")
    b.add_argument("--out", required=True)
    b.add_argument("--previous")
    b.add_argument("--levels", action="store_true", help="an optimization-level run")
    b.add_argument("--run-url")
    b.add_argument("--date")
    b.add_argument("--crustsmith-commit")
    f = sub.add_parser("file")
    f.add_argument("board")
    f.add_argument("--dry-run", action="store_true")
    f.add_argument("--show", action="store_true", help="print the issues a dry run would file")
    f.add_argument("--max-new", type=int, default=2, help="new issues per repository per night")
    f.add_argument("--summary", help="append a markdown report here ($GITHUB_STEP_SUMMARY)")
    args = ap.parse_args()
    {"collect": collect, "board": board, "file": file_issues}[args.cmd](args)


if __name__ == "__main__":
    main()
