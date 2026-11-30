#!/usr/bin/env node
// review-flow-eval.js - the mechanics of /review-flow-eval: replay the
// regression set through today's /review-flow, record what each run produced,
// and compare one eval with another.
//
//   start   --label L [--depth full|quick|both] [--only 12,34] [--no-controls]
//   prep    <eval_dir> <key>                    replay prep for one run, plus its case setup
//   mark    <eval_dir> <key> <event>            timestamp an event (explainer-start, ...)
//   persist <eval_dir> <key> <workflow_output>  write the workflow result into the run dir
//   record  <eval_dir> <key> [--explainer-tokens N] [--ledger-tokens N]   copy outputs and write metrics.json
//   summary <eval_dir> [--against <eval_dir>] [--write-results]
//   cleanup <eval_dir>                          delete the replay run dirs it created
//
// The cases live outside the repo, in a private markdown file
// (REVIEW_FLOW_EVALS, default ~/.local/share/dotfiles-private/review-flow-evals.md),
// and so do the eval results (REVIEW_FLOW_EVAL_ROOT, default
// ~/.local/share/dotfiles-private/review-flow-eval-runs). Adjudication is model
// work: the command spawns adjudicators with review-flow-eval-adjudicate.md.

const fs = require("fs");
const os = require("os");
const path = require("path");
const { spawnSync } = require("child_process");

const HOME = os.homedir();
const CASES_FILE = process.env.REVIEW_FLOW_EVALS || path.join(HOME, ".local/share/dotfiles-private/review-flow-evals.md");
const EVAL_ROOT = process.env.REVIEW_FLOW_EVAL_ROOT || path.join(HOME, ".local/share/dotfiles-private/review-flow-eval-runs");
const SCRIPTS = path.dirname(fs.realpathSync(__filename));
const PREP = process.env.REVIEW_FLOW_PREP || path.join(SCRIPTS, "review-flow-prep.js");

function main() {
  const [cmd, ...rest] = process.argv.slice(2);
  const opts = parseOpts(rest);
  const commands = { start, prep, mark, persist, record, summary, cleanup, cases: listCases };
  if (!commands[cmd]) {
    console.error("usage: review-flow-eval.js start|prep|mark|persist|record|summary|cleanup|cases ...");
    process.exit(2);
  }
  commands[cmd](opts);
}

function parseOpts(args) {
  const o = { _: [] };
  for (let i = 0; i < args.length; i++) {
    const a = args[i];
    if (a.startsWith("--")) {
      const k = a.slice(2);
      if (i + 1 < args.length && !args[i + 1].startsWith("--")) o[k] = args[++i];
      else o[k] = true;
    } else o._.push(a);
  }
  return o;
}

function out(obj) {
  process.stdout.write(JSON.stringify(obj, null, 2) + "\n");
}
function fail(msg, code = 1) {
  console.error(msg);
  process.exit(code);
}
function readJson(p, dflt = null) {
  try { return JSON.parse(fs.readFileSync(p, "utf8")); } catch { return dflt; }
}
function writeJson(p, v) {
  fs.mkdirSync(path.dirname(p), { recursive: true });
  fs.writeFileSync(p, JSON.stringify(v, null, 2) + "\n");
}

// ---------- cases ----------

// Rows of the form | #N | `base` | `head` | expected | page expectation |,
// controls as | #N | `base` | `head` |, and the setup table | #N | k=v ... |.
function parseCases(text) {
  const repo = (text.match(/^Repository:\s*`([^`]+)`/m) || [])[1] || null;
  const cases = [];
  const setup = {};
  let section = null;
  for (const line of text.split("\n")) {
    if (/^\*\*Negative controls\.\*\*/.test(line)) section = "control";
    else if (/^## Cases/.test(line)) section = "case";
    else if (/^## /.test(line)) section = null;
    if (/^Case setup/.test(line)) section = "setup";
    const cells = line.startsWith("|") ? line.split("|").slice(1, -1).map((c) => c.trim()) : null;
    if (!cells || !/^#\d+$/.test(cells[0] || "")) continue;
    const pr = Number(cells[0].slice(1));
    if (section === "setup") {
      setup[pr] = Object.fromEntries(cells[1].split(/\s+/).filter(Boolean).map((kv) => kv.split("=")));
      continue;
    }
    const sha = (c) => (c || "").replace(/`/g, "");
    if (!/^[0-9a-f]{40}$/.test(sha(cells[1])) || !/^[0-9a-f]{40}$/.test(sha(cells[2]))) continue;
    cases.push({
      pr,
      base: sha(cells[1]),
      head: sha(cells[2]),
      kind: section === "control" ? "control" : "case",
      expected: cells[3] || null,
      page_expectation: cells[4] || null,
    });
  }
  for (const c of cases) c.setup = setup[c.pr] || {};
  return { repo, cases };
}

