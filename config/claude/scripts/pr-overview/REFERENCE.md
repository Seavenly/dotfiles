# PR page reference

This is the explainer's reference for a pull request page (`page: pr-v2`). Write `out/overview.items.json`; `render-overview.js` turns it into the page in a fixed shell. Lint until clean:

```bash
node ~/.claude/scripts/render-overview.js <run_dir> --lint   # errors and warnings, exit 1 on errors
node ~/.claude/scripts/render-overview.js <run_dir>          # writes out/overview.html to look at
```

Keep your working files (generator scripts, screenshots, drafts) in `<run_dir>/work/`, not in a shared scratch folder: other explainers may be running at the same time.

## The page, top to bottom

The shell fixes the order, so every PR page reads the same way.

1. **First screen:** title, takeaway, the effort line, the structure figure, and the first four items as cards.
2. **Review block.** `render-review.js` fills it from the review. You never write it, and it says "still running" until the review lands.
3. **The full ranked list of items.**
4. **How it's proven.**
5. **Folded:** why this level, the bundled units, open questions, terms.

## `overview.items.json`

Text fields are plain text: `code` and **bold** are the only markup. Figure fields hold inline SVG or HTML.

```json
{
  "version": 1,
  "title": "A heading that states what the PR does",
  "takeaway": "One or two sentences: what changes and what it costs.",
  "effort": {
    "level": "Light | Standard | Deep",
    "deciding": "the dimension and its evidence, in a phrase",
    "dimensions": [
      { "name": "Blast radius",      "risk": "low|medium|high|unknown", "value": "production sign-in path", "evidence": "one line naming the file, resource or behaviour" },
      { "name": "Reversibility",     "risk": "...", "value": "plain revert",        "evidence": "..." },
      { "name": "Architectural fit", "risk": "...", "value": "follows the sibling module", "evidence": "..." },
      { "name": "Safety net",        "risk": "...", "value": "production only",     "evidence": "..." }
    ],
    "note": "optional: why the level differs from what the dimensions alone suggest"
  },
  "structure": { "html": "<div class=\"pair\">...before and after svg...</div>", "caption": "The takeaway, in one sentence.", "refs": [] },
  "items": [
    {
      "id": "a1",
      "title": "A heading that states the point",
      "type": "decision | pattern-introduced | pattern-missed | pattern-followed | behaviour-change | bundled-unit",
      "declared": "declared | undeclared | partly",
      "what": "What changed, in two or three sentences.",
      "why": "Why it matters to someone deciding (optional).",
      "decide": "The choice the reader has to make, with its options (optional).",
      "figure": { "html": "<svg ...>", "caption": "The takeaway, in one sentence." },
      "refs": [ { "path": "src/server/a.ts", "side": "new | old", "lines": "120-137" } ],
      "ledger_ids": ["L3"],
      "already_raised": { "by": "login", "source": "review comment on the PR" }
    }
  ],
  "proof": [ { "behaviour": "the risky behaviour", "evidence": "test-run | assertion-read | none", "detail": "which test or check catches it, or why nothing does", "riskiest": true, "refs": [] } ],
  "absence_checks": [ { "claim": "no flag gates the new export path", "search": "git grep -n -i flag -- src/server", "result": "no matches outside tests" } ],
  "units": [ { "name": "The logging cleanup", "files": ["a.ts"], "serves_purpose": false, "note": "optional" } ],
  "open_questions": ["A question the sources leave open."],
  "terms": [ { "term": "Export job", "definition": "One sentence." } ]
}
```

Optional fields: `effort.note`, `structure.refs`, `proof[].riskiest` (at least one row needs it), an item's `page_check_corrected` (set it to `true` when you correct an item after the page check, so the page notes the correction instead of the warning; the correction pass sets the same field on a ledger entry it corrects in `out/ledger.json`), an item's `why`, `decide`, `figure`, `already_raised` and `ledger_ids`, `proof[].refs`, `units`, `open_questions` and `terms`. Everything else is required.

