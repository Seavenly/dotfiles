# Collie design system

Collie is a keyboard-first workspace for following agents and doing the work around them. The active terminal, patch, report, or story should get the most space and attention. Keep the chrome still when a connection recovers, a feed refreshes, or an agent changes state.

## Visual hierarchy

- **Workspace**. Canvas separates panes. Panel holds content. Chrome groups navigation and field distinguishes editable text. Use the quieter pane edge for workspace frames and reserve the stronger border for controls and internal dividers.
- **Type**. Use Inter for interface text and the existing monospace face for code, shortcuts, timestamps and identifiers. Use the heading's size and weight to lead. Compact labels and metadata must remain readable on selected and hovered rows.
- **Selection**. Show the current destination with the selected fill and a short accent edge or underline. Preserve selection while focus is in a nearby terminal, dialog, or pane.
- **Search results**. Give hover its own lighter-weight fill. Keep the active keyboard result visible when the pointer passes over another row.
- **Focus**. Outline the exact keyboard target. A pane may show a softer outline when focus enters it. Focus and selection must be independently visible, including under hover and at 125% scale.
- **State**. Color and a word or glyph tell the same story. Reserve urgency colors for requests or failures that need attention. A connected service, an idle pane, and a successfully completed item should each read without a bright fill.
- **Density**. Keep repeated actions compact. At 125% interface scale, check workspaces at 1040×640 and short dialogs at 510×430. Wrap when it preserves a meaningful label or a safe action. Collapse optional detail consistently.

Use 4–6 logical points between adjacent controls, 8–12 for panel insets and related content, and 14–16 for dialog padding. A quiet toolbar control is normally 24–28 points high. A form's main action is 30 points high. Use rounded 4–6 point control corners and 8-point search dialogs. Keep footer metadata at 11–12 points and main content at 13–14 unless the surface has its own reading scale. Treat these as starting dimensions and check fitted layouts around long titles, selected rows, and failure copy.

A Rune proof at `9d893ab` compared Inter and Geist with the same sizes, weights, palette, and monospace slot. The Finder prompt occupied less width in Geist at 125% scale. The long Today title wrapped on the same word, and both typefaces fit the report-linked Review header. Keep Inter for the live interface while evaluating the specimens.

## Interaction and motion

Use `ui::controls` for pane tabs, search controls, list selection, dialog surfaces, switches and status messages. The caller owns the destination, action, key and focus policy. Use `ui::type_scale` for shared labels, section headings, reading text and metadata. Keep specialized terminal, code and document scales independent.

Use the compact `Feedback::text` treatment where a footer must stay one line. Use `Feedback::row` in a list or form and `Feedback::panel` when the entire pane has no content. Keep delayed or unavailable data distinct from a successful empty result. Include the action that can resolve a failure when one is available. Give the entire message a single accessible name.

Keep timings in `ui::motion`. Hover settles in 80 ms and clears in 100 ms. Press tint appears immediately and releases over 120 ms. Filled buttons compress slightly on press. List rows hold their position. Dialog backdrops fade while the panel and focus target land immediately. Workspace content enters from 72% opacity over 120 ms. Old content leaves immediately to avoid overlapping text. Sliding panels settle in 220 ms and exit in 180 ms. A gesture controls travel directly until release.

Reserve movement for deliberate interactions. Refresh, scrolling, keyboard insets and terminal reflow must keep their exact geometry. Reduce Motion skips the workspace entrance, holds activity marks still and disables press scaling. The component proof checks the destination’s opacity, input geometry and keyboard focus with Reduce Motion enabled and disabled.

### Verify transitions in motion

Exercise the real input and poll loop when checking animation. The same frame
can include a focus update, an asynchronous refresh and a user tap. Keep
refreshes immediate. A deliberate drawer entrance still needs to run during
that update. Leave edge peeks under the finger until release.

When Keys opens on either phone display, anchor the editor and Send to the
bottom of the dock. Clip the key row to its own slot on the way out. Check
an interrupted tap, a tall keyboard, a multiline draft and a reduced-motion
pass. The [Android parity matrix](android/PARITY.md) lists the motion proofs.
Running the gallery with `--screens` checks the full trajectories and also
saves intermediate frames for visual comparison.

