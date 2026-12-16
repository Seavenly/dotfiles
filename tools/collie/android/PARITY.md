# Desktop and Android parity

The reference desktop is macOS. Linux runs the shared Rune views and headless
proofs, but lacks the embedded browser. Compare **what the user can finish**
on the same Rex and HQ connection. An unavailable server, a missing provider,
and a platform limitation each need a different explanation.

## Workflow matrix

| Workflow | Desktop | Android | Gap or constraint |
| --- | --- | --- | --- |
| Connect and resume | Launch against a Rex socket or SSH forward with optional HQ | Configure SSH and HQ under Settings → Servers. Keystore protects the saved identity. | Setup differs by host. Test a failed reconnect and two saved endpoints for isolation of drafts, pins, reports and selection. |
| Manage servers | Settings → Servers or the connection indicator. Local sockets and SSH aliases. | Details, then the server icon. The phone reuses its SSH key and pins each host fingerprint. | Verify the same task name on two servers, disconnect one, restart and check the other terminal, pins and alert destinations. |
| Move between workspaces | Workspace tabs, shortcuts and side panes | Sessions drawer holds Command, Today, Review and Epic. Wide windows restore panes. | Switching workspaces is one level deeper when folded. Check rotation while a drawer is open. |
| Find a task or action | Finder and command palette. Command-Shift-P on Mac. | Tap the Command title for Finder, then Commands. Ctrl-Shift-Space with a keyboard. | Check hardware shortcuts with the terminal and embedded page focused. Both can consume keys. |
| Organize sessions and agents | Right-click rows or terminal tabs to rename, pin or manage waits where supported | Hold the same rows or tabs for the same actions | Long press is less discoverable. Keep common actions visible in menus and verify labels with TalkBack. |
| Check account limits | Usage beside connection status on wide windows, Agent usage in Commands at all widths | Details → Usage on the cover or inner display | Without HQ, Usage explains what is missing and opens Servers. Keep account quotas distinct from network traffic in Settings. |
| Monitor several terminals | Dock panels, split or pin a preview, then change focus | Terminal actions exposes layout controls. Swipe to read pinned output. | Simultaneous panes depend on usable width. A shared Rex grid has one size owner. **Resize here** affects other viewers. |
| Type and send | Direct terminal input, shortcuts and clipboard | Direct typing or a per-terminal draft. The same sheet expands over the grid on either display. Keys offers reorderable shortcuts. | A soft keyboard covers part of the app and offers a subset of hardware chords. Test predictive composition, editing mid-line and reconnect before retrying a send. |
| Search terminal output | Find uses the terminal footer. Return goes to an older match and Shift-Return to a newer one. | Find temporarily replaces the draft. Up goes to older matches and Down to newer ones. | Check user input, the visible highlight, and draft restoration after rotating or using Back. |
| Read and copy output | Mouse selection, wheel, context menu and Find output | Use Terminal actions or hold for Select text. Flick to scroll and pinch for text size. Both clients offer Copy terminal screen without dragging. | Edge gestures compete with system Back. Check left and right edges while selecting text and while a terminal app owns scrolling. |
| Share input with an agent | Attach file from the terminal menu or paste a supported image | Attach file through the Android picker. Attach image requires HQ. | Android offers Copy link address for terminal file links. A remote file path cannot open as a local phone file. Use a published report for portable pages. |
| Search notifications | Press / in Notifications, then Return to focus the first match | Tap the magnifier, type, then tap a result or action | History includes dismissed items. Test a short keyboard viewport, Back and disabled bulk dismissal. |
| Answer requests and review waits | Inspector Activity, notifications and task navigation | Details or the request count opens Activity. Optional phone alerts deep-link to tasks. | Test a request on a different task and a stale notification. Acting on a request must preserve its owner. Background alerts depend on permission and the listening service. |
| Review code | Queue, changed files, patch search, comments, Git panel and companion terminal | Review drawer, filename picker, selection handles and Comment. Details holds Git. | Patch and agent can occupy separate views. Check Back from a report-linked patch and the destination before sending a draft. |
| Manage task resources | Task links and local pages in Details | Tap a title or use the visible Copy and Remove actions. Confirm removal on touch. | Local HTML paths on another machine need a published report for phone viewing. |
| Read reports | Embedded browser, outline, page search and drafts on macOS | Report opens the Android WebView. Page actions holds secondary controls on narrow screens. | Linux has no embedded viewer. Native text selection, authentication, Back and deep links require host tests. |
| Plan the day | Today sidebar, triage, notes and linked terminals | Today drawer and direct Terminal at 360 points. Triage Undo restores selection and keyboard focus. | Requires HQ. Check that the selected date and unsaved text survive workspace and posture changes. |
| Navigate projects | Epic index, stories, graph and linked review | Epics drawer and focused story or graph | Requires HQ. Check touch panning and return to the same story from Review. |
| Tune the interface | Settings, theme, scale and shortcut preferences | Shared settings plus Android system motion preference | Large text, cutouts, hinges, screen readers and reduced motion need native checks. |
| Record a meeting | macOS recorder command with microphone permission and the local recorder installed | No meeting recorder | Platform-specific capability. The Android terminal scroll trace is a separate diagnostic. |
| Update the client | Desktop installation workflow | Check for updates in Settings → About Collie or Commands, then choose Download, tap the APK in Downloads and confirm in Android | Separate installers and trust checks. Verify retention of settings when upgrading. |

