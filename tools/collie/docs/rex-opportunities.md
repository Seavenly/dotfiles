# What Collie can use from Rex

17 December 2026 • Desktop and Android

**Remote web previews were the first priority.** When an agent starts a development server on a remote machine, tap its localhost link in Collie and try the result on your phone. That closes the gap between an agent saying “done” and you deciding whether the change works. A static task report is still useful for a write-up.

See the [desktop and mobile client audit](rex-client-audit.md) for the follow-up on shared workflows.

## Implementation follow-up

Collie 0.2.240 adds [Terminal details and previews](../README.md#inspect-a-remote-terminal).
The sections below preserve the original investigation. The implementation
uses the system browser and a loopback port for live previews. File previews
use native views. Recovery checks compare provider transcript evidence with
the active HQ conversation and display Rex restart trust separately.

For reconnects, the measured improvement came from removing redundant
version queries on reader connections and overlapping the terminal data
WebSocket upgrade with authorization. The existing catalog still reconciles
new and missing sessions. Using bootstrap on every terminal reader would
subscribe it to additional session events and transfer unrelated session
data. See [verification](../VERIFICATION.md#rex-terminal-details-and-previews).

## What works today

I checked the [server API](https://www.superlogical.com/rex/docs/reference/api), the installed server's method descriptions and Collie's actual calls. This host runs Rex Server 1.0.1 on Linux with API revision 31. Collie normally requests revision 24 and uses a separate revision 31 connection for keyed creation (see `src/protocol.rs` and `src/backend.rs`).

I ran an isolated copy of that Rex binary, started a loopback HTTP server in a test terminal, and created a small text file. At every negotiated revision from 24 through 31, the following worked.

- A single `session.bootstrap` call returned the catalog and attached the selected session.
- `terminal.ports` found the one listener.
- `terminal.download_begin` issued a data ticket. The bytes matched the fixture. A second request with the version and `if_none_match` returned unchanged with no ticket. A newly written file initially had no version, so caching must be optional.
- Status, resume records and input mode queries returned responses. That establishes availability only. No agent was restored.

These are protocol tests against one binary. They do not establish support on every older server, Android performance or a fix for foreground disconnects. Discover block methods with `session.describe_block` and handle missing capabilities independently per host.

## 1. Preview a running app

**The experience.** Tap a local development URL in a remote terminal. Show the server, process and port before opening. Offer discovered listeners in the existing terminal actions menu when there is no printed link. Keep the path and query, including the route the agent wants tested.

**The gap.** A phone's localhost points at the phone. Rex's [Mac](https://www.superlogical.com/rex/docs/reference/mac-actions) and [iOS](https://www.superlogical.com/rex/docs/reference/ios-actions) clients implement forwarding actions. Calling `client.perform` asks a connected client to act wherever that client runs. It cannot create a listener inside Collie on Android by itself. The installed tunnel info method describes an existing tunnel.

**First experiment.** Connect the link handler in `src/terminal/links.rs` to a narrowly scoped SSH forward using the transport in `src/android_ssh.rs`. Start with explicit HTTP loopback previews only, on a fresh local port bound to loopback. Avoid arbitrary network targets and silent forwarding. Use an isolated web context without privileged app bridges. Close the forward on exit or disconnect. Refresh on demand because [port events](https://www.superlogical.com/rex/docs/reference/events) can lag. Never assume every listener speaks HTTP.

**Pass when** two Rex hosts can both serve port 3000, each link opens the correct app, live reload works, and closing one preview releases only its own listener. Check rotation and reconnect. Defer authenticated callbacks and HTTPS origin handling.

## 2. Open the file an agent just produced

**The experience.** Tap a screenshot, patch or short log from a remote terminal and inspect it in place. Collie already uploads files and images. Remote file paths currently lead to a copy-address fallback, and agents have to publish reports for richer handoffs.

**First experiment.** Reuse the existing terminal link menu and Rex data channel. Start with explicit absolute paths, restricted image formats and plain text. Show the host and size before large transfers. Limit actual bytes and decoded image dimensions, render text inertly and never run scripts from a downloaded file. Use an in-memory cache scoped to host, terminal and resolved path. Revalidate by version when provided. Retain Copy address.

**Pass when** opening an unchanged screenshot twice transfers its body once, replacing it updates the preview, and identical paths on different hosts never share contents. Test a missing file, a large file and disconnect mid-transfer. Avoid building a general file manager.

## 3. Make returning to Collie faster

**The opportunity.** The catalog already reuses previous snapshots and processes events. It still lists sessions to detect new ones, then requests details as needed (`src/backend/catalog.rs`). The [bootstrap API](https://www.superlogical.com/rex/docs/reference/api) can combine listing with selected attachments. A wider event scope can reveal newly created sessions while idle, but may also increase traffic.

**First experiment.** Measure the current path against bootstrap for cold launch, warm return and network changes. Start with only the selected session attached. Compare time to first usable terminal, bytes per reconnect, idle bytes over ten minutes and missed changes. Test with two hosts, one unavailable, and create or close a session from another client during reconnect.

**Pass when** median and slow-case resume times improve without increasing idle traffic or leaving stale agents. Keep periodic reconciliation, explicit attachment for terminal data and ownership, and the current fallback. Diagnose queue capacity errors separately.

## 4. Explain why a terminal is waiting

Collie already reads [program status](https://www.superlogical.com/rex/docs/build/program-status), including progress. Use structured blocked kinds for distinctions such as approval versus missing input. One existing background-task heuristic in `src/command_ui.rs` looks for English words in the status message. Keep free text for display and prefer structured HQ task data when the reporter is ambiguous. Test with localized messages and stale blocked events after approval.

For a terminal that will not resize, use the owner ID and `client.list` to show which connected client controls the grid when known. Keep the existing explicit takeover action. Test with desktop and phone attached simultaneously, including a client disappearing between lookup and display.

## 5. Make recovery honest

[Session restore](https://www.superlogical.com/rex/docs/features/session-restore) distinguishes restoring a layout from resuming the process in it. A configured rule alone does not establish that a recoverable conversation exists. The docs describe a Claude Code integration and a gap in built-in Codex reporting. Check actual [resume records](https://www.superlogical.com/rex/docs/build/program-resume) alongside Collie's existing HQ recovery information. Show a recovery option only for a recognized, trusted identity and never execute terminal-provided command text automatically. Test in a throwaway workspace with a known conversation and an empty shell.

## What to leave alone

- **Composer submission.** The [Lua reference](https://www.superlogical.com/rex/docs/reference/lua) describes sending paste and Enter in one write. The installed API did not list terminal input as a method, and calling `block.method` with `input` returned `method_not_found` at both 24 and 31. Keep the current safeguards around uncertain sends. Even one successful write cannot confirm that an agent accepted a task.
- **Preview releases.** The [server changelog](https://www.superlogical.com/rex/changelog?platform=server) includes localhost sign-in callback forwarding in 1.0.2-preview.3. Revisit when stable and check client support. Neither of the first two experiments requires this upgrade.
- **Full client parity.** Collie already has terminal snapshots, ownership, status, undo close, uploads and multi-server navigation. Avoid duplicating native client configuration, global clipboard mirroring, or another persistent navigation bar.

## Ongoing coverage

Every manually requested engineering brief asks the researcher to check Rex server and client changes and [Rune's changelog](https://github.com/anomalyco/rune/blob/dev/CHANGELOG.md), commits and merged PRs. Check adoption against the installed server and the Rune pin in `scripts/bootstrap.sh` (a32440d3 at review time). Prioritize keyboard layout, gestures, accessibility and rendering behavior on foldables. A release deserves space when it changes what the user can do, prevents a regression or materially changes performance. Quiet weeks need no dependency story.
