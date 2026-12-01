#!/usr/bin/env node
// render-overview.js - assemble a review-flow run's HTML overview from the
// explainer's items file and the review block, in one fixed shell.
//
//   node render-overview.js <run_dir>          assemble out/overview.html
//   node render-overview.js <run_dir> --lint   check out/overview.items.json only
//   node render-overview.js <run_dir> --check-ledger   check out/ledger.json against the candidates
//
// Inputs (all under <run_dir>): brief.md, out/pr.diff, the checkout repo/,
// out/overview.items.json (written by the explainer; schema in
// pr-overview/REFERENCE.md) and out/review-block.json (written by
// render-review.js). Either may be missing: assembly always writes a page,
// with a placeholder for a review still running and a fallback page with only
// the review block when the items file is missing or invalid.
//
// The output depends only on its inputs (no timestamps), so re-running after
// either input changes is the whole update path; nothing edits the page by hand.

const fs = require("fs");
const path = require("path");
const { spawnSync } = require("child_process");

const SHELL = path.join(path.dirname(fs.realpathSync(__filename)), "pr-overview", "shell.html");

const LEVELS = ["Light", "Standard", "Deep"];
const DIMENSIONS = ["Blast radius", "Reversibility", "Architectural fit", "Safety net"];
const DIM_SHORT = { "Blast radius": "Blast", Reversibility: "Undo", "Architectural fit": "Fit", "Safety net": "Proof" };
const RISKS = ["low", "medium", "high", "unknown"];
const TYPES = {
  decision: ["decision", "t-decision"],
  "pattern-introduced": ["pattern introduced", "t-pattern"],
  "pattern-missed": ["pattern missed", "t-pattern"],
  "pattern-followed": ["pattern followed", "t-pattern"],
  "behaviour-change": ["behaviour change", "t-behaviour"],
  "bundled-unit": ["bundled unit", ""],
};
const DECLARED = { declared: ["declared", ""], undeclared: ["not in PR body", "undecl"], partly: ["partly declared", "undecl"] };
const EVIDENCE = { "test-run": "test run", "assertion-read": "assertion read", none: "none" };

// A claim that something is absent has to be backed by a recorded search.
// Each pattern names the noun an absence_checks claim must mention.
const ABSENCE = [
  [/\b(?:no|without(?: a| any)?)\s+(?:feature[- ])?(?:flag|flags|kill switch)\b/i, /flag|kill switch/i],
  [/\b(?:no|without(?: a| any)?)\s+(?:staged\s+)?rollout\b/i, /rollout|flag/i],
  [/\b(?:no|without(?: a| any)?)\s+(?:unit\s+|integration\s+)?tests?\b|\bnot (?:tested|covered)\b|\buntested\b/i, /test/i],
  [/\bnothing\s+(?:reads|uses|calls|checks|consumes)\b|\bno (?:callers?|readers?|consumers?)\b/i, /read|use|call|consum|caller/i],
];

function main() {
  const args = process.argv.slice(2);
  const runDir = args.find((a) => !a.startsWith("--"));
  const lintOnly = args.includes("--lint");
  if (!runDir) {
    console.error("usage: render-overview.js <run_dir> [--lint | --check-ledger]");
    process.exit(2);
  }
  const outDir = path.join(runDir, "out");
  const brief = readBrief(path.join(runDir, "brief.md"));
  const diff = parseDiff(readText(path.join(outDir, "pr.diff")) || "");
  const repoDir = fs.existsSync(path.join(runDir, "repo", ".git")) ? path.join(runDir, "repo") : null;
  const itemsPath = path.join(outDir, "overview.items.json");
  const ledgerPath = path.join(outDir, "ledger.json");
  const ledger = readJson(ledgerPath);

  if (args.includes("--check-ledger")) {
    const candidates = readJson(path.join(outDir, "removed-candidates.json"));
    const res = ledger ? checkLedger(ledger, candidates, { diff, repoDir, brief }) : { errors: ["out/ledger.json is missing or not valid JSON"], warnings: [] };
    process.stdout.write(JSON.stringify({ ok: res.errors.length === 0, ...res }, null, 2) + "\n");
    process.exit(res.errors.length ? 1 : 0);
  }

  let items = null;
  let errors = [];
  let warnings = [];
  if (!fs.existsSync(itemsPath)) errors.push("out/overview.items.json does not exist");
  else {
    try {
      items = JSON.parse(fs.readFileSync(itemsPath, "utf8"));
    } catch (e) {
      errors.push(`out/overview.items.json is not valid JSON: ${e.message}`);
    }
    if (items) ({ errors, warnings } = lint(items, { diff, repoDir, brief, ledger }));
  }

  if (lintOnly) {
    process.stdout.write(JSON.stringify({ ok: errors.length === 0, errors, warnings }, null, 2) + "\n");
    process.exit(errors.length ? 1 : 0);
  }

  const block = readJson(path.join(outDir, "review-block.json"));
  const check = readJson(path.join(outDir, "page-check.json"));
  const ok = items && errors.length === 0;
  reviewLink = reviewLinker({ brief, diff, repoDir });
  const html = ok ? renderPage(items, block, brief, diff, ledger, check) : renderFallback(brief, diff, block, errors);
  const overviewPath = path.join(outDir, "overview.html");
  fs.writeFileSync(overviewPath, html);
  process.stdout.write(
    JSON.stringify({
      overview: overviewPath,
      overview_url: "file://" + encodeURI(path.resolve(overviewPath)),
      items_ok: Boolean(ok),
      review_block: Boolean(block),
      effort: ok ? `${items.effort.level} - ${items.effort.deciding}` : null,
      errors,
      warnings,
    }) + "\n"
  );
}