Keep the dimmer mounted at the same depth when replacing a dialog, such as
switching between Tasks and Commands. Only the dimmer fades. The fields and
focus targets must be ready on the first frame. Let short status messages
fade over 120 ms and clear over 100 ms. Wrap them inside the active pane.
Check the first and last frame with Reduce Motion on.

Use one editor at a time for touch terminal search. Keep the draft tied to
its terminal while search occupies its slot. The desktop uses the existing
footer so opening Find preserves the terminal grid. Provide the full match
position to assistive technology even when the visible counter is compact.

## Actions

Use shared type styles for workspace titles, controls, search fields and metadata. Keep terminal cell metrics independent. The full label and track of a preference switch act as one target. Expose its checked state and keep the label still as the thumb moves.

Use the same pane tabs for Today, Review and Epic. Moving focus among tabs
keeps the current pane selected until activation. Preserve the selection in
the Today drawer. Keep controls at least 44 points high for touch even when
unfolding makes room for several panes.

| Kind | Treatment | Examples |
| --- | --- | --- |
| Main action | Filled, one per pane or dialog when needed | Start review, save a draft, confirm Park |
| Secondary action | Quiet text or small icon with an accessible label and help | Copy, refresh, back, open tools |
| Selection or disclosure | Persistent selected state or visible disclosure glyph | Workspace tab, scope, expand history |
| Destructive action | Quiet until a clear confirmation, then an explicit danger treatment | Close a terminal, delete drafts |
| Feedback | Small, nearby text. Offer Undo when supported | Draft saved, action failed, queue item snoozed |

Keep Return and Escape predictable. The shared chrome, primary, and danger buttons activate with Return when focused. Escape closes the smallest open layer and restores its launcher where appropriate. Use a clear safe action as initial focus before destructive confirmation. Preserve keyboard access, tooltips, and exact source or terminal identity when moving actions into a menu.

When arrow keys browse results while a search field keeps focus, expose the highlighted result and its list to assistive technology. Clear the active result when the query has no matches.

Shortcuts and Settings share a dialog. Give each its own view and keep the shortcut query when switching. Settings groups size and theme above panel hints, the optional terminal prefix, and the local journal. The Theme menu shows the saved choice and previews the built-in palettes. Arrow keys browse, Return applies, and Escape closes one layer at a time. Choosing a theme or closing the menu returns focus to Theme and preserves the shortcut search.

Use the same 44-point Settings targets on phones and wide touch layouts. Keep the explanation of a switch stable so changing it leaves neighboring controls in place. Keep the Shortcuts action in the header above the keyboard. Keep Close visible and let the settings scroll if they need more room.

Use the same quiet ellipsis for terminal, sidebar and inspector menus. Preserve the name and help of each control for keyboard and pointer discovery.

Center confirmation dialogs within the usable display area. Keep their decision controls in view while longer details scroll. The live and passive terminal rectangles stay fixed while the close dialog reads checkout details. Keep Cancel reachable as the dialog grows. For an in-place save, leave the content and focused control readable while a nearby status explains the wait.

Use the available space in the app header for short confirmations. Keep the full meaning in the announcement and tooltip. Longer instructions and errors need room to wrap. Keep both kinds clear of the selected file and its controls when the layout allows.

Show a single relative age on each notification with the precise UTC time in help. Omit a redundant timer note when it only echoes the ready title and clock. Keep custom notes.

Notifications keeps its heading and Close control in place when filtering or dismissing a row. A short list fits its content. Longer histories scroll. History includes dismissed items and Dismiss unread acts on the current unread list from All.

On touch layouts, increase the bell, toast dismissal and notification controls to 44-point targets. In short panes, scroll the filters with the notifications so Close stays visible and each action can scroll fully into view.

## Command and terminals

On touch screens, hide the shell strip while an agent is active. Keep shells available under Spaces in Sessions. On desktop, mark the shell strip when the active agent is outside it. Show the current task and status together in the terminal header. Preserve the active tab, shell ordering, and selection through resizing.

Folding changes the workspace layout while retaining the same composer,
key controls, editing mode and draft. On wide touch displays, label the
Details toggle and keep Usage in the panel header. Fit the foreground
terminal to its pane even before the user starts typing.

