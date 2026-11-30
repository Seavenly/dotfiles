---
description: Replay the review-flow regression set through today's /review-flow, score every run against its expected outcome and page expectation, and compare with an earlier eval. Args - --label name (required), optional --depth full|quick|both, --only 12,34, --no-controls, --against <eval dir>, --batch N (default 4).
---

Run a review-flow eval: `$ARGUMENTS`. `review-flow-eval.js` does the mechanics: it parses the private case file, replays each case, persists results, times each stage and records metrics. You drive each run through `/review-flow` exactly as `commands/review-flow.md` steps 1 to 3 describe, spawn the adjudicators, and report the result. A run is never posted.

```bash
E=~/.claude/scripts/review-flow-eval.js
```

## 1. Start

`node $E start --label <label> [--depth ...] [--only ...] [--no-controls]`

It prints `{ evalDir, dotfiles_commit, runs }`. Tell the user how many runs that is, and the rough cost: about 0.6-0.9M tokens per full run and 0.3M per quick run. Then continue.

## 2. Run each case, in batches of `--batch` (default 4)

For each run key, follow `commands/review-flow.md` steps 1 to 3 with these substitutions. Never run step 4 (posting).

1. **Prep:** `node $E prep <evalDir> <key>`. It runs the replay prep, applies the case's setup from the case file (for example, restoring an old description), and prints `{ runDir, page, depth, launchArgs, ... }`.
2. **Page work:** spawn it where `review-flow.md` says: for page v2, the behaviour-ledger agent right after prep (when `ledger` is true), then the explainer with the step 3.6 prompt. Bracket each one with `node $E mark <evalDir> <key> ledger-start` / `ledger-end` and `explainer-start` / `explainer-end`, and note each one's token count from its completion notification.
3. **Launch:** first `node $E mark <evalDir> <key> workflow-start`, then the saved workflow `review-flow-run` with `launchArgs`.
4. **When the workflow notifies:** run `node $E persist <evalDir> <key> <the notification's output-file>`. This replaces `review-flow.md`'s steps 3.1-3.2. Then run Codex (3.3), `render-review.js` (3.4) and, for page v2, `render-overview.js`, as written.
5. **Once the review and the explainer are both done:** for page v2, run the page check (`review-flow.md` step 3.7) when `pageCheck` is true, then `render-review.js` and `render-overview.js <runDir>` again. Then run `node $E mark <evalDir> <key> page-done` and `node $E record <evalDir> <key> --explainer-tokens <n> [--ledger-tokens <n>]`.

Start the next run when a slot frees, so that at most `--batch` workflows run at once. Keep the user posted with one line per finished run: the key, the verdict, the counts and the time to the page.

## 3. Adjudicate

When every run is recorded, spawn general-purpose agents in the background, each taking at most 4 runs. Give each one:
- the brief `~/.dotfiles/config/claude/review-flow-eval-adjudicate.md`;
- the eval dir and its run keys;
- the case file `~/.local/share/dotfiles-private/review-flow-evals.md`.

Don't tell them which runs you expect to pass. Before you accept a result, spot-check at least one verdict per agent against the checkout yourself.

## 4. Summarise and clean up

1. `node $E summary <evalDir> [--against <earlier evalDir>] --write-results`. It writes `summary.md`, flags regressions against the comparison eval, and adds one result entry per run to the case file's Results section.
2. `node $E cleanup <evalDir>`. It deletes only the replay run dirs that this eval created and recorded.
3. Report the summary table and the regressions to the user. Then report what changed against the comparison eval, and the total tokens.

Eval dirs live under `~/.local/share/dotfiles-private/review-flow-eval-runs/`. Use the most recent one as `--against` unless the user names another.
