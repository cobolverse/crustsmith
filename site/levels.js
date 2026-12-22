// The optimization-level table: optlevels.json, written by the nightly run of
// .github/workflows/opt-levels.yml and put beside this page by pages.yml.
const LEVELS = ["O1", "O2", "O3", "Os"];
const WHAT = { DIFF: "wrong output", MISMATCH: "wrong output", CRASH: "crash", BROKEN: "does not compile",
  CFAIL: "does not compile", REJECT: "refused at every level", TIMEOUT: "too slow" };

function el(tag, attrs = {}, ...kids) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) e.setAttribute(k, v);
  e.append(...kids);
  return e;
}

function cell(c) {
  if (!c) return el("td", { class: "num" }, "–");
  if (!c.programs) return el("td", { class: "num" }, "none ran");
  return c.differ
    ? el("td", { class: "num differ" }, `${c.differ} of ${c.programs} differ`)
    : el("td", { class: "num same" }, `${c.same} same`);
}

function found(row) {
  const td = el("td");
  if (row.note) td.append(row.note);
  else if (!row.failures.length) td.append(row.programs ? "nothing" : "–");
  row.failures.forEach((f, i) => {
    const crash = /internal compiler error/.test(f.detail || "") ? "compiler crash, " : "";
    const text = `${crash}${WHAT[f.kind] || f.kind} (seed ${f.seed})`;
    if (i) td.append(", ");
    td.append(f.issue ? el("a", { href: f.issue }, text) : text);
  });
  return td;
}

function render(doc) {
  const head = el("tr", {}, el("th", { scope: "col" }, "Compiler"), el("th", { scope: "col" }, "What changes"),
    ...LEVELS.map((l) => el("th", { scope: "col", class: "num" }, `${l} vs O0`)), el("th", { scope: "col" }, "Found"));
  const rows = doc.compilers.map((r) => el("tr", {}, el("th", { scope: "row" }, r.label), el("td", {}, r.knob),
    ...LEVELS.map((l) => cell(r.levels[l])), found(r)));
  document.getElementById("levels-table").replaceChildren(
    el("table", { class: "levels" }, el("thead", {}, head), el("tbody", {}, ...rows)));
  const total = doc.history.reduce((n, h) => n + Object.values(h.compilers).reduce((m, c) => m + c.programs, 0), 0);
  const nights = doc.history.length;
  const meta = document.getElementById("levels-meta");
  meta.replaceChildren(`Run of ${doc.date}. ${total.toLocaleString("en")} programs over ${nights} ${nights === 1 ? "run" : "runs"}. `);
  if (doc.run) meta.append(el("a", { href: doc.run }, "The run and its programs"));
}

fetch("optlevels.json")
  .then((r) => (r.ok ? r.json() : Promise.reject(new Error(`HTTP ${r.status}`))))
  .then(render)
  .catch((e) => {
    document.getElementById("levels-table").replaceChildren(
      el("p", { class: "small" }, `The last run's results did not load (${e.message}).`));
  });
