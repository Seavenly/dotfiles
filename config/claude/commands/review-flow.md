---
description: Review a GitHub PR with a dynamic workflow — parallel reviewers across lenses → critic → adversarial verify → Codex cross-model check → rendered review.md + HTML overview, optional pending draft. Args — PR number (required), optional --repo owner/name, --urgency hotfix|fast|standard, --depth quick|full (quick = one derived reviewer audited by Codex, criticals and importants only), --max-comments N, --prepare-draft, --lenses security,correctness,design,tests,observability, --no-codex, --page v2|legacy (v2, the default: a fixed-shape page with the review block; legacy: the free-form page), --no-ledger (v2 without the removed-behaviour ledger), --no-page-check (v2 without Codex checking the page), --focus "text", --since-last-review (re-review only the commits since your last submitted review), --at-base SHA --at-head SHA (replay frozen revisions; never posted).
---

Review PR `$ARGUMENTS`. Scripts do the mechanics; you run them in order, relay what they report, and talk to the user. If `$ARGUMENTS` is empty or `help`, explain the flags, the three urgency tiers (urgency only decides what the draft carries: hotfix = criticals, fast = + importants, standard = all; the local report always shows everything) and the two depths (full, the default: five lens reviewers, critic, verifier, Codex; quick, for a small low-risk PR: one reviewer reporting criticals and importants, Codex as its only audit, postable only when Codex applied) and stop.

## 1. Prepare

