// Tests for config/claude/scripts/render-overview.js and the review block that
// config/claude/scripts/render-review.js writes for it, against a throwaway
// git repo with a base and a head commit.
const test = require("node:test");
const assert = require("node:assert");
const fs = require("fs");
const os = require("os");
const path = require("path");
const { spawnSync } = require("child_process");

const scripts = path.resolve(__dirname, "../config/claude/scripts");
const renderReview = path.join(scripts, "render-review.js");
const renderOverview = path.join(scripts, "render-overview.js");

function sh(cwd, cmd, args) {
  const r = spawnSync(cmd, args, { cwd, encoding: "utf8" });
  if (r.status !== 0) throw new Error(`${cmd} ${args.join(" ")}: ${r.stderr}`);
  return r.stdout.trim();
}

function fixture() {
  const runDir = fs.mkdtempSync(path.join(os.tmpdir(), "render-overview-"));
  const repo = path.join(runDir, "repo");
  const out = path.join(runDir, "out");
  fs.mkdirSync(repo);
  fs.mkdirSync(out);
  sh(repo, "git", ["init", "-q"]);
  sh(repo, "git", ["config", "user.email", "test@example.com"]);
  sh(repo, "git", ["config", "user.name", "test"]);
  fs.writeFileSync(path.join(repo, "client.ts"), Array.from({ length: 10 }, (_, i) => `// base line ${i + 1}`).join("\n") + "\n");
  sh(repo, "git", ["add", "."]);
  sh(repo, "git", ["commit", "-qm", "base"]);
  const base = sh(repo, "git", ["rev-parse", "HEAD"]);
  fs.writeFileSync(path.join(repo, "client.ts"), Array.from({ length: 14 }, (_, i) => `// head line ${i + 1}`).join("\n") + "\n");
  fs.writeFileSync(path.join(repo, "readers.ts"), "export const readers = 3;\n");
  sh(repo, "git", ["add", "."]);
  sh(repo, "git", ["commit", "-qm", "head"]);
  const head = sh(repo, "git", ["rev-parse", "HEAD"]);
  fs.writeFileSync(path.join(out, "pr.diff"), sh(repo, "git", ["diff", base, head]) + "\n");
  fs.writeFileSync(
    path.join(runDir, "brief.md"),
    `---\ntype: review\npr_number: 42\npr_title: "Move the feed reader onto the shared fetch helper"\nrepo: example/repo\npr_url: https://example.invalid/pull/42\nhead_sha: ${head}\nbase_sha: ${base}\nconfig:\n  urgency: standard\n  depth: full\n  max_comments: 20\n  reviewer_lenses: [correctness]\n---\n\n# Review brief\n`
  );
  return { runDir, out };
}

function readBriefField(runDir, name) {
  return fs.readFileSync(path.join(runDir, "brief.md"), "utf8").match(new RegExp(`^${name}: (\\w+)$`, "m"))[1];
}

function comments(over = {}) {
  return {
    urgency: "standard",
    depth: "full",
    posture: "merge_ready_with_followups",
    posture_rationale: "Nothing important survived verification.",
    cluster: null,
    decisions: ["Keep the short timeout on preview fetches, or accept the default."],
    inline: [
      { id: "f1", path: "client.ts", line: 3, side: "RIGHT", tier: "important", lens: "correctness", body: "A status outside the list comes back as data. It should throw.", evidence: "x", confidence: 0.7, pre_existing: false },
      { id: "f2", path: "client.ts", line: 5, side: "RIGHT", tier: "recommended", lens: "design", body: "Consider a per-call override.", evidence: "y", confidence: 0.5, pre_existing: false },
    ],
    general: [],
    cross_check: { status: "applied", model: "m", effort: "high", duration_s: 1, kept: 1, struck: 0, down_tiered: 0, strengthened: 1, unreviewed: 0, unknown_ids: 0, raised: 1, posture_affected: true, severe_changes: 1 },
    codex_raised: [{ id: "cx1", path: "client.ts", line: 7, tier: "important", body: "A stalled body is never timed out. Detail follows." }],
    ...over,
  };
}

