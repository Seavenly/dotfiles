# Collie on Android

See [the staged package migration and push setup](PUSH.md) for the new Android application ID.

Android runs the same Collie views, Rex worker, and HQ workflows as desktop.
A compact window uses drawers and full-width workspaces. Unfolded windows
can show multiple panes. In unfolded Command, tap **Details** at the top
right, then **Usage** in the panel header for account limits. Tap **Details**
again to give the space back to the terminal. Hardware keyboards use the
shared Collie shortcuts.
See [desktop and Android parity](PARITY.md) for workflow differences and checks.
On a narrow screen, swipe inward near the top of the Command terminal to
open Sessions from the left or Details from the right. Android’s Back gesture
is available along the rest of the edge. Swipe vertically in the terminal
to read its scrollback. In Command, the text moves with your finger between
rows. A quick flick coasts and slows to a stop. A vertical swipe also
scrolls the read-only output in a pinned or split preview. Android Back
returns through the current workspace.

In folded Command, tap the current title to switch tasks or shells. Its
second line shows the agent's state and space. Open **Sessions** for Today,
Review, or Epic. When a task publishes a report, tap **Report** beside the
title. The ellipsis opens **Terminal actions**, including **New terminal**
and **Open task report**.

**Details** holds the connection, notifications, and task inspector. When
there are questions or approvals, their count replaces the Details icon.
Tap the count to open Activity on the oldest request across all tasks.
Tap another task's question to preview it in place. **Copy** copies the
question and choices. **Open terminal** or **Open prompt** switches to the
owner. Dismissing an approval leaves permission pending.

Drag either drawer in from its edge. Drag the drawer header back toward
that edge, tap Close, or tap the dimmed area to dismiss it. Spaces and Agents
can be collapsed independently.
Hold a Space, agent task, or terminal tab for its contextual actions. Agent tasks
offer Rename and Pin, plus wait actions when HQ is connected.
To capture a scroll problem, open **Terminal actions > Record scroll trace**
and reproduce it within 15 seconds. Then choose **Attach scroll trace** and
press **Enter** after Rex pastes the path. The trace records touch timing,
movement, and terminal scroll state. It excludes terminal output and typed
text, and stays in memory until you choose to attach it.
When the phone folds or unfolds, the active terminal requests the space
available between the panels. This works before typing into a restored
preview. With a short keyboard viewport the shell actions move inline.
When you return to Collie and another client owns a narrower or wider
Rex grid, Collie sizes that shared terminal to the phone. If another client
takes over, the header shows the shared dimensions. **Resize here** changes
the grid for everyone viewing that terminal. Find it under **Terminal actions**
when **Report** is in the toolbar.
Escape from a hardware keyboard or the **Keys** menu goes to the terminal during
normal typing. To copy part of the output, choose **Select text** from
**Terminal actions** or hold the terminal to open its menu. Drag across
the text, then tap **Copy**. **Cancel**, Escape, or Android Back returns
to terminal input. To copy without dragging, choose **Copy terminal screen**.
It copies the current Rex grid, joins soft wraps and leaves out surrounding
scrollback. The same command is available in Review's terminal menu.
Choose **Find output** in **Terminal actions** to search scrollback. The
search field replaces the composer while you search. Tap **↑** to jump to
an older match or **↓** to return to a newer one. Tap **Done** to get your
draft back. Each terminal remembers its own last query while the app runs.

Pinch with two fingers to resize terminal text in Command, Today, or Review.
Collie applies the new terminal dimensions when you lift your fingers.
Tap the terminal to type directly into the active program. Use the composer
to draft and send text together. **Keys** sends arrows, Tab, Shift+Tab,
Enter, Shift+Enter, Escape, and Ctrl-C directly to the terminal while preserving
the composer draft. Use **Keys > Ctrl** for common shell chords, including
Ctrl+D for end-of-input, Ctrl+L to redraw, and Ctrl+R to search history.
Use **Keys > Nav** for Home, End, Page Up, and Page Down.
With the keyboard hidden, Android Back dismisses the open Keys panel.
In short landscape windows, swipe sideways on the shortcut strip to reach
the remaining keys.
Unsent composer text stays with its terminal when you
switch sessions or reopen Collie. Text still being composed by your keyboard
is saved when the keyboard commits it.
The composer clears a submitted draft after Rex acknowledges both paste and
Enter. If delivery is uncertain, check the terminal before retrying.
Tap **Retry** to review your options. **Keep draft** or Back leaves the text
in place. **Clear draft** removes it locally if you already see it in Rex.
**Send again** resubmits the entire draft and could run a command twice.
Editing the draft turns it into a new message.
The cover and inner displays share the same composer, keyboard icon and
Send button. Tap the handle or drag up to expand
the draft over the terminal. Return inserts a new line. Back, tapping the
handle, or dragging down restores the inline composer with the same caret
and draft. The terminal grid stays the same size throughout.
If you unfold with the editor expanded, Return still inserts a line break.
Use the arrow to send. Key reordering also stays active across a fold.
While you reorder Keys above a tall keyboard, the editor and Send can share
a row again. Tap **Done** to restore the handle if space runs out.
In Review’s tuicr pane, tap **Aa** to compose text. **Paste** inserts it in
the terminal. Use the separate **Enter** key when tuicr calls for Return.
In Command, open **Terminal actions** and choose **Attach file** to send a
video, document, or other file up to 512 MiB through the Rex connection.
Rex pastes the saved path into that terminal once the transfer finishes.
Press **Enter** to give the path to the agent.
For a PNG or JPEG, choose **Attach image** in Command’s **Terminal actions**
menu or hold the terminal and choose **Attach image**. With HQ connected,
Collie converts JPEGs to PNG. If HQ is unavailable, Command sends the original
file through Rex. The image picker in Review requires HQ.

Open **Details** and tap the server icon to see a warning on the affected
server. Tap that server for the full message, **Retry now**, and connection
details.

## Set up

Install the ARM64 APK and connect the phone to NetBird. On a new installation
or in **Servers → Add server**, use **Paste setup code** as described below.
Manual setup remains available.

1. Check that the phone can reach the SSH host.
2. Enter the VM’s NetBird address, SSH port, SSH user, and absolute Rex socket
   path. On the VM, `rex whoami --json` reports the socket in its `endpoint`
   field. Use the path after `unix://`.
3. Enter the SHA256 fingerprint of the VM’s Ed25519 SSH host key. For default
   OpenSSH installations, read it during a trusted SSH session with
   `ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub`.
4. Copy Collie’s public key into the SSH account’s `authorized_keys`. Collie
   generates the key inside its Android no-backup directory. Upgrades with the
   same signing key reuse it. The SSH account needs Unix-socket forwarding
   and permission to open the Rex socket.
5. Leave automatic HQ selected. HQ uses SSH TCP forwarding to loopback port
   8765. The initial check also needs permission to run a fixed command over
   SSH to read the account’s HQ token. For forwarding-only SSH accounts,
   select **Change HQ settings** and enter the credentials privately.

Collie saves its connection settings and last terminal in private Android
storage. Reopening Collie also restores the last workspace for that Rex
connection, including the selected day in Today and the available Review
or Epic bookmarks. If you switch Rex endpoints and later return to one you used
before, Collie restores that connection's own terminal, workspace, drafts, and
pinned terminal. An older pin can migrate when it has one known Rex connection.
Review drafts, viewed files, and local Git bookmarks are also scoped to the
Rex connection. On upgrade, legacy Review data moves automatically when it
has one known owner. Ambiguous legacy records stay in the settings file.
If Command was showing a published task report, Collie reopens that report page
after the same Rex terminal and Collie HQ reconnect. New input or an explicit
report link takes precedence during startup.
Review restores an open report alongside its saved patch when the same
companion agent still owns it.
For a pull request opened from a report, reopening Review restores the linked
files and hunks if HQ still associates that report's task with the pull request.
For a local diff opened from a report, **Resume patch** in **Details > Git**
restores its filters when the checkout, Git scope, and report's Rex task match.
Android Keystore protects the saved server profile and SSH identity.
On upgrade, Collie protects the existing credentials in place and keeps the
same public key. In **Settings** → **Servers**, choose the original server
and tap **Edit connection**. Collie checks the new Rex and HQ
settings before replacing the saved connection. **Back** discards the edits.

Open the left sidebar in Command and choose **Settings** → **About Collie**
→ **Check for updates** on either display. You can also search **Commands**
for **Check for updates**. On versions through 0.2.210, use the connection
indicator in the top bar or the server icon in **Details** instead.
Collie fetches releases from the VM’s
loopback preview service over its saved SSH connection through NetBird.
From 0.2.220, choose **Download**. Collie verifies the package ID, version,
SHA-256 and signing certificate. On Android 10 and newer it saves the APK
in Downloads and opens Downloads. Tap the new Collie APK and confirm in
Android. If Downloads does not open, use **Files → Downloads**. On older
devices or if Downloads cannot create the file, choose where to save it.
Stop if Play Protect blocks the installation.

After a verified save with the current updater on Android 10 or newer,
**Check for updates** checks the last saved file against the current release
and offers **Open Downloads** if it still matches. Only the entry created by
Collie is read. If it was deleted, moved or changed, you can download again.

The installed version controls the upgrade. Versions 0.2.216 through
0.2.218 ask you to save the APK and open it in Files. Version 0.2.219
opens the Android installer directly.