function loadCases() {
  if (!fs.existsSync(CASES_FILE)) fail(`no case file at ${CASES_FILE}`);
  return parseCases(fs.readFileSync(CASES_FILE, "utf8"));
}

function listCases() {
  out(loadCases());
}

// ---------- start ----------

function start(o) {
  if (!o.label || o.label === true) fail("start needs --label");
  const { repo, cases } = loadCases();
  if (!repo) fail(`no "Repository:" line in ${CASES_FILE}`);
  const only = o.only ? new Set(String(o.only).split(",").map((x) => Number(x.replace("#", "")))) : null;
  const depths = o.depth === "both" ? ["full", "quick"] : [o.depth && o.depth !== true ? o.depth : "full"];
  const picked = cases.filter((c) => (!only || only.has(c.pr)) && (c.kind === "case" || !o["no-controls"]));
  const runs = picked.flatMap((c) => depths.map((depth) => ({ key: `${c.pr}-${depth}`, pr: c.pr, base: c.base, head: c.head, depth, kind: c.kind, setup: c.setup })));
  const date = new Date().toISOString().slice(0, 10);
  const evalDir = path.join(EVAL_ROOT, `${date}-${String(o.label).replace(/[^a-z0-9-]+/gi, "-")}`);
  if (fs.existsSync(path.join(evalDir, "plan.json"))) fail(`${evalDir} already has a plan; pick another --label`);
  const commit = git(["rev-parse", "--short", "HEAD"]);
  const dirty = git(["status", "--porcelain"]) ? "+dirty" : "";
  writeJson(path.join(evalDir, "plan.json"), { label: o.label, created: new Date().toISOString(), repo, dotfiles_commit: commit + dirty, runs });
  out({ evalDir, dotfiles_commit: commit + dirty, runs: runs.map((r) => r.key) });
}

function git(args) {
  const r = spawnSync("git", ["-C", path.join(HOME, ".dotfiles"), ...args], { encoding: "utf8" });
  return r.status === 0 ? r.stdout.trim() : "";
}

function plan(evalDir) {
  const p = readJson(path.join(evalDir, "plan.json"));
  if (!p) fail(`no plan.json in ${evalDir}`);
  return p;
}
function runOf(evalDir, key) {
  const p = plan(evalDir);
  const r = p.runs.find((x) => x.key === key);
  if (!r) fail(`no run ${key} in ${evalDir}`);
  return { p, r, dir: path.join(evalDir, key) };
}

// ---------- marks ----------

function addMark(dir, event, t = Date.now()) {
  const f = path.join(dir, "marks.json");
  const marks = readJson(f, {});
  marks[event] = Math.round(t / 1000);
  writeJson(f, marks);
  return marks;
}
function mark(o) {
  const [evalDir, key, event] = o._;
  if (!event) fail("usage: mark <eval_dir> <key> <event>");
  const { dir } = runOf(evalDir, key);
  out(addMark(dir, event));
}

// ---------- prep ----------

