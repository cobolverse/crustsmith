//! Differential fuzzing: one crustsmith program, several COBOL compilers.
//!
//! For every seed and every compiler under test, crustsmith generates a
//! program within what that compiler accepts (its compat profile), GnuCOBOL
//! compiles and runs it as the reference, the compiler under test compiles
//! and runs the same text, and the two outputs are compared.
//!
//! Usage:
//!   crustsmith-diff [N] [start] --compilers gcobol,cobol2rust,ferrobol,ourobol
//!                   [--cobc PATH] [--gcobol PATH] [--cobol2rust PATH/cobol2rust.py]
//!                   [--python PATH] [--rustc PATH] [--ferrobol PATH]
//!                   [--ourobol DIR] [--cc PATH]
//!                   [--work DIR] [--no-minimize] [--min-budget N] [--known-bugs]
//!
//! Outcomes, per compiler and seed:
//!   same       output matches GnuCOBOL's
//!   DIFF       compiled and ran, but printed something else          (bug)
//!   CRASH      compiled, then exited non-zero or timed out            (bug)
//!   BROKEN     a translator wrote code its own back end can't build   (bug)
//!   REJECT     refused the program: a bug for gcobol, and "not supported
//!              yet" for the subset compilers (cobol2rust, ferrobol,
//!              ourobol)
//!   skip       GnuCOBOL itself failed on the program (crustsmith's problem;
//!              crustsmith-fuzz catches those)
//!
//! Output is compared line by line with trailing blanks removed. The first
//! failing program per compiler and outcome is shrunk statement by statement
//! (while it keeps failing the same way) and kept, with both outputs, under
//! the work directory. Exit status is 1 if any bug outcome was seen.
//!
//! With --levels, no reference: each compiler against itself, at different
//! optimization levels.
//!   crustsmith-diff [N] [start] --compilers gnucobol,gcobol,... --levels all
//!   crustsmith-diff ... --levels O0,O2        (the first one is the baseline)
//! What the level is depends on the compiler: cobc -O.., gcobol -O.., rustc's
//! opt-level for cobol2rust's Rust, cc -O.. for ourobol's C, and ferrobol -O0/-O1
//! (its bytecode optimizer). A correct optimizer can't change what a program
//! prints, so every difference is a bug, in the compiler or in the code it
//! generated (undefined behaviour that one level happens to forgive). There:
//!   DIFF       a level printed something else than the baseline
//!   CRASH      some levels ran to the end and others did not
//!   BROKEN     some levels compile and others do not
//!   REJECT     refused at every level: not the optimizer's doing, but still a
//!              bug for a full compiler (gcobol, gnucobol)
//!   skip       ran and failed the same way at every level
//! Even seeds get programs whose output the standard defines; odd seeds also get
//! the implementation-defined forms (overflow, binary items, invalid numeric
//! data), which one compiler still has to treat alike at every level.
//!
//! One program, as an interestingness test for a reducer such as cobreduce:
//!   crustsmith-diff --judge prog.cbl --compiler C --save-sig FILE   (record)
//!   crustsmith-diff --judge prog.cbl --compiler C --same-sig FILE   (test)
//! The signature is the outcome kind and the shape of its first line
//! (digit runs -> 9, letter runs -> A, positions dropped), so a reduction
//! cannot drift onto a different bug. --same-sig exits 0 when the program
//! still fails that way, 1 when not. GnuCOBOL runs with -debug here, so an
//! out-of-range subscript is a skip rather than a "difference". With --levels
//! the signature also has the disagreeing level and what GnuCOBOL -debug says.

use crustsmith::exec::{run_with_timeout, Ran};
use crustsmith::reduce::minimize;
use crustsmith::{check_program, Feature, Profile};
use rand::{Rng, SeedableRng};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

const COMPILE_SECS: u64 = 120;

/// Bugs crustsmith-diff found, with a reproducer each under
/// tools/repro/. `--known-bugs` generates the forms that trigger them again.
pub const KNOWN_BUGS: &[(&str, &str, &str)] = &[
    ("gcobol 15.2", "SIGSEGV in a caller's COMPUTE ... ON SIZE ERROR after the called program took ON SIZE ERROR", "gcobol-size-error-after-call.cbl"),
    ("gcobol 15.2", "SIGSEGV in DIVIDE ... REMAINDER into a LINKAGE SECTION item", "gcobol-remainder-linkage.cbl"),
    ("gcobol 15.2", "rejects the class condition `x IS NOT class-name`", "gcobol-is-not-class.cbl"),
    ("gcobol 15.2", "SIGSEGV in a COMPUTE ... ON SIZE ERROR that runs before the first one in the source has", "gcobol-size-error-order.cbl"),
    ("gcobol 15.2", "subtracting a product with a compound factor (B - X * Y * Z) gives 0 or 1", "gcobol-product-subtraction.cbl"),
    ("gcobol 15.2", "DIVIDE ... REMAINDER with a negative dividend: SIZE ERROR and remainder 0", "gcobol-remainder-negative.cbl"),
    ("gcobol 15.2, 16", "MOVE A(off:) TO B, B as long as A, reads past the end of A", "gcobol-refmod-tail.cbl"),
    ("gcobol 16", "internal compiler error in MULTIPLY A BY B when A is a signed binary item (not gated; --levels writes binary items)", "gcobol-multiply-signed-binary.cbl"),
    ("ferrobol main", "packed VALUE digits, MOVE truncation, + sign and trailing spaces on DISPLAY (not gated)", "ferrobol-display-and-move.cbl"),
];
const RUN_SECS: u64 = 15;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
enum Compiler {
    GnuCobol,
    Gcobol,
    Cobol2Rust,
    Ferrobol,
    Ourobol,
}