On folded Android Command, use one bar. Lead with Sessions and the current
task or shell title. Tapping the title opens Finder. Show the status mark,
state and space on a quieter line, and name them for assistive technology.
Give a published Report a direct action. Keep Details and terminal actions in
fixed positions at the trailing edge. Keep New terminal and Open task report
in terminal actions too. The Sessions drawer holds the workspace tabs.

When questions or approvals are waiting, use the Details target for the
request count across all tasks. Open Activity on the oldest request without
switching terminals. Keep unread updates separate from that count. When
another client owns the grid, show its size and explain that Resize here
changes the shared terminal for all clients. Keep Resize here in terminal
actions when Report occupies that slot.

Crossfade the workspace selection underline in 120 ms. Keep focus, hit targets and terminal rows still. On Android, respect the animator setting at startup and on resume.

On compact windows, put the terminal first and open Sessions and Details as
drawers. Reuse the same sidebar and inspector content in the drawer and on
wide windows. Use desktop spacing for Spaces and Agents inside Sessions on
mobile, including when the pane is docked. Keep the input composer above
the on-screen keyboard and the underlying terminal out of the focus order
while a drawer is open. A separating hinge keeps the active workspace in
one contiguous display area.
The hinge, cutout, and software keyboard keep their window positions as the
interface scales. Keep a full terminal line above the composer on a short
screen. In the narrowest Command header, put the connection control in Details
and keep Sessions, Finder, and notifications reachable. Let the workspace tabs
use their full labels before adding a visual Today count. Keep that count in
the accessible name and help text. When the folded header runs out of room,
put Notifications in Details and keep Sessions, Finder, and Details visible.

Label the empty composer action Enter and use Send when it has text.
Keep the control the same width so typing leaves its position steady.
During Rex recovery, preserve the selected agent and editable text, and
enable delivery when the live terminal route returns. Keep Keys and Send
reachable while browsing the shortcut strip above the folded keyboard.
The folded sheet keeps terminal shortcuts in one horizontally scrollable
row. Put Reorder keys at its end and show movement controls directly above
the row while editing.
Give the folded composer one line and a full-width Expand draft handle.
The handle follows the finger and slides the same draft over the terminal, leaving the terminal
grid size steady. Keys and Send sit at the trailing edge of the bottom
row, with space beside them for a short last line. Keep wider lines and
earlier edits above the controls. Back or the sheet handle returns the
cursor and unsent text to the inline field.

Use at least 44 logical points for compact workspace tabs, drawer controls,
patch and file-picker actions, and terminal keys. Keep the quiet colors and
type of the desktop controls. Fit menus to their pane and let the choices
scroll when the keyboard takes space.

Put the close control in the drawer's header with a full touch target and
an accessible name. Scroll secondary controls before sacrificing Close.
Keep the panel opaque while it slides and fade the scrim independently.
An inward swipe previews the drawer under the finger. Wait until release
to move focus. Respect Reduce Motion. Tapping the dimmed area also closes
the drawer.

Android Back closes an open menu or filter first. It then closes the drawer and restores its launcher, or returns from the Review queue to Command.

Right previews an agent from Sessions while keeping the row focused and its reply unread. Return enters the terminal and closes the drawer.
Use matching disclosure controls for the Spaces and Agents headings. Each
section remembers its expanded or collapsed state independently.
Long-press on touch and right-click with a pointer open the same contextual
actions on a Space, agent task, or terminal tab. Keep actions scoped to the
row that launched the menu, even if another terminal is selected.

Cycle panes from the surface that owns the focused control. Terminal Find and its match buttons belong to the terminal being searched, including the linked agent and independent tuicr panes. A pane shortcut closes an open terminal Actions menu. Keep the Find query available after focus moves.

Use Live and Activate in compact terminal preview headers to leave room for the terminal name. Keep Back to live and Make active as their accessible names.

Center the launcher, Rename, and Park task dialogs in the usable window above the on-screen keyboard. Let the form scroll while keeping the action row reachable.

Keep the repository picker and connection details centered in the usable display area. Scroll the repository results and connection facts so closing the dialog stays within reach.