```bash
node ~/.claude/scripts/review-flow-prep.js $ARGUMENTS
```
It pins the reviewed snapshot, clones that exact commit, fetches the stated intent and prior review threads, reads the repo rules from the base revision (never the PR's own copies), CI annotations on the head and a changed-file census, writes the brief, and prints `{ runDir, launchArgs, codex, page, ledger, pageCheck, prepareDraft, confirm, warnings }`. It also writes `out/removed-candidates.json`, the promises the removed code may have made. With `--at-base`/`--at-head` it replays frozen revisions for the manual regression set (`~/.dotfiles/config/claude/review-flow-evals.md`); a replay can never be posted. With `--since-last-review` it reviews only the changes since your last submitted review (`out/delta.diff`; the full `out/pr.diff` stays context and the anchor set) and falls back to a full review, with a warning, when there is no such review or the branch was force-pushed past it; a delta re-review is postable.
- Exit 3: the PR isn't open. Confirm with the user, then re-run with `--allow-closed`. Exit 4: `gh` failed (if unauthenticated, tell the user to run `gh auth login`). Exit 5: nothing new since your last review; relay stderr and stop.
- Show `confirm` and every warning on one or two lines, then continue. Don't wait for a reply.
- Unless urgency is hotfix, start the page work now, in the background, then launch. With `page` v2 (the default) and `ledger` true, spawn the `behaviour-ledger` agent now (Agent tool, `subagent_type: behaviour-ledger`; give it the run dir) and, when it finishes, the explainer as step 3.6 describes; with `ledger` false, spawn the explainer now. Both run at every depth. With `page` legacy, only depth quick spawns it here (step 3.5's inputs minus `orientation.md` and `comments.json`); depth full spawns it at step 3.5.

## 2. Launch and wait

Confirm auto permission mode is on (ask the user to `Shift+Tab` if not); pre-allowlisting `gh`, `git` and `node` avoids prompts mid-run. Run the saved workflow `/review-flow-run` with `launchArgs` as its args; never regenerate the script. Tell the user it launched (typically 5–15 minutes), then **wait for the completion notification**. Don't poll, narrate, probe `comments.json`, or review the PR yourself in parallel.

It returns `{ commentsPath, orientationMd, counts, postCritic, postVerify, verify, cluster, lensesRun, rawFindings }`. `verify: null` means the verifier died and the critic's set is unverified; say so.

Depth quick returns the same keys plus `depth`, `escalate` and `comments` (the set in `comments.json` shape). `postCritic` is the quick reviewer's posture; `postVerify` and `verify` are null by design, since there is no Claude verifier. `comments: null` means the reviewer died; offer a re-run.

## 3. Persist, cross-check, render

1. Depth quick: write `comments` verbatim to `commentsPath` first. `comments.json` must exist and parse (trust the file over any flag). If it doesn't, the critic died; offer a re-run.
2. Write each `rawFindings` entry (findings, decisions, coverage) to `<outDir>/findings/<lens>.json`, and `orientationMd` (if any) to `<outDir>/orientation.md`. Lenses in `lensesFailed` get no file; the report shows them as not run.
3. Unless `codex` is false: `node ~/.claude/scripts/codex-cross-check.js <runDir>` (foreground, a few minutes, fail-soft). Relay its one-line result.
4. `node ~/.claude/scripts/render-review.js <runDir>`. If it errors, log stderr to `out/render-error.log`, write a minimal `review.md` from `comments.json`, and treat the run as having **no draft**.
5. Page legacy only: unless urgency is hotfix or depth is quick (already spawned), spawn the `explainer` agent in the background (Agent tool, `subagent_type: explainer`) for the HTML overview. Give it:
   - the PR: number, title, URL, head SHA;
   - sources: `<runDir>/out/pr-body.md`, `<runDir>/brief.md`, `<runDir>/out/pr.diff`, the checkout (`launchArgs.repoDir`) if any, `<runDir>/out/orientation.md` if written, and `<runDir>/out/comments.json` (its `decisions[]` and `posture`; line-level findings live in `review.md`, so it raises one only where it changes the design picture);
   - the purpose: the user is about to judge this PR with little or no prior context in the area, and needs the higher-level picture and the design and architecture choices to align on, not a line-by-line review;
   - output: `<runDir>/out/overview.html`.

   Handle the render output below while it runs; wait for it before the wrap-up. If it fails, say so; `review.md` stands on its own.
6. Page v2. The explainer is spawned at step 1, after the ledger when it runs (Agent tool, `subagent_type: explainer`, in the background). If the ledger agent fails, spawn the explainer without it and say so. Give it:
   - `page: pr-v2`; the PR: number, title, URL, head SHA; the run dir `<runDir>`; output `<runDir>/out/overview.items.json`;
   - sources: `<runDir>/out/pr-body.md`, `<runDir>/brief.md`, `<runDir>/out/pr.diff`, the checkout (`launchArgs.repoDir`) if any, `<runDir>/out/ledger.json` when the ledger ran (the page must cover every promise it finds lost or changed without being declared), and `launchArgs.priorReviewPath` if set (earlier comments and reviews, for its "already raised" tags). It gets neither `comments.json` nor `orientation.md`: it reads the code independently, and the review reaches the page through the review block;
   - the purpose: the user reviews this PR from this page alone, with little or no prior context in the area, and needs the higher-level picture, the design and architecture choices to align on, and the behaviour changes, not a line-by-line review.

   After step 4, and again when the explainer finishes, run `node ~/.claude/scripts/render-overview.js <runDir>`. It rebuilds the whole page from the explainer's items and the review block that `render-review.js` writes, so the order in which they finish doesn't matter. Its stdout JSON gives `items_ok`, `effort` and `errors`. Wait for the explainer before the wrap-up. If `items_ok` is false once it has finished, the page holds the review block alone; say so and relay `errors`.
7. Page check. When `pageCheck` is true and the explainer's items passed (`items_ok`), run `node ~/.claude/scripts/codex-page-check.js <runDir>` (foreground, a few minutes, fail-soft) once the review and the explainer are both done, then `render-review.js` and `render-overview.js` again. Relay its one-line result. It marks page items Codex finds wrong, misleading or unsupported, links the review's decisions to page items, and adds `page_raised[]` to `comments.json`: outcomes from the page that no critical or important finding covers, local and never drafted, like `codex_raised`. Put each one in front of the user with the wrap-up. When its stdout `corrections` is above 0, send `out/page-corrections.md` as is to the explainer (SendMessage to the same agent). It lists every item that isn't supported (an item that contradicts the review's own critical or important findings counts as wrong), every absence check that isn't confirmed and every ledger correction. The explainer checks each one against the code, corrects the items and ledger entries that hold, marks each with `page_check_corrected: true` and re-lints; then run `render-review.js` and `render-overview.js` once more. Don't re-run the page check: the page keeps its verdicts, and shows a corrected entry's as a correction note.
8. Collie. Each time `render-overview.js` runs after the explainer has finished (including the re-renders in step 7 and any later correction), run `node ~/.claude/scripts/review-flow-publish.js <runDir>` right after it. It links this terminal's Collie task to the PR, which the page's code references need to open the change in Collie's Review diff, and attaches `out/overview.html` to the task report, replacing the previous page while keeping its link, so the open report refreshes in place. It skips replay runs and terminals outside Collie, and is fail-soft. Its stdout JSON gives `status` (published, skipped or failed) and, when published, `url` and `linked_pr` (null with a `link_error` when linking failed; the page still publishes, but its code links can't open the diff).