impl Compiler {
    fn parse(s: &str) -> Option<Compiler> {
        match s.trim().to_ascii_lowercase().as_str() {
            "gnucobol" | "cobc" => Some(Compiler::GnuCobol),
            "gcobol" => Some(Compiler::Gcobol),
            "cobol2rust" => Some(Compiler::Cobol2Rust),
            "ferrobol" => Some(Compiler::Ferrobol),
            "ourobol" => Some(Compiler::Ourobol),
            _ => None,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Compiler::GnuCobol => "gnucobol",
            Compiler::Gcobol => "gcobol",
            Compiler::Cobol2Rust => "cobol2rust",
            Compiler::Ferrobol => "ferrobol",
            Compiler::Ourobol => "ourobol",
        }
    }
    /// Full compilers must accept every program crustsmith writes for them;
    /// subset compilers may reject what they have not implemented yet.
    fn is_subset(self) -> bool {
        matches!(self, Compiler::Cobol2Rust | Compiler::Ferrobol | Compiler::Ourobol)
    }
    /// The levels `--levels all` runs, baseline first.
    fn levels(self) -> &'static [Level] {
        match self {
            // its bytecode optimizer is on or off
            Compiler::Ferrobol => &[Level::O0, Level::O1],
            _ => &Level::ALL,
        }
    }
    /// What crustsmith writes for this compiler. Without `known_bugs`, forms
    /// that hit a reported bug (KNOWN_BUGS in this file) are left out, so a
    /// run on stock toolchains is green unless something new turns up.
    fn profile(self, known_bugs: bool) -> Profile {
        match self {
            Compiler::GnuCobol => Profile::default(),
            Compiler::Gcobol if known_bugs => Profile::default(),
            Compiler::Gcobol => Profile {
                omit: vec![
                    Feature::Calls,
                    Feature::ClassNames,
                    Feature::SizeErrorOrder,
                    Feature::ProductSubtraction,
                    Feature::Remainder,
                    Feature::RefModTail,
                ],
                ..Profile::default()
            },
            Compiler::Cobol2Rust => Profile::compat("cobol2rust").unwrap(),
            Compiler::Ferrobol => Profile::compat("ferrobol").unwrap(),
            Compiler::Ourobol => Profile::compat("ourobol").unwrap(),
        }
    }
}

/// An optimization level, as `--levels` names it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Level {
    O0,
    O1,
    O2,
    O3,
    Os,
}

impl Level {
    const ALL: [Level; 5] = [Level::O0, Level::O1, Level::O2, Level::O3, Level::Os];

    fn parse(s: &str) -> Option<Level> {
        Level::ALL.into_iter().find(|l| l.name() == s.trim())
    }
    fn name(self) -> &'static str {
        match self {
            Level::O0 => "O0",
            Level::O1 => "O1",
            Level::O2 => "O2",
            Level::O3 => "O3",
            Level::Os => "Os",
        }
    }
    /// gcobol's, cc's and ferrobol's spelling.
    fn flag(self) -> String {
        format!("-{}", self.name())
    }
    /// cobc has -O where the others have -O1.
    fn cobc_flag(self) -> String {
        if self == Level::O1 { "-O".to_string() } else { self.flag() }
    }
    /// rustc -C opt-level=
    fn rustc_level(self) -> &'static str {
        &self.name()[1..]
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Outcome {
    Same,
    Diff(String),
    Crash(String),
    Broken(String),
    Reject(String),
    Skip(String),
}

impl Outcome {
    fn kind(&self) -> &'static str {
        match self {
            Outcome::Same => "same",
            Outcome::Diff(_) => "DIFF",
            Outcome::Crash(_) => "CRASH",
            Outcome::Broken(_) => "BROKEN",
            Outcome::Reject(_) => "REJECT",
            Outcome::Skip(_) => "skip",
        }
    }
    fn detail(&self) -> &str {
        match self {
            Outcome::Same => "",
            Outcome::Diff(d) | Outcome::Crash(d) | Outcome::Broken(d) | Outcome::Reject(d) | Outcome::Skip(d) => d,
        }
    }
    fn is_bug(&self, c: Compiler) -> bool {
        match self {
            Outcome::Diff(_) | Outcome::Crash(_) | Outcome::Broken(_) => true,
            Outcome::Reject(_) => !c.is_subset(),
            _ => false,
        }
    }
}

#[derive(Clone)]
struct Tools {
    cobc: String,
    gcobol: String,
    cobol2rust: Option<String>,
    python: String,
    rustc: String,
    ferrobol: String,
    /// ourobol's checkout: build/ouro (run `make` there first) and rt/
    ourobol: Option<PathBuf>,
    cc: String,
    cobc_flags: Vec<String>,
}

/// The first line where two outputs part, for a DIFF's detail.
fn first_difference(want: &[String], want_name: &str, got: &[String], got_name: &str) -> String {
    let n = want.len().max(got.len());
    let i = (0..n).find(|&i| want.get(i) != got.get(i)).unwrap_or(0);
    format!(
        "line {}: {} {:?}, {} {:?}",
        i + 1,
        want_name,
        want.get(i).map(|s| s.as_str()).unwrap_or("<end>"),
        got_name,
        got.get(i).map(|s| s.as_str()).unwrap_or("<end>")
    )
}