In Android Server settings, keep key-copy feedback, connection progress, and validation visible below the scrolling form. Let longer errors scroll within that status area.

Use the same search bar for Tasks and Commands. Keep each query and the original destination when switching. If the connection changes while browsing tasks, check the original command context again before allowing any terminal action.

Keep Finder, the command palette, shortcuts, and notifications in the same display area as the active workspace. Search fields and close controls stay in view while the result lists give up space to the keyboard.

In Finder, keep the scope controls and one full result ahead of the count
when a tall keyboard leaves little room. Show **Previous** only for the
exact live task in the user's view history. Changing a filter keeps the
search field focused. Archive uses the same touch target sizes. Move
provider and bulk actions under **Filters** before the first result loses
its action row. At the smallest heights, let the controls scroll with the
results.

On touch layouts, keep tuicr’s navigation keys visible while its composer is open. Paste inserts the draft into the current tuicr editor or prompt. Keep Return directly available as a separate key.

Follow the program's VT cursor settings. Blink only the focused live cursor in the active window. Keep the caret's IME position available during the hidden phase and leave passive terminal previews steady.

In a compact Command inspector, keep the branch visible while Git Find uses the toolbar's space for matches. Arrow keys browse visible files even when the field is empty. Return opens the selected change, and Back restores the search and selected file. Show an expanded approval's actions below the request and keep adjacent requests still under hover and focus.

Place a parked task's countdown beside its name in Activity. Keep the exact deadline in help and the accessible description. Give the current task's note more room while keeping its countdown in the same place. Use a quiet chevron and count to disclose the parked group.

Wait for Rex's catalog before showing an empty workspace. In a terminal-only profile, give the empty terminal one primary action. Open a shell in the only existing space, or create a space when the user needs one. Keep one connection error visible while Rex is offline and preserve cached space positions during recovery.

## Today

Keep decisions visible on narrow touch screens. Put source links and Draft task
under More and restore the exact action on return. Give Undo,
history and FYI the same touch targets as the decisions. When a short pane
cannot fit a whole row above the footer, scroll those controls with the list.

In Today, show the latest inbox update with one control for opening the dated history. On short windows the default split leaves more room for triage and keeps Brief readable. A saved split takes priority, and selecting an item leaves the divider in place.

When a compact window is too short for both panes, give Brief and Triage separate tabs and keep the current reading pane visible. Use the split where both panes fit, including a wide enough landscape window.

Name the inbox separately from today's triage list. While the list is active, show how many additional items are in the inbox. After the list is complete, use one message and keep the remaining inbox count in that message.

Page Up and Page Down follow keyboard focus between Brief and Triage. Arrow keys continue to move between Brief rows and references, or between inbox items in Triage.

When a Brief link regains focus after Review, keep the full link in view as contextual shortcuts appear. If the brief changes, follow the same reference to its new position when it is unique.

Escape folds the selected item’s update history or Recent actions before moving focus back to the terminal. Keep the history launcher focused and leave previous decisions intact.

While focus is on Recent actions, the keyboard hints describe its disclosure or the exact Undo. Restore the triage hints when focus is back on an inbox item. Show Return to edit only when the inbox row or its pane owns Return.

Name the two triage source destinations Source note and Inbox line followed by the line number. When the inbox line opens, reveal the start of its highlighted text. Page Up and Page Down belong to the source while it has keyboard focus. Escape returns to the exact triage control that opened it.

## Review, reports, and comments

From a report-linked patch, the touch Report button and Android Back return to the same page in the workspace where it was open. Keep the loaded page and its reading position.

Keep Find and the return to Terminal or Diff in the report toolbar on narrow
touch layouts. Use a scrollable Page actions view for secondary controls.
Back closes Page actions and returns focus to its launcher. When a short
Review pane shows a report, give the report the space normally used by the PR
header. The header returns with the diff.

In touch Browser Find, keep the page bounds steady while match status
changes. Show the active match and total when the Browser can report them.
In a narrow pane, keep the query and Close together and place the match
controls below, with independent touch targets.
When the report toolbar has room for two actions, keep Page actions and Diff
visible and make Find the first action in the menu.

