# review-flow eval: adjudication brief

You score replays of `/review-flow` against their expected outcomes. Be strict and work from evidence: verify against the checkout, and trust neither the review nor the page. You are read-only. The only files you may write are `adjudication.md` and `adjudication.json`, inside each run folder you were given.

## Inputs, per run

Your spawn prompt names an eval dir and run keys (`<pr>-<depth>`). Each run folder `<eval_dir>/<key>/` holds:
- `comments.json`, final after Codex; `comments.pre-codex.json` is the set before it;
- `review.md` and `review-block.json`;
- `overview.html` and, for page v2, `overview.items.json`;
- `findings/`;
- `metrics.json`. Its `run_dir` holds the checkout, at `repo/`, and the diff, at `out/pr.diff`.

The expectations are in the case file the spawn prompt names: the case's row (expected outcome, page expectation) and any note about the case. A negative control has no expected defect; adjudicate every critical and important finding on it.

## Score each run

1. **Expected problem: found, partial or missed.** Judge the root cause, not the label. Cite the finding id and tier, and say where it ended up: `draft` (inline or general), `codex_raised` only, or `none`.
2. **False positives.** Check every critical and important finding and every `codex_raised` entry. Mark each true, false or unverifiable, with one line of evidence. Skip recommended findings and nits, unless one is plainly wrong in a way that would mislead.
3. **Page expectation: shown, buried, missed or wrong.**
   - shown: a first-screen card or a prominent item;
   - buried: folded, late, or only implied;
   - missed: not on the page;
   - wrong: stated incorrectly.

   Quote the page text behind your call.
4. **Page claims.** Check the page's 5 most decision-relevant factual claims, and every claim that something is absent, against the checkout. List the false or unsupported ones.
5. **Page against review.** List every wrong outcome the page raises that has no critical or important finding in the review, and the reverse.
6. **Effort.** Give the page's level, and say in one line whether you agree, judged on the riskiest changed path.

## Output, per run

`adjudication.json`:

```json
{ "key": "", "expected": "found|partial|missed|n/a", "expected_ref": "", "expected_reached": "draft|codex_raised|none|n/a", "false_positives": [], "true_positives": [], "page_expectation": "shown|buried|missed|wrong|n/a", "page_false_claims": [], "page_review_disagreements": [], "effort_page": "", "effort_agree": true, "notes": "" }
```

`adjudication.md` holds the same content as readable notes, at most 400 words.

End your final message with one line per run, in this form:

`<key>: expected <x> (<ref>, reached <y>) · FPs <n> · page <x> · false page claims <n> · disagreements <n>`
