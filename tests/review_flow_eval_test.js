// Tests for config/claude/scripts/review-flow-eval.js: the case-file parser,
// start, record and summary against a fake eval root, so no PR or model runs.
const test = require("node:test");
const assert = require("node:assert");
const fs = require("fs");
const os = require("os");
const path = require("path");
const { spawnSync } = require("child_process");

const script = path.resolve(__dirname, "../config/claude/scripts/review-flow-eval.js");
const { parseCases } = require(script);

const SHA = (c) => c.repeat(40);
const CASES = `# set

## Cases

Repository: \`example/repo\`

| PR | Comparison base | Head | Expected outcome | Page expectation |
|---|---|---|---|---|
| #10 | \`${SHA("a")}\` | \`${SHA("b")}\` | The bug. | The bug on the page. |
| #11 | \`${SHA("c")}\` | \`${SHA("d")}\` | Another bug. | |

Case setup, applied by prep:

| PR | Setup |
|---|---|
| #11 | body_revision=2026-01-01T00:00:00Z |

**Negative controls.** Approved revisions.

| PR | Comparison base | Head |
|---|---|---|
| #12 | \`${SHA("e")}\` | \`${SHA("f")}\` |

## Recording a result

## Results

None recorded yet.
`;

function env(root) {
  const casesFile = path.join(root, "cases.md");
  fs.writeFileSync(casesFile, CASES);
  return { ...process.env, REVIEW_FLOW_EVALS: casesFile, REVIEW_FLOW_EVAL_ROOT: path.join(root, "runs") };
}
function run(e, ...args) {
  const r = spawnSync("node", [script, ...args], { encoding: "utf8", env: e });
  return { status: r.status, stdout: r.stdout, stderr: r.stderr };
}

test("parses cases, controls, setup and the repository", () => {
  const { repo, cases } = parseCases(CASES);
  assert.strictEqual(repo, "example/repo");
  assert.deepStrictEqual(cases.map((c) => [c.pr, c.kind]), [[10, "case"], [11, "case"], [12, "control"]]);
  assert.strictEqual(cases[0].page_expectation, "The bug on the page.");
  assert.deepStrictEqual(cases[1].setup, { body_revision: "2026-01-01T00:00:00Z" });
});

test("start plans one run per case and depth, and refuses to reuse a label", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rfe-"));
  const e = env(root);
  const r = run(e, "start", "--label", "t1", "--depth", "both", "--only", "10,12");
  assert.strictEqual(r.status, 0, r.stderr);
  const plan = JSON.parse(r.stdout);
  assert.deepStrictEqual(plan.runs, ["10-full", "10-quick", "12-full", "12-quick"]);
  assert.strictEqual(run(e, "start", "--label", "t1").status, 1);
});

test("record and summary turn a finished run into metrics, a table and result entries", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rfe-"));
  const e = env(root);
  const evalDir = JSON.parse(run(e, "start", "--label", "t2", "--only", "10").stdout).evalDir;
  const runDir = path.join(root, "run");
  fs.mkdirSync(path.join(runDir, "out"), { recursive: true });
  fs.writeFileSync(path.join(runDir, "brief.md"), "---\npr_number: 10\n---\n");
  fs.writeFileSync(path.join(runDir, "out", "comments.json"), JSON.stringify({ posture: "merge_after_fixes", codex_raised: [{ id: "cx1" }], cross_check: { status: "applied" } }));
  fs.writeFileSync(path.join(runDir, "out", "review-block.json"), JSON.stringify({ verdict: { posture: "merge_after_fixes", stated: "merge_ready_with_followups" }, counts: { critical: 0, important: 1, recommended: 2, nit: 0 } }));
  fs.writeFileSync(path.join(runDir, "out", "overview.items.json"), JSON.stringify({ items: [{}, {}], effort: { level: "Deep" } }));
  const key = path.join(evalDir, "10-full");
  fs.mkdirSync(key, { recursive: true });
  fs.writeFileSync(path.join(key, "prep.json"), JSON.stringify({ runDir, page: "v2" }));
  fs.writeFileSync(path.join(key, "marks.json"), JSON.stringify({ "prep-start": 1000, "prep-end": 1060, "workflow-start": 1060, "workflow-end": 1900, "page-done": 2200 }));
  fs.writeFileSync(path.join(key, "usage.json"), JSON.stringify({ workflow_tokens: 500000, verify: "ok" }));
  const rec = run(e, "record", evalDir, "10-full", "--explainer-tokens", "120000");
  assert.strictEqual(rec.status, 0, rec.stderr);
  const m = JSON.parse(rec.stdout);
  assert.strictEqual(m.timing_s.to_page, 1200);
  assert.strictEqual(m.posture_stated, "merge_ready_with_followups");
  assert.strictEqual(m.page_items, 2);
  assert.ok(fs.existsSync(path.join(key, "overview.items.json")));
  fs.writeFileSync(path.join(key, "adjudication.json"), JSON.stringify({ expected: "partial", expected_ref: "f1", expected_reached: "draft", false_positives: [], page_expectation: "buried", page_false_claims: ["x"], page_review_disagreements: [] }));

  // An earlier eval where the same run did better reads as a regression.
  const prev = JSON.parse(run(e, "start", "--label", "t0", "--only", "10").stdout).evalDir;
  fs.mkdirSync(path.join(prev, "10-full"), { recursive: true });
  fs.writeFileSync(path.join(prev, "10-full", "metrics.json"), JSON.stringify({ ...m }));
  fs.writeFileSync(path.join(prev, "10-full", "adjudication.json"), JSON.stringify({ expected: "found", expected_reached: "draft", false_positives: [], page_expectation: "shown", page_false_claims: [] }));

  const s = run(e, "summary", evalDir, "--against", prev, "--write-results");
  assert.strictEqual(s.status, 0, s.stderr);
  assert.ok(s.stdout.includes("| 10-full | partial (draft) ⚠ expected found→partial, page shown→buried, more false page claims | buried |"));
  assert.ok(s.stdout.includes("Regressions: 10-full"));
  const cases = fs.readFileSync(e.REVIEW_FLOW_EVALS, "utf8");
  assert.ok(!cases.includes("None recorded yet."));
  assert.ok(/### \d{4}-\d{2}-\d{2} #10 - /.test(cases));
  assert.ok(cases.includes("- page expectation: buried"));
});
