#!/usr/bin/env node
// codex-page-check.js - cross-model check of the PR overview's own claims.
//
//   node codex-page-check.js <run_dir> [--timeout-sec N] [--model M] [--effort E]
//
// The overview is the reviewer's main reading surface, and the review's
// verifiers never see it. This runs `codex exec` (read-only, against the
// pinned checkout) over the explainer's items, its recorded absence checks and
// the behaviour ledger, and asks for:
//   - a verdict on every page item: supported, misleading, unsupported or wrong;
//   - a verdict on every absence check;
//   - which page item covers each of the review's decisions (the review block's links);
//   - up to three page items that describe a wrong outcome no critical or
//     important review finding covers (page_raised: local, never drafted);
//   - corrections to ledger entries it finds wrong.
//
// Writes out/page-check.json and adds page_raised[] and page_check to
// comments.json; render-review.js and render-overview.js show both. When
// anything needs correcting (an item that isn't supported, an absence check
// that isn't confirmed, a ledger correction), it also writes
// out/page-corrections.md, the message the conversation sends to the
// explainer as is; stdout's `corrections` counts its entries. Fail-soft:
// every failure path records a status and exits 0. Audit trail: out/codex-page/.

const fs = require("node:fs");
const path = require("node:path");
const { spawnSync } = require("node:child_process");
const { resolveCodexModel } = require("./codex-model");
const { readReviewDefaults } = require("./review-flow-prep");

const MAX_RAISED = 3;
const ITEM_VERDICTS = ["supported", "misleading", "unsupported", "wrong"];

function main() {
  const argv = process.argv.slice(2);
  const runDir = argv.find((x) => !x.startsWith("--"));
  if (!runDir) {
    console.error("usage: codex-page-check.js <run_dir> [--timeout-sec N] [--model M] [--effort E]");
    process.exit(2);
  }
  const opt = (name, dflt) => {
    const i = argv.indexOf(`--${name}`);
    return i >= 0 && argv[i + 1] ? argv[i + 1] : dflt;
  };
  const requestedModel = opt("model", "latest-sol");
  let model = requestedModel;
  let effort = opt("effort", defaultEffort());
  let modelSource = null;
  const timeoutSec = Number(opt("timeout-sec", 900));

  const outDir = path.join(runDir, "out");
  const cxDir = path.join(outDir, "codex-page");
  fs.mkdirSync(cxDir, { recursive: true });
  const commentsPath = path.join(outDir, "comments.json");
  const checkPath = path.join(outDir, "page-check.json");
  const comments = readJson(commentsPath);
  const items = readJson(path.join(outDir, "overview.items.json"));
  const ledger = readJson(path.join(outDir, "ledger.json"));

  const correctionsPath = path.join(outDir, "page-corrections.md");
  const finish = (status, extra = {}, result = null) => {
    const summary = { status, model, requested_model: requestedModel, model_source: modelSource, effort, ...extra };
    fs.writeFileSync(checkPath, JSON.stringify({ ...summary, ...(result || {}) }, null, 2));
    fs.rmSync(correctionsPath, { force: true });
    if (result && result.corrections.length) fs.writeFileSync(correctionsPath, correctionsMessage(result.corrections, runDir));
    if (comments) {
      comments.page_check = summary;
      comments.page_raised = result ? result.page_raised : comments.page_raised || [];
      fs.writeFileSync(commentsPath, JSON.stringify(comments, null, 2));
    }
    process.stdout.write(JSON.stringify(summary) + "\n");
    process.exit(0);
  };

  if (!items || !Array.isArray(items.items)) return finish("skipped", { reason: "no valid out/overview.items.json" });
  if (!comments) return finish("skipped", { reason: "no out/comments.json" });

  const probe = spawnSync("codex", ["login", "status"], { encoding: "utf8", timeout: 20000 });
  if (probe.error) return finish("skipped", { reason: `codex not runnable: ${probe.error.code || probe.error.message}` });
  if (probe.status !== 0) return finish("skipped", { reason: "codex not logged in (run `codex login`)" });
  const resolved = resolveCodexModel(requestedModel, effort);
  if (!resolved.model) return finish("skipped", { reason: `model resolution unavailable: ${resolved.reason}` });
  ({ model, effort, source: modelSource } = resolved);

  const snapshot = readJson(path.join(outDir, "snapshot.json"));
  const repoDir = path.join(runDir, "repo");
  const haveCheckout = Boolean(snapshot && snapshot.checkout_sha && snapshot.checkout_sha === snapshot.head_sha && fs.existsSync(repoDir));
  const cwd = haveCheckout ? repoDir : runDir;

  const schemaPath = path.join(cxDir, "schema.json");
  const promptPath = path.join(cxDir, "prompt.md");
  const verdictPath = path.join(cxDir, "verdict.json");
  fs.rmSync(verdictPath, { force: true });
  fs.writeFileSync(schemaPath, JSON.stringify(SCHEMA, null, 2));
  fs.writeFileSync(promptPath, buildPrompt({ runDir, outDir, items, ledger, comments, haveCheckout, repoDir }));

  const started = Date.now();
  const res = spawnSync(
    "codex",
    ["exec", "-m", model, "-c", `model_reasoning_effort="${effort}"`, "-c", "project_doc_max_bytes=0", "-s", "read-only", "-C", cwd,
      "--skip-git-repo-check", "--ephemeral", "--color", "never", "--output-schema", schemaPath, "-o", verdictPath, "-"],
    { input: fs.readFileSync(promptPath, "utf8"), encoding: "utf8", timeout: timeoutSec * 1000, maxBuffer: 64 * 1024 * 1024 }
  );
  const durationSec = Math.round((Date.now() - started) / 1000);
  fs.writeFileSync(path.join(cxDir, "exec.log"), `${res.stdout || ""}\n--- stderr ---\n${res.stderr || ""}`);
  if (res.error && res.error.code === "ETIMEDOUT") return finish("failed", { reason: `timed out after ${timeoutSec}s`, duration_s: durationSec });
  if (res.status !== 0) return finish("failed", { reason: `codex exited ${res.status}; see out/codex-page/exec.log`, duration_s: durationSec });
  const verdict = readJson(verdictPath);
  if (!verdict || !Array.isArray(verdict.items)) return finish("failed", { reason: "no valid verdict JSON; see out/codex-page/exec.log", duration_s: durationSec });

  const result = applyVerdict(verdict, { items, ledger, comments });
  return finish("applied", { duration_s: durationSec, ...result.counts }, result);
}