function items(over = {}) {
  return {
    version: 1,
    title: "Four hand-written fetches move onto the shared helper",
    takeaway: "Simpler structure; the helper becomes the only response check. <script>alert(1)</script>",
    effort: {
      level: "Deep",
      deciding: "Safety net",
      dimensions: [
        { name: "Blast radius", risk: "high", value: "every feed refresh", evidence: "every refresh goes through the helper" },
        { name: "Reversibility", risk: "low", value: "plain revert", evidence: "code only" },
        { name: "Architectural fit", risk: "medium", value: "follows the sibling", evidence: "same as `client.ts`" },
        { name: "Safety net", risk: "high", value: "production only", evidence: "malformed feeds only seen in the wild" },
      ],
    },
    structure: { html: '<svg viewBox="0 0 10 10"><g class="n"><rect x="1" y="1" width="8" height="8"/></g></svg>', caption: "Two feed readers over one shared helper.", refs: [{ path: "readers.ts", side: "new", lines: "1" }] },
    items: [
      { id: "a1", title: "The helper alone checks the feed format", type: "decision", declared: "declared", what: "The `xml` check goes.", why: "Only real feeds exercise it.", decide: "Ship it behind a config switch.", refs: [{ path: "client.ts", side: "old", lines: "2-4" }, { path: "client.ts", side: "new", lines: "10-14" }] },
      { id: "a2", title: "An unknown element now fails the parse", type: "behaviour-change", declared: "undeclared", what: "It used to be skipped.", refs: [{ path: "client.ts", side: "new", lines: "6" }], already_raised: { by: "reviewer-bot", source: "review on the PR" } },
    ],
    proof: [{ behaviour: "Feed format", evidence: "none", detail: "Only real feeds exercise it.", riskiest: true, refs: [] }],
    absence_checks: [],
    open_questions: ["Which feeds does it ship to first?"],
    terms: [{ term: "Shared helper", definition: "The one fetch wrapper every reader uses." }],
    ...over,
  };
}

function run(script, runDir, extra = []) {
  const r = spawnSync("node", [script, runDir, ...extra], { encoding: "utf8" });
  const text = r.stdout.trim();
  let json = null;
  if (text) {
    try { json = JSON.parse(text); } catch { json = JSON.parse(text.split("\n").pop()); }
  }
  return { status: r.status, json, stderr: r.stderr };
}

test("render-review raises a stale verdict and writes the review block", () => {
  const { runDir, out } = fixture();
  fs.writeFileSync(path.join(out, "comments.json"), JSON.stringify(comments()));
  const r = run(renderReview, runDir);
  assert.strictEqual(r.status, 0, r.stderr);
  assert.strictEqual(r.json.posture, "merge_after_fixes");
  assert.strictEqual(r.json.posture_raised, true);
  const block = JSON.parse(fs.readFileSync(path.join(out, "review-block.json"), "utf8"));
  assert.strictEqual(block.verdict.posture, "merge_after_fixes");
  assert.strictEqual(block.verdict.rationale_stale, true);
  assert.ok(block.verdict.caveats.some((c) => c.startsWith("raised from merge ready")));
  assert.ok(block.verdict.caveats.some((c) => c.includes("Codex raised 1")));
  assert.deepStrictEqual(block.findings.map((f) => f.id), ["f1"]);
  assert.strictEqual(block.codex_raised[0].summary, "A stalled body is never timed out.");
  const draft = JSON.parse(fs.readFileSync(path.join(out, "draft-review.json"), "utf8"));
  assert.ok(!JSON.stringify(draft).includes("Nothing important survived"), "a stale rationale stays out of the posted draft");
});