Keep the exact pull request in the review launch header while instructions or validation scroll. Provider and review depth are mutually exclusive choices, and a separate agent is a setting applied by the main action. A rejected launch preserves the submitted draft, reveals the error, and restores the control that submitted it.

Patch options opens on Go to file and keeps Find in patch directly available. Group occasional actions under More navigation, Copy, Review, and Display. Report-linked working-copy changes also have a Compare group. The groups reuse the same anchored menu, and Search finds actions across every group. Escape returns from a group to its trigger, then from the menu to the patch or toolbar button that opened it.

Keep the file and hunk picker within the active display area. Its scope tabs and Close control stay above the on-screen keyboard while results take the remaining space.

On tight touch layouts, give the current filename priority over progress text. Keep the full path available through the file picker and the control’s accessible name.

Find in patch outlines the matching text and brings it into view in the corresponding split or stacked line. Give the match count and result status a fixed slot so the input stays still while searching. Use quiet scope and match controls alongside the input. Escape clears the outline and leaves the selected line in place.

Make each inline patch marker keyboard reachable. Return opens the focused question, thread, comment, or draft. Keep old and new draft locations distinct. Escape from the draft editor restores visible keyboard focus to the marker or draft list that opened it.

Keep the review editor's source and recipient visible in short windows. Limit the visible code preview to two lines at short heights and leave the full source available to Copy and Paste to agent. Keep validation directly above the actions so a long note cannot hide it. Return inserts a line break in the note and submits a prepared prompt only when the agent terminal has focus.

Keep comment editors above the on-screen keyboard and within one display area on a separating hinge. Anchor a report comment beside its quote when there is room. When the quote is covered or the space is too small, center the editor and include the quote excerpt. On the shortest folds, keep the note field, Save, and Paste to agent visible together. Leave occasional actions in the editor's scrolling area.

Put paste progress and errors above the editor actions. Keep the actions in place while Rex responds and restore the exact Paste control or note field if delivery fails. After Rex confirms a linked Review paste, show the Enter cue in the receiving terminal's header. Shorten the cue in a side pane to keep the recipient and navigation visible. Keep the cue visible through unrelated confirmations while the handoff is pending in that terminal. Sending requires a fresh Return there. Confirm a copied question where the user returns after closing the editor.

A comment opened over a Command report keeps its page and draft in view until Rex acknowledges the paste. Reveal the receiving terminal only while the same visit and report page are current. Leave the report available on its original page.

The file and hunk chooser marks the selected scope and active match independently. The scope tabs let arrows move focus and Return change scope. Keep the path’s ending readable when it truncates and include both paths when announcing a rename.

Give an empty Review scope a short explanation. Show lane headings when they describe available reviews, search counts, or a source error. Keep the active patch available while browsing an empty queue.

Group saved worktree actions under Queue entry. Keep approval and copy quiet. Removal uses an explicit danger action, with Cancel focused in the confirmation.

When the window is too narrow for the queue's usual minimum, leave most of its width to the detail. Keep the saved queue width for the next wider window. Shorten the sort and pull request references while retaining their full descriptions in help. Let the linked agent's name open its switcher. At the tightest split, use the provider name when it identifies one agent and keep the full name on the control and in the list.

The command palette exposes the same Review queue and agent visibility controls as the workspace header. If a pane closes with keyboard focus inside it, move focus to its visibility control and keep the patch position.

In single-pane Review, keep the selected review’s title and pull request number beside the pane tabs while Agent is active. Keep the agent’s own name and actions in its terminal header.

Drafts puts scope and filtering in the header. The footer keeps the exact source, Edit, and conversation close to the selected draft. More groups actions for that draft separately from actions for the review or profile. Copy all includes drafts outside the filter. Confirm bulk deletion against the counted set of visible drafts and focus Keep first. Leave Undo visible after the deletion. When the user needs room for a new draft, keep Delete selected and Back to draft directly available.

In Review discussions, keep the author and source link on the same line when space allows. State how many threads are loaded when only some are available so expanding the list has a clear scope.

Put the agent's recommended choice in the compact question when available. Spell out Questions beside its count when the linked agent's header has enough width. Opening Questions by keyboard focuses its reading viewport. Page Up, Page Down, Home, and End scroll the questions independently of the patch and terminal. Escape closes expanded details first and then returns from the questions pane to its toggle. When the last question clears, return keyboard focus to the patch or report. Keep the patch line and linked terminal selected.