Read the render's stdout JSON:
- `draft_blocked` — no draft exists. Show each hit and its `fix`. For a contested critical/important, put Claude's claim and Codex's rebuttal in front of the user (open the cited file if that settles it in a minute, and say what you'd pick); the user decides and you record `"resolution": "restore" | "strike"` on that `contested[]` entry.
- `draft_total: 0` — nothing to post at this urgency; say so.
- `coverage_gaps`: lenses not run or partial, unreviewable files, missing repo rules. Relay them; they stay out of the draft.

**Every correction goes through `comments.json` plus a re-render; never edit rendered files.** When the set changes, re-derive `posture`, `posture_rationale` and `cluster` in the same edit. Correction notes go in a finding's `evidence`, never its `body` (the author reads `body`). To shape what gets posted without changing findings, set `"draft": false` on a finding or change the brief's urgency, then re-render. With page v2, run `render-overview.js` after every `render-review.js`, so the page's review block always matches `review.md`; the explainer's items are not regenerated, so if the finding set changes materially, tell the user the page's items predate the change and regenerate them only on request. With page legacy, the overview is not re-rendered: if the finding set changes materially after it was written, tell the user it predates the change, and regenerate it only on request.

`comments.json`: `{ urgency, posture, posture_rationale, cluster, decisions[], inline[], general[], cross_check?, contested[]?, codex_raised[]? }`; a finding is `{ id, path, line, side, tier, lens, body, evidence, confidence, pre_existing, draft? }`.

## 4. Post (only when asked, or `prepareDraft`)

Unpublished artifacts are free to rebuild; a posted comment can only be corrected by a public retraction. If you doubt the set, show the user first. Before posting, read each critical and important against the changes the stated intent declares; any that argues against a declared change rather than showing a wrong outcome is reason for doubt (a scope finding asks where a change belongs, not whether it is right, so it isn't). Put those in front of the user before posting, not in front of the author after.

```bash
node ~/.claude/scripts/review-flow-post.js <runDir>      # add --dry-run to check the gates only
```
It refuses replay runs (exit 7), then re-checks, at post time: a draft exists, the head hasn't moved (exit 4: tell the user and offer a fresh run; never post stale findings), no pending review of theirs already exists (exit 5: never delete it to repost, which resurrects comments they struck; ask whether they'll submit or discard it, or want the new comments listed to add by hand), and every anchor lands in the diff (unanchorable comments are folded into the body). A quick set whose Codex cross-check did not apply is refused (exit 8): it is one agent's unaudited word; offer a cross-check re-run or a full review. It posts PENDING with `commit_id` pinned to the reviewed SHA and prints the URL. Never rebuild the payload by hand.

## 5. Wrap up

```
✓ review-flow complete
  PR:        #<num> — <title>  @ <sha:10>  ·  re-review since <delta.sinceSha:10>   (the re-review part only with launchArgs.delta)
  verdict:   <the render's `posture` (add "raised from <posture_stated>" when `posture_raised`)>  ·  urgency: <urgency>  ·  depth: <depth>
  effort:    <the explainer's effort line after `effort:`, verbatim>   (omit if the overview failed or was skipped)
  escalate:  consider a full review: <escalate>   (quick only, when set or effort is Deep)
  verify:    struck <n>, down-tiered <n>, strengthened <n>   (or ⚠ verifier failed, or Codex audit only (quick))
  codex:     kept <n>, strengthened <n>, down-tiered <n>, contested <n>, raised <n> · <s>s   (or ⚠ skipped/failed: <reason>, or off)
  page:      <page check: wrong <n>, misleading <n>, unsupported <n>, raised <n> · <s>s, or ⚠ skipped/failed: <reason>>   (page v2 with the page check only)
  markdown:  <runDir>/out/review.md
  overview:  file://<runDir>/out/overview.html
  collie:    <the publish `url`, or ⚠ failed: <reason>>   (omit when publishing was skipped)
  draft:     <url | not posted | ⚠ blocked: <reason>>
  findings:  <total> local, <in draft> in draft  (critical X, important Y, recommended Z, nit W)
  coverage:  <coverage_gaps joined, or complete>
```
`overview:` must be a full `file://` URL; omit the line if the overview failed or was skipped. Depth quick: when effort is Deep, the `escalate:` line also carries `effort Deep - <dimension>: <evidence>` (alone when `escalate` is null), and list each `codex_raised` finding (tier, location, one line) under the block, since nothing else looked for what the single reviewer missed. Repeat any prep warnings (for example "no checkout"). Stay available for follow-ups; the user can run `/retro` afterwards.