test("a verdict the final set supports is kept, never lowered", () => {
  const { runDir, out } = fixture();
  fs.writeFileSync(path.join(out, "comments.json"), JSON.stringify(comments({ posture: "do_not_merge", codex_raised: [], cross_check: null })));
  const r = run(renderReview, runDir);
  assert.strictEqual(r.json.posture, "do_not_merge");
  assert.strictEqual(r.json.posture_raised, false);
});

test("render-overview assembles the page from items and the review block", () => {
  const { runDir, out } = fixture();
  fs.writeFileSync(path.join(out, "comments.json"), JSON.stringify(comments()));
  run(renderReview, runDir);
  fs.writeFileSync(path.join(out, "overview.items.json"), JSON.stringify(items()));
  const r = run(renderOverview, runDir);
  assert.strictEqual(r.status, 0, r.stderr);
  assert.strictEqual(r.json.items_ok, true, JSON.stringify(r.json.errors));
  assert.strictEqual(r.json.effort, "Deep - Safety net");
  const html = fs.readFileSync(path.join(out, "overview.html"), "utf8");
  assert.ok(html.includes("Review verdict: merge after fixes"));
  assert.ok(html.includes("Raised by Codex, not verified by the review"));
  assert.ok(html.includes("&lt;script&gt;alert(1)&lt;/script&gt;"), "text fields are escaped");
  assert.ok(!html.includes("<script>alert(1)"));
  assert.ok(html.includes('data-side="old"') && html.includes('data-lines="2-4"'));
  assert.ok(html.includes("not in PR body"));
  assert.ok(html.includes("already raised by reviewer-bot"));
  assert.ok(html.includes("How it&#39;s proven") || html.includes("How it's proven"));
  const again = run(renderOverview, runDir);
  assert.strictEqual(again.status, 0);
  assert.strictEqual(fs.readFileSync(path.join(out, "overview.html"), "utf8"), html, "re-rendering is idempotent");
});

test("the page renders before the review finishes", () => {
  const { runDir, out } = fixture();
  fs.writeFileSync(path.join(out, "overview.items.json"), JSON.stringify(items()));
  const r = run(renderOverview, runDir);
  assert.strictEqual(r.json.review_block, false);
  assert.ok(fs.readFileSync(path.join(out, "overview.html"), "utf8").includes("Review still running"));
});

test("an absence claim needs a recorded search", () => {
  const { runDir, out } = fixture();
  const bad = items();
  bad.items[0].why = "There is no flag or staged rollout.";
  fs.writeFileSync(path.join(out, "overview.items.json"), JSON.stringify(bad));
  const r = run(renderOverview, runDir, ["--lint"]);
  assert.strictEqual(r.status, 1);
  assert.ok(r.json.errors.some((e) => e.includes("claims an absence")));
  bad.absence_checks = [{ claim: "no flag gates the new path", search: "git grep -n new-path-flag", result: "no matches" }];
  fs.writeFileSync(path.join(out, "overview.items.json"), JSON.stringify(bad));
  const ok = run(renderOverview, runDir, ["--lint"]);
  assert.strictEqual(ok.status, 0, JSON.stringify(ok.json.errors));
});

test("refs must exist on their side, and figures stay inert", () => {
  const { runDir, out } = fixture();
  const bad = items();
  bad.items[0].refs = [{ path: "client.ts", side: "old", lines: "12" }, { path: "readers.ts", side: "old", lines: "1" }];
  bad.structure.html = '<svg onclick="x()"><image href="https://example.invalid/a.png"/></svg>';
  fs.writeFileSync(path.join(out, "overview.items.json"), JSON.stringify(bad));
  const r = run(renderOverview, runDir, ["--lint"]);
  assert.strictEqual(r.status, 1);
  assert.ok(r.json.errors.some((e) => e.includes("client.ts:12") && e.includes("only 10 lines")));
  assert.ok(r.json.errors.some((e) => e.includes("readers.ts:1") && e.includes("no such file on the old side")));
  assert.ok(r.json.errors.some((e) => e.includes("event handlers")));
  assert.ok(r.json.errors.some((e) => e.includes("remote resources")));
});