function prep(o) {
  const [evalDir, key] = o._;
  const { p, r, dir } = runOf(evalDir, key);
  addMark(dir, "prep-start");
  const args = [PREP, String(r.pr), "--repo", p.repo, "--at-base", r.base, "--at-head", r.head, "--depth", r.depth];
  const res = spawnSync("node", args, { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  if (res.status !== 0) {
    writeJson(path.join(dir, "prep-error.json"), { status: res.status, stderr: res.stderr });
    fail(`prep failed (${res.status}): ${res.stderr.trim().split("\n").pop()}`);
  }
  const prepOut = JSON.parse(res.stdout);
  const applied = [];
  if (r.setup.body_revision) {
    applied.push(applyBodyRevision(p.repo, r.pr, r.setup.body_revision, prepOut.launchArgs.prBodyPath, dir));
  }
  addMark(dir, "prep-end");
  writeJson(path.join(dir, "prep.json"), { ...prepOut, setup_applied: applied });
  out({ runDir: prepOut.runDir, page: prepOut.page, depth: r.depth, confirm: prepOut.confirm, warnings: prepOut.warnings, setup_applied: applied, launchArgs: prepOut.launchArgs });
}

// Replace the live description with the revision edited at that time; the
// live one is kept beside the eval results for reference.
function applyBodyRevision(repo, pr, at, bodyPath, dir) {
  const [owner, name] = repo.split("/");
  const q = `query{repository(owner:"${owner}",name:"${name}"){pullRequest(number:${pr}){userContentEdits(first:100){nodes{editedAt diff}}}}}`;
  const res = spawnSync("gh", ["api", "graphql", "-f", `query=${q}`], { encoding: "utf8", maxBuffer: 16 * 1024 * 1024 });
  if (res.status !== 0) fail(`body_revision: gh failed: ${res.stderr.trim()}`);
  const nodes = JSON.parse(res.stdout).data.repository.pullRequest.userContentEdits.nodes;
  const hit = nodes.find((n) => n.editedAt === at);
  if (!hit) fail(`body_revision: no description edit at ${at}`);
  fs.copyFileSync(bodyPath, path.join(dir, "pr-body-live.md"));
  fs.writeFileSync(bodyPath, hit.diff);
  return `pr-body.md replaced with the ${at} revision`;
}

// ---------- persist ----------

// What commands/review-flow.md step 3.1-3.2 asks of the conversation, done
// mechanically from the Workflow tool's output file.
function persist(o) {
  const [evalDir, key, wfOutput] = o._;
  const { dir } = runOf(evalDir, key);
  addMark(dir, "workflow-end");
  const wf = readJson(wfOutput);
  if (!wf) fail(`cannot read workflow output ${wfOutput}`);
  let r = wf.result;
  if (typeof r === "string") r = JSON.parse(r);
  if (!r) fail("workflow output has no result");
  const outDir = path.dirname(r.commentsPath);
  const wrote = [];
  if (r.depth === "quick") {
    if (!r.comments) fail("quick reviewer died: comments is null; re-run this case", 3);
    fs.writeFileSync(r.commentsPath, JSON.stringify(r.comments, null, 2));
    wrote.push("comments.json");
  }
  JSON.parse(fs.readFileSync(r.commentsPath, "utf8"));
  const failed = new Set(r.lensesFailed || []);
  const entries = Array.isArray(r.rawFindings) ? r.rawFindings.map((x) => [x.lens, x]) : Object.entries(r.rawFindings || {});
  for (const [lens, rec] of entries) {
    if (failed.has(lens)) continue;
    writeJson(path.join(outDir, "findings", `${lens}.json`), rec);
    wrote.push(`findings/${lens}.json`);
  }
  if (r.orientationMd) {
    fs.writeFileSync(path.join(outDir, "orientation.md"), r.orientationMd);
    wrote.push("orientation.md");
  }
  const usage = readJson(path.join(dir, "usage.json"), {});
  usage.workflow_tokens = wf.totalTokens || null;
  usage.verify = r.verify === null && r.depth !== "quick" ? "failed" : r.depth === "quick" ? "none (quick)" : "ok";
  writeJson(path.join(dir, "usage.json"), usage);
  out({ wrote, counts: r.counts, verify: usage.verify, lensesFailed: [...failed] });
}

// ---------- record ----------

const COPY = ["comments.json", "comments.pre-codex.json", "review.md", "review-block.json", "overview.html", "overview.items.json", "orientation.md", "draft-review.json", "removed-candidates.json", "ledger.json", "page-check.json"];

function record(o) {
  const [evalDir, key] = o._;
  const { dir } = runOf(evalDir, key);
  const prepOut = readJson(path.join(dir, "prep.json"));
  if (!prepOut) fail(`${key}: no prep.json; run prep first`);
  const runDir = prepOut.runDir;
  const outDir = path.join(runDir, "out");
  for (const f of COPY) if (fs.existsSync(path.join(outDir, f))) fs.copyFileSync(path.join(outDir, f), path.join(dir, f));
  for (const d of ["findings", "codex"]) {
    if (fs.existsSync(path.join(outDir, d))) fs.cpSync(path.join(outDir, d), path.join(dir, d), { recursive: true });
  }
  fs.copyFileSync(path.join(runDir, "brief.md"), path.join(dir, "brief.md"));
  const usage = readJson(path.join(dir, "usage.json"), {});
  if (o["explainer-tokens"]) usage.explainer_tokens = Number(o["explainer-tokens"]);
  if (o["ledger-tokens"]) usage.ledger_tokens = Number(o["ledger-tokens"]);
  writeJson(path.join(dir, "usage.json"), usage);
  const marks = addMark(dir, "recorded");
  const cm = readJson(path.join(outDir, "comments.json"), {});
  const block = readJson(path.join(outDir, "review-block.json"), {});
  const items = readJson(path.join(outDir, "overview.items.json"));
  const span = (a, b) => (marks[a] && marks[b] ? marks[b] - marks[a] : null);
  const pageAt = marks["page-done"] || marks["explainer-end"] || null;
  const metrics = {
    key,
    run_dir: runDir,
    page: prepOut.page || "legacy",
    timing_s: {
      prep: span("prep-start", "prep-end"),
      workflow: span("workflow-start", "workflow-end"),
      ledger: span("ledger-start", "ledger-end"),
      explainer: span("explainer-start", "explainer-end"),
      to_page: pageAt && marks["prep-start"] ? pageAt - marks["prep-start"] : null,
    },
    tokens: { workflow: usage.workflow_tokens || null, explainer: usage.explainer_tokens || null, ledger: usage.ledger_tokens || null },
    verify: usage.verify || null,
    posture: block.verdict ? block.verdict.posture : cm.posture || null,
    posture_stated: block.verdict ? block.verdict.stated : cm.posture || null,
    counts: block.counts || null,
    codex_raised: (cm.codex_raised || []).length,
    cross_check: cm.cross_check ? cm.cross_check.status : "off",
    page_items: items && Array.isArray(items.items) ? items.items.length : null,
    page_effort: items && items.effort ? items.effort.level : null,
    page_check: cm.page_check ? { status: cm.page_check.status, wrong: cm.page_check.wrong, misleading: cm.page_check.misleading, unsupported: cm.page_check.unsupported, raised: cm.page_check.raised } : null,
  };
  writeJson(path.join(dir, "metrics.json"), metrics);
  out(metrics);
}

// ---------- summary ----------

function collect(evalDir) {
  const p = plan(evalDir);
  return p.runs.map((r) => {
    const d = path.join(evalDir, r.key);
    return { key: r.key, kind: r.kind, m: readJson(path.join(d, "metrics.json")), a: readJson(path.join(d, "adjudication.json")) };
  });
}

const RANK = { found: 2, partial: 1, missed: 0, shown: 3, buried: 2, wrong: 1 };

function summary(o) {
  const [evalDir] = o._;
  const p = plan(evalDir);
  const rows = collect(evalDir);
  const prev = o.against && o.against !== true ? Object.fromEntries(collect(o.against).map((x) => [x.key, x])) : null;
  const lines = [];
  lines.push(`# review-flow eval ${path.basename(evalDir)} (dotfiles ${p.dotfiles_commit})`);
  if (prev) lines.push(`Compared against ${path.basename(o.against)}.`);
  lines.push("");
  lines.push("| Run | Expected (reached) | Page | False page claims | FPs | Verdict | Time to page | Tokens |");
  lines.push("|---|---|---|---|---|---|---|---|");
  const tot = { tokens: 0, regressions: [] };
  for (const { key, kind, m, a } of rows) {
    if (!m) { lines.push(`| ${key} | not recorded | | | | | | |`); continue; }
    const tok = (m.tokens.workflow || 0) + (m.tokens.explainer || 0) + (m.tokens.ledger || 0);
    tot.tokens += tok;
    const exp = !a ? "not adjudicated" : kind === "control" ? "control" : `${a.expected} (${a.expected_reached})`;
    const page = a ? a.page_expectation : "";
    const fpc = a ? (a.page_false_claims || []).length : "";
    const fps = a ? (a.false_positives || []).length : "";
    const t = m.timing_s.to_page != null ? `${(m.timing_s.to_page / 60).toFixed(1)} min` : "";
    let cmp = "";
    const pv = prev && prev[key];
    if (pv && pv.a && a) {
      const d = [];
      if ((RANK[a.expected] ?? -1) < (RANK[pv.a.expected] ?? -1)) d.push(`expected ${pv.a.expected}→${a.expected}`);
      if ((RANK[a.page_expectation] ?? -1) < (RANK[pv.a.page_expectation] ?? -1)) d.push(`page ${pv.a.page_expectation}→${a.page_expectation}`);
      if ((a.false_positives || []).length > (pv.a.false_positives || []).length) d.push("more FPs");
      if ((a.page_false_claims || []).length > (pv.a.page_false_claims || []).length) d.push("more false page claims");
      if (d.length) { tot.regressions.push(`${key}: ${d.join(", ")}`); cmp = ` ⚠ ${d.join(", ")}`; }
    }
    lines.push(`| ${key} | ${exp}${cmp} | ${page} | ${fpc} | ${fps} | ${m.posture || ""} | ${t} | ${Math.round(tok / 1000)}k |`);
  }
  lines.push("");
  lines.push(`Total tokens (workflow, ledger and explainer; Codex and adjudication not counted): ${Math.round(tot.tokens / 1000)}k.`);
  if (prev) lines.push(tot.regressions.length ? `Regressions: ${tot.regressions.join("; ")}.` : "No regressions against the comparison eval.");
  const md = lines.join("\n") + "\n";
  fs.writeFileSync(path.join(evalDir, "summary.md"), md);
  if (o["write-results"]) writeResults(evalDir, p, rows);
  process.stdout.write(md);
}

// One entry per run in the case file's Results section, newest first.
function writeResults(evalDir, p, rows) {
  const date = path.basename(evalDir).slice(0, 10);
  const entries = rows.filter((x) => x.m && x.a).map(({ key, kind, m, a }) => {
    const [pr, depth] = key.split("-");
    const fps = (a.false_positives || []).map((x) => (typeof x === "string" ? x : JSON.stringify(x)));
    const pfc = (a.page_false_claims || []).map((x) => (typeof x === "string" ? x : x.claim || JSON.stringify(x)));
    return `### ${date} #${pr} - ${p.dotfiles_commit} (${path.basename(evalDir)})
- depth: ${depth}; page ${m.page}
- expected problem: ${kind === "control" ? "n/a (negative control)" : `${a.expected} (${a.expected_ref || "none"}; reached ${a.expected_reached})`}
- false positives: ${fps.length ? fps.join("; ") : "none"}
- placement and coverage: verdict ${m.posture}${m.posture_stated && m.posture_stated !== m.posture ? ` (stated ${m.posture_stated})` : ""}; codex_raised ${m.codex_raised}; verifier ${m.verify}
- page expectation: ${a.page_expectation}
- page claims: ${pfc.length ? pfc.join("; ") : "none"}
- time to page: ${m.timing_s.to_page != null ? `${(m.timing_s.to_page / 60).toFixed(1)} min` : "unknown"}; workflow ${m.tokens.workflow ? Math.round(m.tokens.workflow / 1000) + "k" : "?"}, explainer ${m.tokens.explainer ? Math.round(m.tokens.explainer / 1000) + "k" : "?"} tokens
- notes: page/review disagreements ${(a.page_review_disagreements || []).length}; page effort ${a.effort_page || m.page_effort || ""}. ${String(a.notes || "").replace(/\s+/g, " ").slice(0, 500)}
`;
  });
  if (!entries.length) return;
  const text = fs.readFileSync(CASES_FILE, "utf8");
  const marker = "## Results\n\n";
  if (!text.includes(marker)) fail(`no "## Results" section in ${CASES_FILE}`);
  const body = text.replace("## Results\n\nNone recorded yet.\n", marker);
  fs.writeFileSync(CASES_FILE, body.replace(marker, marker + entries.join("\n") + "\n"));
}

// ---------- cleanup ----------

function cleanup(o) {
  const [evalDir] = o._;
  const p = plan(evalDir);
  const runsRoot = path.join(HOME, ".agent-teams", "runs");
  const removed = [];
  for (const r of p.runs) {
    const prepOut = readJson(path.join(evalDir, r.key, "prep.json"));
    const runDir = prepOut && prepOut.runDir;
    if (!runDir || !fs.existsSync(runDir)) continue;
    const real = fs.realpathSync(runDir);
    if (path.dirname(real) !== fs.realpathSync(runsRoot) || !/-replay$/.test(real)) continue;
    if (!fs.existsSync(path.join(evalDir, r.key, "metrics.json"))) continue;
    fs.rmSync(real, { recursive: true, force: true });
    removed.push(real);
  }
  out({ removed });
}

if (require.main === module) main();
module.exports = { parseCases };