/// A program's run: what it printed, or why it did not get that far.
enum Run {
    Ok(Ran),
    Rejected(String),
    Broken(String),
}

struct Harness {
    tools: Tools,
    work: PathBuf,
    counter: AtomicU64,
}

fn first_lines(s: &str, n: usize) -> String {
    let v: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).take(n).collect();
    v.join(" | ")
}

/// Line-by-line text with trailing blanks dropped (and CR, and trailing
/// empty lines), so `DISPLAY` padding conventions do not count as a diff.
fn normalize(b: &[u8]) -> Vec<String> {
    let s = String::from_utf8_lossy(b);
    let mut v: Vec<String> = s.lines().map(|l| l.trim_end_matches([' ', '\r']).to_string()).collect();
    while v.last().map(|l| l.is_empty()).unwrap_or(false) {
        v.pop();
    }
    v
}

impl Harness {
    fn fresh_dir(&self, label: &str) -> PathBuf {
        let k = self.counter.fetch_add(1, Ordering::Relaxed) + 1;
        let d = self.work.join(format!("{}-{}", label, k));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("cannot create scratch dir");
        d
    }

    fn cmd(&self, prog: &str, dir: &Path) -> Command {
        let mut c = Command::new(prog);
        c.current_dir(dir);
        c
    }

    fn run_exe(&self, dir: &Path, exe: &Path) -> Run {
        // run in a subdirectory so files the program writes start fresh
        let rd = dir.join("run");
        std::fs::create_dir_all(&rd).ok();
        let mut c = Command::new(exe);
        c.current_dir(&rd);
        match run_with_timeout(&mut c, Duration::from_secs(RUN_SECS)) {
            Ok(r) => Run::Ok(r),
            Err(e) => Run::Broken(format!("cannot start {}: {}", exe.display(), e)),
        }
    }

    fn compile_with(&self, mut c: Command, what: &str) -> Result<(), String> {
        // messages name files in the scratch directory, which is a new one every time
        let dir = c.get_current_dir().map(|d| format!("{}/", d.display())).unwrap_or_default();
        match run_with_timeout(&mut c, Duration::from_secs(COMPILE_SECS)) {
            Ok(r) if r.success() => Ok(()),
            Ok(r) if r.timed_out() => Err(format!("{} timed out", what)),
            Ok(r) => {
                let said = format!("{}{}", r.stderr_text(), r.stdout_text());
                let said = if dir.is_empty() { said } else { said.replace(&dir, "") };
                // GCC may print notes first, and a backtrace after
                match said.find("internal compiler error") {
                    Some(i) => Err(first_lines(&said[i..], 2)),
                    None => Err(first_lines(&said, 3)),
                }
            }
            Err(e) => Err(format!("cannot run {}: {}", what, e)),
        }
    }

    /// Compile and run `text` with `c`, then delete the scratch directory.
    /// `level` None is each compiler's usual way of being run.
    fn build_and_run(&self, c: Compiler, level: Option<Level>, text: &str) -> Run {
        let dir = self.fresh_dir(c.name());
        let r = self.build_and_run_in(c, level, text, &dir);
        let _ = std::fs::remove_dir_all(&dir);
        r
    }

    fn build_and_run_in(&self, c: Compiler, level: Option<Level>, text: &str, dir: &Path) -> Run {
        let dir = dir.to_path_buf();
        let src = dir.join("prog.cbl");
        std::fs::write(&src, text).expect("write prog.cbl");
        let exe = dir.join("prog.exe");
        match c {
            Compiler::GnuCobol => {
                let mut k = self.cmd(&self.tools.cobc, &dir);
                k.args(&self.tools.cobc_flags).args(level.map(Level::cobc_flag)).arg("-x").arg("-o").arg(&exe).arg(&src);
                if let Err(e) = self.compile_with(k, "cobc") {
                    return Run::Rejected(e);
                }
                self.run_exe(&dir, &exe)
            }
            Compiler::Gcobol => {
                let mut k = self.cmd(&self.tools.gcobol, &dir);
                k.args(level.map(Level::flag)).arg("-o").arg(&exe).arg(&src);
                if let Err(e) = self.compile_with(k, "gcobol") {
                    return Run::Rejected(e);
                }
                self.run_exe(&dir, &exe)
            }
            Compiler::Cobol2Rust => {
                let script = self.tools.cobol2rust.as_ref().expect("checked in main");
                let rs = dir.join("prog.rs");
                let mut k = self.cmd(&self.tools.python, &dir);
                k.arg("-I").arg(script).arg(&src).arg("-o").arg(&rs);
                if let Err(e) = self.compile_with(k, "cobol2rust") {
                    return Run::Rejected(e);
                }
                let mut r = self.cmd(&self.tools.rustc, &dir);
                let opt = level.unwrap_or(Level::O1).rustc_level();
                r.arg("-C").arg(format!("opt-level={}", opt)).arg("-o").arg(&exe).arg(&rs);
                if let Err(e) = self.compile_with(r, "rustc") {
                    return Run::Broken(format!("generated Rust does not build: {}", e));
                }
                self.run_exe(&dir, &exe)
            }
            Compiler::Ferrobol => {
                // ferrobol compiles to bytecode and runs it on its VM in one
                // step; "compiled <PROGRAM> (...)" on stderr marks a good parse
                let rd = dir.join("run");
                std::fs::create_dir_all(&rd).ok();
                let mut k = self.cmd(&self.tools.ferrobol, &rd);
                k.args(level.map(Level::flag)).arg(&src);
                match run_with_timeout(&mut k, Duration::from_secs(RUN_SECS)) {
                    Ok(r) => {
                        let compiled = r.stderr_text().lines().any(|l| l.starts_with("compiled "));
                        if !compiled && !r.timed_out() {
                            Run::Rejected(first_lines(&r.stderr_text(), 2))
                        } else {
                            let mut r = r;
                            // drop the banner so stderr holds only the program's own
                            let e: Vec<&str> = std::str::from_utf8(&r.stderr)
                                .unwrap_or("")
                                .lines()
                                .filter(|l| !l.starts_with("compiled "))
                                .collect();
                            r.stderr = e.join("\n").into_bytes();
                            Run::Ok(r)
                        }
                    }
                    Err(e) => Run::Broken(format!("cannot run ferrobol: {}", e)),
                }
            }
            Compiler::Ourobol => {
                // ourobol reads ouro-in.cob and writes ouro-out.c in its
                // working directory; cc builds that against rt/ouro.h
                let root = self.tools.ourobol.as_ref().expect("checked in main");
                std::fs::write(dir.join("ouro-in.cob"), text).expect("write ouro-in.cob");
                let k = self.cmd(&root.join("build").join("ouro").to_string_lossy(), &dir);
                if let Err(e) = self.compile_with(k, "ourobol") {
                    return Run::Rejected(e);
                }
                let mut k = self.cmd(&self.tools.cc, &dir);
                k.arg(level.unwrap_or(Level::O1).flag()).arg("-w").arg("-I").arg(root.join("rt")).arg("-o").arg(&exe).arg(dir.join("ouro-out.c"));
                if let Err(e) = self.compile_with(k, "cc") {
                    return Run::Broken(format!("generated C does not build: {}", e));
                }
                self.run_exe(&dir, &exe)
            }
        }
    }