test("an invalid items file falls back to a page with only the review block", () => {
  const { runDir, out } = fixture();
  fs.writeFileSync(path.join(out, "comments.json"), JSON.stringify(comments()));
  run(renderReview, runDir);
  fs.writeFileSync(path.join(out, "overview.items.json"), "{ not json");
  const r = run(renderOverview, runDir);
  assert.strictEqual(r.status, 0);
  assert.strictEqual(r.json.items_ok, false);
  const html = fs.readFileSync(path.join(out, "overview.html"), "utf8");
  assert.ok(html.includes("The overview isn") && html.includes("Review verdict: merge after fixes"));
});

const { removedBehaviourCandidates } = require(path.join(scripts, "review-flow-prep.js"));

test("prep pulls removed promises, guards, limits and test titles from the diff", () => {
  const diff = [
    "diff --git a/src/client.ts b/src/client.ts",
    "--- a/src/client.ts",
    "+++ b/src/client.ts",
    "@@ -10,6 +10,3 @@ export function refresh() {",
    "-  // Optional, so a missing title never fails the refresh.",
    "-  const title = schema.optional().catch(undefined);",
    "-  if (!url) throw new Error(\"no url\");",
    "-  const timeout = AbortSignal.timeout(3_000);",
    "+  const timeout = 5000;",
    "   return url;",
    "diff --git a/src/client.test.ts b/src/client.test.ts",
    "--- a/src/client.test.ts",
    "+++ b/src/client.test.ts",
    "@@ -1,2 +1,2 @@",
    "-it(\"still refreshes when the title is missing\", () => {});",
    "+it(\"refreshes\", () => {});",
    "diff --git a/src/generated/api.ts b/src/generated/api.ts",
    "--- a/src/generated/api.ts",
    "+++ b/src/generated/api.ts",
    "@@ -1 +1 @@",
    "-// generated: do not edit",
    "+// generated v2",
  ].join("\n");
  const r = removedBehaviourCandidates(diff);
  const kinds = r.candidates.map((c) => [c.kind, c.path, c.lines]);
  assert.deepStrictEqual(kinds, [
    ["comment", "src/client.ts", "10"],
    ["guard", "src/client.ts", "11"],
    ["guard", "src/client.ts", "12"],
    ["constant", "src/client.ts", "13"],
    ["test", "src/client.test.ts", "1"],
  ]);
  assert.ok(r.candidates.every((c) => c.side === "old" && /^rc\d+$/.test(c.id)));
});

function ledgerFixture() {
  const f = fixture();
  fs.writeFileSync(path.join(f.out, "removed-candidates.json"), JSON.stringify({ version: 1, candidates: [
    { id: "rc1", kind: "comment", path: "client.ts", side: "old", lines: "2", text: "// never fails the refresh" },
    { id: "rc2", kind: "guard", path: "client.ts", side: "old", lines: "3", text: "throw" },
  ] }));
  const ledger = { version: 1, entries: [
    { id: "L1", candidate_ids: ["rc1"], guarantee: "A missing title never fails the refresh.", status: "lost", declared: "undeclared", consequence: "A missing title fails the refresh.", trigger: "a feed without a title", old_ref: { path: "client.ts", side: "old", lines: "2" }, new_ref: { path: "client.ts", side: "new", lines: "6" }, evidence: "read both", confidence: 0.8 },
  ], noise: ["rc2"] };
  fs.writeFileSync(path.join(f.out, "ledger.json"), JSON.stringify(ledger));
  return { ...f, ledger };
}

