# Handoff: Review's native diff: more context, one continuous scroll, the report in place

A check to finish first, then three pieces of work on Collie's native diff (Review → a PR or local review → the
patch). Build each in its own worktree and branch off `feat/collie`, one at a
time, in order. Leave each for local review in tuicr. Don't push or open
pull requests.

## Where the diff is today

- The patch for a PR comes from HQ as one unified diff:
  `Review.diff` in `scripts/hq_review.py` runs `gh pr diff <n> --repo <repo>`
  (Git's three lines of context, 8 MiB cap). The app parses it into files
  (`collie::review_diff::FileDiff`, lines of `Kind` Context, Added, Removed,
  Hunk, Note).
- Local diffs (working copy, staged, branch, committed files) come from
  `read_patch` in `scripts/hq_git.py`, which already takes a `context` of
  0 to 80 lines (`--unified`). The app asks through `Action::LocalDiff { context,
  .. }` (`src/review.rs`), and Patch options has a whole-patch toggle for it,
  `PatchContext` (`src/review_ui/local.rs`: Git default, 12 or 40 lines).
- The diff view is `view` in `src/review_ui/diff.rs`. It shows the selected
  file only (`ReviewState::file()` in `src/review_ui.rs`, `select_file`,
  `reveal_file`): its rows are a virtual list (`virtual_rows` under the `SCROLL`
  and `DIFF_ROWS` keys) built from `ReviewState::patch_rows(file)`, one row per
  line or split-layout pair. `line_row` draws a row; `line_content` draws its
  text, with a `Fit` of Wrap, Clip (split layout) or Scroll (stacked without
  wrapping: the rows take `scroll_width` and the diff scrolls both ways).
- Per-file state hangs off the selected file: viewed marks, line drafts and
  their previews, review threads (`thread_marks`), local comments, agent
  questions, search (`r.finder`), hunk and file navigation (J/K, N/P), the
  highlighted line (`r.highlight`), `visible_rows`, and the file rail
  (`diff_files`, `sizing::file_rail_*`).

## 0. First: finish checking the inspector redesign

Command's right inspector was just made quieter: one muted label style (red only
on "Waiting on you"), no title block, a flat surface without cards or coloured
bars, compact question options with the actions shown only on hover or focus
(Rune's `hover_group` and `group_opacity`), and one footer line (`N closed ·
Report · N PR · Details`, with Link PR in the PR view). The left sidebar's agent
rows also lost their age. Code: `src/command_ui/inspector.rs` and
`inspector/{attention,standing,recent}.rs`, `src/ui/question_details.rs`,
`src/command_ui/pulls.rs` (`footer_link`), `src/command_ui/task_row.rs`.

`test-review.py` passes (bar the known tuicr cwd assert). `test-hq-sessions.py`,
which holds most Command proofs, had not run for a while; it now gets through 68
proofs. Finish it:

- Its next failure: `claude resumed under Rex's different provider
  configuration` (`record["config"] == env[config_key]` in
  `scripts/test-hq-sessions.py`). Likely the same Rex drift as the fixes already
  made there (Rex now starts shells through `login`, and macOS reports temporary
  folders under `/private`); check before assuming.
- Keep going until the suite passes. Where a proof expected the old layout
  (`inspector-active-title`, `agent-phase`, the `terminal-link-pr` button in
  Activity, `task-age/...` in sidebar rows, headings without ages), change the
  proof to the new layout rather than the layout back.
- A failure that predates the redesign: in the `command-polish` profile at 125%
  (1040×640), the sidebar is narrower than `FULL_SIDEBAR_MIN` and draws its
  compact form, which has no `sidebar-options` button, so
  `tap_sidebar_option(rt, "group-agents")` after `command-populated-125.png`
  fails. It fails on the commit before the redesign too. Find why the sidebar is
  compact there (or whether the proof's expectation is stale) and fix it.
- Look at the screenshots the proofs write (`artifacts/command-polish/`,
  `artifacts/task-standing/` and others): spacing between sections, the footer
  line's alignment with the headings (`.ml(-4.0)` on `inspector-footer`), and the
  revealed actions covering the age in a request's header.
- Run `test-provider-pair.py`, `test-epic.py` and `test-reports.py` too; they
  tap request buttons and the report link.

Commit the fixes on `feat/collie` like the rest; no worktree needed for this one.

## 1. Expand the unchanged lines around a change

Goal: between two hunks, and above the first and below the last, a row offers
more context, as GitHub does: 20 lines up, 20 lines down, or the whole gap.
Expanding is per gap and per file, and lasts while the patch is open.

Recommended approach, agreed with the owner: work from a local copy of the
PR's latest commits rather than GitHub's diff.

- HQ fetches the PR's head into a local clone of its repository
  (`git fetch origin pull/<n>/head:<ref>`, or into a bare cache), and makes the
  PR's diff with `git diff <merge-base>...<head>` through the same code path as
  local diffs, so `context` already works. Find the clone through HQ's
  repository index (`scripts/hq_repos.py`) or `review.json`'s repositories;
  when there's no clone, keep `gh pr diff` and offer no expansion.
- For a gap, HQ returns the file's lines at the head commit (`git show
  <head>:<path>`, or the base side for removed-only gaps), bounded; the app
  splices them in as context rows. A coarser first step is a per-file
  `--unified=N` re-read, but a per-gap request expands one gap without moving
  the others.
- Keep everything read-only: fetches into a ref or bare cache, never the
  user's working tree or branches. Bound sizes and time as `read_command` does.
- Line numbers, drafts, threads and highlights key on old/new line numbers;
  check they still land on the right lines after rows are spliced in.

Rough size: a day. HQ fetch and diff source, a gap row in `line_row`, the
expand state, and proofs.

## 2. Scroll through every file in one view

Goal: the diff is one scrolling list of every file, each under its own file
header row (path, +/−, Viewed), instead of one selected file at a time. The
file rail follows the file at the top of the viewport, and choosing a file in
the rail scrolls to it.

- A local copy of the branch doesn't help here: Review already has every
  file's lines. The work is in the app.
- One virtual list across files: rows are (file, row) with a header row per
  file. `patch_rows` and the row keys (`diff_key`) need a file component.
- "The current file" becomes the file under the top of the viewport (from
  `on_visible_rows`), which drives the file rail's selection, Viewed, the
  toolbar's path, and per-file actions. Choosing a file scrolls to its header.
- Revisit everything keyed to the selected file: drafts, threads, local
  comments, questions, search matches (they span files now), J/K hunks and N/P
  files (scroll to them), highlight, reading position bookmarks
  (`reading_position.rs`), unviewed-only filtering, and split layout.
- Keep virtualization: a PR can have thousands of files (a proof uses 1,200).

Rough size: a few days. Land it as a branch of its own for review.

## 3. Swap the diff for the task report, in place

Goal: the review agent's task report (the HTML overview its agent published)
shows in the diff's place inside Review, and one key flips between the two,
so the overview, the diff and the agent chat are a key apart without adding a
panel. Build it after 1 and 2: it changes the same pane.

- Today the report opens in Command, not Review: `back_to_task_report` and
  `agent_report` in `src/review_ui.rs` find it (the report Review came from,
  or the review agent's published one) and hand it to `local_html`
  (`show_linked_report`), which draws it in a native web view
  (`src/local_html.rs`, `native/local_html.m`). Command-[ and Ctrl-A then v
  open it; from it, Ctrl-A then r returns to the PR.
- Make the diff pane hold either the diff or the report, with Command-[ (or a
  new key) flipping them in place, and the report's code links switching back
  to the diff at their line. The web view is a native overlay positioned from
  a laid-out rect, so it must follow the pane's rect and hide while the diff
  shows.
- Keyboard-first: the owner means to remove the header's Report button once
  the keys are in. Keep the Ctrl-A hint, the focus layers
  (`src/command_ui/layers.rs`) and Shortcuts listing the keys.

## Build, check and test

From `tools/collie`:

```sh
export ZIG="$PWD/.deps/zig-0.17.0/zig"
rustup run 1.99.1 cargo fmt --package collie
rustup run 1.99.1 cargo clippy --locked --package collie --all-targets -- -D warnings
rustup run 1.99.1 cargo test --locked --package collie
rustup run 1.99.1 cargo build --locked --package collie
python3 scripts/test-review.py target/debug/collie artifacts/review
```

- `test-review.py` runs the Review proofs (`src/review_ui/proof.rs`) and
  writes screenshots; look at them, they are the visual check. Add proofs for
  new behaviour there, and fixture data (long lines, many hunks, gaps) in the
  script's fake `gh`.
- Known failures that aren't yours: `test-review.py`'s last assertion compares
  a fake tuicr's `/private/var/...` working directory with `/var/...` on macOS
  (`same_dir` in `test-hq-sessions.py` shows the fix); `test-terminal-exit.py
  --exit` is flaky.
- The proofs draw with a CPU renderer: avoid rotations other than quarter turns
  (it refuses them), and note element paths escape `/` as `%2F`.
- `scripts/test-hq-*.py`-style Python tests cover HQ; add one for the new diff
  source and gap reads.

## Conventions

- Commit with clear messages that say what changed and why; no co-author or
  agent trailers. Update `README.md` (the Review section) for what users see.
- The repository is public: no employer, team, colleague, ticket or private
  repository names in code, tests, fixtures, docs or commits. Use `owner/repo`
  and `sample/...` style fixtures.
- Write in plain words: a hyphen, never an em dash.