// ---------- inputs ----------

function readText(p) {
  try { return fs.readFileSync(p, "utf8"); } catch { return null; }
}
function readJson(p) {
  try { return JSON.parse(fs.readFileSync(p, "utf8")); } catch { return null; }
}

// Top-level scalar keys of the brief's frontmatter are all this needs.
function readBrief(p) {
  const raw = readText(p) || "";
  const m = raw.match(/^---\n([\s\S]*?)\n---/);
  const out = {};
  if (!m) return out;
  for (const line of m[1].split("\n")) {
    const kv = line.match(/^([a-z_]+):\s*(.*)$/);
    if (!kv || kv[2] === "") continue;
    let v = kv[2].trim();
    if (/^".*"$/.test(v)) { try { v = JSON.parse(v); } catch { v = v.slice(1, -1); } }
    out[kv[1]] = v;
  }
  return out;
}

// Per file: old and new paths and changed line counts.
function parseDiff(text) {
  const files = [];
  let cur = null;
  for (const line of text.split("\n")) {
    if (line.startsWith("diff --git ")) {
      cur = { oldPath: null, newPath: null, added: 0, removed: 0, oldHunks: [], newHunks: [] };
      files.push(cur);
    } else if (!cur) continue;
    else if (line.startsWith("--- ")) cur.oldPath = line === "--- /dev/null" ? null : line.replace(/^--- (a\/)?/, "");
    else if (line.startsWith("+++ ")) cur.newPath = line === "+++ /dev/null" ? null : line.replace(/^\+\+\+ (b\/)?/, "");
    else if (line.startsWith("@@ ")) {
      const h = line.match(/^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/);
      if (h) {
        const span = (start, count) => [Number(start), Number(start) + (count === undefined ? 1 : Number(count)) - 1];
        cur.oldHunks.push(span(h[1], h[2]));
        cur.newHunks.push(span(h[3], h[4]));
      }
    }
    else if (line.startsWith("+") && !line.startsWith("+++")) cur.added++;
    else if (line.startsWith("-") && !line.startsWith("---")) cur.removed++;
  }
  return {
    files,
    added: files.reduce((n, f) => n + f.added, 0),
    removed: files.reduce((n, f) => n + f.removed, 0),
    newPaths: new Set(files.map((f) => f.newPath).filter(Boolean)),
    oldPaths: new Set(files.map((f) => f.oldPath).filter(Boolean)),
  };
}

// ---------- lint ----------