    fn reference(&self, text: &str, cache: &mut HashMap<String, Result<Vec<String>, String>>) -> Result<Vec<String>, String> {
        if let Some(r) = cache.get(text) {
            return r.clone();
        }
        let r = match self.build_and_run(Compiler::GnuCobol, None, text) {
            Run::Ok(r) if r.success() => Ok(normalize(&r.stdout)),
            Run::Ok(r) => Err(format!("GnuCOBOL run: {} {}", r.describe(), first_lines(&r.stderr_text(), 1))),
            Run::Rejected(e) | Run::Broken(e) => Err(format!("GnuCOBOL compile: {}", e)),
        };
        cache.insert(text.to_string(), r.clone());
        r
    }

    fn judge(&self, c: Compiler, text: &str, cache: &mut HashMap<String, Result<Vec<String>, String>>) -> Outcome {
        if let Some(e) = check_program(text) {
            return Outcome::Skip(format!("structural: {}", e));
        }
        let want = match self.reference(text, cache) {
            Ok(w) => w,
            Err(e) => return Outcome::Skip(e),
        };
        match self.build_and_run(c, None, text) {
            Run::Rejected(e) => Outcome::Reject(e),
            Run::Broken(e) => Outcome::Broken(e),
            Run::Ok(r) if !r.success() => {
                Outcome::Crash(format!("{} {}", r.describe(), first_lines(&r.stderr_text(), 2)))
            }
            Run::Ok(r) => {
                let got = normalize(&r.stdout);
                if got == want {
                    return Outcome::Same;
                }
                Outcome::Diff(first_difference(&want, "gnucobol", &got, c.name()))
            }
        }
    }

    /// Run `text` at every level at once.
    fn run_levels(&self, c: Compiler, levels: &[Level], text: &str) -> Vec<Run> {
        std::thread::scope(|s| {
            let runs: Vec<_> =
                levels.iter().map(|&l| s.spawn(move || self.build_and_run(c, Some(l), text))).collect();
            runs.into_iter().map(|h| h.join().expect("a level's thread panicked")).collect()
        })
    }

    /// The compiler against itself: every level against the first. Returns the
    /// program's outcome, and each level's own (the baseline's is `Same`).
    fn judge_levels(&self, c: Compiler, levels: &[Level], text: &str) -> (Outcome, Vec<Outcome>) {
        let all = |o: Outcome| (o.clone(), vec![o; levels.len()]);
        if let Some(e) = check_program(text) {
            return all(Outcome::Skip(format!("structural: {}", e)));
        }
        compare_levels(levels, &self.run_levels(c, levels, text)).unwrap_or_else(all)
    }

    /// What GnuCOBOL -debug makes of a program: a reduction must not trade the
    /// original's behaviour for an out-of-range subscript.
    fn guard(&self, text: &str) -> String {
        match self.reference(text, &mut HashMap::new()) {
            Ok(_) => "clean".to_string(),
            Err(e) => guard_shape(&e),
        }
    }
}