function defaultEffort() {
  try {
    return readReviewDefaults(path.join(__dirname, "..", "defaults.yaml")).codex_effort || "high";
  } catch {
    return "high";
  }
}

function readJson(p) {
  try { return JSON.parse(fs.readFileSync(p, "utf8")); } catch { return null; }
}

// Keep only verdicts that name real ids, so a hallucinated id never reaches the page.
function applyVerdict(verdict, { items, ledger, comments }) {
  const itemIds = new Set(items.items.map((it) => it.id));
  const ledgerIds = new Set(((ledger && ledger.entries) || []).map((e) => e.id));
  const decisions = comments.decisions || [];
  const out = { items: [], absence: [], decision_links: [], ledger: [], page_raised: [] };
  const seen = new Set();
  for (const v of verdict.items || []) {
    if (!itemIds.has(v.id) || seen.has(v.id) || !ITEM_VERDICTS.includes(v.verdict)) continue;
    seen.add(v.id);
    out.items.push({ id: v.id, verdict: v.verdict, reason: v.reason, evidence: v.evidence });
  }
  out.absence = (verdict.absence || []).filter((a) => Number.isInteger(a.index) && a.index >= 0 && a.index < (items.absence_checks || []).length);
  const linked = new Set();
  for (const l of verdict.decision_links || []) {
    if (!Number.isInteger(l.decision) || l.decision < 0 || l.decision >= decisions.length || linked.has(l.decision)) continue;
    linked.add(l.decision);
    out.decision_links.push({ decision: l.decision, item_id: l.item_id && itemIds.has(l.item_id) ? l.item_id : null });
  }
  out.ledger = (verdict.ledger || []).filter((x) => ledgerIds.has(x.id));
  out.page_raised = (verdict.page_raised || [])
    .filter((r) => itemIds.has(r.item_id) && ["critical", "important"].includes(r.tier))
    .slice(0, MAX_RAISED)
    .map((r, i) => ({ id: `pg${i + 1}`, item_id: r.item_id, tier: r.tier, path: r.path, line: r.line, body: r.body, evidence: r.evidence, lens: "page" }));
  const checks = items.absence_checks || [];
  const entries = new Map(((ledger && ledger.entries) || []).map((e) => [e.id, e]));
  out.corrections = [
    ...out.items.filter((v) => v.verdict !== "supported").map((v) => ({ kind: "item", id: v.id, verdict: v.verdict, reason: v.reason, evidence: v.evidence })),
    ...out.absence.filter((a) => a.verdict !== "confirmed").map((a) => ({ kind: "absence", index: a.index, claim: checks[a.index].claim, verdict: a.verdict, reason: a.reason })),
    ...out.ledger.map((x) => ({ kind: "ledger", id: x.id, guarantee: entries.get(x.id).guarantee, status: entries.get(x.id).status, verdict: x.verdict, reason: x.reason })),
  ];
  const by = (k) => out.items.filter((x) => x.verdict === k).length;
  out.counts = {
    checked: out.items.length,
    unchecked: items.items.length - out.items.length,
    misleading: by("misleading"),
    unsupported: by("unsupported"),
    wrong: by("wrong"),
    absence_wrong: out.absence.filter((a) => a.verdict !== "confirmed").length,
    ledger_corrections: out.ledger.length,
    raised: out.page_raised.length,
    corrections: out.corrections.length,
  };
  return out;
}