function lint(items, { diff, repoDir, brief, ledger }) {
  const errors = [];
  const warnings = [];
  const need = (cond, msg) => { if (!cond) errors.push(msg); };
  const str = (v) => typeof v === "string" && v.trim().length > 0;

  need(str(items.title), "title: required");
  need(str(items.takeaway), "takeaway: required");
  const ef = items.effort || {};
  need(LEVELS.includes(ef.level), `effort.level: one of ${LEVELS.join(", ")}`);
  need(str(ef.deciding), "effort.deciding: name the dimension that decided the level");
  const dims = Array.isArray(ef.dimensions) ? ef.dimensions : [];
  for (const name of DIMENSIONS) {
    const d = dims.find((x) => x && x.name === name);
    if (!d) { errors.push(`effort.dimensions: "${name}" missing`); continue; }
    need(RISKS.includes(d.risk), `effort.dimensions[${name}].risk: one of ${RISKS.join(", ")}`);
    need(str(d.value), `effort.dimensions[${name}].value: a short self-describing value, e.g. "plain revert"`);
    need(str(d.evidence), `effort.dimensions[${name}].evidence: one line naming the file, resource or behavior`);
  }

  if (LEVELS.includes(ef.level) && DIMENSIONS.every((n) => dims.some((x) => x && x.name === n && RISKS.includes(x.risk)))) {
    const want = levelFor(dims);
    if (want !== ef.level) errors.push(`effort.level is ${ef.level}, but the dimension ratings give ${want} (see the review-effort rules); fix the level or the rating that is wrong`);
  }

  const sf = items.structure || {};
  need(str(sf.html), "structure.html: the before/after structure figure is required");
  need(str(sf.caption), "structure.caption: a sentence stating the takeaway");

  const list = Array.isArray(items.items) ? items.items : [];
  need(list.length > 0, "items: at least one item");
  need(list.length <= 10, `items: ${list.length} items; merge related ones (one item per decision a reader makes) to 8 or fewer`);
  if (list.length > 8 && list.length <= 10) warnings.push(`items: ${list.length} items; aim for 8 or fewer by merging related ones`);
  const ids = new Set();
  list.forEach((it, i) => {
    const at = `items[${i}]${it && it.id ? ` (${it.id})` : ""}`;
    need(str(it.id) && /^[a-z0-9-]+$/i.test(it.id), `${at}.id: letters, digits and dashes`);
    if (it.id) { need(!ids.has(it.id), `${at}.id: duplicate`); ids.add(it.id); }
    need(str(it.title), `${at}.title: a heading that states the point`);
    need(it.type in TYPES, `${at}.type: one of ${Object.keys(TYPES).join(", ")}`);
    need(it.declared in DECLARED, `${at}.declared: one of ${Object.keys(DECLARED).join(", ")}`);
    need(str(it.what), `${at}.what: required`);
    need(Array.isArray(it.refs) && it.refs.length > 0, `${at}.refs: at least one path:lines reference`);
    if (it.already_raised != null) need(str(it.already_raised.by) && str(it.already_raised.source), `${at}.already_raised: { by, source }`);
    if (it.figure != null) {
      need(str(it.figure.html), `${at}.figure.html: required when figure is set`);
      need(str(it.figure.caption), `${at}.figure.caption: a sentence stating the takeaway`);
    }
  });

  const proof = Array.isArray(items.proof) ? items.proof : [];
  need(proof.length > 0, "proof: one entry per risky behaviour, saying what would catch it going wrong");
  proof.forEach((p, i) => {
    need(str(p.behaviour), `proof[${i}].behaviour: required`);
    need(p.evidence in EVIDENCE, `proof[${i}].evidence: one of ${Object.keys(EVIDENCE).join(", ")}`);
    need(str(p.detail), `proof[${i}].detail: which test or check, or why there is none`);
  });

  // Safety net follows from the proof rows on the riskiest changed path: if
  // nothing before production would catch one of them, it is High.
  const riskiest = proof.filter((p) => p.riskiest === true);
  need(riskiest.length > 0, "proof: mark the rows on the riskiest changed path with \"riskiest\": true");
  const net = dims.find((x) => x && x.name === "Safety net");
  if (net && riskiest.length) {
    if (riskiest.some((p) => p.evidence === "none") && net.risk !== "high") {
      errors.push(`effort Safety net is ${net.risk}, but a riskiest-path proof row has no check before production; that makes it high`);
    } else if (riskiest.every((p) => p.evidence !== "test-run") && net.risk === "low") {
      errors.push("effort Safety net is low, but no riskiest-path proof row has a test that ran; that makes it at least medium");
    }
  }

  // Figures are inlined as markup: no script, handlers or anything remote.
  const figures = [sf.html, ...list.map((it) => it.figure && it.figure.html)].filter(Boolean);
  for (const f of figures) {
    if (/<script|<foreignObject|<iframe|\son[a-z]+\s*=|javascript:/i.test(f)) errors.push("figure markup: no script, event handlers, foreignObject or iframes");
    if (/(?:href|src)\s*=\s*["']?\s*(?:https?:)?\/\//i.test(f) || /url\(\s*["']?(?:https?:)?\/\//i.test(f)) errors.push("figure markup: no remote resources");
  }

  // Every ref must exist on its side.
  const refs = [...(sf.refs || []), ...list.flatMap((it) => it.refs || []), ...proof.flatMap((p) => p.refs || [])];
  for (const r of refs) checkRef(r, { diff, repoDir, brief, errors, warnings });

  // Absence claims need a recorded search.
  const checks = Array.isArray(items.absence_checks) ? items.absence_checks : [];
  checks.forEach((c, i) => need(str(c.claim) && str(c.search) && str(c.result), `absence_checks[${i}]: { claim, search, result }`));
  for (const [where, text] of proseFields(items)) {
    for (const [pat, noun] of ABSENCE) {
      const m = String(text).match(pat);
      if (m && !checks.some((c) => noun.test(String(c.claim || "")))) {
        errors.push(`${where}: "${m[0]}" claims an absence; search the checkout and record it in absence_checks (claim, search, result), or drop the claim`);
      }
    }
  }

  // Every guarantee the ledger found lost or changed, and the PR body doesn't
  // declare, has to reach the page through some item.
  if (ledger && Array.isArray(ledger.entries)) {
    const byId = new Map(ledger.entries.map((e) => [e.id, e]));
    const covered = new Set();
    for (const it of list) {
      for (const id of it.ledger_ids || []) {
        if (!byId.has(id)) errors.push(`items(${it.id}).ledger_ids: no ledger entry ${id}`);
        covered.add(id);
      }
    }
    for (const e of ledger.entries) {
      if ((e.status === "lost" || e.status === "changed") && e.declared !== "declared" && !covered.has(e.id)) {
        errors.push(`ledger ${e.id} (${e.status}, ${e.declared}: ${String(e.guarantee || "").slice(0, 120)}) is on no item; cover it in an item's ledger_ids`);
      }
    }
  }

  const firstScreen = [items.title, items.takeaway, ...dims.map((d) => d && d.value), ...list.slice(0, 4).map((it) => it.title)]
    .join(" ").split(/\s+/).filter(Boolean).length;
  if (firstScreen > 250) warnings.push(`first screen is ${firstScreen} words; aim for about 250`);
  return { errors, warnings };
}

const LEDGER_STATUS = ["kept", "changed", "lost", "moot"];
const LEDGER_DECLARED = ["declared", "partly", "undeclared"];

function checkLedger(ledger, candidates, { diff, repoDir, brief }) {
  const errors = [];
  const warnings = [];
  const entries = Array.isArray(ledger.entries) ? ledger.entries : [];
  const noise = Array.isArray(ledger.noise) ? ledger.noise : [];
  const known = new Set(((candidates && candidates.candidates) || []).map((c) => c.id));
  const seen = new Map();
  const claim = (id, where) => {
    if (!known.has(id)) errors.push(`${where}: no candidate ${id}`);
    if (seen.has(id)) errors.push(`${where}: ${id} is also in ${seen.get(id)}`);
    seen.set(id, where);
  };
  const ids = new Set();
  entries.forEach((e, i) => {
    const at = `entries[${i}]${e && e.id ? ` (${e.id})` : ""}`;
    if (!e.id || ids.has(e.id)) errors.push(`${at}.id: required and unique`);
    ids.add(e.id);
    if (!Array.isArray(e.candidate_ids) || !e.candidate_ids.length) errors.push(`${at}.candidate_ids: at least one`);
    for (const c of e.candidate_ids || []) claim(c, at);
    if (!e.guarantee) errors.push(`${at}.guarantee: required`);
    if (!LEDGER_STATUS.includes(e.status)) errors.push(`${at}.status: one of ${LEDGER_STATUS.join(", ")}`);
    if (!LEDGER_DECLARED.includes(e.declared)) errors.push(`${at}.declared: one of ${LEDGER_DECLARED.join(", ")}`);
    if ((e.status === "lost" || e.status === "changed") && !e.consequence) errors.push(`${at}.consequence: required when ${e.status}`);
    if (!e.old_ref) errors.push(`${at}.old_ref: required`);
    for (const r of [e.old_ref, e.new_ref].filter(Boolean)) checkRef(r, { diff, repoDir, brief, errors, warnings });
  });
  for (const id of noise) claim(id, "noise");
  for (const id of known) if (!seen.has(id)) errors.push(`candidate ${id} has no disposition: put it in an entry or in noise`);
  return { errors, warnings };
}

// The explainer's level rule, so a level can't drift from its own ratings.
// Unknown counts as Medium: not enough to make a path High, too much for Light.
function levelFor(dims) {
  const r = (n) => {
    const v = (dims.find((d) => d.name === n) || {}).risk;
    return v === "unknown" ? "medium" : v;
  };
  const blast = r("Blast radius"), undo = r("Reversibility"), fit = r("Architectural fit"), net = r("Safety net");
  const all = [blast, undo, fit, net];
  if ((blast === "high" && (undo === "high" || net === "high")) || fit === "high") return "Deep";
  if (!all.includes("high") && undo === "low" && fit === "low" && all.filter((x) => x === "medium").length <= 1) return "Light";
  return "Standard";
}

function checkRef(r, { diff, repoDir, brief, errors, warnings }) {
  const label = r && r.path ? `${r.path}:${r.lines || ""}` : JSON.stringify(r);
  if (!r || typeof r.path !== "string" || !r.path) { errors.push(`ref ${label}: path required`); return; }
  if (!["new", "old"].includes(r.side)) { errors.push(`ref ${label}: side must be "new" or "old"`); return; }
  const lines = parseLines(r.lines);
  if (r.lines != null && r.lines !== "" && !lines) { errors.push(`ref ${label}: lines must look like "12" or "12-20"`); return; }
  const rev = r.side === "new" ? brief.head_sha : brief.base_sha;
  if (!repoDir || !rev) {
    const inDiff = r.side === "new" ? diff.newPaths.has(r.path) : diff.oldPaths.has(r.path);
    if (!inDiff) warnings.push(`ref ${label}: no checkout to verify a path outside the diff`);
    return;
  }
  const show = spawnSync("git", ["-C", repoDir, "show", `${rev}:${r.path}`], { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  if (show.status !== 0) { errors.push(`ref ${label}: no such file on the ${r.side} side`); return; }
  if (lines) {
    const total = show.stdout.split("\n").length - (show.stdout.endsWith("\n") ? 1 : 0);
    if (lines[1] > total) errors.push(`ref ${label}: the ${r.side} side has only ${total} lines`);
  }
}

function parseLines(v) {
  if (v == null || v === "") return null;
  const m = String(v).match(/^(\d+)(?:-(\d+))?$/);
  if (!m) return null;
  const a = Number(m[1]);
  const b = m[2] ? Number(m[2]) : a;
  return a >= 1 && b >= a ? [a, b] : null;
}

function* proseFields(items) {
  yield ["title", items.title];
  yield ["takeaway", items.takeaway];
  for (const d of (items.effort && items.effort.dimensions) || []) yield [`effort.${d.name}`, `${d.value} ${d.evidence}`];
  yield ["structure.caption", (items.structure || {}).caption];
  for (const it of items.items || []) {
    for (const k of ["title", "what", "why", "decide"]) if (it[k]) yield [`items(${it.id}).${k}`, it[k]];
    if (it.figure && it.figure.caption) yield [`items(${it.id}).figure.caption`, it.figure.caption];
  }
  for (const [i, p] of (items.proof || []).entries()) yield [`proof[${i}]`, `${p.behaviour} ${p.detail}`];
  for (const [i, q] of (items.open_questions || []).entries()) yield [`open_questions[${i}]`, q];
}

// ---------- rendering ----------

const undeclaredOf = (ledger) =>
  ((ledger && ledger.entries) || []).filter((e) => (e.status === "lost" || e.status === "changed") && e.declared !== "declared");
const itemFor = (list, id) => list.find((it) => (it.ledger_ids || []).includes(id));

// Built from the ledger, not the explainer's ranking, so a promise the PR breaks
// without saying so is always on the first screen.
function ledgerVerdicts(check) {
  return new Map(((check && check.ledger) || []).map((x) => [x.id, x]));
}

function undeclaredPanel(ledger, list, check) {
  const disputed = ledgerVerdicts(check);
  const rows = undeclaredOf(ledger).sort((a, b) => (a.declared === "undeclared" ? 0 : 1) - (b.declared === "undeclared" ? 0 : 1));
  if (!rows.length) return "";
  const n = rows.filter((e) => e.declared === "undeclared").length;
  const counts = [n ? `${n} not in the PR body` : "", rows.length - n ? `${rows.length - n} only partly declared` : ""].filter(Boolean).join(", ");
  return `<section class="panel undecl-panel" id="undeclared"><p class="rowhead"><b>Behaviour changes the PR doesn't fully declare</b> <span>${counts} · from the behaviour ledger</span></p><ul>${rows
    .map((e) => {
      const it = itemFor(list, e.id);
      const text = firstSentence(e.consequence || e.guarantee);
      const d = disputed.get(e.id);
      const note = d && (e.page_check_corrected ? "corrected after the page check" : `page check: ${esc(d.verdict)} - ${fmt(firstSentence(d.reason, 160))}`);
      return `<li title="${esc(e.trigger ? `When: ${e.trigger}` : "")}"><span class="tag undecl">${e.declared === "partly" ? "partly" : "undeclared"}</span> ${it ? `<a href="#${esc(it.id)}">${fmt(text)}</a>` : fmt(text)}${note ? ` <span class="sub">· ${note}</span>` : ""}</li>`;
    })
    .join("")}</ul></section>`;
}

function firstSentence(text, max = 200) {
  const t = String(text || "").replace(/\s+/g, " ").trim();
  const m = t.match(/^(.+?[.?!])(\s|$)/);
  const one = m ? m[1] : t;
  return one.length > max ? one.slice(0, max - 1).trimEnd() + "…" : one;
}

function ledgerTable(ledger, list, check) {
  const disputed = ledgerVerdicts(check);
  return `<details id="ledger"><summary>What the removed code promised, and where it went (${ledger.entries.length})</summary><div class="scroll"><table><tr><th>Promise</th><th>Now</th><th>Declared</th><th>Consequence</th><th>Code</th></tr>${ledger.entries
    .map((e) => `<tr><td>${fmt(e.guarantee)}</td><td>${esc(e.status)}</td><td>${esc(e.declared)}</td><td>${fmt(e.consequence || "")}${disputed.has(e.id) ? `<br><span class="sub">${e.page_check_corrected ? "Corrected after the Codex page check found:" : `Page check: ${esc(disputed.get(e.id).verdict)} -`} ${fmt(disputed.get(e.id).reason)}</span>` : ""}</td><td>${[e.old_ref, e.new_ref].filter(Boolean).map(refHtml).join(" ")}</td></tr>`)
    .join("")}</table></div><p class="sub">One agent's reading of the removed code; the items above verify the entries they build on.</p></details>`;
}

function esc(s) {
  return String(s == null ? "" : s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
}
// Text fields allow `code` and **bold**, nothing else.
function fmt(s) {
  return esc(s)
    .replace(/`([^`]+)`/g, "<code>$1</code>")
    .replace(/\*\*([^*]+)\*\*/g, "<b>$1</b>");
}

// Set by renderPage for the page it renders: a ref's Collie review link, or null.
let reviewLink = () => null;

// A ref into a file the PR changes links to Collie's Review diff
// (`#collie-review?...`, the fragment `collie-hq report-patch-link` writes).
// A line inside a hunk opens that hunk, verified by the line's text on its
// side when that line is unique in its file; any other line opens the whole file. A file outside the diff has no
// patch to open, so its ref stays a label. Outside Collie the link is inert.
function reviewLinker({ brief, diff, repoDir }) {
  const number = Number(brief.pr_number);
  if (!brief.repo || !/^[\w.-]+\/[\w.-]+$/.test(brief.repo) || !Number.isInteger(number) || number < 1) return () => null;
  const byPath = { new: new Map(), old: new Map() };
  for (const f of diff.files) {
    if (f.newPath) byPath.new.set(f.newPath, f.newHunks || []);
    if (f.oldPath) byPath.old.set(f.oldPath, f.oldHunks || []);
  }
  const sources = new Map();
  const lineText = (side, file, n) => {
    const rev = side === "new" ? brief.head_sha : brief.base_sha;
    if (!repoDir || !rev) return null;
    const key = `${rev}:${file}`;
    if (!sources.has(key)) {
      const show = spawnSync("git", ["-C", repoDir, "show", key], { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
      sources.set(key, show.status === 0 ? show.stdout.split("\n") : null);
    }
    const lines = sources.get(key) || [];
    const t = (lines[n - 1] || "").trim();
    if (!t || Buffer.byteLength(t) > 320 || /[\u0000-\u0008\u000a-\u001f\u007f-\u009f]/.test(t)) return null;
    // Review follows a moved line by a unique match, so only a unique line verifies.
    return lines.filter((l) => l.trim() === t).length === 1 ? t : null;
  };
  const enc = (v) => encodeURIComponent(v).replace(/[!'()*]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`);
  return (r) => {
    const side = r.side === "old" ? "old" : "new";
    const hunks = byPath[side].get(r.path);
    if (!hunks) return null;
    const fields = [["pr", `${brief.repo}#${number}`], ["file", r.path]];
    const range = parseLines(r.lines);
    if (range) {
      let line = null;
      for (let n = range[0]; n <= range[1] && line === null; n++) if (hunks.some(([lo, hi]) => n >= lo && n <= hi)) line = n;
      if (line !== null) {
        fields.push(["line", String(line)], ["side", side]);
        const text = lineText(side, r.path, line);
        if (text) fields.push(["text", text]);
      }
    }
    return `#collie-review?${fields.map(([k, v]) => `${k}=${enc(v)}`).join("&")}`;
  };
}

function refHtml(r) {
  const short = r.path.split("/").slice(-2).join("/");
  const text = `${short}${r.lines ? `:${r.lines}` : ""}`;
  const href = reviewLink(r);
  const tag = href ? "a" : "span";
  const attrs = `class="ref${r.side === "old" ? " old" : ""}"${href ? ` href="${esc(href)}"` : ""} data-path="${esc(r.path)}" data-side="${esc(r.side)}" data-lines="${esc(r.lines || "")}" title="${esc(href ? `${r.path} - open in Collie's Review` : r.path)}"`;
  return `<${tag} ${attrs}>${esc(text)}</${tag}>`;
}
function refsHtml(refs) {
  return refs && refs.length ? `<span class="refs">${refs.map(refHtml).join("")}</span>` : "";
}

function tagsHtml(it, broken) {
  const [tl, tc] = TYPES[it.type];
  const [dl, dc] = DECLARED[it.declared];
  const tags = [`<span class="tag ${tc}">${esc(tl)}</span>`];
  if (it.declared !== "declared" || it.type !== "decision") tags.push(`<span class="tag ${dc}">${esc(dl)}</span>`);
  if ((it.ledger_ids || []).some((id) => !broken || broken.has(id))) tags.push(`<span class="tag t-behaviour">removed guarantee</span>`);
  if (it.already_raised) tags.push(`<span class="tag raised" title="${esc(it.already_raised.source)}">already raised by ${esc(it.already_raised.by)}</span>`);
  return `<div class="tags">${tags.join("")}</div>`;
}

function header(brief, diff, title) {
  const sha = brief.head_sha ? ` · head ${esc(String(brief.head_sha).slice(0, 7))}` : "";
  const size = diff.files.length ? ` · ${diff.files.length} files, +${diff.added} / −${diff.removed}` : "";
  return `<p class="eyebrow">#${esc(brief.pr_number || "?")}${brief.repo ? ` · ${esc(brief.repo)}` : ""}${sha}${size}</p>
  <h1>${fmt(title)}</h1>`;
}

function nav(brief, entries) {
  return `<nav class="top" aria-label="Sections"><div class="wrap"><b>PR ${esc(brief.pr_number || "")}</b>${entries
    .map(([id, label]) => `<a href="#${id}">${esc(label)}</a>`)
    .join("")}</div></nav>`;
}

function reviewBlockHtml(block, check) {
  if (!block) {
    return `<section class="panel review" id="review"><p class="verdict pending">Review still running</p>
  <p class="sub">The verdict and findings are added when the review finishes and this page is re-rendered.</p></section>`;
  }
  const v = block.verdict || {};
  const c = block.counts || {};
  const parts = [];
  const unverified = [...(block.codex_raised || []), ...(block.page_raised || [])].filter((f) => f.tier === "critical" || f.tier === "important").length;
  parts.push(`<p class="verdict">Review verdict: ${esc(v.label || v.posture || "unknown")}${unverified ? ` <span class="pending">· ${unverified} unverified important outcome(s) to confirm first</span>` : ""}</p>`);
  if (v.rationale) parts.push(`<p class="sub${v.rationale_stale ? " stale" : ""}" style="margin:0">${fmt(v.rationale)}${v.rationale_stale ? " (written before the Codex cross-check)" : ""}</p>`);
  for (const cav of v.caveats || []) parts.push(`<p class="warnline">⚠ ${fmt(cav)}</p>`);
  const cc = block.cross_check;
  const ccChip = !cc ? "Codex cross-check: off" : cc.status === "applied"
    ? `Codex cross-check: applied (kept ${cc.kept}, down-tiered ${cc.down_tiered}, strengthened ${cc.strengthened}, contested ${cc.struck}, raised ${cc.raised})`
    : `Codex cross-check: ${cc.status}${cc.reason ? ` - ${cc.reason}` : ""}`;
  parts.push(`<div class="counts">
    <span class="chip ${c.critical ? "high" : "low"}">${c.critical || 0} critical</span>
    <span class="chip ${c.important ? "medium" : "low"}">${c.important || 0} important</span>
    <span class="chip">${(c.recommended || 0) + (c.nit || 0)} smaller, in review.md</span>
    <span class="chip">depth ${esc(block.depth)}</span>
    <span class="chip">${esc(ccChip)}</span></div>`);
  if (block.draft_blocked) parts.push(`<p class="warnline">⚠ No draft: ${fmt(block.draft_blocked)}</p>`);
  if (block.contested_unresolved) parts.push(`<p class="warnline">⚠ ${block.contested_unresolved} contested finding(s) need your call.</p>`);
  if ((block.findings || []).length) {
    parts.push(`<p style="margin:0 0 4px"><b>Critical and important findings</b></p><ul>${block.findings
      .map((f) => `<li><span class="tag ${f.tier === "critical" ? "undecl" : "t-behaviour"}">${esc(f.tier)}</span> ${fmt(f.summary)} ${f.path ? refHtml({ path: f.path, side: f.side === "LEFT" ? "old" : "new", lines: f.line ? String(f.line) : "" }) : ""}</li>`)
      .join("")}</ul>`);
  }
  if ((block.codex_raised || []).length) {
    parts.push(`<p style="margin:0 0 4px"><b>Raised by Codex, not verified by the review</b></p><ul>${block.codex_raised
      .map((f) => `<li>${f.tier ? `<span class="tag">${esc(f.tier)}</span> ` : ""}${fmt(f.summary)} ${f.path ? refHtml({ path: f.path, side: "new", lines: f.line ? String(f.line) : "" }) : ""}</li>`)
      .join("")}</ul>`);
  }
  if ((block.page_raised || []).length) {
    parts.push(`<p style="margin:0 0 4px"><b>Raised by the page check, not covered by a review finding</b></p><ul>${block.page_raised
      .map((f) => `<li><span class="tag">${esc(f.tier)}</span> ${fmt(f.summary)} ${f.item_id ? `<a href="#${esc(f.item_id)}">item</a> ` : ""}${f.path ? refHtml({ path: f.path, side: "new", lines: f.line ? String(f.line) : "" }) : ""}</li>`)
      .join("")}</ul>`);
  }
  if ((block.decisions || []).length) {
    const linkOf = new Map(((check && check.decision_links) || []).filter((l) => l.item_id).map((l) => [l.decision, l.item_id]));
    parts.push(`<p style="margin:0 0 4px"><b>Decisions the review left to you</b></p><ul>${block.decisions
      .map((d, i) => `<li>${fmt(d)}${linkOf.has(i) ? ` <a href="#${esc(linkOf.get(i))}">See item</a>` : ""}</li>`)
      .join("")}</ul>`);
  }
  if (check && check.status) {
    const c = check;
    parts.push(c.status === "applied"
      ? `<p class="genby">Page check (Codex): ${c.checked} items checked; ${c.wrong} wrong, ${c.misleading} misleading, ${c.unsupported} unsupported; ${c.absence_wrong} absence claim(s) not confirmed; ${c.ledger_corrections} ledger correction(s).</p>`
      : `<p class="genby">Page check: ${esc(c.status)}${c.reason ? ` - ${esc(c.reason)}` : ""}.</p>`);
  }
  parts.push(`<p class="genby">Built from the review's comments.json by render-review.js. The effort level above says how hard to look; the verdict says what the review found.</p>`);
  const tone = unverified && v.posture === "merge_ready_with_followups" ? "merge_after_fixes" : v.posture;
  return `<section class="panel review p-${esc(tone)}" id="review">${parts.join("\n")}</section>`;
}

function renderPage(items, block, brief, diff, ledger, check) {
  const verdictOf = new Map(((check && check.items) || []).map((v) => [v.id, v]));
  // Only a guarantee the head loses or changes earns the tag.
  const broken = new Set(((ledger && ledger.entries) || []).filter((e) => e.status === "lost" || e.status === "changed").map((e) => e.id));
  const corrected = new Set(items.items.filter((it) => it.page_check_corrected === true).map((it) => it.id));
  const flagged = (id) => { const v = verdictOf.get(id); return v && v.verdict !== "supported" && !corrected.has(id) ? v : null; };
  const list = items.items;
  const ef = items.effort;
  const dim = (name) => ef.dimensions.find((d) => d.name === name);
  const top = list.slice(0, 4);
  const out = [];
  out.push(nav(brief, [["picture", "Picture"], ["align", "Align on"], ["review", "Review"], ["proof", "How it's proven"], ["level", `Why ${ef.level}`], ["details", "Details"]]));
  out.push(`<div class="wrap">`);
  out.push(`<header>${header(brief, diff, items.title)}
  <p class="takeaway">${fmt(items.takeaway)}</p>
  <div class="effort" aria-label="Review effort"><span class="level ${ef.level.toLowerCase()}">${esc(ef.level)}</span>${DIMENSIONS.map((n) => {
    const d = dim(n);
    return `<span class="chip ${esc(d.risk)}" title="${esc(d.evidence)}"><i>${esc(DIM_SHORT[n])}</i>${fmt(d.value)}</span>`;
  }).join("")}<a href="#level">why</a></div></header>`);

  out.push(`<div class="first">
  <figure class="panel" id="picture">${items.structure.html}
    <figcaption>${fmt(items.structure.caption)} ${refsHtml(items.structure.refs)}</figcaption></figure>
  <div id="align-top"><p class="rowhead"><b>Align on first</b> <span>ranked by what it costs if it's wrong · <a href="#align">all ${list.length}</a></span></p>
  <ol class="cards">${top.map((it, i) => `<li><a href="#${esc(it.id)}"><span class="num">${i + 1}</span><span class="ttl">${fmt(it.title)}</span></a>${tagsHtml(it, broken)}${flagged(it.id) && flagged(it.id).verdict === "wrong" ? `<p class="warnline">⚠ page check: a claim here is wrong</p>` : ""}</li>`).join("")}</ol></div>
</div>`);

  out.push(undeclaredPanel(ledger, list, check));
  out.push(reviewBlockHtml(block, check));

  out.push(`<section id="align"><h2>What to align on</h2>
  <p class="sub">Decisions, patterns and behaviour changes in one list, most expensive to get wrong first.</p>
  <ol class="align">${list.map((it) => `<li id="${esc(it.id)}"><h3>${fmt(it.title)}</h3>${tagsHtml(it, broken)}
    ${corrected.has(it.id) && verdictOf.has(it.id) ? `<p class="sub">Corrected after the Codex page check found: ${fmt(verdictOf.get(it.id).reason)}</p>` : ""}
    ${flagged(it.id) ? (flagged(it.id).verdict === "misleading" ? `<p class="sub">Page check note (Codex): ${fmt(flagged(it.id).reason)}</p>` : `<p class="warnline">⚠ Page check (Codex): ${esc(flagged(it.id).verdict)}. ${fmt(flagged(it.id).reason)}</p>`) : ""}
    <p>${fmt(it.what)}</p>
    ${it.why ? `<p><span class="k">Why it matters:</span> ${fmt(it.why)}</p>` : ""}
    ${it.figure ? `<figure class="fig">${it.figure.html}<figcaption>${fmt(it.figure.caption)}</figcaption></figure>` : ""}
    ${it.decide ? `<p><span class="k">To decide:</span> ${fmt(it.decide)}</p>` : ""}
    ${it.already_raised ? `<p class="sub">Already raised by ${esc(it.already_raised.by)} (${fmt(it.already_raised.source)}); this overview checked it and agrees.</p>` : ""}
    <div class="refs">${(it.refs || []).map(refHtml).join("")}</div></li>`).join("\n")}</ol></section>`);

  out.push(`<section id="proof"><h2>How it's proven</h2>
  <p class="sub">For each risky behaviour, what would catch it going wrong before users do.</p>
  <div class="panel"><table><tr><th>Behaviour</th><th>Evidence</th><th>What checks it</th></tr>${items.proof
    .map((p) => `<tr><td>${fmt(p.behaviour)}</td><td><span class="ev ${esc(p.evidence)}">${esc(EVIDENCE[p.evidence])}</span></td><td>${fmt(p.detail)} ${refsHtml(p.refs)}</td></tr>`)
    .join("")}</table></div></section>`);

  const det = [];
  det.push(`<details id="level"><summary>Why ${esc(ef.level)}: ${fmt(ef.deciding)}</summary><table><tr><th>Dimension</th><th>Rating</th><th>Evidence</th></tr>${ef.dimensions
    .map((d) => `<tr><td>${esc(d.name)}</td><td>${esc(d.risk)}: ${fmt(d.value)}</td><td>${fmt(d.evidence)}</td></tr>`)
    .join("")}</table>${ef.note ? `<p>${fmt(ef.note)}</p>` : ""}</details>`);
  if ((items.units || []).length) {
    det.push(`<details><summary>What the diff bundles</summary><table><tr><th>Unit</th><th>Files</th><th>Serves the stated purpose</th></tr>${items.units
      .map((u) => `<tr><td>${fmt(u.name)}${u.note ? `<br><span class="sub">${fmt(u.note)}</span>` : ""}</td><td>${(u.files || []).map((f) => `<code>${esc(f)}</code>`).join(" ")}</td><td>${u.serves_purpose === false ? "no" : "yes"}</td></tr>`)
      .join("")}</table></details>`);
  }
  if (ledger && (ledger.entries || []).length) det.push(ledgerTable(ledger, list, check));
  if ((items.open_questions || []).length) det.push(`<details><summary>Open questions the sources don't settle</summary><ul>${items.open_questions.map((q) => `<li>${fmt(q)}</li>`).join("")}</ul></details>`);
  if ((items.terms || []).length) det.push(`<details><summary>Terms</summary><dl class="gl">${items.terms.map((t) => `<dt>${fmt(t.term)}</dt><dd>${fmt(t.definition)}</dd>`).join("")}</dl></details>`);
  out.push(`<section id="details">${det.join("\n")}</section>`);
  out.push(`<footer>Built by render-overview.js from the explainer's items and the review block.${brief.pr_url ? ` PR: ${esc(brief.pr_url)}` : ""}</footer></div>`);
  return wrap(items.title, out.join("\n"));
}

function renderFallback(brief, diff, block, errors) {
  const out = [];
  out.push(nav(brief, [["review", "Review"]]));
  out.push(`<div class="wrap"><header>${header(brief, diff, brief.pr_title || `PR #${brief.pr_number || ""}`)}</header>
  <div class="errbox"><b>The overview isn't available.</b> The review below stands on its own; re-render once the explainer's items file is fixed.
  <ul>${errors.slice(0, 12).map((e) => `<li>${esc(e)}</li>`).join("")}</ul></div>`);
  out.push(reviewBlockHtml(block));
  out.push(`</div>`);
  return wrap(brief.pr_title || "PR overview", out.join("\n"));
}

function wrap(title, content) {
  const shell = fs.readFileSync(SHELL, "utf8");
  return shell.replace("{{TITLE}}", () => esc(stripMarks(title))).replace("<!--CONTENT-->", () => content);
}
function stripMarks(s) {
  return String(s || "").replace(/[`*]/g, "");
}

if (require.main === module) main();
module.exports = { lint, checkLedger, levelFor, parseDiff, readBrief, fmt, parseLines };