test("--check-ledger wants every candidate dispositioned and every ref real", () => {
  const { runDir, out, ledger } = ledgerFixture();
  assert.strictEqual(run(renderOverview, runDir, ["--check-ledger"]).status, 0);
  ledger.noise = [];
  ledger.entries[0].old_ref.lines = "40";
  fs.writeFileSync(path.join(out, "ledger.json"), JSON.stringify(ledger));
  const r = run(renderOverview, runDir, ["--check-ledger"]);
  assert.strictEqual(r.status, 1);
  assert.ok(r.json.errors.some((e) => e.includes("rc2 has no disposition")));
  assert.ok(r.json.errors.some((e) => e.includes("client.ts:40")));
});

test("the page has to cover every undeclared lost or changed guarantee", () => {
  const { runDir, out } = ledgerFixture();
  fs.writeFileSync(path.join(out, "overview.items.json"), JSON.stringify(items()));
  const r = run(renderOverview, runDir, ["--lint"]);
  assert.strictEqual(r.status, 1);
  assert.ok(r.json.errors.some((e) => e.startsWith("ledger L1 (lost, undeclared")));
  const covered = items();
  covered.items[1].ledger_ids = ["L1"];
  fs.writeFileSync(path.join(out, "overview.items.json"), JSON.stringify(covered));
  assert.strictEqual(run(renderOverview, runDir, ["--lint"]).status, 0);
  run(renderOverview, runDir);
  assert.ok(fs.readFileSync(path.join(out, "overview.html"), "utf8").includes("removed guarantee"));
});

test("the effort level has to follow from the four ratings", () => {
  const { runDir, out } = fixture();
  const bad = items();
  bad.effort.level = "Standard";
  fs.writeFileSync(path.join(out, "overview.items.json"), JSON.stringify(bad));
  const r = run(renderOverview, runDir, ["--lint"]);
  assert.strictEqual(r.status, 1);
  assert.ok(r.json.errors.some((e) => e.includes("the dimension ratings give Deep")));
  const { levelFor } = require(renderOverview);
  const d = (b, u, f, n) => [["Blast radius", b], ["Reversibility", u], ["Architectural fit", f], ["Safety net", n]].map(([name, risk]) => ({ name, risk }));
  assert.strictEqual(levelFor(d("low", "low", "low", "medium")), "Light");
  assert.strictEqual(levelFor(d("medium", "low", "low", "medium")), "Standard");
  assert.strictEqual(levelFor(d("high", "low", "medium", "unknown")), "Standard");
  assert.strictEqual(levelFor(d("low", "low", "high", "low")), "Deep");
});

test("undeclared ledger changes reach the first screen, and every promise is listed", () => {
  const { runDir, out } = ledgerFixture();
  const covered = items();
  covered.items[1].ledger_ids = ["L1"];
  fs.writeFileSync(path.join(out, "overview.items.json"), JSON.stringify(covered));
  run(renderOverview, runDir);
  const html = fs.readFileSync(path.join(out, "overview.html"), "utf8");
  const panel = html.indexOf("Behaviour changes the PR doesn");
  assert.ok(panel > 0 && panel < html.indexOf('id="review"'), "the panel sits above the review block");
  assert.ok(html.includes('href="#a2">A missing title fails the refresh.</a>'));
  assert.ok(html.includes("What the removed code promised, and where it went (1)"));
});

test("Safety net follows from the riskiest-path proof rows", () => {
  const { runDir, out } = fixture();
  const bad = items();
  bad.effort.dimensions[3] = { name: "Safety net", risk: "medium", value: "unit tests", evidence: "mocks" };
  bad.effort.level = "Standard";
  fs.writeFileSync(path.join(out, "overview.items.json"), JSON.stringify(bad));
  const r = run(renderOverview, runDir, ["--lint"]);
  assert.ok(r.json.errors.some((e) => e.includes("no check before production; that makes it high")));
  bad.proof = [{ behaviour: "x", evidence: "assertion-read", detail: "a test asserts it", refs: [] }];
  fs.writeFileSync(path.join(out, "overview.items.json"), JSON.stringify(bad));
  assert.ok(run(renderOverview, runDir, ["--lint"]).json.errors.some((e) => e.includes('"riskiest": true')));
});

