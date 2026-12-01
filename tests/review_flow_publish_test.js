// review-flow-publish.js: attach the overview to the terminal's Collie task, never from a replay.
const test = require("node:test");
const assert = require("node:assert");
const fs = require("fs");
const os = require("os");
const path = require("path");
const { spawnSync } = require("child_process");

const script = path.resolve(__dirname, "../config/claude/scripts/review-flow-publish.js");

function setup({ replay = false, page = true, stubExit = 0, linkExit = 0, pr = true } = {}) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "review-flow-publish-"));
  const runDir = path.join(dir, "run");
  fs.mkdirSync(path.join(runDir, "out"), { recursive: true });
  fs.writeFileSync(path.join(runDir, "brief.md"), `---\ntype: review\n${pr ? "pr_number: 42\nrepo: example/repo\n" : ""}${replay ? "replay: true\n" : ""}---\n`);
  if (page) fs.writeFileSync(path.join(runDir, "out", "overview.html"), "<!doctype html><title>x</title>");
  const calls = path.join(dir, "calls.txt");
  const stub = path.join(dir, "collie-hq");
  fs.writeFileSync(stub, `#!/bin/sh
echo "$@" >> "${calls}"
if [ "$1" = link-pr ]; then
  ${linkExit ? `echo "The selected terminal has no live Claude or Codex session." >&2; exit ${linkExit}` : "exit 0"}
fi
${stubExit ? `echo "Rex could not find the session for this terminal." >&2\nexit ${stubExit}` : 'echo "collie://report/abc123"'}
`);
  fs.chmodSync(stub, 0o755);
  return { runDir, calls, env: { ...process.env, COLLIE_HQ: stub, REX_BLOCK: "block:test" } };
}

function run(runDir, env) {
  const r = spawnSync("node", [script, runDir], { encoding: "utf8", env });
  assert.strictEqual(r.status, 0, "always exits 0");
  return JSON.parse(r.stdout);
}

test("links the task to its PR, then publishes the page to its report", () => {
  const { runDir, calls, env } = setup();
  const page = path.join(runDir, "out", "overview.html");
  assert.deepStrictEqual(run(runDir, env), { status: "published", url: "collie://report/abc123", page, linked_pr: "example/repo#42" });
  assert.deepStrictEqual(fs.readFileSync(calls, "utf8").trim().split("\n"), ["link-pr --review example/repo#42", `publish-report --url ${page}`]);
});

test("a failed PR link still publishes, and says why", () => {
  const { runDir, env } = setup({ linkExit: 1 });
  const r = run(runDir, env);
  assert.strictEqual(r.status, "published");
  assert.strictEqual(r.linked_pr, null);
  assert.strictEqual(r.link_error, "The selected terminal has no live Claude or Codex session.");
  const noPr = setup({ pr: false });
  assert.strictEqual(run(noPr.runDir, noPr.env).linked_pr, null);
  assert.strictEqual(fs.readFileSync(noPr.calls, "utf8").trim().split("\n").length, 1, "no PR, no link-pr call");
});

test("a replay never replaces a task's report", () => {
  const { runDir, calls, env } = setup({ replay: true });
  assert.deepStrictEqual(run(runDir, env), { status: "skipped", reason: "replay run" });
  assert.ok(!fs.existsSync(calls), "collie-hq is not called");
});

test("skips without a page, outside Collie, or without collie-hq", () => {
  const a = setup({ page: false });
  assert.strictEqual(run(a.runDir, a.env).reason, "no out/overview.html");
  const b = setup();
  const { REX_BLOCK, ...noBlock } = b.env;
  assert.strictEqual(run(b.runDir, noBlock).reason, "not in a Collie task terminal");
  assert.ok(!fs.existsSync(b.calls));
  const c = setup();
  assert.strictEqual(run(c.runDir, { ...c.env, COLLIE_HQ: path.join(os.tmpdir(), "no-such-collie-hq") }).reason, "collie-hq not installed");
});

test("a failed publish is reported, not thrown", () => {
  const { runDir, env } = setup({ stubExit: 1 });
  assert.deepStrictEqual(run(runDir, env), { status: "failed", reason: "Rex could not find the session for this terminal." });
});