## The fields' rules

- **Items** are one ranked list, most expensive to get wrong first.
  - `type`: a decision is a choice the PR makes. A pattern item says how the change relates to what the codebase already does, naming the sibling or the pattern. A behaviour change is something a user, caller or operator will see differently.
  - `declared`: judge each item against the PR body. If one item has both a declared part and an undeclared part, mark it `partly` and name the undeclared part in `what`.
  - The first four items are the first-screen cards, so put the ones that change the reader's vote there.
  - Keep it to 8 items or fewer: one item per decision the reader makes, with related changes merged into it (several ledger entries can share one item). The lint warns above 8 and fails above 10. The ledger table and the proof table carry the detail, so an item doesn't have to.
- **`refs`** cite each item where the decision lives, not every line it touches. `side` is `old` for removed code (the base revision) and `new` for the head. The lint checks every path and line range against the checkout, so a ref that doesn't exist fails.
- **`ledger_ids`** link an item to entries in `out/ledger.json`, the behaviour ledger: the promises the removed code made, and whether the head keeps them. When a ledger exists, every entry that is `lost` or `changed` and not fully `declared` has to be covered by some item, or the lint fails. Group related entries into one item where they share a decision, and verify an entry before building on it, since the ledger is one agent's reading. An entry you find wrong still needs an item: say what the ledger got wrong.
- **`already_raised`** is for a point someone already made on the PR, in `prior-review.json`, that you checked and agree with. Leave it out when you disagree, and say so in `what` instead.
- **`proof`** has one entry per risky behaviour on the page. The evidence values:
  - `test-run`: you or CI ran a test that would fail.
  - `assertion-read`: a test asserts it, but nobody ran it here.
  - `none`: nothing would catch it.

  Name the test. Mark the rows on the riskiest changed path `"riskiest": true`. The Safety net rating follows from them: a riskiest row with `none` makes it `high`, and with no `test-run` it can't be `low`. The lint enforces both.
- **`absence_checks`** back up any claim that something is absent, such as "no flag", "no test" or "nothing reads X". Search the checkout first and record what you ran and what it returned. The lint fails on absence wording that no recorded check backs. Absence claims are where these pages have been wrong.
- **`effort`** rates the riskiest changed path, not an average across paths. `value` describes itself ("plain revert", "one-way", "production only"); the bare word Low or High never goes on a chip.
- **First screen:** keep it to about 250 words. The lint warns above that.

## Figures

The structure figure comes first. It is a before and after of how the parts connect, showing what the PR reshapes. When the PR doesn't reshape anything, use a before and after of the behaviour instead.

Add a figure inside an item wherever a picture says it faster than prose, each one from a different angle: checks that moved, failure outcomes, timings, reach. There's no fixed count. Every caption states the takeaway.

Use inline SVG with a `viewBox`, and colour it through these shell classes so light and dark both work:

| Class | Use |
|---|---|
| `pair` (div) with `lab` (p) | before and after side by side, each with a label |
| `fig` and `scroll` (divs) | a wide figure inside an item; `scroll` lets it scroll on a phone |
| `n` (g holding a rect and text) | a box; `text.s` is the subtitle |
| `n new` / `n key` / `n up` / `n old` | new box / the central box / the upstream system / a removed box |
| `n bad` / `n warn` | a box that marks harm / a box that marks a caution |
| `e new` / `e gone` (path) | a new edge / a removed edge, dashed |
| `ar loose` / `ar tight`, with `ah loose` / `ah tight` | an arrow and its head for a loosened (red) or tightened (amber) check |
| `tl`, `tl warn`, `grp`, `grpt` | a label on an edge, and a dashed group box with its label |
| `hd`, `fl`, `ef`, `sm` | column header, row label, effect text, small muted text |
| `bar-b`, `bar-a`, `bar-r`, `lg`, `ax` | bars for before, after and retries; the legend; the axis |

Figures are inert: no script, event handlers, `foreignObject`, iframes or remote resources. The lint rejects them.