/// Every level's run against the first's. Err when they all failed alike.
fn compare_levels(levels: &[Level], runs: &[Run]) -> Result<(Outcome, Vec<Outcome>), Outcome> {
    // how far a run got: 0 no program, 1 it failed, 2 it ran to the end
    let stage = |r: &Run| match r {
        Run::Rejected(_) | Run::Broken(_) => 0,
        Run::Ok(r) if !r.success() => 1,
        Run::Ok(_) => 2,
    };
    let what = |r: &Run| match r {
        Run::Rejected(e) | Run::Broken(e) => format!("does not compile: {}", e),
        Run::Ok(r) if !r.success() => format!("{} {}", r.describe(), first_lines(&r.stderr_text(), 2)),
        Run::Ok(_) => "runs to the end".to_string(),
    };
    let base = &runs[0];
    let base_name = levels[0].name();
    let mut each = vec![Outcome::Same];
    for (l, r) in levels.iter().zip(runs).skip(1) {
        let o = if stage(r) != stage(base) {
            let d = format!("{} {}, {} {}", l.name(), what(r), base_name, what(base));
            if stage(r) == 0 || stage(base) == 0 { Outcome::Broken(d) } else { Outcome::Crash(d) }
        } else if let (Run::Ok(b), Run::Ok(r)) = (base, r) {
            let (want, got) = (normalize(&b.stdout), normalize(&r.stdout));
            if want != got {
                Outcome::Diff(first_difference(&want, base_name, &got, l.name()))
            } else if b.describe() != r.describe() {
                Outcome::Crash(format!("{} {}, {} {}", l.name(), r.describe(), base_name, b.describe()))
            } else {
                Outcome::Same
            }
        } else {
            Outcome::Same
        };
        each.push(o);
    }
    if let Some(o) = each.iter().find(|o| **o != Outcome::Same) {
        return Ok((o.clone(), each));
    }
    match stage(base) {
        0 => Err(Outcome::Reject(what(base).trim_start_matches("does not compile: ").to_string())),
        1 => Err(Outcome::Skip(format!("at every level: {}", what(base)))),
        _ => Ok((Outcome::Same, each)),
    }
}

/// "parse error: line 15: ..." and "prog.cbl:111:63:" -> without the numbers,
/// so the same unsupported form counts once.
fn strip_positions(s: &str) -> String {
    let mut out = String::new();
    let mut prev_digit = false;
    for ch in s.chars() {
        if ch.is_ascii_digit() {
            if !prev_digit {
                out.push('N');
            }
            prev_digit = true;
        } else {
            prev_digit = false;
            out.push(ch);
        }
    }
    out
}

/// Digit runs -> 9, letter runs -> A: the shape of a symptom, for --same-sig.
fn shape(s: &str) -> String {
    let mut out = String::new();
    let mut last = ' ';
    for ch in s.chars() {
        let c = if ch.is_ascii_digit() {
            '9'
        } else if ch.is_alphabetic() {
            'A'
        } else {
            ch
        };
        if (c == '9' || c == 'A') && c == last {
            continue;
        }
        out.push(c);
        last = c;
    }
    out
}

/// The shape of a libcob message without the file it names (a scratch
/// directory) and without what it quotes (which item, and its contents):
/// "subscript out of bounds" stays apart from "not numeric", and no more.
fn guard_shape(e: &str) -> String {
    let unquoted: String = e.split('\'').step_by(2).collect();
    let words: Vec<&str> = unquoted.split_whitespace().filter(|w| !w.contains('/')).collect();
    words.join(" ").chars().filter(|c| !c.is_ascii_digit()).collect()
}

/// An outcome's signature: its kind and the shape of its first detail line,
/// without the "line N:" a DIFF starts with (that moves while reducing).
fn signature(o: &Outcome) -> String {
    let d = o.detail();
    let d = match (o, d.find(": ")) {
        (Outcome::Diff(_), Some(i)) if d.starts_with("line ") => &d[i + 2..],
        _ => d,
    };
    let first = d.split(" | ").next().unwrap_or("");
    format!("{} {}", o.kind(), shape(first))
}

fn same_kind(a: &Outcome, b: &Outcome) -> bool {
    std::mem::discriminant(a) == std::mem::discriminant(b)
}

/// An older ferrobol takes -O0 for a file name, so ask its usage text.
fn ferrobol_has_levels(ferrobol: &str) -> bool {
    run_with_timeout(&mut Command::new(ferrobol), Duration::from_secs(RUN_SECS))
        .is_ok_and(|r| r.stderr_text().contains("-O0"))
}