// The message for the explainer's correction pass, one entry per verdict.
function correctionsMessage(corrections, runDir) {
  const line = (c) => {
    if (c.kind === "item") return `- item ${c.id} (${c.verdict}): ${c.reason}${c.evidence ? ` Evidence: ${c.evidence}` : ""}`;
    if (c.kind === "absence") return `- absence check ${c.index}, "${c.claim}" (${c.verdict}): ${c.reason}`;
    return `- ledger ${c.id}, "${c.guarantee}" (marked ${c.status}; ${c.verdict}): ${c.reason}`;
  };
  return `Page-check correction pass for the overview in ${runDir}. Codex checked the page against the code and found these:

${corrections.map(line).join("\n")}

Check each one against the code (git -C repo show <sha>:<path>; read only, never run the PR's code or tests). For each that holds:
- an item: correct it in out/overview.items.json, then set \`page_check_corrected: true\` on it. Correct an absence check the same way, and mark the item that carries the claim.
- a ledger entry: correct its status, consequence and trigger in out/ledger.json, then set \`page_check_corrected: true\` on the entry. A status that becomes lost or changed needs an item that covers it.

Where you find Codex wrong, leave the claim and say why. Then run \`node ~/.claude/scripts/render-overview.js ${runDir} --check-ledger\` (when a ledger exists) and \`node ~/.claude/scripts/render-overview.js ${runDir}\` until both pass. Keep scratch files under ${path.join(runDir, "work")}. Reply with one line per entry: corrected, or kept and why.
`;
}

const SCHEMA = {
  type: "object",
  additionalProperties: false,
  required: ["items", "absence", "decision_links", "ledger", "page_raised"],
  properties: {
    items: {
      type: "array",
      items: {
        type: "object", additionalProperties: false, required: ["id", "verdict", "reason", "evidence"],
        properties: { id: { type: "string" }, verdict: { type: "string", enum: ITEM_VERDICTS }, reason: { type: "string" }, evidence: { type: "string" } },
      },
    },
    absence: {
      type: "array",
      items: {
        type: "object", additionalProperties: false, required: ["index", "verdict", "reason"],
        properties: { index: { type: "integer" }, verdict: { type: "string", enum: ["confirmed", "misleading", "wrong"] }, reason: { type: "string" } },
      },
    },
    decision_links: {
      type: "array",
      items: {
        type: "object", additionalProperties: false, required: ["decision", "item_id"],
        properties: { decision: { type: "integer" }, item_id: { type: ["string", "null"] } },
      },
    },
    ledger: {
      type: "array",
      items: {
        type: "object", additionalProperties: false, required: ["id", "verdict", "reason"],
        properties: { id: { type: "string" }, verdict: { type: "string", enum: ["wrong", "overstated", "understated"] }, reason: { type: "string" } },
      },
    },
    page_raised: {
      type: "array",
      items: {
        type: "object", additionalProperties: false, required: ["item_id", "tier", "path", "line", "body", "evidence"],
        properties: {
          item_id: { type: "string" }, tier: { type: "string", enum: ["critical", "important"] },
          path: { type: ["string", "null"] }, line: { type: ["integer", "null"] }, body: { type: "string" }, evidence: { type: "string" },
        },
      },
    },
  },
};