const { applyVerdict } = require(path.join(scripts, "codex-page-check.js"));

test("page-check verdicts reach the page and its raised outcomes the review block", () => {
  const { runDir, out } = fixture();
  const it = items();
  const c = comments();
  const verdict = {
    items: [
      { id: "a1", verdict: "misleading", reason: "A config switch can turn the path off.", evidence: "reader.ts:40" },
      { id: "a2", verdict: "supported", reason: "Holds.", evidence: "x" },
      { id: "zz", verdict: "wrong", reason: "unknown id", evidence: "" },
    ],
    absence: [],
    decision_links: [{ decision: 0, item_id: "a1" }, { decision: 7, item_id: "a2" }],
    ledger: [],
    page_raised: [{ item_id: "a2", tier: "important", path: "client.ts", line: 6, body: "An unknown element now fails the parse. Detail.", evidence: "read it" }],
  };
  const res = applyVerdict(verdict, { items: it, ledger: null, comments: c });
  assert.deepStrictEqual(res.items.map((x) => x.id), ["a1", "a2"], "unknown ids are dropped");
  assert.deepStrictEqual(res.decision_links, [{ decision: 0, item_id: "a1" }]);
  assert.strictEqual(res.counts.misleading, 1);
  fs.writeFileSync(path.join(out, "page-check.json"), JSON.stringify({ status: "applied", ...res.counts, ...res }));
  fs.writeFileSync(path.join(out, "comments.json"), JSON.stringify({ ...c, page_raised: res.page_raised, page_check: { status: "applied" } }));
  run(renderReview, runDir);
  const block = JSON.parse(fs.readFileSync(path.join(out, "review-block.json"), "utf8"));
  assert.strictEqual(block.page_raised[0].summary, "An unknown element now fails the parse.");
  assert.ok(block.verdict.caveats.some((x) => x.startsWith("the page check raised 1")));
  assert.ok(fs.readFileSync(path.join(out, "review.md"), "utf8").includes("## Raised by the page check (1"));
  fs.writeFileSync(path.join(out, "overview.items.json"), JSON.stringify(it));
  run(renderOverview, runDir);
  const html = fs.readFileSync(path.join(out, "overview.html"), "utf8");
  assert.ok(html.includes("Page check note (Codex): A config switch can turn the path off."), "misleading is a soft note");
  assert.ok(!html.includes("page check: a claim here is wrong"), "cards flag only wrong items");
  assert.ok(html.includes("2 unverified important outcome(s) to confirm first"));
  assert.ok(html.includes('<a href="#a1">See item</a>'));
  assert.ok(html.includes("Raised by the page check, not covered by a review finding"));
});

test("a corrected item trades its page-check warning for a note", () => {
  const { runDir, out } = fixture();
  const it = items();
  it.items[0].page_check_corrected = true;
  fs.writeFileSync(path.join(out, "page-check.json"), JSON.stringify({ status: "applied", items: [
    { id: "a1", verdict: "wrong", reason: "The helper allows an empty feed.", evidence: "helper.ts:4" },
    { id: "a2", verdict: "wrong", reason: "The element is still skipped.", evidence: "client.ts:6" },
  ], absence: [], decision_links: [], ledger: [], page_raised: [] }));
  fs.writeFileSync(path.join(out, "overview.items.json"), JSON.stringify(it));
  run(renderOverview, runDir);
  const html = fs.readFileSync(path.join(out, "overview.html"), "utf8");
  const a1 = html.slice(html.indexOf('<li id="a1">'), html.indexOf('<li id="a2">'));
  assert.ok(a1.includes("Corrected after the Codex page check found: The helper allows an empty feed."));
  assert.ok(!a1.includes("⚠"), "the corrected item carries no warning");
  assert.ok(html.slice(html.indexOf('<li id="a2">')).includes("⚠ Page check (Codex): wrong."), "an uncorrected item keeps its warning");
  assert.strictEqual(html.split("page check: a claim here is wrong").length - 1, 1, "only the uncorrected card is flagged");
});