## Verification boundary

Run the motion and layout checks below together with live terminal resize,
shared viewports, IME, search, interface zoom, account usage and send recovery.
This uses a desktop build, a local Rex executable, a temporary profile and
disposable sessions. It saves captures under the output directory.

```sh
python3 scripts/test-foldable.py target/debug/collie artifacts/foldable
```

To isolate a failure, run one mode with demo data and a temporary profile.
Set one mode at a time with `COLLIE_DEMO=1` and pass `--proof <output-directory>`.
See [desktop verification](../README.md#compatibility-and-verification) for setup.

| Mode | Regression covered |
| --- | --- |
| `COLLIE_DRAWER_MOTION_PROOF=1` | First and repeated taps on either drawer after visiting each workspace, including focus changes in the same frame and reduced motion |
| `COLLIE_COMPOSER_MOTION_PROOF=1` | Keys reveal, dismissal and reversal without editor or Send overshoot, keyboard overlap, draft loss or extra terminal resizing on either display |
| `COLLIE_STATUS_MOTION_PROOF=1` | Transient status messages, scrollable warnings and transitions between Finder and Commands. Check stable focus, drawer clearance, narrow screens, hinges and reduced motion. |
| `COLLIE_DRAWER_MENU_PROOF=1` | Direction of travel, drag cancellation, close controls, desktop density and pointer versus touch menus |
| `COLLIE_FOLDED_TERMINAL_PROOF=1` | Reduced motion, edge peek, workspace access, interrupted gestures, key order, shortcut names, keyboard clearance and live Japanese composition while folding |
| `COLLIE_RESPONSIVE_PROOF=1` | Compact, wide and keyboard-constrained layouts, including narrow controls |

These checks run the shared views with simulated input. They cannot establish
Android gesture arbitration, IME timing, native page behavior, accessibility or
background delivery. Use the [foldable checklist](README.md#checks-on-the-foldable)
for those checks. Repeat the drawer and draft gestures with animations disabled.
A drag should still track the finger and stop immediately on release. Cancel
each gesture once and confirm that the previously focused task and draft remain.

### Integration checks

Run from the Collie directory with a built client, a local Rex executable and
the usual [fixture prerequisites](../README.md#compatibility-and-verification).
The Rex tests launch disposable servers. Replace `target/debug/collie` with your
build path. The host checks need Kotlin and a JVM. The JNI check uses cached
Rust dependencies and runs without Android or a connected device.

| Fixture | What it verifies |
| --- | --- |
| `python3 scripts/test-multi-server.py target/debug/collie artifacts/servers` | Two hosts share task IDs. Finder and Archive must find the task on the named host and show both server names after clearing the search. |
| `python3 scripts/test-catalog-recovery.py target/debug/collie artifacts/recovery all` | Run all connection recovery scenarios with separate profiles and captures. Include preview loss on a narrow screen with the keyboard open. |
| `python3 scripts/test-terminal-exit.py target/debug/collie --unfold` | Restore a 59 × 29 terminal without an owner. Record every live PTY resize and compare the sequence of column changes with usable cells before typing, on the inner display, with the keyboard open and back on the cover. |
| `python3 scripts/test-terminal-exit.py target/debug/collie --pan` | Shared-grid ownership, panning, cursor tracking, Resize here and focus changes |
| `python3 scripts/test-terminal-exit.py target/debug/collie --search` | Find with the real scrollback, match visibility after resize, arrow direction, drafts and Back |
| `python3 scripts/test-usage.py target/debug/collie artifacts/usage` | Simulated account limits served through HQ and rendered from folded Details, docked Details and Commands |
| `python3 scripts/test-terminal-exit.py target/debug/collie --menu` | Desktop and touch clipboard actions, Unicode, exact selected text, terminal ownership, Cancel and Back |
| `python3 scripts/test-terminal-exit.py target/debug/collie --ime` | Real PTY input, Shift and Ctrl keys, draft focus, composition, subprocess restart and isolation between endpoints |
| `python3 scripts/test-terminal-exit.py target/debug/collie --touch-flick` | Vertical flicks in a full-screen terminal program |
| `python3 scripts/test-terminal-exit.py target/debug/collie --touch-history-flick` | Coasting in both directions in terminal history |
| `python3 scripts/test-catalog-recovery.py target/debug/collie artifacts/receipts composer-ack` | Held and lost acknowledgements, duplicate-send prevention, retained drafts and retry after relaunch |
| `COLLIE_FOLDED_COMPOSER_RECEIPTS_PROOF=1 python3 scripts/test-catalog-recovery.py target/debug/collie artifacts/folded composer-ack` | The same receipt and restart checks with the Android sheet, including a narrow hinge pane at 125% scale |
| `python3 scripts/test-catalog-recovery.py target/debug/collie artifacts/catalog reconnect-catalog` | Cached entries remain visible during reconnect and become selectable when metadata returns |
| `python3 scripts/test-catalog-recovery.py target/debug/collie artifacts/empty reconnect-empty` | A confirmed empty catalog replaces stale rows |
| `python3 scripts/test-rex-launch.py --android-preflight` | On Linux with OpenSSH and Rex, check server identity, socket and HQ credentials against disposable local services |
| `scripts/check-android.sh` | Run the complete local Android suite before release, including updates, signing, WebView and push. |
| `scripts/test-android-host.sh` | Two JVM objects use the real JNI bridge. A late stop, preference callback or detach from the former Activity cannot hide or change the replacement. |
| `scripts/test-android-update.sh` | Raw and compressed transfer verification, cancellation during a stalled request and disposal of a prepared file |
| `python3 scripts/test-android-feed.py` | Manifest and both APK paths over loopback, manual downloads, and protection against publishing with visual drift |
| `scripts/test-android-alert-delivery.sh` | Queued alerts, replacement of old completion cards and rejection of stale delivery callbacks |

The shared checks reproduced an input focus loss in the simulated wide
phone layout. They now verify that a Japanese preedit survives the posture
change, commits once at the original caret and keeps Return mapped to a
newline in an expanded editor. The JVM check reproduced a late stop from
the former Activity hiding its replacement. The check now confirms that
only the installed Activity can change visibility or reduced motion.

### Physical-device checks

For a device pass, open an idle session, unfold without typing and confirm
that an interactive terminal program reaches both edges of the new grid.
Check Details → Usage with the keyboard hidden and while typing. Then fold
and unfold mid-composition and while reordering keys.
Confirm that Return still inserts a line break in an expanded draft. Switch
apps before releasing a drawer and verify the previous task remains selected.
With TalkBack enabled, try Copy terminal screen without dragging. Confirm that
the clipboard contains the current grid, including any part wider than the
phone, and excludes history outside it. Check a stale alert after changing
servers, a denied notification permission and an interrupted attachment picker.