Starting with 0.2.206, Collie shows the transfer size before you approve
a download. It uses the smaller compressed file when the feed offers one.
Download progress uses that transfer size and counts resumed bytes only once.
If the connection drops, **Resuming** keeps the current percentage visible
while Collie reconnects to the download.
Verification and saving use the full signed APK.
On a range-capable server, Collie requests only missing bytes and checks
that the server still has the same file. It can resume twice during one
approved download if the first retry made progress. If the file changes,
the retry stalls or the connection drops again, choose **Check again**
to request a fresh offer.
Partial downloads never appear in Downloads. Cancel or press Back to stop
a download. You can also decline the Android installation prompt.
Cancel asks Android to close the active connection in the background, even
if the server has stopped responding. The network timeout remains a fallback.
If the update server is unavailable, **Check again** requests the latest
release information. Collie asks before downloading again. A failed check
leaves About Collie open so you can retry or return to Settings.

Older clients and browser downloads use the original APK, including when
upgrading from 0.2.205 to 0.2.206.

### Account limits

To see Codex and Claude account limits, open **Command**. On the inner
display tap **Details** beside **Sessions** at the far right of the top
bar. Tap **Usage** directly below it in the panel. On the cover, open
the right drawer and tap **Usage**. If **Terminal info** is the only
section, it opens automatically. Tap it to collapse or expand the space,
working directory and program reports.

When several servers provide HQ, select a server in **Usage** to see
its accounts. On a terminal-only connection or a disconnected host,
**Server settings** opens that host directly. Back returns to its Usage
view, where Collie checks for account data again if HQ is available.