fn usage() -> ! {
    eprintln!(
        "usage: crustsmith-diff [N] [start] --compilers gcobol,cobol2rust,ferrobol,ourobol\n\
         \x20      [--cobc PATH] [--gcobol PATH] [--cobol2rust PATH/cobol2rust.py]\n\
         \x20      [--python PATH] [--rustc PATH] [--ferrobol PATH] [--ourobol DIR] [--cc PATH] [--work DIR] [--no-minimize] [--min-budget N] [--known-bugs]\n\
         \x20      [--levels all|O0,O1,O2,O3,Os]  (each compiler against itself; gnucobol too)\n\
         \x20      crustsmith-diff --judge prog.cbl --compiler C [--save-sig FILE | --same-sig FILE] [tool flags]"
    );
    std::process::exit(2);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut nums: Vec<u64> = Vec::new();
    let mut compilers: Vec<Compiler> = Vec::new();
    let env = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| d.to_string());
    let mut tools = Tools {
        cobc: env("COBC", "cobc"),
        gcobol: env("GCOBOL", "gcobol"),
        cobol2rust: std::env::var("COBOL2RUST").ok(),
        python: env("PYTHON", "python3"),
        rustc: env("RUSTC", "rustc"),
        ferrobol: env("FERROBOL", "ferrobol"),
        ourobol: std::env::var("OUROBOL").ok().map(PathBuf::from),
        cc: env("CC", "cc"),
        cobc_flags: Vec::new(),
    };
    let mut work: Option<PathBuf> = None;
    let mut do_min = true;
    let mut min_budget: i32 = 300;
    let mut known_bugs = false;
    let mut judge: Option<PathBuf> = None;
    let mut judge_compiler: Option<Compiler> = None;
    let mut save_sig: Option<PathBuf> = None;
    let mut same_sig: Option<PathBuf> = None;
    // Some: compare each compiler with itself; empty means all it has
    let mut levels: Option<Vec<Level>> = None;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let val = |i: usize| args.get(i + 1).cloned().unwrap_or_else(|| usage());
        match a {
            "--compilers" => {
                for s in val(i).split(',') {
                    match Compiler::parse(s) {
                        Some(c) => compilers.push(c),
                        None => {
                            eprintln!("unknown compiler {:?} (gcobol, cobol2rust, ferrobol, ourobol)", s);
                            std::process::exit(2);
                        }
                    }
                }
                i += 1;
            }
            "--cobc" => { tools.cobc = val(i); i += 1; }
            "--gcobol" => { tools.gcobol = val(i); i += 1; }
            "--cobol2rust" => { tools.cobol2rust = Some(val(i)); i += 1; }
            "--python" => { tools.python = val(i); i += 1; }
            "--rustc" => { tools.rustc = val(i); i += 1; }
            "--ferrobol" => { tools.ferrobol = val(i); i += 1; }
            "--ourobol" => { tools.ourobol = Some(PathBuf::from(val(i))); i += 1; }
            "--cc" => { tools.cc = val(i); i += 1; }
            "--work" => { work = Some(PathBuf::from(val(i))); i += 1; }
            "--judge" => { judge = Some(PathBuf::from(val(i))); i += 1; }
            "--compiler" => {
                judge_compiler = Some(Compiler::parse(&val(i)).unwrap_or_else(|| usage()));
                i += 1;
            }
            "--save-sig" => { save_sig = Some(PathBuf::from(val(i))); i += 1; }
            "--same-sig" => { same_sig = Some(PathBuf::from(val(i))); i += 1; }
            "--levels" => {
                levels = Some(match val(i).as_str() {
                    "all" => Vec::new(),
                    list => list.split(',').map(|l| Level::parse(l).unwrap_or_else(|| usage())).collect(),
                });
                i += 1;
            }
            "--no-minimize" => do_min = false,
            "--known-bugs" => known_bugs = true,
            "--min-budget" => {
                min_budget = val(i).parse().unwrap_or_else(|_| usage());
                i += 1;
            }
            "-h" | "--help" => usage(),
            other => match other.parse::<u64>() {
                Ok(v) => nums.push(v),
                Err(_) => usage(),
            },
        }
        i += 1;
    }
    if let Some(c) = judge_compiler {
        compilers.push(c);
    }
    if compilers.is_empty() {
        usage();
    }
    compilers.sort();
    compilers.dedup();
    if levels.is_none() && compilers.contains(&Compiler::GnuCobol) {
        eprintln!("gnucobol is the reference; list the compilers to compare with it (or use --levels)");
        std::process::exit(2);
    }
    if levels.as_ref().is_some_and(|l| l.len() == 1) {
        eprintln!("--levels needs two levels to compare");
        std::process::exit(2);
    }
    if levels.is_some() && compilers.contains(&Compiler::Ferrobol) && !ferrobol_has_levels(&tools.ferrobol) {
        eprintln!("this ferrobol has no -O0 switch, so it has no levels to compare");
        std::process::exit(3);
    }
    // the levels to run a compiler at, or None to compare it with GnuCOBOL
    let levels_of = |c: Compiler| -> Option<Vec<Level>> {
        levels.as_ref().map(|l| if l.is_empty() { c.levels().to_vec() } else { l.clone() })
    };
    if compilers.contains(&Compiler::Ourobol) {
        match &tools.ourobol {
            Some(d) if d.join("build").join("ouro").is_file() => {
                tools.ourobol = Some(std::fs::canonicalize(d).expect("cannot resolve --ourobol"));
            }
            _ => {
                eprintln!("ourobol needs --ourobol <checkout> (or $OUROBOL) with build/ouro built by `make`");
                std::process::exit(2);
            }
        }
    }
    if compilers.contains(&Compiler::Cobol2Rust) && tools.cobol2rust.is_none() {
        eprintln!("cobol2rust needs --cobol2rust <path to cobol2rust.py> (or $COBOL2RUST)");
        std::process::exit(2);
    }
    let n = nums.first().copied().unwrap_or(50);
    let start = nums.get(1).copied().unwrap_or(1);
    let work = work.unwrap_or_else(|| std::env::temp_dir().join(format!("crustdiff-{}", std::process::id())));
    std::fs::create_dir_all(&work).expect("cannot create work dir");
    // the compilers run inside per-program directories under it: a relative
    // --work made every path wrong there and every program a "skip"
    let work = std::fs::canonicalize(&work).expect("cannot resolve work dir");
    if let Some(file) = judge {
        // one program: print its outcome, and record or compare its signature
        let c = match (judge_compiler, compilers.as_slice()) {
            (Some(c), _) => c,
            (None, [c]) => *c,
            _ => usage(),
        };
        let text = std::fs::read_to_string(&file).unwrap_or_else(|e| {
            eprintln!("cannot read {}: {}", file.display(), e);
            std::process::exit(2);
        });
        let ls = levels_of(c);
        // under test itself, GnuCOBOL runs as it is; only the guard has -debug
        let plain = Tools { cobc_flags: Vec::new(), ..tools.clone() };
        tools.cobc_flags.push("-debug".to_string());
        let h = Harness { tools, work: work.clone(), counter: AtomicU64::new(0) };
        let (out, sig, bug) = match ls {
            None => {
                let out = h.judge(c, &text, &mut HashMap::new());
                let (sig, bug) = (signature(&out), out.is_bug(c));
                (out, sig, bug)
            }
            Some(ls) => {
                let hp = Harness { tools: plain, work: work.join("plain"), counter: AtomicU64::new(0) };
                let (out, each) = hp.judge_levels(c, &ls, &text);
                // "-" when they all fail alike: no level stands out
                let first = each.iter().position(|o| *o != Outcome::Same).filter(|&i| i > 0).map_or("-", |i| ls[i].name());
                let sig = format!("{} [{} vs {}; GnuCOBOL -debug: {}]", signature(&out), first, ls[0].name(), h.guard(&text));
                let bug = out.is_bug(c);
                (out, sig, bug)
            }
        };
        let _ = std::fs::remove_dir_all(&work);
        println!("{} {}: {} {}", file.display(), c.name(), out.kind(), out.detail());
        if let Some(p) = save_sig {
            std::fs::write(&p, format!("{}\n", sig)).expect("cannot write --save-sig");
        }
        if let Some(p) = same_sig {
            let want = std::fs::read_to_string(&p).unwrap_or_default();
            std::process::exit(if want.trim_end() == sig { 0 } else { 1 });
        }
        std::process::exit(if bug { 1 } else { 0 });
    }
    let h = Harness { tools, work: work.clone(), counter: AtomicU64::new(0) };

    // tally[compiler][kind] = count; reasons[compiler][first line] = count
    let mut tally: BTreeMap<Compiler, BTreeMap<&'static str, usize>> = BTreeMap::new();
    let mut reasons: BTreeMap<Compiler, BTreeMap<String, usize>> = BTreeMap::new();
    let mut kept: BTreeMap<(Compiler, &'static str), PathBuf> = BTreeMap::new();
    // level_tally[compiler][level's index][kind] = count
    let mut level_tally: BTreeMap<Compiler, Vec<BTreeMap<&'static str, usize>>> = BTreeMap::new();
    let mut bugs = 0usize;

    for seed in start..start + n {
        let mut rng = rand::rngs::StdRng::seed_from_u64(seed ^ 0xD1FF_5EED_0BAD_C0DE);
        let stmts = rng.random_range(20..60) as i32;
        let mut cache: HashMap<String, Result<Vec<String>, String>> = HashMap::new();
        for &c in &compilers {
            let mut prof = c.profile(known_bugs);
            let ls = levels_of(c);
            if ls.is_none() || seed % 2 == 0 {
                prof.omit.push(Feature::ImplDefined);
            }
            let mut g = prof.generator(seed, stmts, true);
            let tail = g.rand_tail();
            let pid = format!("COBRAND-{:08}-{}", seed, tail);
            let text = g.generate(&pid, &format!("crustsmith-diff seed={} compiler={}", seed, c.name()));
            let out = match &ls {
                None => h.judge(c, &text, &mut cache),
                Some(ls) => {
                    let (out, each) = h.judge_levels(c, ls, &text);
                    let t = level_tally.entry(c).or_insert_with(|| vec![BTreeMap::new(); ls.len()]);
                    for (t, o) in t.iter_mut().zip(&each) {
                        *t.entry(o.kind()).or_default() += 1;
                    }
                    out
                }
            };
            *tally.entry(c).or_default().entry(out.kind()).or_default() += 1;
            if matches!(out, Outcome::Reject(_)) {
                let key: String = strip_positions(out.detail()).chars().take(110).collect();
                *reasons.entry(c).or_default().entry(key).or_default() += 1;
            }
            if out != Outcome::Same && !matches!(out, Outcome::Skip(_)) && !(matches!(out, Outcome::Reject(_)) && c.is_subset()) {
                println!("seed {} {}: {} {}", seed, c.name(), out.kind(), out.detail());
            }
            if out.is_bug(c) {
                bugs += 1;
                let key = (c, out.kind());
                if !kept.contains_key(&key) {
                    let dir = work.join(format!("{}-{}-seed{}", c.name(), out.kind().to_ascii_lowercase(), seed));
                    std::fs::create_dir_all(&dir).ok();
                    std::fs::write(dir.join("prog.cbl"), &text).ok();
                    let mut small = text.clone();
                    if do_min {
                        let target = out.clone();
                        small = minimize(&text, min_budget, |cand| {
                            let o = match &ls {
                                None => h.judge(c, cand, &mut HashMap::new()),
                                Some(ls) => h.judge_levels(c, ls, cand).0,
                            };
                            same_kind(&o, &target)
                        });
                        std::fs::write(dir.join("min.cbl"), &small).ok();
                    }
                    // record both outputs of the (smallest) reproducer
                    let mut cc = HashMap::new();
                    let fin = match &ls {
                        None => h.judge(c, &small, &mut cc),
                        Some(ls) => h.judge_levels(c, ls, &small).0,
                    };
                    let refout = match h.reference(&small, &mut cc) {
                        Ok(v) => v.join("\n"),
                        Err(e) => e,
                    };
                    std::fs::write(dir.join("gnucobol.out"), refout + "\n").ok();
                    // (gnucobol.out, plain cobc's, stays there as a second opinion)
                    let runs = match &ls {
                        None => vec![(c.name().to_string(), h.build_and_run(c, None, &small))],
                        Some(ls) => ls
                            .iter()
                            .map(|l| format!("{}-{}", c.name(), l.name()))
                            .zip(h.run_levels(c, ls, &small))
                            .collect(),
                    };
                    for (name, r) in runs {
                        if let Run::Ok(r) = r {
                            std::fs::write(dir.join(format!("{}.out", name)), &r.stdout).ok();
                            std::fs::write(dir.join(format!("{}.err", name)), &r.stderr).ok();
                        }
                    }
                    std::fs::write(dir.join("outcome.txt"), format!("{} {}\n", fin.kind(), fin.detail())).ok();
                    println!(
                        "  kept {} ({} -> {} lines)",
                        dir.display(),
                        text.lines().count(),
                        small.lines().count()
                    );
                    kept.insert(key, dir);
                }
            }
        }
    }

    println!();
    let reference = if levels.is_some() { "the same compiler at its first level" } else { "GnuCOBOL" };
    println!("{} seeds from {} (reference: {})", n, start, reference);
    let kinds = |t: &BTreeMap<&'static str, usize>| -> String {
        let parts: Vec<String> = ["same", "DIFF", "CRASH", "BROKEN", "REJECT", "skip"]
            .iter()
            .filter_map(|k| t.get(k).map(|v| format!("{} {}", v, k)))
            .collect();
        parts.join(", ")
    };
    for c in &compilers {
        let t = tally.get(c).cloned().unwrap_or_default();
        println!("  {:<10} {}", c.name(), kinds(&t));
        if let (Some(ls), Some(ts)) = (levels_of(*c), level_tally.get(c)) {
            for (l, t) in ls.iter().zip(ts).skip(1) {
                println!("      {} vs {}: {}", l.name(), ls[0].name(), kinds(t));
            }
        }
        if c.is_subset() {
            if let Some(r) = reasons.get(c) {
                let mut v: Vec<(&String, &usize)> = r.iter().collect();
                v.sort_by(|a, b| b.1.cmp(a.1));
                for (msg, k) in v.into_iter().take(5) {
                    println!("      {:>4} x not supported yet: {}", k, msg);
                }
            }
        }
    }
    println!("work dir: {}", work.display());
    if bugs > 0 {
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A finished run, made by a real process so it has a real exit status.
    fn ran(out: &str, code: i32) -> Run {
        let mut k = Command::new("sh");
        k.arg("-c").arg(format!("printf '%s' '{}'; exit {}", out, code));
        Run::Ok(run_with_timeout(&mut k, Duration::from_secs(5)).unwrap())
    }

    const L: [Level; 3] = [Level::O0, Level::O1, Level::O2];

    #[test]
    fn levels_that_agree_are_same() {
        let (o, each) = compare_levels(&L, &[ran("A  \nB", 0), ran("A\nB", 0), ran("A\nB\n", 0)]).unwrap();
        assert_eq!(o, Outcome::Same);
        assert_eq!(each, vec![Outcome::Same; 3]);
    }

    #[test]
    fn one_level_that_prints_something_else_is_a_diff() {
        let (o, each) = compare_levels(&L, &[ran("7", 0), ran("7", 0), ran("8", 0)]).unwrap();
        assert_eq!(o, Outcome::Diff("line 1: O0 \"7\", O2 \"8\"".to_string()));
        assert_eq!(each[1], Outcome::Same);
        assert_eq!(each[2], o);
    }

    #[test]
    fn a_level_that_dies_or_does_not_compile_is_a_bug_either_way_round() {
        let bad = || Run::Rejected("ice".to_string());
        let kind = |r: Vec<Run>| compare_levels(&L, &r).unwrap().0.kind();
        assert_eq!(kind(vec![ran("7", 0), ran("7", 0), ran("", 1)]), "CRASH");
        assert_eq!(kind(vec![ran("", 1), ran("7", 0), ran("7", 0)]), "CRASH");
        assert_eq!(kind(vec![ran("", 1), ran("", 1), ran("", 2)]), "CRASH");
        assert_eq!(kind(vec![ran("7", 0), bad(), ran("7", 0)]), "BROKEN");
        assert_eq!(kind(vec![bad(), ran("7", 0), ran("7", 0)]), "BROKEN");
    }

    #[test]
    fn the_guard_keeps_the_kind_of_error_only() {
        let a = "GnuCOBOL run: exit 1 libcob: /tmp/a-1/prog.cbl:70: error: 'WS-A' (Type: PACKED) not numeric: '  '";
        let b = "GnuCOBOL run: exit 1 libcob: /tmp/b/c/prog.cbl:8: error: 'WS-LONG-B2' (Type: PACKED) not numeric: 'x'";
        let c = "GnuCOBOL run: exit 1 libcob: /tmp/b/c/prog.cbl:8: error: subscript of 'WS-B' out of bounds: 9";
        assert_eq!(guard_shape(a), guard_shape(b));
        assert_ne!(guard_shape(a), guard_shape(c));
        assert!(guard_shape(c).contains("subscript of"));
    }

    #[test]
    fn failing_alike_at_every_level_is_not_the_optimizers_bug() {
        let bad = || Run::Rejected("no such verb".to_string());
        assert_eq!(compare_levels(&L, &[bad(), bad(), bad()]).unwrap_err(), Outcome::Reject("no such verb".to_string()));
        let e = compare_levels(&L, &[ran("x", 3), ran("x", 3), ran("x", 3)]).unwrap_err();
        assert_eq!(e.kind(), "skip");
        assert!(!e.is_bug(Compiler::Gcobol));
    }
}