test("only a lost or changed guarantee earns the removed-guarantee tag", () => {
  const { runDir, out, ledger } = ledgerFixture();
  ledger.entries.push({ ...ledger.entries[0], id: "L2", status: "kept", consequence: null, trigger: null });
  fs.writeFileSync(path.join(out, "ledger.json"), JSON.stringify(ledger));
  const it = items();
  it.items[0].ledger_ids = ["L2"];
  it.items[1].ledger_ids = ["L1"];
  fs.writeFileSync(path.join(out, "overview.items.json"), JSON.stringify(it));
  run(renderOverview, runDir);
  const html = fs.readFileSync(path.join(out, "overview.html"), "utf8");
  const align = html.slice(html.indexOf('<section id="align">'));
  const a1 = align.slice(0, align.indexOf('<li id="a2">'));
  assert.ok(!a1.includes("removed guarantee"), "a kept guarantee earns no tag");
  assert.ok(align.slice(align.indexOf('<li id="a2">')).includes("removed guarantee"));
  assert.ok(html.includes('<div class="scroll"><table>'), "the ledger table scrolls on its own at phone width");
});

const { correctionsMessage } = require(path.join(scripts, "codex-page-check.js"));

test("every unsupported verdict and ledger correction goes to the correction pass", () => {
  const { runDir, out, ledger } = ledgerFixture();
  const it = items({ absence_checks: [{ claim: "No flag gates the path", search: "rg flag", result: "none" }] });
  const verdict = {
    items: [
      { id: "a1", verdict: "misleading", reason: "A kill switch can turn it off.", evidence: "route.ts:106" },
      { id: "a2", verdict: "supported", reason: "Holds.", evidence: "x" },
    ],
    absence: [{ index: 0, verdict: "wrong", reason: "A switch exists." }],
    decision_links: [],
    ledger: [{ id: "L1", verdict: "wrong", reason: "The head still tolerates it." }],
    page_raised: [],
  };
  const res = applyVerdict(verdict, { items: it, ledger, comments: comments() });
  assert.deepStrictEqual(res.corrections.map((c) => `${c.kind}:${c.id ?? c.index}`), ["item:a1", "absence:0", "ledger:L1"], "misleading counts; supported does not");
  assert.strictEqual(res.counts.corrections, 3);
  const msg = correctionsMessage(res.corrections, runDir);
  assert.ok(msg.includes('- item a1 (misleading): A kill switch can turn it off. Evidence: route.ts:106'));
  assert.ok(msg.includes('- absence check 0, "No flag gates the path" (wrong): A switch exists.'));
  assert.ok(msg.includes(`- ledger L1, "${ledger.entries[0].guarantee}" (marked lost; wrong): The head still tolerates it.`));
  assert.ok(msg.includes("`page_check_corrected: true`"));

  fs.writeFileSync(path.join(out, "page-check.json"), JSON.stringify({ status: "applied", ...res.counts, ...res }));
  it.items[1].ledger_ids = ["L1"];
  fs.writeFileSync(path.join(out, "overview.items.json"), JSON.stringify(it));
  run(renderOverview, runDir);
  let html = fs.readFileSync(path.join(out, "overview.html"), "utf8");
  assert.ok(html.includes("Page check: wrong - The head still tolerates it."), "an uncorrected ledger entry shows the verdict");
  ledger.entries[0].page_check_corrected = true;
  fs.writeFileSync(path.join(out, "ledger.json"), JSON.stringify(ledger));
  assert.strictEqual(run(renderOverview, runDir, ["--check-ledger"]).status, 0, "the flag passes the ledger check");
  run(renderOverview, runDir);
  html = fs.readFileSync(path.join(out, "overview.html"), "utf8");
  assert.ok(!html.includes("Page check: wrong - The head still tolerates it."));
  assert.ok(html.includes("Corrected after the Codex page check found: The head still tolerates it."));
  assert.ok(html.includes("· corrected after the page check"), "the first-screen panel notes it too");
});