// An independent read: it gets the page, the inputs and the vocabulary, not
// the explainer's or the reviewers' prompts.
function buildPrompt({ runDir, outDir, items, ledger, comments, haveCheckout, repoDir }) {
  const severe = [...(comments.inline || []), ...(comments.general || [])]
    .filter((f) => ["critical", "important"].includes(f.tier) && !f.pre_existing)
    .map((f) => ({ id: f.id, tier: f.tier, path: f.path || null, line: f.line || null, body: f.body }));
  const raisedByCodex = (comments.codex_raised || []).map((f) => ({ id: f.id, tier: f.tier, path: f.path, body: f.body }));
  const page = {
    title: items.title, takeaway: items.takeaway, effort: items.effort,
    items: items.items.map(({ figure, ...rest }) => ({ ...rest, figure_caption: figure ? figure.caption : null })),
    proof: items.proof, absence_checks: (items.absence_checks || []).map((a, index) => ({ index, ...a })),
  };
  return `You are checking an HTML overview page that a senior engineer will use, on its own, to decide whether to merge a pull request. Another model wrote it. Your job is to find what on it is false, misleading or unsupported, by reading the code. Be adversarial, and work from evidence.

Inputs:
- The PR description: ${path.join(outDir, "pr-body.md")}
- The diff: ${path.join(outDir, "pr.diff")}
- ${haveCheckout ? `The checkout at the PR head (your working directory): ${repoDir}. The base revision is available with \`git show <base_sha>:<path>\`; see ${path.join(runDir, "brief.md")} for base_sha.` : "No checkout; work from the diff."}
${ledger ? `- The behaviour ledger the page was built from: ${path.join(outDir, "ledger.json")}` : ""}

The page (its items, proof table and recorded absence checks):
${JSON.stringify(page, null, 2)}

The review's critical and important findings, which appear on the page's review block:
${JSON.stringify(severe, null, 2)}

Codex-raised findings the review didn't verify:
${JSON.stringify(raisedByCodex, null, 2)}

The review's decisions, by index:
${JSON.stringify((comments.decisions || []).map((d, i) => ({ decision: i, text: d })), null, 2)}

Return:
1. items: one verdict for EVERY page item id.
   - supported: you checked its central claims against the code and they hold.
   - misleading: true in a narrow sense, but a reader would come away believing something false that would change their merge decision or what they ask the author. For example, "no flag picks old or new code" on a path a config switch can turn off. An imprecise detail that wouldn't change either is supported.
   - unsupported: you couldn't establish it from the code or the inputs.
   - wrong: a central claim is false. A claim that contradicts one of the review's critical or important findings above, or one of your own page_raised outcomes, is wrong unless you find that finding itself false; name the finding in the reason. A claim repeated from the PR description counts the same as any other.

   Give a one-sentence reason and the file:line evidence.
2. absence: for every recorded absence check, by index, search for the absent thing yourself. Is the claim confirmed, misleading or wrong?
3. decision_links: for each review decision index, the page item that covers the same choice, or null.
4. ledger: only the ledger entries you find wrong, overstated or understated, each with a reason. Leave out entries that hold.
5. page_raised: at most ${MAX_RAISED} page items that describe a wrong outcome (an error, a wrong result, a security or data problem that a user, caller or operator would hit) that none of the review's critical or important findings covers, where you have confirmed the outcome in the code. Give a tier (critical or important), the path and line where it happens, a body a PR author could act on, and your evidence. An empty list is the normal result.
`;
}

if (require.main === module) main();
module.exports = { applyVerdict, correctionsMessage, SCHEMA };
