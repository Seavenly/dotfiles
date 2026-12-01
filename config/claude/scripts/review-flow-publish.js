#!/usr/bin/env node
// review-flow-publish.js - attach a run's overview page to this terminal's Collie task.
//
//   node review-flow-publish.js <run_dir>
//
// Links the task to the run's PR as one it reviews (`collie-hq link-pr
// --review`, additive and idempotent): the page's `#collie-review` links into
// the diff need the link, and the task's row then shows Collie's Review chip.
// Then runs `collie-hq publish-report` on out/overview.html. That replaces the
// task's report and keeps its URL, so republishing after a correction pass
// refreshes the page in place. Collie finds the task from the terminal
// (REX_BLOCK). Skips replay runs, which must never replace a real task's
// report, and terminals outside Collie. Fail-soft: prints one JSON line
// { status: published | skipped | failed, ... } and exits 0.
// COLLIE_HQ overrides the collie-hq command (tests use a stub).

const fs = require("node:fs");
const path = require("node:path");
const { spawnSync } = require("node:child_process");

function publish(runDir, env = process.env) {
  const page = path.join(runDir, "out", "overview.html");
  if (isReplay(runDir)) return { status: "skipped", reason: "replay run" };
  if (!fs.existsSync(page)) return { status: "skipped", reason: "no out/overview.html" };
  if (!env.REX_BLOCK) return { status: "skipped", reason: "not in a Collie task terminal" };
  const cmd = env.COLLIE_HQ || "collie-hq";
  const hq = (args) => spawnSync(cmd, args, { encoding: "utf8", env, timeout: 30000 });
  const why = (r) => (r.error ? r.error.message : (r.stderr || r.stdout || `exit ${r.status}`).trim());
  const pr = prCoordinate(runDir);
  const link = pr ? hq(["link-pr", "--review", pr]) : null;
  if (link && link.error && link.error.code === "ENOENT") return { status: "skipped", reason: "collie-hq not installed" };
  const res = hq(["publish-report", "--url", page]);
  if (res.error) return res.error.code === "ENOENT" ? { status: "skipped", reason: "collie-hq not installed" } : { status: "failed", reason: res.error.message };
  if (res.status !== 0) return { status: "failed", reason: why(res) };
  const out = { status: "published", url: res.stdout.trim(), page, linked_pr: link && link.status === 0 ? pr : null };
  if (link && link.status !== 0) out.link_error = why(link);
  return out;
}

// owner/name#N from the brief, or null.
function prCoordinate(runDir) {
  let brief = "";
  try { brief = fs.readFileSync(path.join(runDir, "brief.md"), "utf8"); } catch { return null; }
  const field = (k) => ((brief.match(new RegExp(`^${k}:\\s*"?([^"\\n]+?)"?\\s*$`, "m")) || [])[1] || null);
  const repo = field("repo");
  const n = Number(field("pr_number"));
  return repo && /^[\w.-]+\/[\w.-]+$/.test(repo) && Number.isInteger(n) && n > 0 ? `${repo}#${n}` : null;
}

function isReplay(runDir) {
  try {
    if (/^replay:\s*true\s*$/m.test(fs.readFileSync(path.join(runDir, "brief.md"), "utf8"))) return true;
  } catch {}
  try {
    return JSON.parse(fs.readFileSync(path.join(runDir, "out", "snapshot.json"), "utf8")).replay === true;
  } catch {
    return false;
  }
}

if (require.main === module) {
  const runDir = process.argv[2];
  if (!runDir) {
    console.error("usage: review-flow-publish.js <run_dir>");
    process.exit(2);
  }
  process.stdout.write(JSON.stringify(publish(runDir)) + "\n");
}

module.exports = { publish };