Park keeps validation next to its actions while the form scrolls. If HQ rejects the wait, return focus to the field or action that submitted it and keep the entered values.

## Epic

Keep the driver, requests, review actions, changed files and dependency links
individually tappable in Story. Let details scroll as the targets grow.

Epic uses its progress bar for completed stories and keeps actionable counts beside it. Card states and the dependency legend explain the graph. Keep a visible bottom inset below the progress line when a card title wraps. Story details put pull request evidence and any open question from the Epic driver before file shortcuts. When there are multiple requests, the shortcut names the oldest request it will open and shows the total. Holding a navigation key can continue moving. Toggles and destination opens act once per keypress.

When the window widens and Epic's compact tabs disappear, move focus to the matching docked pane. Keep the selected story and Rex terminal. If the matching pane is hidden, focus the graph.

## Baseline and audit

The baseline is `0583d38`. The board uses crops from actual Rune fixtures and the checked-in report example rendered in Chromium. The example is report content. Capturing the native WebKit surface and its comment placement requires macOS.

| Area | Baseline finding | Acceptance |
| --- | --- | --- |
| Shared focus | Framework blue can appear inside the muted violet pane outline | Separate focus from selection consistently, at normal and 125% scale |
| Command and dialogs | Older blue primaries, field ghost text, and several equal-weight actions | Reuse semantic field and action treatments; make the intended action clear |
| Review | Tight row metadata, repeated chrome around a patch, and duplicate emphasis for retry and main action | Keep the reason readable, leave room for the code, and preserve the exact selected line |
| Report and comments | The report, chrome, and companion editor have distinct ownership | Theme Collie controls consistently; preserve authored page styling, selection and focus return |
| Today | Expanded history occupies space while another row has keyboard focus; feedback actions compete | Keep the next triage action visible and make Undo easy to find |
| Epic | Saturated state colors recur across graph and story details; a dependency resembles a primary action | Give the story and next decision hierarchy, keep dependencies readable and distinct |
| Color | Baseline muted text on selected fill can be 4.02:1 | Aim for at least 4.5:1 for compact text, including combined states |

Astra's independent review recommended preserving Rosé Pine Moon as the starting palette, addressing focus and action hierarchy before introducing new colors, and comparing candidate palettes using identical content. A profile theme should cover Collie's semantic color roles, including patch treatments. Terminal ANSI styles, syntax semantics, and authored report CSS should retain their own meaning. Keep named built-in themes and a clear default.

## Rebuild the mobile board

Place these proof captures in one directory under the following names. Symbolic links are fine. Use the named source revision's `src/theme.rs` for the swatches.

| Board image | Proof capture |
| --- | --- |
| `command.png` | Demo `demo.png` |
| `review-queue.png` | Review `review-queue-keyboard-heading.png` |
| `review-patch.png` | Review `03-review-native-split.png` |
| `today.png` | Today `today-keyboard-focused-item.png` |
| `today-feedback.png` | Today `today-triage-room.png` |
| `epic.png` | Epic `04-epic-pr-detail.png` |
| `park.png` | Review `park-task-link.png` |
| `connection.png` | Terminal menu-overlays `connection-keyboard.png` |
| `report.png` | Chromium 480×660 capture of `examples/pr-overview.html` |

Run `python3 scripts/design-board.py CAPTURES THEME_RS REVISION OUTPUT.html` from the Collie directory. It uses ffmpeg to embed the captures as WebP and checks the Moshi size limit. The crop boxes describe the baseline captures. Update them deliberately when replacing a specimen.

Tap a wide capture to see it at full size, then swipe sideways within the image. With a keyboard, focus the capture, press Return or Space to zoom, and use the arrow keys to pan. Activate the capture again to fit it to the board.

Use `--current` for the current component board, with these capture names.

