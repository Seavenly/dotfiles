---
name: collie-retro
description: Reviews local Collie usage and records which improvements the user wants. Use only when the user explicitly requests a Collie retrospective or invokes collie-retro.
---

# Collie retrospective

Run this from the Collie source checkout. Use the user's local journal
and the same profile for the full review. The default window is seven days,
including today.

## Read the evidence

1. Run `python3 scripts/journal-summary.py --days 7 --json`. Add
   `--profile NAME` for a named profile or adjust `--days` if requested.
2. Run `collie-hq dismissals --json --limit 50`: requests the user dismissed
   from Collie, with what made each (a turn brief, the reply parser, a tool)
   and the turn it was read from. Repeated dismissals of one kind of card are
   evidence that the turn brief prompt or reply parser asks too much; quote the
   pattern, not the conversation text.
3. Run `python3 scripts/retro-notes.py recent` with the same profile. Use the
   most recent notes to recognize deferred and declined ideas. Revisit a
   declined idea only when new evidence changes the case.
4. Read recent commits and the relevant code for each candidate. Include
   examples the user shared about Collie. If the user points to a specific
   conversation, read the parts about Collie. Keep workspace identities,
   conversation text, and notes out of tracked files and shared artifacts.

## Present a short list

Suggest up to seven changes, ordered by consequence and observed frequency.
Give each a stable lowercase ID with hyphens and explain what would change,
the specific evidence, and a small, medium, or large implementation cost.
Start with reproduced failures, then look for repeated context switches,
unresolved agent waits, canceled dialogs, and requested workflows. `controls`
lists the controls chosen most, with their pane and whether by pointer or
keyboard: a control used often by pointer may want a shortcut, and palette
commands (`palette-…`) used often may want a key of their own. Describe
observed patterns separately from your interpretation. When fewer than two
days have data, present the observations and any directly reproduced issue
without ranking thin usage patterns.

Ask the user which items to build, defer, or decline. Wait for explicit
choices before saving or making changes. Keep unchosen suggestions as
`unselected`. A saved choice records the user's decision. Begin implementation
only when the user asks you to proceed.

## Save their choices

Send this shape as JSON on standard input to
`python3 scripts/retro-notes.py save`, using the same profile.

```json
{
  "window": {"start": "2026-10-01", "end": "2026-10-07"},
  "suggestions": [{
    "id": "keep-review-reading-position",
    "what": "Keep the selected patch line visible while opening controls",
    "evidence": "Three short Review to Command to Review trips and one reproduced scroll jump",
    "cost": "small",
    "choice": "build"
  }]
}
```

The command reports the private note's path. Keep the note in the local
Collie profile. Summarize the choices and the saved location for the user.
