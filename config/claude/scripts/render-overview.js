#!/usr/bin/env node
// render-overview.js - assemble a review-flow run's HTML overview from the
// explainer's items file and the review block, in one fixed shell.
//
//   node render-overview.js <run_dir>          assemble out/overview.html
//   node render-overview.js <run_dir> --lint   check out/overview.items.json only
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
    console.error("usage: render-overview.js <run_dir> [--lint]");
    process.exit(2);
  }
  const outDir = path.join(runDir, "out");
  const brief = readBrief(path.join(runDir, "brief.md"));
  const diff = parseDiff(readText(path.join(outDir, "pr.diff")) || "");
  const repoDir = fs.existsSync(path.join(runDir, "repo", ".git")) ? path.join(runDir, "repo") : null;
  const itemsPath = path.join(outDir, "overview.items.json");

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
    if (items) ({ errors, warnings } = lint(items, { diff, repoDir, brief }));
  }

  if (lintOnly) {
    process.stdout.write(JSON.stringify({ ok: errors.length === 0, errors, warnings }, null, 2) + "\n");
    process.exit(errors.length ? 1 : 0);
  }

  const block = readJson(path.join(outDir, "review-block.json"));
  const ok = items && errors.length === 0;
  const html = ok ? renderPage(items, block, brief, diff) : renderFallback(brief, diff, block, errors);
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
      cur = { oldPath: null, newPath: null, added: 0, removed: 0 };
      files.push(cur);
    } else if (!cur) continue;
    else if (line.startsWith("--- ")) cur.oldPath = line === "--- /dev/null" ? null : line.replace(/^--- (a\/)?/, "");
    else if (line.startsWith("+++ ")) cur.newPath = line === "+++ /dev/null" ? null : line.replace(/^\+\+\+ (b\/)?/, "");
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

function lint(items, { diff, repoDir, brief }) {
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

  const sf = items.structure || {};
  need(str(sf.html), "structure.html: the before/after structure figure is required");
  need(str(sf.caption), "structure.caption: a sentence stating the takeaway");

  const list = Array.isArray(items.items) ? items.items : [];
  need(list.length > 0, "items: at least one item");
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

  const firstScreen = [items.title, items.takeaway, ...dims.map((d) => d && d.value), ...list.slice(0, 4).map((it) => it.title)]
    .join(" ").split(/\s+/).filter(Boolean).length;
  if (firstScreen > 250) warnings.push(`first screen is ${firstScreen} words; aim for about 250`);
  return { errors, warnings };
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

function esc(s) {
  return String(s == null ? "" : s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
}
// Text fields allow `code` and **bold**, nothing else.
function fmt(s) {
  return esc(s)
    .replace(/`([^`]+)`/g, "<code>$1</code>")
    .replace(/\*\*([^*]+)\*\*/g, "<b>$1</b>");
}

function refHtml(r) {
  const short = r.path.split("/").slice(-2).join("/");
  const text = `${short}${r.lines ? `:${r.lines}` : ""}`;
  return `<span class="ref${r.side === "old" ? " old" : ""}" data-path="${esc(r.path)}" data-side="${esc(r.side)}" data-lines="${esc(r.lines || "")}" title="${esc(r.path)}">${esc(text)}</span>`;
}
function refsHtml(refs) {
  return refs && refs.length ? `<span class="refs">${refs.map(refHtml).join("")}</span>` : "";
}

function tagsHtml(it) {
  const [tl, tc] = TYPES[it.type];
  const [dl, dc] = DECLARED[it.declared];
  const tags = [`<span class="tag ${tc}">${esc(tl)}</span>`];
  if (it.declared !== "declared" || it.type !== "decision") tags.push(`<span class="tag ${dc}">${esc(dl)}</span>`);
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

function reviewBlockHtml(block) {
  if (!block) {
    return `<section class="panel review" id="review"><p class="verdict pending">Review still running</p>
  <p class="sub">The verdict and findings are added when the review finishes and this page is re-rendered.</p></section>`;
  }
  const v = block.verdict || {};
  const c = block.counts || {};
  const parts = [];
  parts.push(`<p class="verdict">Review verdict: ${esc(v.label || v.posture || "unknown")}</p>`);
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
  if ((block.decisions || []).length) {
    parts.push(`<p style="margin:0 0 4px"><b>Decisions the review left to you</b></p><ul>${block.decisions.map((d) => `<li>${fmt(d)}</li>`).join("")}</ul>`);
  }
  parts.push(`<p class="genby">Built from the review's comments.json by render-review.js. The effort level above says how hard to look; the verdict says what the review found.</p>`);
  return `<section class="panel review p-${esc(v.posture)}" id="review">${parts.join("\n")}</section>`;
}

function renderPage(items, block, brief, diff) {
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
  <ol class="cards">${top.map((it, i) => `<li><a href="#${esc(it.id)}"><span class="num">${i + 1}</span><span class="ttl">${fmt(it.title)}</span></a>${tagsHtml(it)}</li>`).join("")}</ol></div>
</div>`);

  out.push(reviewBlockHtml(block));

  out.push(`<section id="align"><h2>What to align on</h2>
  <p class="sub">Decisions, patterns and behaviour changes in one list, most expensive to get wrong first.</p>
  <ol class="align">${list.map((it) => `<li id="${esc(it.id)}"><h3>${fmt(it.title)}</h3>${tagsHtml(it)}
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
module.exports = { lint, parseDiff, readBrief, fmt, parseLines };