| Board image | Proof capture |
| --- | --- |
| `terminal-tabs.png` | Command workspace `terminal-tab-selected-hover.png` |
| `palette-hover.png` | Command menu overlays `palette-keyboard-and-pointer.png` |
| `git-find.png` | Git inspector `command-git-search-125.png` |
| `approval.png` | Command approvals `command-compact-requests-125.png` |
| `empty-command.png` | Terminal first space `command-empty-125.png` |
| `patch-options.png` | Review at laptop scale `review-laptop-125-options-keyboard.png` |
| `find-match.png` | Review drafts `review-find-unicode-split-125.png` |
| `patch-picker.png` | Review linked report routes `report-patch-linked-files-narrow.png` |
| `empty-queue.png` | Review Comment on unchanged context proof `context-empty-queue.png` |
| `linked-patch.png` | Review linked report routes `patch-theme-moon.png` |
| `ask.png` | Review linked report routes `review-ask-narrow-125.png` |
| `ask-error.png` | Review linked report routes `review-long-ask-error-125.png` |
| `paste-wait.png` | Review with the paste transport gate `review-paste-pending-125.png` |
| `paste-ready.png` | Review linked report routes `review-paste-ready-125.png` |
| `side-handoff.png` | Review side companion `review-agent-handoff-beside-125.png` |
| `agent-questions.png` | Review questions pane `questions-keyboard-focus.png` |
| `agent-switcher.png` | Review companion switch `review-agent-switcher-laptop-125.png` |
| `review-threads.png` | Review overview `review-overview-laptop-125.png` |
| `drafts.png` | Review drafts `review-drafts-filter-laptop-125.png` |
| `draft-actions.png` | Review drafts `review-drafts-actions-laptop-125.png` |
| `entry-removal.png` | Saved Review entry actions `agent-review-removal.png` |
| `triage.png` | Today `today-keyboard-focused-item.png` |
| `latest-update.png` | Today `today-update-preview-125.png` |
| `recent-actions.png` | Today `today-recent-actions.png` |
| `inbox-source.png` | Today `today-source-line-125.png` |
| `saving.png` | Today with inbox writes `today-inbox-saving.png` |
| `today-complete.png` | Today with later inbox arrivals `today-finished-inbox-backlog-125.png` |
| `epic.png` | Epic `epic-laptop-request-125.png` |
| `close.png` | Git inspector `command-close-assessment-125.png` |
| `shortcuts.png` | Interface size fixture `shortcuts-interface-125.png` |
| `shortcuts-settings.png` | Interface size fixture `shortcuts-settings-narrow-125.png` |
| `shortcuts-theme.png` | Interface size fixture `shortcuts-theme-125.png` |
| `notifications.png` | Timed notification routes `notification-center-compact-125.png` |
| `park-error.png` | PR wait fixture `park-error-125.png` |

On Linux or macOS, generate the current board directly from a Collie executable built from the same revision. With Rex, tuicr, tuicr-reviews, and ffmpeg on your path, run the following from the Collie directory.

```sh
python3 scripts/design-board.py --current --capture-with COLLIE_BIN \
  CAPTURES src/theme.rs REVISION OUTPUT.html
```

This runs the named proofs in disposable sessions, each with its own home folder, and saves the selected PNGs in `CAPTURES`. A proof that fails a later check still contributes the captures it took; the board stops only when a capture is missing. When ffmpeg has no WebP encoder, as Homebrew's lacks, the board embeds 64-colour PNGs instead, which keep interface text sharp within the size limit.

## Compare the built-in themes

Open **Theme** in Shortcuts Settings or search for **Interface theme** in the command palette. Both show the surface, accent, and focus colors for each built-in theme. Collie saves the choice in its Command profile and keeps the working context.

Rex Dark and Moshi Dark adapt their respective apps' dark appearances to Collie's color roles. Kanagawa Wave uses upstream Wave's ink surfaces, ivory text, and blue accents. [Rex reference](https://www.superlogical.com/videos/agents-at-work/wide.webp) · [Moshi reference](https://getmoshi.app/features/chat-view.webp) · [Kanagawa palette](https://github.com/rebelot/kanagawa.nvim/blob/master/lua/kanagawa/colors.lua)