test("refs into the diff link to Collie's Review, verified by a unique line", () => {
  const { runDir, out } = fixture();
  const it = items();
  it.items[1].refs = [
    { path: "client.ts", side: "new", lines: "6" },
    { path: "client.ts", side: "old", lines: "2-4" },
    { path: "readers.ts", side: "new", lines: "1" },
  ];
  fs.writeFileSync(path.join(out, "overview.items.json"), JSON.stringify(it));
  run(renderOverview, runDir);
  const html = fs.readFileSync(path.join(out, "overview.html"), "utf8");
  const pr = "pr=example%2Frepo%2342";
  assert.ok(html.includes(`href="#collie-review?${pr}&amp;file=client.ts&amp;line=6&amp;side=new&amp;text=%2F%2F%20head%20line%206"`), "a new-side line opens its hunk with its text");
  assert.ok(html.includes(`href="#collie-review?${pr}&amp;file=client.ts&amp;line=2&amp;side=old&amp;text=%2F%2F%20base%20line%202"`), "an old-side range opens at its first line");
  assert.ok(html.includes(`href="#collie-review?${pr}&amp;file=readers.ts&amp;line=1&amp;side=new&amp;text=export%20const%20readers%20%3D%203%3B"`));
  assert.ok(/<a class="ref" href="#collie-review/.test(html), "a linked ref is an anchor");
});

test("a ref outside the diff stays a label, and a repeated line links without text", () => {
  const { runDir, out } = fixture();
  const repo = path.join(runDir, "repo");
  // readers.ts gains a duplicate line; util.ts never changes, so it is not in the diff.
  const base = readBriefField(runDir, "base_sha");
  fs.writeFileSync(path.join(repo, "util.ts"), "export {};\n");
  fs.writeFileSync(path.join(repo, "readers.ts"), "}\nexport const readers = 3;\n}\n");
  sh(repo, "git", ["add", "."]);
  sh(repo, "git", ["commit", "-qm", "dup"]);
  const head = sh(repo, "git", ["rev-parse", "HEAD"]);
  fs.writeFileSync(path.join(out, "pr.diff"), sh(repo, "git", ["diff", base, head, "--", "client.ts", "readers.ts"]) + "\n");
  const brief = fs.readFileSync(path.join(runDir, "brief.md"), "utf8").replace(/head_sha: \w+/, `head_sha: ${head}`);
  fs.writeFileSync(path.join(runDir, "brief.md"), brief);
  const it = items();
  it.items[1].refs = [{ path: "util.ts", side: "new", lines: "1" }, { path: "readers.ts", side: "new", lines: "1" }];
  fs.writeFileSync(path.join(out, "overview.items.json"), JSON.stringify(it));
  run(renderOverview, runDir);
  const html = fs.readFileSync(path.join(out, "overview.html"), "utf8");
  assert.ok(html.includes('<span class="ref" data-path="util.ts"'), "no patch to open for a file outside the diff");
  assert.ok(html.includes('href="#collie-review?pr=example%2Frepo%2342&amp;file=readers.ts&amp;line=1&amp;side=new"'), "a non-unique line gets no verification text");
});

test("the page check is fail-soft when there is nothing to check", () => {
  const { runDir, out } = fixture();
  fs.writeFileSync(path.join(out, "comments.json"), JSON.stringify(comments()));
  const r = spawnSync("node", [path.join(scripts, "codex-page-check.js"), runDir], { encoding: "utf8" });
  assert.strictEqual(r.status, 0);
  assert.strictEqual(JSON.parse(r.stdout).status, "skipped");
  assert.strictEqual(JSON.parse(fs.readFileSync(path.join(out, "comments.json"), "utf8")).page_check.status, "skipped");
});