You can also open **Commands** from the magnifying glass and choose
**Agent usage** on desktop or Android. If a task search has no results,
**Search commands** keeps the words you typed. For network traffic use
[Measure a session](#measure-a-session).

Each active window shows the percentage used and left, a countdown and
the reset date and time. Times use the device time zone when available.
A UTC label identifies the fallback. When a reset passes, tap **Refresh**
to request a more recent limit. The countdown updates locally.
The bar shows the percentage used. Its tick marks how much of
the quota window has elapsed, so you can see how usage compares with an
even pace. The tick appears on active windows with a known duration and reset.

On the Rex host, Collie HQ reads Codex limits from the installed Codex app
server on demand and caches successful reads for 45 seconds. With an
up-to-date HQ, **Refresh** bypasses that cache. Concurrent refreshes
share the same check. Run
`collie-hq setup-claude-usage` on the host to enable Claude Code’s usage
status line. Collie shows the quota from the next normal Claude Code turn
that reports one. The setup command preserves an existing status-line
command and supplies the Collie recorder command for integrating it.

See [Publish an Android update](#publish-an-android-update) to make a new
build available through **Check for updates**.

Tap a public HTTP or HTTPS link in a terminal to open Android's browser.
Loopback links and HQ-published reports open in Collie's Browser. The
command palette offers **Open last terminal link** for the focused
terminal. Use **Copy link address** for file paths on Rex.
Link to `http://collie.localhost/report` in a terminal message to open the
report attached to that terminal. To refer to a specific report across
terminals, use its portable `collie://report/…` address.
Publish an HTML overview through HQ to read it on the phone. A copied
`collie://report/…` link can open the published report from another Android app.
Review links in a report open the focused patch. Tap the current filename
at the bottom of a compact patch to jump to another changed file. Use Android
Back or tap **Report** to return from a report-linked patch to the report.
From a report in Review, **Ctrl+P** opens the patch's file picker.
**Find in patch** in the palette searches that patch. Select report text
and choose **Comment in Collie** to draft a question for the linked agent.
In a patch, hold a line of code and choose **Select text**. Drag the selection
handles to adjust the excerpt, then tap **Comment** below the patch. Android
Back clears the selection and leaves the patch open.
To open a terminal's working-copy diff, open **Details**, choose **Git** from
the panel menu, then tap **Staged** or **Unstaged**.
In a Report or Review comment editor, **Ctrl-Shift-Enter** pastes the draft
into the linked agent's terminal. Press **Enter** in that terminal to send it.
Tap **Find in page** in the Browser toolbar to search the open report or
webpage. Use the arrow buttons to move between matches and **Close Find** to
return to the page. In a narrow report, tap **Page actions** for secondary
controls such as **Sections** and **Drafts**. Back closes Page actions and
leaves the report open. On the narrowest screens, **Find in page** is also in
Page actions. To open the command palette, tap the main magnifying
glass, then **Commands**. Choose **Settings** to change the theme,
interface size, and shortcut preferences.
With a hardware keyboard, **Ctrl+Shift+Space** opens the command palette,
**Ctrl+F** finds text in the report, and **Ctrl+R** reloads it. While the page
has focus, **Ctrl+Shift+K** opens Finder, **Ctrl+Shift+PageDown** cycles
workspaces. **Ctrl+Shift+B** opens Command, **Ctrl+Shift+Y** opens Today,
**Ctrl+Shift+R** opens Review, and **Ctrl+Shift+E** opens Epic.
To check the Browser without HQ,
choose **Open local HTML** in the command palette, then
**Open example**. You can also open or share a local HTML file to **Collie**
from Android Files, even before configuring a Rex connection.

Choose **Search notifications** in the command palette from any workspace.
In **Notifications**, tap the magnifier or press **/** to search titles,
messages, sources and server names. For example, **Office ready** finds
alerts from Office containing “ready”. Counts follow the search and History
filters. Search uses the notifications already loaded.
**History** includes dismissed items. **Done** clears the query. Bulk
dismissal stays unavailable while the search field is open.

Enable **Phone alerts** in the attention menu to receive system notifications
for Claude and Codex completions, agent requests, and ready waits. Completions
have their own Android notification channel and can appear while Collie is open.
If Android disables a channel while Phone alerts are on, open Notifications
or Settings and tap **Completions off** or **Activity alerts off** to review
that channel in Android. Collie rechecks both when you return.

HQ publishes completions reported through turn hooks. With the live listener,
Collie also checks Rex’s agent status for sessions started outside HQ. Tap a completion alert to open the agent’s
terminal. Each server keeps its own latest completion card. When you have
multiple servers saved, Android shows the server name in the card header.
The original connection uses “Home” until you name it. Updates to a visible
completion card are quiet. Tap requests or waits to open their task in Activity.

In a [push-enabled build](PUSH.md), granting notification permission lets
Collie register with each connected HQ. Once all accept, Android receives
encrypted events without an ongoing listener notification. Push delivery
can continue after swiping Collie out of Recents. Turn off **Phone alerts**
to stop receiving them. A force-stopped app must be reopened.

If a server lacks push support or registration fails, Collie keeps the live
listener while the app is in Recents. Android shows an ongoing notification
for that service. You can stop the listener by removing Collie from Recents.

When an established Rex connection drops, Collie retries immediately once
per 15 seconds and uses backoff for repeated failures. It never replays
uncertain terminal input. Connection details show the last interruption
category and a count for the lifetime of that server worker. They also
show when the local action queue filled, separately from network drops.
Adjacent resize and scroll events for the same terminal and visit are
batched in both Command and Review. If Android reports a new default network while Collie is
visible, workers waiting to retry can reconnect immediately. Live connections
and servers you disconnected stay as they are.

When the HQ SSH connection stops responding, Collie opens a replacement
connection and retries establishing the forward before sending the request.
Reports and alerts keep using the same local HQ address across reconnects.
The HQ and update tunnels release their SSH connection 45 seconds after
the last stream closes. A download or open report stream can finish at
its own pace. The next request opens a fresh connection if needed.

Meeting recording and transcription use the optional macOS recorder.

## Connect another server

Choose **Settings** → **Servers**. The server icon in **Details** and the
connection indicator on the inner display open this same list.
Tap **Add server**. Choose **Copy SSH public key** first. The phone shows the
selectable key and confirms the clipboard result. Give only this public line
to the trusted SSH account administrator. Add it once to that account’s
`~/.ssh/authorized_keys`, preserving existing entries and restrictions.
The same phone key works on each authorized host.

On the destination host, as the SSH account that owns the running Rex server,
run the [setup helper](../scripts/collie-setup.py) from the Collie directory.

```sh
python3 scripts/collie-setup.py --install-hq
```

The helper checks the local HQ attention endpoint. A healthy installation
stays running. If HQ is offline, `--install-hq` installs or starts the
Linux systemd user service or runs the existing macOS launchd installer
from this checkout. Without that flag the helper asks first in a terminal
and exits with instructions when run unattended. An occupied port with
failed authentication stops setup. Use a trusted checkout and run as the
Rex user, without sudo.

Copy the single `collie-v1:` line containing the machine name, NetBird IP,
user, SSH port (22), Ed25519 host fingerprint and local Rex socket.
It contains no token. For a different address, SSH port or label use
`--host studio.internal --port 2222 --name Studio`. For nonstandard
installations use `--socket` or `--host-key` with an absolute socket path or
the server’s Ed25519 public key file. The helper needs Python 3.9+, OpenSSH
and, for automatic discovery, NetBird and Rex on PATH. HQ needs Python 3.10+.

For a nearby phone, add `--qr` to the command on a trusted screen. The
optional Python package `segno` draws the code locally. With uv, run
`uv run --no-project --with segno python scripts/collie-setup.py --qr`.
Scan with a phone QR reader, copy the decoded text and use **Paste setup code**.
The QR includes server details and the public fingerprint. Keep it private.
It cannot be combined with `--include-hq`. Verify the host before connecting.

For plain text, transfer the line over a trusted channel. Choose **Paste setup code**,
verify the host and fingerprint against the trusted server and tap **Save**
(**Connect** on first launch). Pasting replaces the draft, including any
HQ token. It never saves or initiates a connection. Existing saved endpoints
cannot be replaced by paste. If the other agent has an earlier checkout,
send it this request along with the phone public key.

> Add my supplied phone public key once to this SSH account’s authorized_keys.
> Preserve existing keys and restrictions. Ensure Collie HQ is running under
> this account on loopback port 8765 using the repository’s install instructions.
> Return a single line starting
> with collie-v1: immediately followed by compact JSON with name, host
> (NetBird IP), user, port (SSH integer), socket (absolute path from rex
> whoami --json without unix://) and fingerprint (SHA256: value from
> ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub). No secrets or HQ token.

Automatic HQ is the default for first launch and additional Android servers
as of 0.2.242, including codes from older helpers. After checking the pinned
SSH host key and Rex socket, Collie reads `~/.local/state/collie-hq/token`
through that authenticated connection. It checks HQ through an SSH forward
before saving. Failure leaves the draft open. Saved servers keep their existing
configuration. To upgrade an existing terminal-only server, open
**Edit connection → Use automatic HQ → Save**.

For a nonstandard port or token location, use **Change HQ settings** and
supply the port and token privately. To use Rex alone, run the helper with
`--skip-hq-check` and choose **Change HQ settings** after pasting. Leave the
HQ fields blank. For older clients only, `--include-hq` embeds a plaintext
token in the code. Keep that code out of chat, logs and shared clipboards.
The additional settings are encrypted with Android Keystore. A blank token
on an edit keeps the current token when the HQ port stays the same.

Tap a server to see its controls. **Edit connection** changes the original SSH
configuration. **Connection details** shows diagnostics for that server.
**Disconnect** persists even when you quit Collie or switch networks. The other hosts keep working.
The app retries connections interrupted by loss of coverage. Disconnect
unused servers to stop their background traffic. **Check for updates** still
uses your original server. **About Collie** names that server and shows its
connection status. Tap the server to check its connection details. Back
returns to About so you can try the download again. [Multi-server workflows](../README.md#connect-several-rex-servers)
cover the unified list, task routing and primary HQ.

## Mobile data

Android prefers delayed SSH compression (`zlib@openssh.com`) after
authentication. Hosts without that option continue with uncompressed SSH.
The same behavior applies over Wi-Fi and mobile networks, including NetBird.
The client still receives active terminal output. Already-compressed files,
images and APKs may see little reduction.

On Rex API revision 24, the Android client checks the session list on
each timer tick. The same connection receives events from attached sessions.
When consecutive title, directory, process or status events identify up to
16 known terminals, Collie rereads each affected session once. The alert
service follows the same rule. Changes to the session list, missed event
numbers, ownership changes, unknown events and larger bursts trigger a full
read. Older API revisions always read the full list.

A full read is due after ten seconds, or thirty with Data saver. A targeted
read does not restart this timer. Changes without events can remain unseen
until the next poll after that threshold, plus network or scheduling delays.
Explicit actions, resume and reconnect always request fresh details.

In compact Command, linked pull requests refresh while Sessions or the PR
inspector is visible. Closing both drawers stops those automatic reads.
In compact Today, switching to Terminal or Triage pauses Engineering Brief
progress checks. Research continues on HQ. Returning to Brief catches up
if a check is due.

With the window visible, the alert service reuses the session list that
Collie already loads. When Android stops the Activity, Collie pauses
automatic workspace, Review and Today refreshes. If Phone alerts are off,
it also pauses the HQ attention feed. Explicit requests still work and
the active terminal stream can still transfer output. Returning to the app
wakes the session reader and requests a conditional HQ attention refresh.
Rex workers waiting to retry skip their remaining delay (up to 12 seconds).
Healthy terminals keep their streams, and deliberately disconnected servers
stay disconnected. This does not cancel an SSH handshake or replay input.
Network recovery and authentication can still take time.

If the Command terminal loses its connection, the last screen stays dimmed
and read-only while Collie reconnects. You can edit a draft. Send becomes
available when a fresh screen arrives. **Retry now** wakes the current
server. If only the output stream failed, **Retry preview** reopens that
stream and **Details** shows the error. Changing tasks or disconnecting the
server clears the saved screen. It stays in memory only.

If a pinned terminal, split preview or Review terminal loses just its
output connection, Collie retries that read twice. It restores the search
query without sending keystrokes or reclaiming terminal ownership. Closing
the pane or selecting a different terminal cancels the old retry.

When encrypted push is active, the hidden window pauses the live alert
reader. When the live listener is active instead, a hidden window checks HQ for requests and waits every four seconds. Rex checks retain
block metadata, titles and statuses while skipping window layouts, working
directories and process lookups. Denying permission pauses these background
checks and keeps the saved preference. Requests already underway may finish.
The alert service can start its own reader if the shared reader disappears
or stalls for a full session interval plus three seconds. Fresh shared data
releases that fallback connection. The service never uses a partial list to
change your selection or rearrange the workspace.

On a matching HQ host, unchanged attention, Review, Today and Epic feeds can
answer with a short HTTP response. The server still checks the current
data on each request. Changes to a question, review, brief, clock minute
or Epic graph return the complete response. Older hosts still return the full snapshot.
A failed read forces a fresh copy before the client reuses the result.
If HQ misses two attention checks in a row, Collie spaces out retries up
to eight seconds in the foreground, or twelve with Data saver. Background
alert retries can reach thirty seconds. Successful reads restore normal
timing. Resuming the app or changing networks can trigger an earlier check.
Archive retries also slow down until HQ reports a newer archive or the
read succeeds. Today and Review slow their periodic reads after two
consecutive failures. They resume normal timing after a successful response.
A manual refresh still runs immediately.

With a matching HQ update, Collie can also reuse unchanged pages of the
task archive after edits and retry interrupted reads. Large JSON snapshots
can use gzip. Upgrading only the app keeps compatibility with older hosts.
The [verification notes](../VERIFICATION.md) include measured transfer
sizes for a large test archive.

For an on-device comparison, start after installing the update. Compare equal
periods with the same sessions and notification settings on mobile data.
Measure quiet foreground use, screen-off use and active output separately.
Check Android's data counters for Collie and the VPN, allowing for overlap.
For repeatable fixture measurements see the
[transfer benchmarks](../README.md#transfer-benchmarks).

### Data saver

Open **Settings** or search **Commands** for **Data usage** to jump directly
to the switch. Turn on **Data saver** for the current profile to
reduce passive reads on all networks. Enable **Metered only** to resume
normal checks when Android reports an unmetered network. The hint shows
whether checks are slowed down right now. Unmetered networks include
unmetered Wi-Fi. The VPN may affect how Android classifies a connection.
When Collie is hidden or network status is unknown, this mode conserves data.

While saving data, session checks run every six seconds
instead of two. Attention checks slow from one to three seconds in the
foreground and from four to twelve seconds in the background with alerts
enabled. Automatic Review queue checks slow from two to six seconds.
Checks for linked pull requests in the sidebar slow from twelve to thirty
seconds. Today and Epic check every thirty seconds instead of fifteen.
Command checks Epic progress once a minute while Sessions is visible and
has active agents. Closing the drawer stops these periodic checks.
Visible terminal streams, keystrokes and explicit requests stay live.
With Data saver on, the grace period starts when the preview leaves the
screen. After 15 seconds, Collie pauses the stream once hidden output
reaches 64 KiB or the size of the last terminal snapshot, whichever is
larger. During those first 15 seconds, only a large burst pauses the stream.
It must reach both 1 MiB and twice the last snapshot size. These thresholds
use terminal bytes before SSH compression. This includes Command when
another workspace or report covers it. A terminal still visible alongside
Today or inside Review stays live. Quiet previews stay attached.
The process keeps running on Rex and alerts continue independently. Returning
to Collie fetches the latest screen and restores the active search. Large
reports, downloads and noisy foreground terminals can still use substantial data.

### Measure a session

When Android provides counters, **Settings** shows Collie's sent
and received bytes since the device restarted. Tap **Start**, close settings
and work normally. Open settings again or tap **Refresh** to see the change
and elapsed time. After 30 seconds the summary shows average traffic per
minute over the whole measurement. No extra network requests are made.
**Clear** forgets the starting point and restores the total since restart. The measurement
stays in memory when Android recreates the Activity, including across folds
in the same app process. It ends on Clear, process restart or counter reset.
Elapsed time includes sleep and ignores changes to the phone’s clock.

The SSH breakdown shows sent and received bytes for Rex (including
terminals), HQ (including Review, Today and reports) and app updates.
The second row divides those same bytes by Android's network classification.
**Unknown** includes traffic while Collie is hidden or Android is still
identifying a network after a switch. A VPN or metered Wi-Fi connection
can affect how much appears under **Metered**. The two rows may differ
slightly due to rounding. This uses the existing network permission.

Before **Start**, the breakdown covers this app process. During measurement
it covers the same period as the Android total. It counts SSH socket bytes
after compression, including connection setup. Android's total can also
include other app traffic and protocol overhead, so the figures can differ.
No session content, server addresses or traffic history are stored by the meter.

These counters include all networks and all profiles on this device.
For a cellular-only total, use Android's per-app mobile data screen.
Collie samples the counters locally on demand without background polling.

## Verification

The current signed ARM64 APK uses package ID `io.github.seavenly.collie`.
The live publisher verifies the manifest, APK and compressed download
against the release on disk. For manual installation over the SSH forward,
open [the current app page](http://127.0.0.1:18766/app/). The server root
is the Classic migration feed.

The folded UI uses the left sidebar to switch between Command, Today, Review,
and Epic. The sidebar also carries the current workspace’s navigation. The
terminal draft and its icon actions share a row beneath a full-width handle.
Expanding slides the draft sheet over the terminal and preserves the terminal
grid size, cursor, and selection. A short final visual line
can share the bottom row with the controls, and writing a longer line moves
the scroll viewport above them without changing the draft.
Keys opens a horizontally scrollable row above the draft. At the end of
the row, **Reorder keys** opens movement controls above the strip. Select a
key, move it, and tap **Done**. Collie saves the order in the profile.
**Reset** restores the default order. Tap **Undo** before moving another
key or leaving reorder mode to restore your custom order.
Folded Command puts the current task or report title in a single top bar.
The request count opens Details when an agent needs you. In a report,
the page actions menu holds Find, Reload, and report tools. Returning to Command
from another workspace or the report viewer gives the focused terminal a
new chance to fit the shared Rex grid.

Android and desktop use the same Rune views, application state, design system,
and Rex and HQ workflows. The Android adapter handles SSH over NetBird, secure
storage, Android lifecycle and system Back, WebView, and system notifications.

| Area | Verification |
| --- | --- |
| Command and agents | Shared desktop fixtures drive Claude and Codex launch, task switching, separate input routes, terminal recovery, and draft restore with local fixture programs. The folded `agent-context-rename` fixture verifies that a long-press rename updates the Rex agent row and Command title while preserving the tab label. |
| Today and Epic | Shared desktop fixtures exercise triage, notes, day switching, linked terminals, Epic navigation, and opening the associated story and review. |
| Review, reports, and Git | Shared unit and UI tests cover report ownership, scoped patches, saved file and hunk filters, local Git bookmarks, and selection after resizing. The Android emulator fetched the published HTML. WebView callbacks, retry, and shortcut dispatch passed adapter tests with a simulated WebView. |
| Foldable layouts | The Rune renderer exercised compact portrait, landscape with the IME open, unfolded panes, drawers, and hinge insets. The Android emulator rendered compact and wide Command and updated its live accessibility tree. |
| Connection and settings | The disposable SSH fixture checks the host fingerprint, Rex socket, and HQ token. The Android emulator checked Keystore-protected storage and per-connection terminal restore after force-stop. |
| System alerts | The Android emulator posted a background ready-wait notification and handled its exact HQ event from a cold alert intent. |

Version 0.2.89 passed 96 shared Rust unit tests and the full desktop Review
fixture, including the restart checks.

Version 0.2.90 passed 97 Rust unit tests. The reconnect test simulates an
SSH connection that stops answering new channel requests. Two concurrent HQ
requests both recover through one replacement connection. A disposable
OpenSSH, Rex, and HQ fixture also passed the Settings connection checks for
the host fingerprint, Rex socket, HQ token, and a successful connection.

Version 0.2.91 passed 98 Rust unit tests, the desktop Review, Today, and
Epic fixtures, and the shared responsive renderer checks. The Review
diff-context fixture verified that repository setup guidance appears after
HQ confirms an empty repository list, while the loading view keeps the
queue clear.

The x86_64 emulator installed 0.2.91, authenticated through disposable
OpenSSH to Rex and HQ, migrated an existing SSH key and server profile
into Keystore-protected storage, and persisted a terminal selection in
the connection’s own record. Android posted a ready-wait notification
while Collie was in the background. A cold alert intent handled that
exact HQ event and retained the protected credentials and Rex selection.
The emulator rendered Command in compact and wide layouts. One Android
accessibility client received the wide tree on resize and the compact
Sessions control when the window returned to its original width.

Version 0.2.92 passed 99 Rust unit tests and the desktop terminal-menu,
responsive layout, and terminal composition fixtures. The shared renderer
returned focus to the terminal when unfolding closed a drawer. The Android
WebView adapter fixture exercised page callbacks, redirect handling, and
retry with a simulated WebView.

A published report intent opened Collie’s report pane. An on-device
probe on 0.2.92 fetched the expected report HTML over the live Android
SSH forward. Android’s system UI interrupted the interactive check,
and the native WebView timed out before exposing the document. On the
same emulator, a standalone WebView app started a load from in-memory
HTML with Collie stopped and also timed out. Android logged several
system-process timeouts during that run. Rendering, report-to-diff
navigation, comments, and keyboard handoff during unfolding still
need a physical-device check.

The 0.2.93 renderer checks exercised the larger Sessions targets, direct
file picking from the compact patch footer, and the Patch Options filter
above the landscape keyboard. The terminal fixture confirmed that the Nav
keys sent the exact PTY input while leaving the composer draft focused.
The signed 0.2.93 ARM64 build passed package, certificate, native-symbol,
and alignment checks.

Version 0.2.94 passed the Today and Epic fixtures and the shared responsive
checks for the compact workspace tabs, Details menu, and theme chooser.
Epic search kept its filtered result visible above the landscape keyboard.
The Android Browser shortcut test dispatched the Epic key through a
simulated WebView, and Chromium verified report text ranges and draft
messages. The signed 0.2.94 ARM64 APK passed the package checks.

Version 0.2.95 passed the full desktop Review fixture and compact Review
checks for exact selected-code comments, Android Back, and visible Patch
Options search results above a short keyboard. The shared responsive proof
opened Interface settings by touch through the command palette. The signed
ARM64 APK passed package, certificate, native-symbol, and alignment checks.

Version 0.2.96 passed the shared responsive and desktop interface-size
checks. Size controls have full touch targets in the folded layout, and
Interface settings fits above a keyboard that leaves 180 points available.
The signed ARM64 APK passed the package checks.

Version 0.2.97 passed the notification route and shared responsive checks.
The compact layout shows a full notification and its dismiss action in a
180-point area above the keyboard. The signed ARM64 APK passed package,
certificate, native-symbol, and alignment checks.
The x86_64 APK upgraded in place on the software emulator. The installed
app connected to disposable Rex and HQ endpoints and rendered compact
Command with Claude fixture output and its Report action. Android System UI
timeouts interrupted the remaining touch and resize checks.

Version 0.2.98 passed the connection dialog layout and copy action checks
above the short keyboard. The shared Rust suite passed 99 tests, with one
ignored. Clippy and the signed ARM64 package checks passed.

Version 0.2.99 passed the Rune Find controls check for touch targets, focus,
and hardware-key behavior with a simulated WebView. The report-link and
compact Review fixtures passed, including the complete file and hunk rows
above the keyboard. The signed ARM64 package checks passed.

Version 0.2.100 passed 101 shared Rust tests, including endpoint-scoped Review
records and unconfirmed composer sends. Rex fixtures checked terminal input,
draft persistence, and opening an alert after a simulated reconnect. The
packaging script verified the Rune pin and signed the ARM64 upgrade.

Version 0.2.101 verified the foreground-service JNI entry points in the
signed package. The JVM alert fixture verified delivery eligibility after
Activity teardown, suppression in the foreground, and dropping queued
alerts from a previous connection. The Browser adapter fixture passed
navigation callback, retry, and workspace shortcut checks.
The API 34 emulator started the installed app's foreground service on a
disposable HQ connection and kept it running when Android destroyed the
Activity while the task stayed in Recents. A repeat ran into Android launcher
and system-service timeouts before Activity destruction. The device checklist
covers matching the posted notification to its specific wait.

Version 0.2.102 uses the scope tabs as the patch picker header on compact
windows. The shared report-to-diff fixture verified the complete search,
scope tabs, result row, and close control in one hinge region above a short
keyboard viewport. The tabs and close control retain 44-point touch targets.

Version 0.2.103 gives the local Review draft editor full-size touch actions
on compact windows. The shared report-to-diff fixture kept the focused field
and all four Ask Agent actions reachable above the on-screen keyboard, then
completed the terminal handoff.

Version 0.2.104 keeps the native Browser covered when its page is replaced
under an open Rune overlay. The Browser adapter fixture reproduced the issue
and checks that the replacement becomes visible when the
overlay closes. Rune drops queued Browser links and shortcuts when the overlay
takes input.
The installed x86_64 build also matched a newly generated HQ ready-wait alert
to Android's posted notification after Android destroyed the Activity on the
API 34 emulator. Collie stayed in Recents during the check. The app opened the
report workspace from its deep link, but an Android launcher timeout covered
the report during the native WebView interaction check.

Version 0.2.105 consumes internal Review fragments without forwarding them
while a Rune overlay is open. The Android Browser fixture verifies that an
uncovered page forwards the exact encoded file and line and that a covered
page clears the fragment without opening a patch. The shared report-to-diff
fixture also passed its focused file, hunk, and agent checks.
On the API 34 emulator, the Android package installed and the system accepted
the report intent. Disposable HQ passed its direct HTML check. Android's
launcher stalled before Collie requested the page, so the native page, patch
tap, and return checks remain pending.

Version 0.2.106 stops the initial load timer when WebView commits the expected
report document. The Browser adapter fixture verified that its links work
while resources finish loading, that pausing and resuming does not restart
the timer, and that document commands become available after the page finishes.
A failed main document still shows its error.
With a minimal test launcher, the installed build requested the published
HTML over the disposable SSH connection and HQ returned HTTP 200. The
emulator's ANR trace caught Chromium starting its first WebView on Collie's
UI thread during a Rune frame. The live report, patch tap, and Back checks
remain pending.

Version 0.2.107 uses AndroidX WebKit's asynchronous startup API before
creating the first Browser renderer. The Browser fixture verifies that only
the latest report request runs after startup, closing the Browser cancels
pending navigation, and the page timer starts with navigation. It also
checks the retry after a startup failure. The packaging script verifies the
checksums of its pinned AndroidX archives.
On the API 34 emulator with WebView 113, the signed x86_64 build opened the
report intent and HQ logged a successful document response from the app.
The emulator showed a black frame while the report was open, so visual
rendering, following the patch link, and returning with Back remain pending.
On API 36 with WebView 133.0.6943.137, the same signed build rendered the
compact report pane and its loading state. The VM's out-of-memory killer
stopped the first run before the report content appeared. On a retry with
more host memory available, Android recorded a native `SIGTRAP` in
`libwebviewchromium.so` before the app requested the document from HQ. A
standalone Android Activity that created a stock WebView and loaded inline
HTML reproduced the same signal at offset `0x249c840` in the same Chromium
build. That check used no Collie, Rune, Rex, SSH, or network content. The
installed report-to-Review tap and Back sequence remains unverified.

Version 0.2.108 gives foreground WebView startup 30 seconds before offering
Retry. The Browser fixture holds the provider callback, stops and restarts
the Activity, and verifies that Retry reopens the exact report subpage and
fragment as soon as the pending provider is ready.

Version 0.2.109 restores a working-copy Review patch as part of the saved
Android workspace. The two-process Rune fixture holds the restore while the
Rex connection is recovering, then checks the same terminal, file, and
highlight after a new line moves the saved code. The existing phone workspace
fixture still restores the PR patch, Today, and per-connection composer drafts.

Version 0.2.110 keeps an unfinished Review editor's text locally with its
connection and exact source anchor. Reopen the same comment or question to
continue typing. The compact fixture types through the IME, reopens the
question in a fresh process, and checks that Cancel discards the unfinished
text and that Save creates one local note.

The API 36 emulator installed the signed x86_64 build, and the disposable
OpenSSH fixture authenticated with its test key. Android reported that its
system process was unresponsive before the runner could observe the Review
patch. The installed force-stop and draft-recovery sequence remains pending.

Version 0.2.111 saves the source workspace and report subpage with a
report-linked PR or working-copy patch. Back and the patch's Report action
return to that subpage, including after a new WebView is needed. The portable
tests verify the bookmark round trip and existing file and hunk scopes.
The Android Browser also retries one interrupted HQ report load in the
foreground. It keeps the requested subpage and anchor, pauses the retry when
the Activity stops, and offers manual Retry if the second load fails.

Version 0.2.112 puts working-copy scope changes under **Patch options →
Compare** in compact Review. The patch header keeps the file and current
scope visible. The compact fixture checks touch targets, scope changes,
Escape returning to the highlighted line, and Compare staying open when the
layout widens.

Version 0.2.113 preserves a report heading anchor when restoring its
workspace or returning from a bookmarked patch. The portable tests verify
the saved anchor and reject internal Review links as reading positions.
The Android Browser fixture requests a subpage with an encoded heading
before WebView is ready and verifies that Retry keeps that exact destination.

Version 0.2.114 keeps unfinished Review editor text when Android Back
returns to the patch. The compact fixture checks the highlighted line and
reopens its question with the text intact. Cancel still discards the
unfinished text.

Version 0.2.115 dismisses the visible Patch options one level at a time with
Android Back. The compact workspace fixture checks that Back returns Compare
to the top of the menu even when the patch has focus, then closes the menu
with the selected line still in view.

Version 0.2.116 gives the compact Review queue scope, search, and refresh
controls full touch targets. In short landscape the filter shares a row with
those controls, leaving room for results. The responsive fixture enters text
through the IME, checks focus and the results area above a 180-point keyboard
inset, and exercises Android Back after the keyboard hides. The compact Rex
and HQ fixture also passed.

Version 0.2.117 gives the Review queue's scope and sort menu options full
touch targets. On short layouts the menu scrolls beside its trigger, staying
inside the usable display. The responsive fixture verifies the scope menu
above a horizontal hinge, keyboard access to the last option, and Android
Back returning focus to the trigger.

Version 0.2.118 keeps the Review queue's touch targets at full size in the
unfolded, two-pane layout. The renderer fixture opens the scope menu with a
touch event and checks the compact control size with a mouse again.

Version 0.2.119 records the reading position in published reports, including
before opening a linked patch and when the Activity stops. Collie restores
the exact offset when the report revision and display width match. The
Browser fixture exercises the saved offset through an interrupted load,
revision changes, and reflow. The 105 shared Rust tests passed, including
preference compatibility with existing report bookmarks.

Version 0.2.120 keeps Patch options and its Compare actions touch sized in
the unfolded layout. The working-copy fixture opens Compare before unfolding,
checks that the active menu and selected line survive the resize, and confirms
the separate row of comparison actions remains available with a mouse on desktop.

Version 0.2.121 keeps the file picker query focused through unfolding and
uses full touch targets for its results. Android Back closes an open patch
search and keeps the highlighted line even if focus moved to the diff or
was cleared. The working-copy, compact Review, and draft recovery fixtures
passed.

Version 0.2.122 gives the linked-agent picker and companion header actions
full touch targets. Android Back dismisses the picker and keeps the active
composer and draft in place. The linked-agent fixture verifies separate
Claude and Codex drafts, a readable terminal above the landscape keyboard,
and return to the exact companion in Command.

Version 0.2.123 gives the draft more room beside the landscape Keys strip in
Command and Review. Android Back collapses expanded question details before
closing the questions pane and preserves focus in the linked composer. The
responsive renderer and Rex/HQ fixtures verify the draft, linked terminal,
and patch position through these interactions.

Version 0.2.124 gives unfolded Today navigation, Brief actions, and Triage
rows full touch targets. Today keeps the same row identities as data loads
and refreshes. Android Back clears a visible Epic filter while retaining the
Index and selected story, and the unfolded Epic search field keeps its touch
height. The Today and Epic fixtures passed.

Version 0.2.125 gives workspace tabs and common header controls full touch
targets in unfolded Command. Terminal tabs and the new-terminal action
also keep their touch size in Command and Today. The responsive renderer
and the Today return fixture passed.

Version 0.2.126 remembers the last Today reading pane with the workspace
bookmark. Back returns from the restored terminal to that pane. The
two-process Rex/HQ fixture verified Triage, the selected date, and the
terminal draft. Profiles saved before this change open Today in Brief.

Version 0.2.127 keeps full touch targets for spaces, live and archived
agents, and sidebar options in the unfolded Sessions list. The shared
renderer verified the docked layout, touch menu interaction, Android Back,
and the denser list with desktop mouse input.

Version 0.2.128 remembers text near the top of a published report. When a
saved report reopens at a different width, Collie returns to that text in
the same revision, including inside an expandable section. The exact
offset still applies at the original width. Headless Chromium and the JVM
adapter fixtures passed. The task launcher also keeps its focused field
and actions visible with the landscape keyboard open. The responsive
renderer and 105 shared Rust tests passed.

Version 0.2.129 shows Claude's unread reply as soon as HQ closes the matching
question, even while Rex's catalog still shows the older status. The
two-provider fixture passed through an HQ restart and kept Codex's separate
approval pending. The repository picker provides full touch targets and
keeps the search field focused above the keyboard. The 323-repository
fixture passed with a hinge and a short viewport.

Version 0.2.130 gives Finder and the command palette full touch targets
and gives the palette a visible Close action. The responsive renderer
verified search, keyboard selection, and touch dismissal beside a hinge.
A separate Rex fixture also verified compact Sessions and exact composer
drafts across a reconnect with a temporarily unavailable catalog.

Version 0.2.131 waits for the new report width when Android Back returns
from Review to a parked report. The WebView fixture verified restoration
without a second navigation. Review drafts keep their search field and
result visible with a short keyboard viewport. The editor keeps its
focused field in view and uses full touch targets for its actions.
The draft-library fixture verified return to the same filter, detached
notes, and recovery when the library reaches its draft limit.

Version 0.2.132 gives the Details picker and Git actions full touch
targets. The Git fixture verified search above the phone keyboard and
using Back to clear the search while keeping Details open. Review and
Git also keep stable element identities as data and diff layouts change.
The full Review and Git fixtures passed.

Version 0.2.133 keeps the Retry state for a composer send without a Rex
acknowledgment, including after reopening Collie. The fixture verified one
confirmed send, one interrupted paste, and no repeat or extra Enter.
Terminal Actions scrolls above a short Android keyboard and preserves the
composer draft when closed. The 105 Rust tests and both Android adapter
fixtures passed.

Version 0.2.134 keeps the Park and Rename controls usable above a short
keyboard. The shared-client fixtures entered a Japanese note, parked a real
Rex task from one side of a simulated hinge, and renamed the exact Rex tab
after unfolding and refolding. The preceding 0.2.133 x86_64 APK upgraded a
disposable API 36 emulator and rendered Collie's Command screen on launch.

Version 0.2.135 gives the Park calendar a touch layout and removes the
opening-terminal message during a disconnect. A real Rex fixture checks
the draft during the outage, read-only cached sessions, and return to the
exact terminal after reconnecting. The build passed 105 Rust tests. The
Android Browser and alert fixtures passed, and Chromium verified that
published reports restore the reading point after text reflows.

The signed 0.2.135 x86_64 APK upgraded the disposable API 36 emulator,
connected through OpenSSH to Rex and HQ, and displayed Claude's terminal
with its Report action. The emulator returned to the launcher during the
composer check, before that run could verify draft persistence. The shared
client passed the exact-terminal draft and process-reopen checks. Later
installed runs verified draft persistence as described below.

Version 0.2.136 restores the saved text position when a published report
stays open through a width change. The Android adapter fixture exercised
successive width changes during restoration and a newer scroll that
superseded an older position. The report stayed on the same page without
a reload.

Version 0.2.137 clips compact Review to the usable display area above the
keyboard. A rendered report-to-patch fixture confirmed that the file picker
stays reachable and the patch footer clears the keyboard boundary. Command
now keeps the saved report page, heading, and settled reading point with
each terminal during the connection, including when another report uses
the renderer. A bookmark applies only to its original report and terminal.

The API 36 emulator reproduced the missing-focused-window timeout in both
Collie and stock Android Settings during synthetic typing. A separate run
waited for the composer to gain focus, entered one character, and verified
that it was saved against Claude's terminal over disposable Rex and HQ.
The signed upgrade from 0.2.136 to 0.2.137 kept the protected profile and SSH
key and cold-launched the same terminal with its draft and Report action.

Version 0.2.138 packs Review navigation into one app header row on a
short folded display and puts pane tabs beside the patch. The renderer
kept part of the selected patch visible when the keyboard left 180 points.
Close and archive confirmations passed the folded touch-target checks.
The Browser adapter verified that a new report heading cancels the
previous heading's in-flight reading restore.

Version 0.2.139 gives the cleanup confirmation step separate **Keep as
is** and **Include step** touch actions. Including a step keeps cleanup
pending until the final action. Android Back dismisses the individual
decision. Archive uses full-size touch actions, and the composer displays
its unconfirmed send message until that terminal's draft changes or Rex
acknowledges the send. The two-process Rex fixture verified the message
after reopening and with the keyboard leaving 180 points.

Version 0.2.140 preserves the last usable Command terminal grid while the
keyboard obscures it. The split terminal fixture kept the remote grid
stable while renaming a terminal. The composer centers its text in a
44-point field, and Archive scrolls its contents so the footer stays
inside the dialog when the keyboard leaves only 180 points.

Version 0.2.141 gives the Browser toolbar full touch targets, including
opening a file, reloading, commenting, and returning to the terminal.
Rune's CPU renderer measured the local Browser actions at 44 points in
compact layouts and 28 points at desktop width. The linked Review
terminal fixture kept its usable grid when the keyboard obscured it.

Version 0.2.142 keeps Browser Find and Review's new **Sections** picker
reachable in short keyboard layouts. Rune's CPU renderer verified Find
and section search in a 390-point hinge region with 180 points above the
keyboard, using a simulated report. The linked-agent fixture kept the
Claude draft and composer focus at those dimensions with the Keys strip
open. The Browser and alert JVM fixtures passed.

Version 0.2.143 keeps Command output and the composer visible in
320- and 390-point hinge regions when the keyboard leaves 180 points.
The linked Review composer keeps Send and the scrollable Keys strip
inside the same pane. The Rex fixtures kept the exact terminal and draft
focus through both folds. A separate check verified uncertain-send
recovery after reconnect.

The installed x86_64 build upgraded from 0.2.137 to 0.2.143 on the API 36
emulator. A cold launch reopened the exact Claude terminal, its Report
action, and a one-character unsent draft typed before the upgrade.
The Keystore-protected Rex profile and SSH identity files were unchanged.

Version 0.2.144 keeps clipboard line breaks and indentation in the
scrolling terminal composer. Shift-Return adds a line break, and Return
submits the draft. The Rex fixture checked the exact paste and preserved
the full draft after an unconfirmed send, including after reopening.
The linked Claude and Codex and tuicr touch fixtures also passed.

Version 0.2.145 keeps Today’s terminal, Epic search, and Patch Options
usable in a 320-point hinge region when the keyboard leaves 180 points.
The Keys strip can still scroll on wider layouts. The compact Rex
reconnect fixture verified that the disconnected notice stays inside
the existing terminal area and preserves its selected terminal and draft.
All 106 shared Rust tests passed.

Version 0.2.146 keeps Android Back inside the current Review when the
agent terminal has focus beside a report. The shared renderer verified
that the gesture preserves the linked terminal and hardware Escape
still belongs to that terminal. Send stays disabled while Rex is
offline, and the real reconnect fixture checked that it re-enables
for the same editable draft when the terminal returns.

Version 0.2.147 keeps the patch line, recipient, editor, and Paste action
visible when the keyboard leaves 180 points in the folded layout. The
same fixture filtered the file picker and opened the exact matching file.
The Rex reconnect test edited the draft while offline, copied the raw
transport error from Connection Details, and reopened the exact edited
draft after recovery. Installed Claude and Codex hook checks passed
against local model fixtures, including question and approval resolution.

Version 0.2.148 fits the patch title and Options on one row in the short
folded Review pane. After file selection, the patch aligns to source
when its file and hunk headers would use the visible space. The fixture
checked an actual code line above the keyboard after choosing a file.
Saved notes keep their original source in the editor header while the
field and save controls stay visible.

Version 0.2.149 puts copy confirmations in the compact app header and
makes the viewed count a full-size Next unviewed target. A 320-point
report-linked patch keeps code visible and uses its selected file path
to open the linked files. The fixture checked Files, Linked, Hunks, and
Android Back while the keyboard left 180 points.

Version 0.2.150 keeps the selected agent pane and its editor visible
while Rex reloads its terminal list. The shared Review fixture edited a
draft with the catalog unavailable, verified Send stays disabled until
the exact linked route returns, and recovered the same draft and focus.
The compact composer shows Enter for an empty draft and Send for typed
text, with the same control width.

The follow-up dual-draft emulator check rendered the connected Claude
terminal on the installed 0.2.143 baseline. API 36 then hit an input-focus
ANR. A screenshot-based retry reached the composer and captured black
frames before typing, so the 0.2.148 dual-draft upgrade check remains
open. The earlier installed single-draft checks are recorded above.

The Android SSH client passed the disposable OpenSSH, Rex, and HQ
preflight on Linux, including rejection of an incorrect host key,
socket path, and HQ credential. The transport also reopened stalled
HQ channels on a single replacement SSH connection.

Version 0.2.151 wraps a loaded Browser's toolbar within its pane. The
shared-renderer check with a simulated Browser bridge kept Open HTML,
Open example, and Terminal reachable at 256, 320, and 390 points with
180 points above the keyboard. It also verified the toolbar at 520
and 1040 points. The final shared-client fixtures checked separate
drafts while switching between Claude and Codex, independent tuicr
drafts and Return, and use of the surviving terminal after an exit.

Version 0.2.153 keeps Android setup feedback visible above the onscreen
keyboard. Connection Details includes the installed version, SSH destination,
and host Rex socket. Browser Find reports the active match and total. The
JVM fixture checks the match position through a new search, navigation, and
clear. The shared renderer keeps the Browser and the Find controls in place
at 256, 320, and 390 points while the status changes.

Version 0.2.154 keeps the workspace clear when a keyboard or safe area
covers part of a separating hinge. It also keeps a loaded report readable
until Rex has an authoritative session catalog. Command and Review fixtures
verify that this recovery keeps the exact report. The authoritative catalog
still controls when its terminal and patch links are available.

Version 0.2.155 preserves the named section in a portable report link.
A Rex and HQ fixture with a simulated Browser bridge checks opening and copying
headings on the main page and an appendix. The Android JVM fixture also checks
that a section in the current document keeps that document ready.

Version 0.2.156 keeps the saved Review report through a Rex catalog gap
and restores Browser input when leaving the linked-agent picker. Heading
jumps record the section when the report gives that heading a unique ID.
A real Rex and HQ fixture checks the linked patch and file picker at 256
and 320 points with 180 points available above the keyboard.

Version 0.2.157 keeps the same report available from its linked patch
across a Rex reconnect and rejects a return from an older selection. At
256 points Command keeps both drawer controls in view, and touching Files
in Review leaves the keyboard closed until the search field is tapped.

Version 0.2.158 keeps Find, Page actions, and Diff within a narrow report's
toolbar. A shared Rune proof with a simulated Browser checks the 256, 320,
and 390 point layouts with 180 points available above the keyboard. It
also checks Android Back and opening Sections, Find, and the linked diff.

Version 0.2.159 preserves a new composer draft when Rex acknowledges an
earlier send, including when the new text matches the earlier draft. In
narrow Command, open Terminal actions for **Resize terminal here** when
another Rex client owns the size. The main toolbar keeps New terminal,
pending requests, and the task's report visible.

Version 0.2.160 keeps the keyboard and hinge boundaries correct as the
interface scales. At 125%, Command and the workspace tabs stay reachable
on the folded viewport. A narrow report keeps Diff visible and puts Find
first in Page actions. Copy report link from Page actions preserves the
current named section.

Version 0.2.161 keeps the composer and its action the same width while
Rex acknowledges a send. The delayed-receipt fixture checks the layout
during a held reply as well as retaining a draft after an uncertain send.

Version 0.2.162 keeps the report visible in Review if its linked Agent
tab becomes unavailable. Android Back and Find follow the visible pane.
Opening Page actions hides the report without drawing a bitmap of it.
The API 36 emulator installed the signed build with Lavapipe and
connected to disposable Rex over SSH. The guest accessibility service
failed before the test could verify touch navigation. A second API 36
run with SwiftShader and guest Vulkan disabled reached the disposable
SSH fixture and timed out waiting for the restored terminal. Native
touch and WebView link acceptance remain on the foldable checklist.

Version 0.2.163 keeps requests, Report, Terminal actions, and New terminal
reachable in folded Command at 125% with the keyboard open. Restore,
minimize, and other pane controls are in Terminal actions on narrow
layouts. The live Rex fixture restored the exact minimized pane.

Version 0.2.164 restores the active report when reopening Review on a
working-copy patch. The shared fixture restored the exact appendix and
the underlying file scope for both Claude and Codex. Resume diff still
opens the patch directly.

Version 0.2.165 gives compact Review reports the full reading pane.
Folding dismisses the wide Review tools menu and restores focus to
the report. Diff and Agent remain available from the report view.

Version 0.2.166 keeps the Today terminal's input and output visible at
125% on a narrow fold with the keyboard open. Brief, Triage, and
Terminal sit above the composer until there is room for the full layout.

Version 0.2.167 moves Review's pane tabs across the top on a narrow fold
with the keyboard open. Selecting code replaces the patch toolbar with
Cancel and Comment, leaving the excerpt visible. The linked agent's
composer fits on the same fold. Starting Find or another report action
keeps the report active if its linked agent returns during recovery.

Version 0.2.168 uses the active pane's width to fit terminal controls
beside a hinge. Terminal actions holds Resize and pane controls when
space is tight, leaving Report and New terminal accessible in Today.
An unconfirmed send keeps its retry state and a line of terminal
output visible together above the folded keyboard.

Version 0.2.169 keeps selected code across a fold and shows the save
confirmation beside the pane tabs. At 125%, the folded patch and report
editors keep the note field, Save, and Paste to agent reachable. The Review
fixture prepares a question in its exact linked terminal and waits for
Send. The report fixture saves a local note on the original page for each
provider. On the narrowest Command fold, New terminal moves to Terminal
actions and Notifications moves to Details.

Version 0.2.170 keeps Send reachable while the shortcut strip is open
on the narrowest fold. The Rex fixture checks that Back closes the strip
with the unsent draft intact and that New terminal opens in the same space.
At 256 points with the keyboard open, the Review proof shows that the
temporary linked-changes copy confirmation can overlap **Full patch**.

Version 0.2.171 verifies folded Command at 412 points and its expanded
editor at 320 points with 180 points left above the keyboard. The renderer
checks drawer navigation, draft growth, and caret retention. The disposable
Rex fixture checks multiline delivery and draft recovery after an
interrupted send from the expanded editor.

Version 0.2.173 adds folded terminal sizing, completion notifications, and
in-app Android updates. The shared-terminal proof uses two real Rex
connections and checks that tapping **Fit** expands the grid to the phone’s
width. Rust tests exercise Claude and Codex completion tracking. The JVM
fixtures check notification delivery state and reject changed, truncated,
oversized, and invalid release downloads. Completion alerts and the
installer confirmation still need a pass on a physical Android phone.

Version 0.2.174 publishes local scrollback changes sooner while keeping
the normal cadence for incoming terminal output. The folded touch replay
reduced median time from a drag update to terminal viewport publication
from about 17 ms to 3.6 ms across three runs. The replay uses a disposable
Rex shell and excludes Android display latency. Run it with
`python3 scripts/test-terminal-exit.py /path/to/collie touch-latency`.

Version 0.2.175 adds fractional-row drag scrolling to Command. The folded
touch proof checks that the rendered grid moves even when Rex stays on the
same row, and that it settles to row alignment on release. A separate test
compares the entering row with the normal terminal grid, including colors
and wide and combining characters.

Version 0.2.176 buffers rows on both sides of the visible terminal. The
folded touch replay checks that a 76-point burst of drag samples moves the
full distance before the next terminal frame, and that reversing the drag
also keeps pace. The alert fixtures check Rex completions for both agents,
duplicate suppression for HQ-managed turns, and notifications with Collie
open or in the background.

Version 0.2.177 adds the Command file picker for arbitrary attachments.
The folded proof opens it through Terminal actions, transfers a binary
recording fixture to a disposable Rex server, and verifies the pasted path
and exact file contents without automatically submitting terminal input.

Version 0.2.178 groups queued touch samples for full-screen programs that
handle their own scrolling. Rex turns each mouse wheel event into one step,
so Collie sends the individual steps together without waiting for each
reply. The folded mouse fixture verifies that a six-line drag delivers all
six steps. Update verification also checks progress against the exact
downloaded byte count.

Version 0.2.179 adds decaying flicks and fits shared grids when Android
returns to the foreground. A disposable Rex fixture verifies scroll steps
after finger release and checks that a background window leaves the shared
grid alone. Android’s expanded editor now uses the platform’s multiline
text field and saves changes back to the same terminal draft.

Version 0.2.180 uses Android's touch samples for flick velocity. The folded
Rex proof checks that a burst of touch events delivered together continues
past the last dragged row in both directions. The expanded draft dialog
opens after Rune finishes processing its tap.

Version 0.2.182 keeps mouse wheel events from a terminal touch gesture at
the cell where it started. The Rex fixture verifies that a flick still scrolls
the transcript after the finger crosses into the terminal program's footer.
The coast requests the next display frame for each step.

Run all eight local Android checks before publishing. They cover release
feed transfers, signing with temporary keys, updates, Activity lifecycle,
WebView, push registration, push encryption and alert delivery. They use a simulated WebView
and run without an emulator. The checks leave the live feed untouched.

```sh
ANDROID_HOME=/path/to/android/sdk ./scripts/check-android.sh
```

Use Java 21, Kotlin and Rust on `PATH`, Android SDK platform 35 and build
tools 35.0.0. Use the HQ Python environment for push encryption or set
`COLLIE_HQ_PYTHON` to its interpreter. The Activity fixture runs Cargo
offline using cached dependencies. Its temporary build needs space for
native objects. Set `TMPDIR` to a writable disk directory if the default
temporary filesystem is constrained.

To run individual checks, use the following commands.

```sh
./scripts/test-android-signing.sh
./scripts/test-android-host.sh
python3 scripts/test-hq-push.py
./scripts/test-android-push.sh
./scripts/test-android-alert-delivery.sh
./scripts/test-android-update.sh
python3 scripts/test-android-feed.py
ANDROID_HOME=/path/to/android/sdk ./scripts/test-android-webview.sh
```

### Checks on the foldable

1. Upgrade the existing app and reconnect over NetBird. Confirm the saved
   endpoint and SSH public key are still present. Type different unsent
   lines in a Claude and a Codex terminal. Reopen Collie and switch between
   them. Each should show its own draft.
2. In Command, swipe open Sessions and Details, scroll terminal history, and
   try both the phone keyboard and a hardware keyboard. Fold, unfold, and
   rotate with a draft open. Check the selected terminal, draft, and touch
   targets near the hinge. The editor, handle, Keys and Send should keep
   their appearance on both displays.
   With no other client sizing the terminal, unfold an idle shell before
   typing. Open **Connected** and check **Grid**. Open **Details** at
   the top right, then **Usage** in its header. Repeat with the keyboard
   visible. Closing Details should restore the original column count at
   the same orientation and keyboard height. A terminal program can wrap
   text earlier than the grid edge, so compare the reported size too.
   Change the theme and interface size in Settings and confirm they
   carry across the workspaces.
   At 125%, check that the folded screen shows all four workspace tabs and
   keeps the terminal composer above the keyboard. With a pending request
   and a report, check that New terminal is still reachable. Open
   Terminal actions to restore a minimized pane.
   On the narrowest fold, check that New terminal is in Terminal actions
   and Notifications is in Details. With Keys open, check that Send stays
   reachable and Back closes the strip without clearing the draft.
   Repeat the fold with a draft open in Today's terminal. Confirm you can
   still type, toggle Keys, and read a line of terminal output. When another
   Rex client owns the terminal size, check that Report and New terminal
   stay reachable and Terminal actions offers Resize.
3. Open a published HQ report from a cold start, select text to make a draft
   comment, and tap a link to a focused diff. Check that Review shows the
   linked file and hunk, then use Android Back to return to the report.
   While viewing an appendix from a local patch in Review, restart Collie.
   Check that the same appendix reopens and Back returns to the scoped patch.
   With the keyboard open on the folded screen, select a code line in the
   patch. Fold or unfold with the selection active, then open Comment and
   check the exact excerpt. Save a local draft and look for the confirmation.
   For a linked question, check that Paste prepares it in the same agent
   terminal and waits for the separate Send action.
   Open Page actions and copy a link to a named section. Reopen the copied
   link and check that it shows the same section.
   Fold and unfold with the report still open after pausing on a paragraph.
   Confirm that paragraph stays in view. Open a drawer over the report
   and check that the report responds to touch after the drawer closes.
   Reopen the app after Android stops its process and check the report page,
   selected line, and which terminal receives the draft. Reopen an unfinished
   editor on the same report passage or patch line and check that it keeps
   the typed text.
4. Open Today and Epic, then enable Phone alerts and background Collie. Tap a
   ready-wait alert and verify that it opens its task. Briefly disconnect
   NetBird with Review's Agent pane open. Edit the draft while waiting,
   reconnect, and confirm the same linked terminal can send it.
   If a send is unconfirmed, check that the folded composer leaves a line
   of terminal output visible so you can check for delivery before retrying.
   To exercise Activity teardown, enable Android's **Don't keep activities**
   developer option, leave Collie in Recents, and trigger a ready wait. Verify
   that the alert arrives, then restore the developer option.

An API 36 software emulator installed the signed x86_64 update from 0.2.143
to 0.2.159 and preserved the saved settings and SSH identity byte for byte.
A separate cold launch of 0.2.159 displayed the seeded Codex draft in the
native accessibility tree. The emulator timed out before confirming the
Sessions switch. Physical-device acceptance for the ARM64 APK is pending.

## Publish an Android update

For a new version intended for the phone, use the VM with the
[Android toolchain](#build) configured. Increment both `versionName` and
`versionCode` in `android/AndroidManifest.xml`. Android offers an update
only when the feed code exceeds the installed code. From `tools/collie` run

```sh
./scripts/build-android.sh --publish
```

The default package is `io.github.seavenly.collie`. Its update feed lives under
`/app/`. Set `COLLIE_FIREBASE_CONFIG` for push-enabled releases. Omitting it
builds the same app with the live listener. For the one-time upgrade of the
old installation, follow [the bridge instructions](PUSH.md) first.

This builds an optimized ARM64 APK, checks the package, signing certificate
and alignment, then updates the preview and feed. Look for **Verified Check
for updates over loopback** with the new version and code. This confirms
that the service returned the expected manifest and the exact signed APK
through both supported download paths. The feed root, index and versioned
install page must all serve the same HTML with the current APK link and
SHA-256 digest. If the live check fails, the publisher
restores the prior manifest, APKs and download pages under the feed lock.
The publisher keeps the original
APK for browsers and older apps. It also creates an `.apk.gz` file and adds
`gzipBytes` to the manifest when that file is smaller. The app decompresses
the stream under the APK size limit and checks the original length, SHA-256,
package, version and signer before saving the APK.
The publisher rejects apps declaring `REQUEST_INSTALL_PACKAGES`.
Local builds, including `--release` and `--install`, leave the feed unchanged.

A still image can miss a jump during a transition or a stale terminal grid.
For changes to Command, run the [foldable checks](PARITY.md#verification-boundary)
with a fresh desktop build before publishing. The checks use disposable Rex
sessions and save captures for review.

Live publication also builds the shared desktop UI with Rust 1.99.1 and checks
its CPU renders against the reviewed gallery before touching the feed. Set
`COLLIE_DESKTOP_TARGET_DIR` to reuse a desktop Cargo cache. The comparison
is saved under `~/.local/state/collie/android-visuals/comparison-VERSION.html`.
A missing baseline or a changed, missing or added frame stops publication.
For first setup or an intentional change, inspect the comparison if present,
then generate and inspect the candidate gallery on the release host.

```sh
state="$HOME/.local/state/collie/android-visuals"
target="${COLLIE_DESKTOP_TARGET_DIR:-$PWD/target}"
mkdir -p "$state"
rustup run 1.99.1 cargo build --locked --bin collie --target-dir "$target"
python3 scripts/component-gallery.py "$target/debug/collie" "$state/gallery.html" --screens --record "$state/candidate"
```

After visual review, archive any existing `reviewed` directory under a unique
name, rename `candidate` to `reviewed` in the same directory and repeat
`--publish`. These images cover the shared UI. Check Android host behavior
separately using [the parity matrix](PARITY.md).

The VM uses `scripts/collie-android-apk-preview.service` to serve
`~/.local/share/collie/android-releases` at `127.0.0.1:18766`. The app’s Android
network security configuration allows cleartext HTTP only for `127.0.0.1`,
where the local SSH forward terminates. On initial setup, save the trusted
certificate's lowercase SHA-256 hex digest in
`~/.config/collie/android-signing.sha256`. Obtain this from a known good
installed release using `apksigner verify --print-certs`. Never replace the
pin just to make a mismatched build pass.

Install the range-capable feed on the VM from the Collie source directory.
The service serves only release files, install pages and archived APKs.
Its working directory contains both Classic and current releases. Restart
this service between downloads. It is independent of HQ.

```sh
mkdir -p ~/.local/share/collie/android-releases
install -Dm644 scripts/serve-android-update.py ~/.local/lib/collie/serve-android-update.py
install -Dm644 scripts/collie-android-apk-preview.service ~/.config/systemd/user/collie-android-apk-preview.service
systemctl --user daemon-reload
systemctl --user enable collie-android-apk-preview.service
systemctl --user restart collie-android-apk-preview.service
```

When the feed advertises byte ranges, live publication checks a resumed
download against the end of each staged file, including the compressed APK.
An incorrect offset, validator, length or payload restores the previous feed.
Older servers without range support still allow full downloads.

To check a build without republishing, set `APK` to the original signed
file and run this on the VM. The check compares the package, pinned signing
certificate, version, file size and SHA-256 with the live release. It also
checks the download pages, compressed transfer and available range requests.

```sh
python3 scripts/publish-android-update.py "$APK" --app --check-live \
  --build-tools "$ANDROID_HOME/build-tools/35.0.0"
```

If the code on the feed is older than the signed build, a local build
may have succeeded without publication. A device that already has the same
or a higher version code will receive no upgrade.

For a manual check, a request for the first byte should return HTTP 206 with
a one-byte body. Replace `VERSION` with the value from the app manifest.

```sh
curl -fsS http://127.0.0.1:18766/app/collie-android-latest.json
curl -fsS --range 0-0 --max-filesize 1 -D - -o /dev/null \
  http://127.0.0.1:18766/app/collie-android-VERSION-arm64-v8a.apk
```

If the signed APK already exists or verification failed after publication,
check the service and retry with the **same file**. Set `APK` to its path.

```sh
systemctl --user status collie-android-apk-preview.service
python3 scripts/publish-android-update.py "$APK" --app --live \
  --build-tools "$ANDROID_HOME/build-tools/35.0.0"
```

The publisher rejects downgrades and conflicting builds with the same code.
Successful publication removes superseded APKs, compressed copies and versioned install pages.
Confirm that **Check for updates** offers the new version in
**Settings** → **About Collie** on both displays and through **Commands**.

## Build

Both Android builds use the adaptive launcher icon in
`android/res/mipmap-anydpi-v26/collie.xml`. Keep the mint background opaque
and extend the terminal strip beyond the launcher mask. Check both round and
rounded-square masks at small sizes. The desktop PNG includes padding that
causes a second frame on Android. Keep it out of the launcher resources.
The notification silhouette lives separately in `android/res/drawable/collie_status.xml`.

Use Rust 1.99.1, Zig 0.17, Android SDK platform 35, build-tools 35.0.0,
Android NDK r28c, Java 21, Kotlin 2.0.21, Python 3.11 or newer, and pkg-config.
Run these commands from `tools/collie`.

```sh
./scripts/bootstrap.sh
rustup target add --toolchain 1.99.1 aarch64-linux-android
./scripts/build-android.sh
```

Set `ANDROID_HOME` to the SDK directory. The APK lands in
`target/android/io.github.seavenly.collie-arm64-v8a.apk`, or the corresponding directory
under `CARGO_TARGET_DIR`. If the Cargo cache is on a quota-limited filesystem,
set `COLLIE_ANDROID_OUTPUT_DIR` to build the APK on another volume while reusing
that cache and its signing identity. With Android Platform Tools installed, pass
`--install` to install and start it on a phone attached to adb.
Development builds create a separate key under the build cache. Use a
disposable device or profile for those builds. They cannot upgrade an
installed release.

### Release signing

Both `--release` and `--publish` require the pinned signing identity. They
never create a replacement. Keep the single-key PKCS12 file at
`~/.config/collie/android-signing/key.p12` and its single-line password in
`~/.config/collie/android-signing/password`. Use a randomly generated
password of at least 16 characters for both the store and the private key.
Protect both files with mode 600 and the directory with mode 700. For
external secret storage set `COLLIE_ANDROID_KEYSTORE` and
`COLLIE_ANDROID_PASSWORD_FILE` to private files. Keep an encrypted backup
off the build host and store its password separately.

To migrate an existing signer, use `keytool -importkeystore` interactively
with the existing source store and a new PKCS12 destination. Verify the
new certificate against the original pin before retiring the old file.
Run `scripts/test-android-signing.sh` to check the signing guards with a
disposable identity. The old ID
`dev.collie.prototype` is reserved for the migration bridge. Use the same
signer for both packages so they can authenticate each other.

For visual checks on a headless emulator, capture the emulator's framebuffer
directly if Android's `screencap` returns a black or stale frame. Use the serial
listed by `adb devices` and an absolute output path.

```sh
adb -s emulator-5554 emu screenrecord screenshot /tmp/collie-emulator.png
```