Run the Review fixture with `COLLIE_TEST_LARGE_QUEUE=only COLLIE_TEST_INTERFACE_THEME=live` to produce `theme-*.png` for each built-in palette. It also checks scrolling to rows outside the initial viewport, returning to the default theme, and reopening the profile. Run `python3 scripts/design-board.py --compare-themes CAPTURES src/theme.rs REVISION OUTPUT.html` for a phone-readable comparison. The board keeps the data, viewport, and selected row constant. The default board compares Moon, Graphite, Warm Charcoal, and Paper. Pass `--theme rex --theme moshi --theme kanagawa` for those dark palettes or `--theme midnight --theme ember --theme porcelain` for the navy, plum and cool white palettes.

Each row in `src/theme.rs` supplies one color per theme in enum order. Keep the theme list, keys, names, light or dark setting, command search terms and design board in sync. Check the palette tests and `scripts/test-terminal-exit.py` with both `--palette` and `--ui-scale` when adding a theme. The former switches a live session with default and program-defined colors. The latter walks the chooser at 125% zoom.

Add the `patch-theme-*.png` captures from the Review fixture with `COLLIE_TEST_REPORT_REVIEW_LINKS=1 COLLIE_TEST_PATCH_THEME_CAPTURE=1` to show the same report-linked change in each theme. The patch keeps a narrow focus edge so the edit colors can stay soft. Syntax, line numbers, and inline changes remain readable together. Paper exercises dark text on light surfaces in both the patch and its embedded terminal. Test program-defined backgrounds separately with the terminal palette fixture.

Add the short-laptop approvals as `command-theme-*.png` to compare the agent inspector too. For each palette use `command-compact-requests-125.png` with that theme in the disposable `command-preview` profile. Crop the focused approval card with the same insets in every image.

## Compare component changes

Run `python3 scripts/design-board.py --compare-polish CAPTURES src/theme.rs REVISION OUTPUT.html` with the capture pairs below. Use the same fixtures and viewports for each pair. The open Finder anchors at a different height between revisions, so its crop coordinates differ.

| Files in the captures directory | Proof capture |
| --- | --- |
| `finder.png`, `finder-before.png` | Command workspace `command-finder.png` |
| `patch.png`, `patch-before.png` | Review `review-current-file-hidden-rail-125.png` |
| `triage.png`, `triage-before.png` | Today `today-keyboard-focused-item.png` |
| `epic.png`, `epic-before.png` | Epic `04-epic-pr-detail.png` |
| `drafts.png`, `drafts-before.png` | Review draft library `review-draft-library-laptop.png` |

## Check native control renders

Run from the Collie directory with Python 3 and a built desktop client. The gallery is a standalone HTML file that can be opened offline. Its screenshots come from Rune's CPU renderer and use the same controls as the app. The proof checks for clipping before publishing each specimen.

```sh
python3 scripts/component-gallery.py COLLIE_BIN gallery.html --screens --record baseline
python3 scripts/component-gallery.py COLLIE_BIN comparison.html --screens --baseline baseline
```

The first command records a new baseline directory. Review it before using it for regression checks. The second writes the comparison and exits with status 1 for changed, added or removed frames. Select a change, then toggle between Current, Baseline and Difference. Black areas in Difference indicate matching pixels. Comparisons are exact PNG and metadata checks, so keep the operating system, fonts and renderer consistent. Store reviewed baselines with your build artifacts.

Omit both baseline flags to browse the current build. Omit `--screens` on both runs for just the shared controls, shown in all ten themes with desktop and touch targets at 100% and 125% interface size. The optional scenes include drawer gestures, folding, keyboard and cutout fixtures. Empty regions in these simulations represent space reserved by the device. Use a physical device to judge real-time motion and keyboard behavior.

On a phone, select a group and use **Prev** and **Next** to move between
captures. **1:1** opens the current image at its original size. Pan within
the preview, then choose **Fit** or press Escape. With the preview focused
at original size the arrow keys scroll the image. Outside it, Left and
Right cycle the group.

Run `python3 scripts/test-component-gallery.py CHROMIUM gallery.html`
on a locally generated gallery. Supply the path to a Chromium executable.
This checks touch targets, fit and original sizing, focus return, keyboard
navigation and overflow on both sides of the 540-pixel breakpoint.

Add shared controls in `src/proof/gallery.rs` with stable keys and visibility checks. To cover additional device states, select repeatable demo captures in the script's `SCREENS` table.
