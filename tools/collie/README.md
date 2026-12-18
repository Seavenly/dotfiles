# Collie

A native workspace for managing Rex terminals, responding to agents, and
reading task reports. The interface and terminal grid run on the client. Rex keeps the
sessions and processes on the server. Collie draws its interface with the
[Rune](https://github.com/anomalyco/rune) UI framework.

Collie was called Rune Rex. Setups made under that name keep working:
`RUNE_REX_*` and `RUNE_HQ_*` variables are read as their `COLLIE_*` names
when those are unset. The first launch of the app or HQ moves the old folders
(`~/Library/Application Support/Rune Rex`, `~/.local/state/rune-rex-hq`) to
their Collie paths and leaves links at the old ones. Rerunning
`scripts/install-hq-mac.sh` replaces the `local.rune-rex.hq` agent and points
`~/.local/bin/rune-hq` at `collie-hq`. Reports with `rune-review` links still
open, and `--from-app` repackages a Rune Rex bundle with its settings.

## Run on Android

Build the same Collie client for Android and connect over SSH through NetBird.
Follow [Android setup and build instructions](android/README.md).
For a new app version, [publish the Android update](android/README.md#publish-an-android-update)
with `./scripts/build-android.sh --publish` on the VM. A local build alone
leaves **Check for updates** unchanged.

## Connect several Rex servers

Open **Settings** in the Command sidebar and choose **Servers**, then **Add server**.
The connection indicator also opens **Servers** directly.
On a phone the indicator is in **Details**. Give each server a short name.
Once you save a second server the indicator shows how many are online.
Choose a server to inspect connection details, disconnect, rename or remove it.
Opening its controls keeps the current task in place. Choose **Open workspace**
to switch to a connected server.
The original connection stays available and can be disconnected.

- On desktop, enter an SSH destination or OpenSSH alias and the absolute Rex
  socket path on that machine. Check that SSH works without a password prompt
  and that the host key is already trusted. Leave the SSH host empty to use a
  local Unix socket.
- For agent features, add the matching HQ service. For SSH use its remote
  loopback port. For local connections use an origin such as
  `http://127.0.0.1:8765`. Specify the absolute path to the token file on
  the client. Both HQ fields can stay blank for terminal access.
- Android uses the phone's SSH key and the host's fingerprint. Follow
  [Android setup](android/README.md#connect-another-server). New Android connections
  retrieve HQ credentials over verified SSH by default. On the Rex server, run
  `python3 scripts/collie-setup.py --install-hq` to check or start HQ and print
  a setup code without credentials.

Collie keeps one list of agents, spaces, pinned tasks, alerts and archived
conversations. Finder, Archive and Notifications show the server name.
Combine a server name with a search term to narrow the list. For example,
search for `office release` to find release tasks on the Office server.
Selecting a task switches the live terminal. Other servers continue
to supply catalog and alert updates. **New** defaults to the current server.
Choosing a different server clears the inherited directory and destination
space. A split stays with its original terminal. Running processes stay
on the server that created them.

Use **Make primary** in the server's settings to choose the
primary HQ. Today, Review and Epic use that source. Disconnecting it leaves
those feeds unavailable until you reconnect or choose another primary.
An alert for a daily brief on another server stays in Notifications.
Make its server primary to open the brief.
Usage is shown separately per server so a shared subscription is counted once.

The original socket, SSH bundle or Android profile and existing task keys stay
in place. Collie remembers enabled connections and the selected terminal on
this device. A network outage triggers retries. **Disconnect** stops retries
until you explicitly reconnect and leaves the remote processes running.
Desktop stores the extra server settings in `servers.json` under the Collie
configuration folder for the current profile. It records token file paths only.
To change a server's endpoint or host key, remove it and add it again. The new
connection gets its own identity and cannot inherit the old host's drafts.

## Run on your MacBook

Prerequisites: Apple's Command Line Tools (`xcode-select --install`),
[Rustup](https://rustup.rs), and an existing SSH connection to the Rex host.
No Rex installation is needed on the Mac. To run the Rex server on the Mac
itself instead, see [Run Rex on the same Mac](#run-rex-on-the-same-mac).

### Set up a second Mac

From the dotfiles checkout, run `cd tools/collie`. Use the SSH host or
alias you already use to reach your Rex server. The first SSH command
lets you establish trust or unlock your key interactively. Finder launches
use the noninteractive SSH configuration verified by the second command.

```sh
REX_HOST='your-rex-ssh-host'
ssh "$REX_HOST" exit
REX_SOCKET=$(ssh -o BatchMode=yes "$REX_HOST" \
  'socket=/run/user/$(id -u)/rex/server.sock; test -S "$socket" && printf "%s\n" "$socket"')
```

If your Rex server uses a custom socket, set `REX_SOCKET` to that path on the
server. For agent management and Review, copy the host's HQ token to the Mac
over SSH. The commands below use the default HQ state directory. If the host
uses a custom state directory, use its token path in the `scp` command.

```sh
HQ_TOKEN="$HOME/.config/collie/hq.token"
mkdir -p -m 700 "$HOME/.config/collie"
(umask 077; scp "$REX_HOST:.local/state/collie-hq/token" "$HQ_TOKEN")
chmod 600 "$HQ_TOKEN"
COLLIE_APP="$HOME/Applications/Collie Work.app"
./scripts/package-mac.sh --ssh "$REX_HOST" --remote-socket "$REX_SOCKET" \
  --hq-token "$HQ_TOKEN" --output "$COLLIE_APP"
```

Omit `--hq-token` if you only need terminals. The first build downloads the
pinned dependencies and may take several minutes. After packaging, check the
connection, then open the app.

```sh
"$COLLIE_APP/Contents/MacOS/collie" --check-connection
open -na "$COLLIE_APP"
```

The check reports the Rex version, HQ status, and counts of tracked live Claude
and Codex conversations. A zero count can mean there are no tracked sessions
running. Launch an agent from **New agent** in Collie and send its first prompt
to verify registration. For Codex, review the hooks in `/hooks` first.

### Run Rex on the same Mac

When Rex.app runs its server on the Mac, Collie connects to that server's
local socket and HQ runs on the Mac as well, with no SSH. Start Rex.app
first so the server is running, then confirm its socket:

```sh
REX_SOCKET="$HOME/Library/Application Support/rex/server.sock"
test -S "$REX_SOCKET" && echo "Rex server is running"
```

Install HQ from this directory. The script copies the HQ host code to
`~/.local/bin` as `collie-hq`, links `~/.local/bin/rex` to the Rex CLI inside
Rex.app, and loads a launchd agent, `local.collie.hq`, that starts HQ at
login and restarts it if it fails. HQ needs Python 3.10 or newer. The script
uses mise's `python3` shim when it exists. Otherwise it looks for Homebrew's
Python. Set `COLLIE_HQ_PYTHON` to choose another interpreter. The installed
`collie-hq` names that interpreter in its shebang, so running it from a shell
whose first `python3` is older still works.

```sh
./scripts/install-hq-mac.sh
```

HQ creates its token in `~/.local/state/collie-hq` on first start, so the
app reads it there and nothing is copied. Package the app against the local
socket:

```sh
COLLIE_APP="$HOME/Applications/Collie.app"
./scripts/package-mac.sh --socket "$REX_SOCKET" --output "$COLLIE_APP" \
  --hq-token "$HOME/.local/state/collie-hq/token" --rex-cli "$HOME/.local/bin/rex"
"$COLLIE_APP/Contents/MacOS/collie" --check-connection
open -na "$COLLIE_APP"
```

Without `--output`, the bundle is named after its version, such as
`Collie 0.508.0.app`, so several versions can sit side by side.

After updating this source tree, rerun `./scripts/install-hq-mac.sh` to load
the new HQ code. Then quit Collie, rebuild the app with the same settings, and
remove the old copy. Rex keeps your sessions while Collie is closed.

```sh
mv "$COLLIE_APP" "$HOME/Applications/Collie previous.app"
./scripts/package-mac.sh --from-app "$HOME/Applications/Collie previous.app" --output "$COLLIE_APP"
rm -rf "$HOME/Applications/Collie previous.app"
open -na "$COLLIE_APP"
```

HQ logs to
`~/Library/Logs/collie-hq.log`. To remove the agent, run
`launchctl bootout "gui/$(id -u)/local.collie.hq"` and delete
`~/Library/LaunchAgents/local.collie.hq.plist`.

The live-conversation checks in HQ read Linux procfs. On a Mac they are
skipped: Archive resumes through HQ's registry of tracked sessions, and HQ
can't detect an untracked conversation that is already running.

To move a Claude conversation that's running in Herdr, use `collie-adopt` from
the dotfiles `bin/`. `collie-adopt --list` shows Herdr terminals that run Claude.
`collie-adopt t78` quits that conversation in Herdr, resumes it in a Rex tab with
HQ's Claude hooks so Collie tracks it, and removes the Herdr terminal once the
Rex copy is running. The tab opens in the Rex session named after the
conversation's Herdr space, which is created if it's missing. Run with no
argument inside a Herdr terminal to move that conversation. Inside Claude,
`! collie-adopt` moves the current session once its turn ends. A working
conversation is moved only with `--wait`, after its turn ends. If any step
fails before Claude resumes in Rex, the Herdr terminal stays as it was.

The conversation keeps the name Herdr lists it under, and a later Claude title
won't replace it. A Herdr wait on the tab, until a time or until cleared, becomes
the same wait in Collie. The pull requests Herdr shows for it are
linked in Collie, less any you hid in Herdr. An epic it drives needs nothing
copied: Collie reads the same epic run, which names the conversation.

### Run directly from source

From this directory:

```sh
./scripts/run-mac.sh --ssh YOUR_SSH_HOST
```

The launcher fetches the pinned Rune source and Zig toolchain, builds the app,
and forwards a private Unix socket through your existing SSH configuration.
When the Rune pin changes, the launcher preserves the old downloaded source
under `.deps/` and installs the newly pinned snapshot.
The first build takes several minutes. The app uses the forwarded socket for
its own WebSocket connection to Rex. The server is never exposed over TCP.
The launcher closes only its SSH tunnel when the app quits; Rex's sessions
keep running.

The default remote socket is `/run/user/1000/rex/server.sock`, matching the
server used during development. Override it when necessary:

```sh
./scripts/run-mac.sh --ssh YOUR_SSH_HOST --remote-socket /absolute/path/server.sock
```

Other modes:

```sh
# Try the native interface without a server (clearly labeled demo data).
./scripts/run-mac.sh --demo

# Connect to a Rex server already available on a local Unix socket.
./scripts/run-mac.sh --local /absolute/path/server.sock

# Render a deterministic demo screenshot and element tree, without a window.
./scripts/run-mac.sh --demo -- --snap demo.png --tree demo-tree.json
```

For direct execution, set `COLLIE_SOCKET` and run `target/debug/collie`.
`COLLIE_DEMO=1` selects the fixture scene and does not connect to Rex.

To open Collie from Finder, build a versioned `.app` in `~/Applications` on the
Mac. Connect to the host in Rex first, then pass its Unix socket. An optional
HQ token and Rex CLI enable agent, Review, Today, and Epic features.

```sh
./scripts/package-mac.sh --socket /absolute/path/to/rex.sock \
  --hq-token /absolute/path/to/hq.token --rex-cli /absolute/path/to/rex
```

Run `./scripts/signing-identity-mac.sh` once per Mac before packaging. It adds
a self-signed code-signing certificate, "Collie Local Signing", to the login
keychain, and the packager signs each bundle with it. macOS keeps grants such
as microphone access against that signature, so they last across builds.
Without it the packager signs ad hoc, with a warning, and each build must be
allowed again.

Pass `--binary /absolute/path/to/collie` to package a native build of this
source version. The packager checks the executable before creating the bundle.
Every bundle gets `assets/Collie.icns` for the Dock and Finder. Run
`./scripts/make-icon.sh` on a Mac after updating `assets/icon.png`. The source
is a 1024 × 1024 RGBA PNG with an 824-pixel tile centered on it. Commit the
source alongside the regenerated icon and `assets/logo.png`.
Run `target/debug/collie --version` to identify a build without opening it.
From a Mac terminal, `open -na "/absolute/path/to/Collie VERSION.app"`
launches that version in a new window even if an older version is open.
Add `--args --profile preview` to open it with separate local Command
settings, including the panel sizes, selected terminal, and repository pins.
The profile name appears beside Collie. Both windows connect to the same
server, so terminals and actions such as archiving a task are shared.
The app bundle points to the token file on your Mac. To package the demo,
use `--demo` in place of the connection options.
To build a new version with the same connection settings as an existing
packaged app, use `./scripts/package-mac.sh --from-app "/path/to/old.app"`.
The new bundle uses the version in the new source. The original stays in
place, and the HQ token file stays at its configured path.
If the bundle's HQ port forward ends, Collie tries to reopen it through the
configured Rex socket and keeps displaying the last loaded workspace data.

To open Collie directly from Finder or the Dock over SSH, package it with an
existing SSH destination or host alias. OpenSSH uses the Mac's SSH config,
agent or key, and known hosts. Confirm the host and finish SSH setup from a
terminal before launching the app.

```sh
./scripts/package-mac.sh --ssh YOUR_SSH_HOST \
  --remote-socket /run/user/1000/rex/server.sock \
  --hq-token "$HOME/.config/collie/hq.token"
```

Use `--remote-socket` for the Unix socket on that Rex host. Omit `--hq-token`
for a terminal-only app. The direct SSH bundle opens both forwards itself
and reconnects when SSH drops. Each launch gets a private Unix socket and an
independent loopback HQ port. It can run with Rex.app closed.

## Try it

The connection indicator distinguishes a terminal-only profile from an HQ
interruption. If HQ is recovering while Rex stays connected, the workspace
tabs remain available and connection details show the age of cached attention.
Once HQ is connected, its background reads can miss one check without changing
the connection indicator. Repeated failures show **HQ recovering**.

1. In **Command**, expand a space to see its shells, or choose a task under
   **Agents**. On touch screens, selecting an agent hides the shell row.
   Return to a shell from **Spaces**. The tabs switch between the current space's
   shells or show shells across spaces. Agent terminals stay in the Agents
   list. The top navigation shows the four available layouts.
   Open **Sidebar options** to group the agents by space or by status.
   The same action is available in the command palette.
   Spaces and Agents scroll separately. With a sidebar row focused, use the
   arrow keys to move, **Tab** to switch sections, and **Escape** to focus the terminal.
   **Return** folds or unfolds a space's shell list in the regular sidebar.
   Use **Shift-Up** or **Shift-Down** to move the focused space, shell tab,
   or agent. Space and shell tab moves update the order shared by Rex
   clients. Their right-click menus also offer move and rename actions.
   With Rex API revision 24, **Move tab to Space…** in the command palette or tab
   context menu moves the running tab to another Space. Agent reports and PR
   links follow the task. **Undo terminal close** in the palette restores a
   recently closed ordinary terminal with its process still running, while Rex
   holds it for about a minute. Archive and resume handles tracked agent tasks.
   **Left** folds Settled or Archived. **Right** opens the section, then moves to its first row.
   Use **Right** on an agent without linked PRs to preview its terminal and
   keep the sidebar cursor. Press **Enter** to focus the terminal.
   Use the **Spaces** disclosure to give Agents more room. It remembers its
   state per profile. On desktop, shell tabs remain above the terminal.
   Tracked Claude and Codex tasks move to **Working** after a prompt. A completed
   reply appears under **Done** until you open the task or click its terminal.
   The time beside a tracked task shows how long it has been working or how
   long its newest reply has been unread. Idle tasks with confirmed open PRs
   stay visible under **Waiting on**. The task row
   surfaces changes requested, failing checks or conflicts, and unread feedback
   ahead of routine PRs when several are linked. **Shift-R** on a focused agent
   opens its review with that same agent alongside the patch.
   Reorder a focused task row with **Option-Up** and **Option-Down** (**Alt**
   on Linux). In **By status**, untimed
   holds use this order and timed holds follow in deadline order. Hover a timed
   hold for its deadline in the Rex host's timezone.
   Pin a task you want to keep in view with **Shift-P** on its focused row,
   **Pin to top** in its right-click menu, or **Pin this task to the top** in
   the command palette. In **By status**, pinned tasks gather under **Pinned**
   above every other group and stay there whatever their state. Each row's mark
   and second line still show whether it needs you, works, or waits. In
   **By space**, pinned tasks lead their space and show a pin. Pinned tasks keep
   your Option-Up and Option-Down order and take the first shortcut numbers.
   Pins are saved with your Command settings.
2. Select a terminal and start typing after it opens. A click inside the
   terminal requests size control when no other client owns it. If another Rex
   client sets the size, you can still type and paste. Choose **Resize here** to
   transfer size control. For a shared grid that's larger than the window,
   swipe sideways to pan across it, or hold **Option** (**Alt** on Linux)
   while scrolling to pan vertically. Typing brings the live cursor into view.
   Open the connection indicator to see the current terminal grid size.
   The terminal's scrollbar shows where you are in its history. Drag the
   thumb or click the track to navigate long output. With the scrollbar
   focused, use **Page Up**, **Page Down**, **Home**, or **End**.
   **Escape** returns focus to the terminal.
   Terminal apps that request mouse reporting receive clicks and drags.
   Switching spaces mid-drag releases the pointer in the original terminal.
   Hold **Shift** to select and copy text in those apps.
3. Use **Find** to search open terminals and archived conversations by task,
   provider, space, folder, wait note, or status. Use the arrow keys to pick a
   match and Return to open it or resume the same archived conversation.
   Matches show their provider, workspace or archived checkout, and any wait
   note. Archived matches also show when the conversation was closed.
   With the search empty and **All** selected, the most recent other live
   terminal comes first, marked **Previous**. Open Finder and press Return
   to switch back. Typing a query or choosing a filter restores the usual
   ranking. Finder also accepts short subsequences of task, space, or folder names.
   Choose **Commands** to search actions and **Tasks** to return to Finder.
   Both searches keep their own text until you leave search. Use **Page Up**
   or **Page Down** to move through tasks or commands one page at a time.
   Page keys stop at the ends of the list. Arrow keys wrap around.
   On Mac, **Command-K** opens Finder, **Command-1** through **Command-9** select
   tabs in the current space, and **Command-I** toggles the inspector. On
   Linux use **Control-Shift** in place of **Command**.
   With an inspector tab focused, use **Left** or **Right** to change tabs,
   and **Home** or **End** to jump to the first or last tab. Collie remembers
   the tab you choose in each profile.
   **Command-Option-1** through **Command-Option-9** open numbered agents from
   any layout. **Command-Backslash** cycles focus among the panes of the current workspace. Open
   **Shortcuts** or press **Command-/** to see the keys for your current view.
   **Command-Shift-L** cycles through the workspaces in toolbar order
   (**Ctrl-Shift-PageDown** on Linux).
   With the workspace tabs focused, use **Left** and **Right** to choose a tab
   and **Return** to open it.
   **Command-Shift-P** opens the command palette (**Ctrl-Shift-Space** on
   Linux). In Review, search for **Native diff**, **Open tuicr**, or
   **PR details**. In Today, search for **Copy brief**, **Edit brief**, or
   **Refresh brief**.
   Type an action or key combination to filter the list, and press **Escape**
   to return to the pane you were using.
   Open **Settings** in Shortcuts to toggle **Panel hints** for this profile.
   Choose **Shortcuts** to return to your filtered list.
   Use **Size** there or **Command-Option-Minus**, **Command-Option-Equals**,
   and **Command-Option-0** to adjust or reset the interface size for this profile.
   Open **Theme** in Shortcuts Settings or search **Interface theme** in the
   command palette. Choose **Rosé Pine Moon** (the default), **Graphite**,
   **Warm Charcoal**, **Paper**, **Rex Dark**, **Moshi Dark**, **Kanagawa Wave**,
   **Midnight** (navy and cyan), **Ember** (plum and coral), or **Porcelain**
   (cool white and teal). The choice is saved per profile.
   Collie immediately repaints open terminals, including scrollback, using the
   theme's background, text, cursor, selection and standard ANSI colors. The
   theme also covers space icons, status indicators, code syntax and diffs.
   Collie adjusts low-contrast text on themed surfaces. Programs that set
   their own terminal defaults keep them. Authored reports keep their own colors.
   Turn on **Journal** under **Settings** to keep a local record of workspace focus,
   agent waiting times, Ctrl-A shortcuts and consumed unbound keys. It records
   outcomes for Finder, Shortcuts, launch forms, Repos and Park task, and each
   control you choose by pointer or keyboard: buttons, chips, menu items, rows
   and cards, command palette commands, and terminal links opened inside Collie
   or in the browser. A control is recorded by its name alone (`wait-save`,
   `sidebar-task`), never the ID, PR, path or title it acts on.
   Terminal input, dialog text and workspace names stay out of the journal.
   Each profile writes its own daily JSONL files
   under `~/Library/Application Support/Collie` on Mac or
   `${XDG_STATE_HOME:-~/.local/state}/collie` on Linux.
   Run `python3 scripts/journal-summary.py` for the last seven days of
   completed focus intervals, quick pane switches, shortcut use, the controls
   chosen most, and agent waits. Use `--days` to change the window, `--profile` to select a named
   profile, or `--json` for aggregate data. The summary stays local and omits
   task identities.
   Ask a Claude or Codex session in this checkout to use
   `skills/collie-retro/SKILL.md` for a retrospective. The workflow reads the
   local summary and your last two retrospectives, presents evidence and
   cost for each suggestion, and saves your explicit choices in the profile
   only after you respond.
   Enable **Ctrl-A prefix** under **Settings** to use two-key shortcuts from any focus in
   every view: a terminal, the sidebar, Epic, Review, a text field.
   Pause after **Ctrl-A** to see what you can do from there, in layers from
   the most specific: the focused item (an agent row, a story, a pull
   request), the panel it's in, then the prefix's own keys.
   They stay up until you press a shortcut, or **Esc** to close them.
   Away from a terminal, **Ctrl-A** then **Left** or **Right** moves between
   the view's panes.
   Press **Ctrl-A** then **S** for Finder, **F** for Repos, or **?** for help.
   Press **Ctrl-A** then **N** or **P** to move between agents in sidebar order.
   Press **Ctrl-A** then **A** for Command, **T** for Today, **R** for Review, or
   **E** for Epic.
   Press **Ctrl-A** then **O** to focus the Command sidebar, the selected PR in
   Review, or Triage in Today. Repeat in the Command sidebar to switch between
   Spaces and Agents, or in Today to move between Triage and Brief.
   **Ctrl-A** then **R** opens the PR being reviewed by the active Claude or
   Codex task. From other terminals it opens the Review workspace.
   **Ctrl-A** then **E** from a linked terminal in Review opens the Epic that
   agent drives. Use **Back** in Epic to resume the review.
   In Command and Today, use the prefix before an **arrow** or **H/J/K/L**
   to focus a split pane, **%** to split right, **"** to split down, or **Z**
   to zoom. Use **Ctrl-A** then **/** to search the focused terminal's output.
   Use **Ctrl-A** then **Shift-arrow** to swap with the neighboring pane while
   keeping focus on the same terminal. On Mac, **Command-Option-Shift-arrow**
   also swaps panes.
   In a tiled split, drag the active pane's header grip to another pane's
   center to swap or to an edge to dock there. **Esc** cancels the drag.
   Press **Ctrl-A** then **Ctrl-L** to return to the last view or **Ctrl-P** for
   the last space. **Esc** or **Ctrl-G** cancels the prefix.
   Press **Ctrl-A** twice to send it to the shell, or to a text field.
   On a Mac with the dotfiles recorder installed, **Ctrl-A** then **Shift-R**
   runs `rec full`, as the tmux prefix does: the first press starts a meeting
   recording, and the next stops it and transcribes it into your notes. The
   command palette offers the same as **Start a meeting recording** or **Stop
   and transcribe the recording**. Collie shows when the recording starts or
   stops. macOS counts the recording as Collie's, so the first recording asks
   for Collie's microphone access before `rec` starts. If the recorder fails,
   or the access is denied, a card says why and stays until it's dismissed, with
   **Microphone settings** to open the right System Settings pane.
   **Sidebar** (**Command-Option-S**) hides or restores Spaces and Agents.
   Its visibility and width are saved independently of the inspector. On a
   narrower sidebar, Spaces and Agents become a compact rail. Drag the divider
   inward to use it and select **Expand** to restore the usual width. Command
   tucks away the inspector when both panels would leave fewer than 80 terminal
   columns. Open it on demand with **Inspector** or **Command-I**. The saved
   inspector layout returns when the window has room. On a task with open
   requests, the terminal header shows their count while the
   inspector is hidden. Select the count to open the oldest request in Activity.
   On a narrow Command window, **Actions** reveals Split, Pin, and Zoom controls.
   Choose **Hide side panels** there or in the terminal's context menu to give
   the terminal the full width. **Show panels** brings back the previous layout.
   **Command-Option-Backslash** switches between the two.
   **Command-Option-L** returns to the last layout and terminal, and
   **Command-Option-P** returns to the most recently used other space. Both skip
   closed terminals. Press either shortcut again to return where you started.
4. **+ Space** (**Command-N**) creates a Rex session. **+ Terminal**
   (**Command-T**) adds a shell in the current space, using the active
   terminal's working directory when available. New shells focus their input
   as soon as the view opens. Choose **New agent…** from **+ New** to launch a tracked Claude or Codex session when
   HQ is connected. **Close** asks before ending a terminal and its process.
   In **New task**, use **Choose repo** to reuse a workspace or start one in a
   project folder. You can compose an optional multiline first message for
   either provider. **Command-Return** starts the task.
   Choose **Shell** or press **Ctrl-T** in the dialog to open a plain terminal
   in the selected folder. With the terminal prefix enabled, **Ctrl-A** then
   **Shift-C** opens the terminal dialog directly.
   To keep a new task alongside the current pane, use **New agent in a split**
   in the Command palette or press **Ctrl-A** then **Shift-A**. The launcher
   shows **Right split** as the destination and accepts Claude, Codex, or a
   plain shell. Tracked splits require the matching HQ version on the Rex host.
   Use **Check checkout** in the close confirmation to inspect local changes
   and linked worktree status. **Close task and clean up** previews the exact
   terminals, waiting notes, local tuicr reviews, and linked worktrees on the
   Rex host. Press **Shift-X** from a focused task row, or **Ctrl-A** then
   **Shift-X** in the terminal with the prefix enabled, to open that preview.
   Use **Up/Down** to move between optional steps and **Return** or **Space** to
   toggle the focused step. Tab to **Close task** to confirm from the keyboard.
   On Linux, the preview also lists identified detached descendants of those
   terminals. If one stays alive after a graceful stop, its checkout stays in place.
   The preview keeps protected worktrees and gives a reason for each one,
   including Git refs, local commits, or Git settings stored only in that worktree.
   When the host can only inspect some local processes, press **Y** after
   selecting a worktree to confirm that step. A linked GitHub PR can verify a
   squash or rebase merge when the head commit and the default branch's
   configured remote repository match the checkout. Cleanup keeps Git branches
   and archives the conversation so Claude or Codex can resume later in the
   original space or an open space for the exact remaining checkout.
   Use **Cleanup results** on the archived conversation to check which steps
   completed and which items were kept. A retained worktree offers **Copy path**
   and **Open shell**. HQ verifies any separate holding folder before offering
   to open a shell there. **Recovery folder** stays available from Activity
   after Resume and from Archive after another close. **Recheck remaining
   work** opens a fresh preview from a partial result. Use **Older result**
   and **Newer result** to read earlier attempts.
   If the conversation was already archived, **Clean up worktree** previews its
   recorded checkout and local review. This uses the same Git and usage checks.
   Cleanup keeps checkouts assigned to a later conversation or switched to a
   different branch. Resume falls back to the verified main checkout in those cases.
   **Hide older** previews the matching conversations closed at least seven
   days ago. The search and provider filters also apply to this list.
   Restore any of these conversations from **Hidden**.
5. Use the right pane icon to toggle the Inspector. It returns focus to the
   terminal when hidden. Use **Left/Right** on the Inspector heading or its
   **⋯** picker to switch panels. **From agents** shows questions, waits and recent
   replies on one flat surface, with a request's **Terminal** and **Resolve**
   buttons showing only while it is pointed at or focused (Return and X do the
   same). One quiet line under them opens the rest: closed requests, the task
   **Report**, the task's PRs, and **Details** for the working directory and raw
   program reports. The sidebar and terminal header name the task, so the
   inspector doesn't repeat its title in **This task**.
   Use **Link PR** in the PR view to add a link; for a task with no PRs, the
   footer's **Link PR** opens it ready. Select a PR in the **Task** scope of the
   PR inspector to unlink it.
   **PRs** shows the current task’s links, checks, and open feedback. **Space**
   includes other tasks in the same space and lists all owners of a shared PR.
   Use **J/K** to select a PR, **Enter** to open it in Review, **D** to mark new
   feedback on your PR seen, **O** for GitHub, and **G** to refresh its details.
   The shown agent lists up to four open PRs in the sidebar. Press **Right**
   on the agent, then **Up/Down** to preview each PR in the inspector.
   **Enter** or **Right** moves keyboard focus into that PR's inspector.
   **P** opens it in Review, **O** opens GitHub,
   and **Left** returns to the agent and the previous Inspector tab.
   Other agents show up to three open PR marks, with new feedback or checks
   on the left and the review verdict on the right. Hover for the details or
   click the marks to see that agent’s PR inspector.
   Press **P** on a sidebar task to open its only PR or focus its PR list.
   **Git** shows the active checkout, branch, and staged, unstaged, untracked,
   or conflicted files from the terminal's working directory. Select a changed
   tracked file to compare only its staged or unstaged patch in Review.
   **All staged** and **All unstaged** open the corresponding checkout-wide patch.
   Select an untracked file to review its contents as a new file.
   Select a conflicted file to compare the working copy with **Base**, **Ours**,
   or **Theirs** while resolving a merge in your terminal. For a missing
   version, Review shows the working file as an addition against that side.
   In an unstaged, untracked, or conflict patch, select a working-copy line
   and press **E** or choose **Open in editor**. HQ verifies that the line
   still matches and opens it in a new editor tab in the same Rex space.
   When the patch comes from a tracked Claude or Codex terminal, **Agent**
   shows that conversation beside or below the patch. The open patch follows
   the conversation when it moves to another terminal in the same checkout.
   Press **?** to copy the
   selected line with its Git context, or **!** to copy its hunk. Either
   shortcut focuses the agent when one is available.
   **Patch options** includes context and refresh controls. Context cycles
   through Git's default, 12, and 40 unchanged lines. **G** refreshes the
   focused patch. Refreshing or changing context keeps your file and line in view.
   The Git inspector remembers the last patch for each task and checkout.
   **Resume patch** restores the file and context after a restart, follows a
   unique matching line, and stays with a tracked conversation when it moves
   between terminals. Hover over it to see the saved file and any pinned
   branch comparison commits.
   Use **Compare branch** to choose a local or remote-tracking branch and review
   the commits on the current HEAD since the shared branch point. The comparison
   uses the local Git history and leaves the checkout and index alone.
   **Review two branches** lets you choose both the topic and base.
   The picker labels local and remote branches when their names match.
   **Native diff** opens the topic's committed changes from the shared branch
   point in Review and keeps the current checkout in place. Both native
   comparisons keep the displayed commits when you change context or resume
   the patch. **G** resolves the branches again. **tuicr** opens a Rex
   tab in the current space at the resolved commits and reuses the tab when
   that pair is still open. If you enabled the terminal prefix, press
   **Ctrl-A** then **B** from a Command terminal to open the picker.
   **Open lazygit in a split** in the Command palette, or **Ctrl-A** then **G**,
   opens lazygit beside the active terminal in its Git checkout. Install
   lazygit on the Rex host and use the matching HQ version.
   **Line counts** shows staged and unstaged additions, deletions, and
   binary changes for the checkout and its tracked files.
   **Find files** searches paths and rename sources across the host's change
   list. Use **Up/Down** to select a match and **Return** to open its patch.
   **Other worktrees** lists sibling checkouts on the Rex host. Select an
   available checkout to open its shell or reuse a terminal already at that path.
   **Archive** filters archived Claude and Codex sessions by provider, task
   title, checkout, saved update, or parked note. With search focused, use
   **Up** and **Down** to choose a session, **Page Up** and **Page Down**
   to move a page at a time, and **Enter** to resume that conversation.
   Visibility, grouping, and fold preferences are saved on this
   device. Drag either Command divider to resize its pane. On a focused
   divider, the arrow keys adjust its width and Home restores the default.
   Rename a space from **Activity**, or open **Actions** above the active
   terminal to rename its shell or agent. You can also rename an agent from
   **Archive**. Task names carry over when you resume Claude or Codex. A task
   that nobody named (its name is still "Claude · folder") takes the name Claude
   gives the conversation, or Codex's thread name, and follows it as it
   changes. A name you choose stays: a rename in Collie or with
   `collie-hq rename`, or `/rename` in Claude, whichever is latest. So does a
   name the launch gave. Codex's `/rename` names an unnamed task, but doesn't
   replace one you chose, since Codex records its own titles the same way.
   Collie remembers the last terminal for the next launch.
   **Pin terminal** (**Command-Option-J**) keeps its output visible when you switch
   to another shell. Scroll its shell history independently. **Make active**
   swaps the pinned and active terminals.
   **Split right** (**Command-D**) and **Split down** (**Command-Shift-D**)
   create a shell beside or below the current pane in the same Rex tab. Click
   a pane or use **Command-Option-arrow** to focus it. The shortcut tries the
   current tiled or floating group first, then panes in nearby layers. **Zoom pane**
   (**Command-Option-Return**) enlarges it in Collie until you restore the split.
   The selected shell tab shows **Z** while its pane is zoomed.
   The other visible panes keep showing their output while you type in the
   focused terminal. Collie remembers the focused pane when you switch tabs.
   Use **Rename tab** in Activity to name a split as a group.
   Double-click a shell tab to rename it, or right-click it for rename and
   move actions. With a tab focused,
   **F2** renames it and **Option-Left/Right** changes its saved Rex order.
   Drag a shell tab to reorder it within its Rex space.
   When shells are available in other Rex spaces, the tab strip defaults to
   all spaces. Use **Command-Option-T**, terminal **Actions**, or the command
   palette to switch between the current space and all spaces.
   On touch screens, selecting an agent hides the shell row. Expand a space
   in **Sessions** and select a shell to see its tabs again.
   When that view has no shell tabs, **+ Terminal** moves into the active
   header. You can still show shells from other spaces when they exist.
   Agent-only tabs are available in the **Agents** list.
   Numbered tab shortcuts follow the visible order.
   Scroll vertically over the tab strip to switch tabs. Swipe
   horizontally to reveal more tab labels.
   Drag between terminals to resize their saved Rex split. On a focused
   divider, use the appropriate arrow keys or **Home** to divide the space evenly.
   Confirming a close returns input to the neighboring pane or tab when one
   is available in the same space.
   **Control-Tab** and **Control-Shift-Tab** move through shell tabs.
   On Mac, **Command-Shift-]** and **Command-Shift-[** also work.
   **Command-Option-[** and **Command-Option-]** move through spaces.
   Use **Command-Option-N** and **Command-Option-B** to step through visible
   agents. **Command-Option-U** goes to the next agent who needs input, and
   **Command-Option-O** goes to the next new reply or finished wait. From the
   focused sidebar, use **1-9** for numbered agents, **/** for Finder,
   **V** for grouping, and **R** to rename the focused space or task. Use **C**
   to start an agent from that workspace, **T** for a shell, **W** to park,
   **U** to clear its wait, **P** for a linked PR, and **X** to confirm closing.
6. Scroll inside a terminal to read its history or scroll a full-screen program.
   **Back to live** returns from scrollback to the current terminal output.
   In a split or pinned preview, it returns that pane to live while the active
   terminal keeps the keyboard.
   **Command-Plus**, **Command-Minus**, and **Command-0** adjust or reset the
   terminal text size. Collie saves the size on this device.
   Collie uses the cursor shape and blink mode set by the terminal program. Only
   the focused terminal in the active window blinks.
   Choose **Find output** from terminal **Actions** or press **Command-F** on
   Mac to search the active terminal's scrollback. Reopening Find in the
   same terminal restores its last query for this app session. Use **↑** or
   **Return** for older matches and **↓** or **Shift-Return** for newer ones.
   **Escape** returns focus to the terminal. On touch screens the search
   field takes the composer’s place. **Done** brings back your unsent draft.
   Click the connection status in the toolbar to see the Rex host, HQ status,
   and the IDs of the selected session and terminal.
   Drag to select output or double-click a word. Copy with **Command-C** on
   Mac or **Control-Shift-C** on Linux. Right-click for **Copy selection**,
   **Paste**, and **Find output**. Right-click an underlined terminal web link
   to copy its address or open the displayed host in your browser.
   With HQ connected, **Control-V** saves a clipboard image on the Rex host
   and pastes its file path into the focused terminal. With no image,
   **Control-V** goes to the terminal program. HQ keeps these PNG files
   private and removes them after a day.
   Click the connection status and choose **Reconnect** after a connection
   failure. Collie reopens the last selected terminal when it is still available. Input with uncertain delivery is never
   replayed.
7. Choose **Browse repositories** in **Sidebar options** or press
   **Command-P** to open a project folder on the Rex host.
   Pick an existing workspace or create a new one with a shell in that folder.
   **Pin** keeps a folder at the top of Repos. Recently opened folders follow.
   You can type an absolute host path. With HQ connected, Collie searches for
   checkouts and linked worktrees under `$COLLIE_PROJECTS_DIR`, `$PROJECTS_DIR`,
   or `~/dev` on the host, in that order. **Rescan** refreshes the inventory.

Collie retries automatically after a Rex interruption. Choose **Retry now**
in the terminal or under **Servers** to skip the wait for that server. A
late retry leaves a recovered session intact. **Reconnect** in connection
details deliberately restarts the connection. **Catalog delayed** means
Collie is retrying the session list. An attached terminal stays usable while its Rex control connection is
healthy. If the SSH tunnel from `scripts/run-mac.sh` itself exits,
quit and rerun that launcher to establish a new tunnel.

## Agent usage

On wide desktop windows, choose **Usage** beside the connection status.
At any width, search Commands for **Agent usage**. On Android open
**Details → Usage**. When several HQ servers are connected, switch between
their account limits inside the dialog without switching terminals.
Use **Home**, **End**, **Page Up** and **Page Down** to read long lists in
Usage and Settings. If a refresh fails, Collie shows the error above the
last available reading. Choose **Refresh** to try again.

Opening the dialog can reuse the last Codex reading for 45 seconds. With
the matching HQ installed, **Refresh** requests a fresh reading. Claude
limits come from the last status line update on that host. See
[Android account limits](android/README.md#account-limits) for setup.

## Agent questions, waits, and reports

Run the HQ service under the same account as Rex. On a Mac that runs its own
Rex server, use `./scripts/install-hq-mac.sh` (see
[Run Rex on the same Mac](#run-rex-on-the-same-mac)). On Linux with a systemd
user manager, use the commands below. Before upgrading an existing HQ,
you can run `python3 scripts/test-hq-schema.py --check-copy ~/.local/state/collie-hq/attention.sqlite3`
to test the migration on an in-memory copy. This leaves the original database
unchanged. Keep a separate backup before upgrading. If HQ reports a database
version newer than it supports, update the host and all its Python modules
together. Leave the database version intact.

```sh
for module in scripts/hq_*.py; do
  install -D -m 644 "$module" "$HOME/.local/bin/${module##*/}"
done
install -D -m 755 scripts/hq-host.py "$HOME/.local/bin/collie-hq"
install -D -m 644 scripts/collie-hq.service "$HOME/.config/systemd/user/collie-hq.service"
systemctl --user daemon-reload
systemctl --user enable --now collie-hq
```

On a host that ran HQ as Rune Rex, stop the old service before installing,
because it still holds port 8765. After installing, link the old command name
so agents started before the rename keep reaching HQ from their hooks.

```sh
systemctl --user disable --now rune-rex-hq
rm -f "$HOME/.config/systemd/user/rune-rex-hq.service"
# Install as above, then:
ln -sfn collie-hq "$HOME/.local/bin/rune-hq"
```

On first start, HQ moves `~/.local/state/rune-rex-hq` and `~/.config/rune-rex`,
which holds `today.json` and `review.json`, to their Collie paths and leaves
links at the old ones. A Mac that reaches this host over SSH keeps its copied
token where it was, so rebuild its app with
`./scripts/package-mac.sh --from-app OLD.app --output "$HOME/Applications/Collie.app"`.

After updating an existing installation, run `systemctl --user restart collie-hq`
to load the new host code.

Rex preview.25 and 1.0.1 supply the block ID in new terminals. Update older
HQ installations before upgrading Rex so agent hooks and report publishing
can resolve the session from that block.

The service listens on `127.0.0.1:8765`. State and the private API token live
in `${XDG_STATE_HOME:-$HOME/.local/state}/collie-hq`.
Use an authenticated SSH connection to copy the token to a user-only file
on the Mac. Point the app to it when starting the port forward.

```sh
export COLLIE_HQ_TOKEN_FILE="$HOME/.config/collie/hq.token"
./scripts/run-mac.sh --ssh YOUR_SSH_HOST --hq-port 8765
```

If you already connected to the host in Rex.app, `scripts/run-with-rex.sh`
can reuse its SSH socket and bring up the HQ port with the Rex CLI. Set
`COLLIE_SOCKET` to the socket and, when running from a source tree, set
`COLLIE_CLIENT` and `COLLIE_BINARY` to the two executable paths.
Each launch picks a free local HQ port. Set `COLLIE_LOCAL_HQ_PORT` to use a
specific local port.

Run these commands inside a Rex terminal to associate them with that task.

```sh
collie-hq ask --key review-request-1 "Should this PR include the migration?"
collie-hq ask --notify "Please review the migration plan."
collie-hq ask --context "The rollout is reversible." \
  --option "canary=Release to a small group" --option "all=Release to everyone" \
  --recommend canary "Which rollout should we use?"
collie-hq decided "Keep the old API route available during rollout."
collie-hq fyi --key test-run "The migration tests passed."
collie-hq pins
collie-hq answer last --answer "Start with the canary group."
collie-hq pins --all --json
collie-hq wait --seconds 600 "Check the review in ten minutes"
collie-hq wait --until "tomorrow 9am" "Check after standup"
collie-hq wait --until-cleared "External handoff"
collie-hq wait --until-cleared --link 'https://example.slack.com/archives/C0123/p1764600000123456' "API sign-off"
collie-hq wait-pr owner/repository#42 --for approval --note "Check the API changes"
collie-hq show-wait
collie-hq clear-wait
collie-hq update-task "The migration passed its tests. Ready for review." \
  --decision "Keep the old API route available during rollout"
collie-hq publish-report /path/to/overview.html
```

**Pins** lists the current conversation's open questions and approvals first,
followed by decisions and FYIs. Add `--all` for resolved questions or
`--limit` for a longer history. Reply or approve in the provider terminal. Use
`collie-hq answer` with the question ID or `last` to record a reply in HQ.

Switch **From agents** between **All** and **This task** in the Command
inspector. Press **Down** on Activity to enter the list. **Up/Down** or
**J/K** move between questions, waits, and **Catch up**. **Return** shows the
focused terminal and keeps a parked wait in place. **X** resolves a focused
question, and **Escape** returns to the sidebar.
Collapse **Parked waits** to see their count and the next timed deadline.
Ready waits appear above **Catch up** in either state. Collie remembers this
choice for the profile.
Options included by Claude or Codex appear on the question.
Use the provider's terminal to answer its prompt.
New questions from the provider hooks also appear under **Notifications**.
Choose **Open notifications** or **Search notifications** in the command
palette from any workspace. Search matches loaded titles, messages and
sources. Turn on **History** to include dismissed alerts.
On Mac, enable **Mac alerts** in Notifications to receive banners for agent
requests and ready waits while Collie is in the background. Choosing a banner
follows the same request or wait as opening it inside Collie.
Use `--notify` on a handwritten ask to send the same alert. Opening it
reveals the question in Activity. Press **Y** on a request to copy its text,
context, and choices. Resolve a question from Activity after you have answered it.

A final Claude or Codex reply can open question cards from its trailing prose,
a ❓ marker, or a heading such as **Decisions for you** or **Open questions**.
HQ keeps the latest six, along with question labels and explicit recommendations.
The next prompt in that conversation clears those reply cards. Questions
from provider dialogs and handwritten asks have their own lifecycle.

**Where it stands** shows the summary and decisions published with
`collie-hq update-task`. When no summary has been published, it shows a
short excerpt from the provider's latest completed reply. The host keeps at
most 60 reply excerpts.

### Turn briefs

With turn briefs on, a small model reads each enabled conversation's completed turn and
writes what you need to get back into the session: where it stands, the calls
the agent made on its own that you may want to veto, and what it asks you, each
question with the context, options and recommendation that make it answerable.
Its questions enrich the cards found in the reply's text, and its summary and
decisions show under **Where it stands** until the agent publishes a newer one.
A Claude conversation resumed in Collie can get a brief of the reply it ended on.
Codex briefs use the final reply from each completed turn while enabled.
Turn them on in `turn-briefs.json` in the Rex host's
Collie configuration directory:

```json
{
  "enabled": true,
  "sources": ["claude", "codex"],
  "provider": "claude",
  "model": "claude-haiku-5-5",
  "effort": "low"
}
```

`sources` selects which conversations get briefs and defaults to `["claude"]`.
`provider` selects the writer and is `claude` (the default, Claude Haiku at low effort) or `codex`,
which runs a GPT model through `codex exec` and needs `model`. Briefs run one at
a time on your own Claude Code or Codex login, with no tools, settings files,
hooks or saved session, and a failed brief is tried again after ten minutes.
HQ logs each brief. A queued Codex reply excerpt stays in HQ's local database
until the brief succeeds or a later turn replaces it.

A request you resolve or dismiss from Collie is kept as an example of one that
wasn't wanted: what it said, whether the reply parser, a turn brief, an agent's
question tool or `collie-hq ask` made it, and for a reply's cards the turn they
were read from (and the brief, with its model). `collie-hq dismissals` lists
the latest, with `--source brief` or `--source reply` to narrow them and
`--json` for data, so you or an agent can see where briefs ask too much and
tune their prompt (`SYSTEM` in `scripts/hq_turn_briefs.py`). HQ keeps the last
300, on this machine. In **All** scope,
**Catch up** shows other live tasks with updates. Updates follow their
Claude or Codex conversation through archive and resume. Use
`collie-hq update-task --clear` to remove the published summary and excerpt.
[Claude Stop hook](https://code.claude.com/docs/en/hooks#stop)
[Codex Stop hook](https://learn.chatgpt.com/docs/hooks#stop)

In **This task**, open **notes** in the footer to read up to six recent notes
from `collie-hq decided` and `collie-hq fyi`. The notes follow the conversation
through archive and resume. **Focus terminal** returns keyboard focus to that
conversation. Use `collie-hq pins` for older notes.
**closed** in the footer shows up to six recently closed requests and any recorded
answers from the same conversation.

For an end-to-end example to give Claude Code or Codex, see the
[task report recipe](examples/task-report-recipe.md).

For a report with relative assets, use `collie-hq report-dir` and put the assets
beside `index.html`. `publish-report` replaces the page while keeping its URL.

Published reports support interactive widgets on Android and on macOS with
an updated HQ host. Put the widget's HTML and inline JavaScript in a sibling
file ending in `.interactive.html` and embed it in the report.

```html
<iframe sandbox="allow-scripts" src="meter.interactive.html" title="Usage meter"></iframe>
```

The frame has its own document and can update its own UI. Use the outer
report for Collie Review links, selections, and comments.

On the Mac, click the **Open task report in Collie** link printed by
`publish-report`, or choose **Open task report** in the task's terminal.
If a terminal app captures clicks, hold **Command** while clicking.
Collie resolves the report against the current terminal and its HQ connection.
Use `publish-report --url` to get the portable address for a text handoff.
The report displays its task name and update time. Relative links can open HTML pages
inside the same report directory. **Back** returns to the previous page.
**Command-[** also goes back when the report is open in Command.
**Reload** or **Command-R** refreshes the current page.
Republishing while a report is open refreshes the page you are reading.
If Rex reconnects while you read, the loaded page stays visible. Review links
resume when Collie verifies the same task.
Press **Command-F** in a report or the Browser to find text on the page.
**Enter** and **Shift-Enter** move between matches. **Focus page** in the
command palette moves the keyboard back to the document. **Escape** closes
Find and puts focus back on the page. **Escape** again or **Terminal** returns
to the task.
A task you leave while its report is open shows the report again when you come
back, on the page you were reading. The last report you left keeps its place on
the page. A task you returned to its terminal opens on the terminal.
Use **Copy report link** in the command palette to copy a portable address for
the page you are reading. Nested HTML pages use
`collie://report/<report-id>/<encoded-relative-path>`.
Open the address from the linked conversation or from another app on
macOS or Android to return to that page.
Close **Alerts** or **Rex connection** to resume the same report page.
The native WKWebView displays HTML, CSS, and images within the report's origin
and path with JavaScript disabled. Use **Open local HTML** in the command
palette to open a file from the Mac.

**Command-click** an HTTP or HTTPS link in the terminal, or right-click and
choose **Open in Collie**, to preview it in the Mac's Browser view. The preview
can follow links within the page's origin. The same menu offers the system
browser for pages that need scripts or cross-site navigation. The Browser's
command palette also offers **Open page in system browser**. Ordinary web
addresses resolve from the Mac. Use `publish-report` to open an overview on
the Rex host through Collie's existing connection.
On a local Mac session, click a `file:///` link, such as an overview an agent
wrote, to open it in the Browser view, titled by the page. A file page loads
with read access to its own folder, can't navigate to other files, and runs
no scripts. For a page that needs its scripts, right-click the link and choose
**Open in its default app**, or use **Open page in system browser** from the
page's command palette; **Show in Finder** reveals the file.
With the terminal focused, use **Open last terminal link** or
**Copy last terminal link** from the command palette. These use the last
supported link on the current terminal screen, including in scrollback.
Open a task report link from the linked agent terminal to read it within
Review. Ordinary web links still open in the Browser in Command.

### Share a session

Use **Copy session reference** for an agent or **Copy session link** for a
shell. Open the link inside Collie or paste it into Finder on another device
connected to that server. Pick the matching task or shell. Resumable archived
agents can also appear. A link carries IDs only and grants no access. Run the
reference's HQ command on the originating server. These links work inside
Collie and have no operating-system URL registration.

### Inspect a remote terminal

Choose **⋯ → Terminal details** in Command. Collie asks the selected Rex
server for the current terminal size owner, blocked requests, program recovery
information and listening ports. Use **Refresh** if a client moves or an app
has just started. **Resize here** explicitly transfers control of the shared
grid. This check runs on demand and does not add background polling.

**Preview a running app.** Tap a link like `http://localhost:3000/settings`
on Android, Command-click it on Mac, or choose **Preview from Rex** from
the link menu. You can also pick a listener in Terminal details. Check the
server, port and process, then choose **Open in browser**. For remote hosts,
Collie rechecks the listener, binds a private local port and forwards it over
SSH. The system browser handles scripts and WebSockets. Return to Collie and
choose **Stop** to release the port. Closing the dialog or losing the Rex
connection also stops forwarding. Closing just the browser tab does not.

Choose **Keep open** to return to work with the preview running. **Servers**
then lists each server, remote port and local address. **Open** opens the
root page. Reopen the original terminal link to revisit its path. Use
**Stop** on one entry or **Stop all previews**. Kept previews expire when
their terminal disappears, the connection drops or Collie exits.

Only forward trusted HTTP apps. Other software on the device can connect
to the loopback port while it is open. The first version requires an explicit
port and a TCP listener Rex associates with this terminal on 127.0.0.1 or
0.0.0.0. Public URLs, HTTPS links and ordinary local Mac links keep their
usual behavior. Apps with hard-coded origins or ports may need adjustment.
For static overviews, a task report works without a running server.

**Preview a remote file.** Choose a `file:///` link or a recognized absolute
artifact path such as `/tmp/result.png` or `/tmp/review.patch`. Use an explicit
file URI for spaces and unusual names. Check the host, path and size before
choosing **Download preview**. UTF-8 text is displayed literally (up to
256 KiB). PNG and JPEG previews accept up to 8 MiB and 12 million pixels.
Collie keeps one versioned preview in memory, scoped to this connection,
terminal and path. Reopening checks the version with Rex. A changed file
needs fresh approval. A file without a version is discarded on close.
**Copy link address** remains available on older servers.

**Check recovery before closing a task.** Terminal details asks the matching
HQ host to verify a local provider transcript for this conversation. HQ
checks the transcript header and working folder and returns a status only.
The provider makes the final decision when you resume from **Archive**.
If verification fails, keep the terminal open while checking the provider's
history. A trusted Rex restart command alone cannot establish conversation
continuity. Collie never runs the command from a restart record.
Update `hq-host.py` on each host for transcript checks. Older hosts can
continue to serve terminals and the normal archive workflow.

### Link to a patch

In a hosted task report, link directly to the native patch for a PR associated
with that task. Use a fragment on a page in the same report directory and
percent-encode the PR coordinate and repository-relative path. In Review,
**Command-[** swaps the report and the native patch in the same pane. The
linked agent stays beside or below that pane. With terminal shortcuts on,
**Ctrl-A then V** opens the report and **Ctrl-A then R** returns to the patch.
The report retains your place while parked. Its code links open the patch at
the linked file and line. The command palette also offers **Back to report**,
**Open agent report**, and **Return to patch** when they apply.
Use **Command-P** from a report in Review to return to the diff and choose
a changed file. **Command-F** searches the report. Choose **Find in patch**
from the command palette to return and search the diff.
Patch search starts at the selected code line and wraps within its search scope.

```html
<a href="#collie-review?pr=owner%2Frepository%2342&amp;file=src%2Fparser.rs&amp;line=81">
  Open parser.rs line 81 in Review
</a>
```

Leave out `line` to open the whole file. A link to a line opens just the hunk
that contains it. A line targets the new side by default.
For a finding that spans several hunks, repeat `--also-hunk FILE LINE SIDE TEXT`
when generating the link. The hunk can be in the primary file or a related
file. Use `old` or `new` for the side and quote a distinctive line of code
to verify it. Pass `''` to use the line number alone. Use `--also-file FILE`
to show a related file in full. Review limits navigation to the named files
and resolves repeated references to the same hunk only once.
The Review queue and agent questions start collapsed when you follow a report link.
A single-file finding also hides the automatic file rail. **J/K** move
between linked hunks, including across files.
Choose **Show full patch** to see all PR files and hunks, then **Show linked
changes** to return to the finding. **L** toggles this scope from the diff.
For a finding with several changes, **Shift-C** copies excerpts from its
linked hunks. **Copy linked changes** is also available in **Patch options**.
On a working-tree report, **Show all hunks** expands the fetched files.
Press **Q** in a diff to show or hide questions from its linked agent.
Selecting a question marker opens that question directly.
Use `&amp;side=old` for a removed or original line. **Back to report** opens
the same task report at your reading position. If the conversation moved,
Collie follows the published report to its current terminal. Collie reloads
the page if the source changed while you were in Review.
Swapping back to the diff also keeps your place in expanded unchanged lines.

In a PR patch, right-click a line number or hunk header and choose **Copy
link for report**. The same action in **Patch options** uses the highlighted
line or hunk. Paste the fragment into the report's HTML `href`. Collie
includes short source lines for verification when the link opens. Longer
lines use the line number.
The action also works in staged, unstaged, untracked, and pinned committed
patches. Paste working-tree links into reports for the same checkout.
Right-click selected code and choose **Copy link for report** to link all
the hunks you selected, including selections across files. Use
**Command-Shift-C** (**Ctrl-Shift-C** on Linux) to link the selection or the
currently highlighted line or hunk.

Run `collie-hq report-patch-link` on the Rex host to generate links for
agents or scripts. `--html` escapes the fragment for an HTML `href` attribute.

```sh
collie-hq report-patch-link 'owner/repository#42' 'src/parser.rs' \
  --line 81 --line-text 'return parser.finish();' \
  --also-hunk 'tests/parser_test.rs' 42 new 'assert!(parsed.is_valid());' --html
```

With verification text, Review checks the code on that side of the patch before
highlighting. If the line moved, it follows a unique match in the same file.
If the text disappeared or matches multiple lines, Review explains what
happened and opens the remaining linked changes. It falls back to the linked
file when the finding has no remaining changes to highlight.

For work without a PR, run the same command from the report task's Git checkout
with `--worktree staged`, `unstaged`, or `untracked` and a path relative to
the repository root.

```sh
collie-hq report-patch-link --worktree unstaged 'src/parser.rs' \
  --line 81 --line-text 'return parser.finish();' --html
```

Review reads the patch from the report's Rex terminal. Add
`--also-file src/parser_test.rs` to include another file from the same patch
scope. **Linked files** lists those changes and identifies any missing files.
If the terminal has moved to another checkout, Review shows a message and
leaves **Back to report** available.

For committed changes before a PR exists, use `--worktree committed` and a
local or remote-tracking base branch. The link records the branch point and
HEAD at creation, so later commits and working-copy changes do not change the
patch behind the report.

```sh
collie-hq report-patch-link --worktree committed --base refs/remotes/origin/main \
  'src/parser.rs' --line 81 --line-text 'return parser.finish();' --html
```

A `claude` you type in a Rex terminal is tracked like the sessions Collie
opens. The dotfiles shell runs it as `collie-hq claude`, which starts Claude
with HQ's hooks and launch stamp, so Collie shows its questions, settles it
once its reply is read, and doesn't mark it outdated. Subcommands such as
`claude mcp`, print runs (`-p`), background starts (`--bg`), and a run with its
own `--settings` start as typed. Outside the dotfiles shell, opt in per session:

```sh
claude --settings "$(collie-hq claude-settings)"
```

**From agents** displays open questions. Click another agent’s question to
open its task. The selected question’s **Focus terminal** action moves the
keyboard to the exact Rex terminal so you can answer there.
Claude's hook clears its question when the dialog returns. **Resolve** clears
an individual entry manually. Choose **Park task** from terminal **Actions**
or the command palette to say what the task waits on and when it returns. Its
optional **Link** takes the Slack thread or other page the task waits on, or
one of the links the task keeps, offered as chips below the field. The wait
then shows that link by name, with **Open link**, and the task keeps it after
the wait ends. Under **Return**, **At a time** takes
a duration in minutes,
`2h30m`, or a calendar expression such as `tomorrow 9am`, `Friday 3pm`,
or `at 9`. The preview shows the resolved deadline in the Rex host's timezone as you
edit. **Edit wait** preserves the original deadline when you change the note.
Entering a new relative duration starts it from the new save time.
Timed waits become ready based on host time,
including while the desktop is closed. A ready task keeps saying what it
waited for on its row, such as "Ready · Rollout sign-off". A PR wait HQ named
itself reads "Ready to return", since the PR's mark on the row shows how it stands. If
that PR merges or closes before you return, HQ clears the wait, since there's nothing
left to return for; a wait for the merge itself stays ready. Use **Return to task** (or **Return now**
before the timer ends) to clear the wait and reopen the same live terminal.
**Edit wait** also offers **Clear wait** for the saved wait.
Choose **Until cleared** when the task has no deadline. **At a time** also
offers one- and two-hour presets and a **Tomorrow 9am** preset. Open
**Calendar…** to choose a day and time using the Rex host's clock.
Use **Tab** and **Return** to choose a mode, preset, or calendar control.
**Return** in a text field saves the wait.

In **Park task**, choose **PR changes** to wait for **Approval**, **Merge**,
or **Any change**. You can use a GitHub URL, `owner/repository#42`, or
`#42` in a tracked agent's GitHub checkout. A single linked PR is prefilled.
**Find by branch** shows open PRs for the task's exact checkout. Choosing
one fills the PR field and selects **Any change**.
The host watches even when Collie is closed and outside the Review feed's
working hours. The first successful read establishes the starting state.
When GitHub is unavailable, the wait stays active and shows its status.

Approval requires a human review. A new request for changes, a new check
failure, or closure can also end an approval wait. A merge wait ends on merge
or closure. An any-change wait watches reviews, comments, pushes, and checks.

Ready waits also appear under **Notifications**. Open the associated PR or
return to the agent from there. Archived agents can be resumed from a
notification. **Hide toasts** clears the on-screen cards while keeping them
unread. From a terminal with the optional prefix enabled, **Ctrl-A** then
**D** does the same. Dismissals and the latest 200 notifications survive a host
service restart. Both Claude and Codex use the same host wait commands.
**Command-Option-A** opens or closes the notification center on Mac.
Use **Up/Down** or **J/K** to move through it, **Return** on a card to
open and dismiss it, **D** to dismiss the focused notification,
**Shift-D** to dismiss all from the **All** inbox, or **U** to show dismissed
history. Choose **Needs you**, or press **A**, to focus on agent questions and
approvals.

Review also posts alerts when your PR gets new feedback or when its review
decision changes to approved or changes requested. The first successful read
seeds the queue quietly. A failed feed generates one alert until it recovers.
Team requests stay in the Review queue.
[Claude Code hooks](https://code.claude.com/docs/en/hooks)

## Archive and resume Claude and Codex

Choose **New agent…** from **+ New** to start Claude or Codex. Enter an optional task name and a
working directory on the Rex host. The form defaults to the last provider
launched in this profile. With a session selected, you can start
the agent in a new window there or in a new Rex session. Collie adds only the
hooks for this launch. For Codex, review the Collie hooks in `/hooks` and then
send a prompt to register the conversation. Codex controls hook trust.
[Codex hooks](https://developers.openai.com/codex/hooks)

The **?** beside a task shows its open questions. Click it to open the oldest
question in Activity. An approval keeps its own preview below the task name.
Press **A** on a task row to open its latest approval or oldest question.
Claude and Codex approval cards open the terminal where you can answer the
prompt. HQ clears the card when the matching tool finishes or its turn ends.

HQ records the conversation ID for tracked interactive agents. To start an
agent yourself from Rex, use the Claude settings above, or run
`collie-hq codex-hooks` and merge the emitted entries into your Codex hooks
configuration. Review the Codex entries in `/hooks`.

Claude and Codex resume in their recorded working directory. If a linked
worktree has been removed, HQ uses the main checkout it recorded for that
conversation when available.

HQ starts each terminal it opens, such as a task's agent, a review or an editor,
from your login shell, so it has the PATH your own terminals get from your
profile: Homebrew, `~/.local/bin` and mise's shims. Rex alone would start it
with only the system folders.

Claude and Codex read the hooks HQ gives them once, when they launch, so a
session started before HQ's hooks or its login shell changed misses the newer
ones, such as the hook that links the PRs it opens. Its **Actions** menu then offers **Restart
to update**; other tracked sessions offer **Restart session**. A restart closes
the terminal and resumes the same conversation in a new one at the same tab
position, with the current hooks. The task keeps its PRs, epics, questions,
notes, waits, links and pages. HQ restarts a session only between turns and
with no prompt or approval open, since those end with the process, as do any
background commands the agent still runs. From another terminal,
`collie-hq restart --conversation ID` does the same.

Choose **Archive task…** from the tracked terminal's **Actions** menu and confirm to close it. The
current HQ service verifies the conversation before closing its Rex pane
and preserves any other panes in the tab. **Undo** becomes available after
HQ records the archive. You can also
expand **Archived** below the active Agents list and choose a conversation, or
search the **Archive** tab in the inspector. **Resume** starts the original
provider with the recorded session ID and working directory, then selects its
Rex terminal. If the original space is still open, the terminal returns to
its last recorded tab position. Cleanup records the live position before
closing the task, including a tab that you just moved. The agent keeps its
order in the Command sidebar. HQ preserves the conversation's wait, report
link, and open questions if its terminal closes or starts a different
conversation. With Collie and the HQ helper updated together, live questions
and waits arrive while Archive loads its own pages. An in-progress resume
holds the conversation while HQ checks
its processes. Repeated clicks reuse the tracked live terminal once it
starts. On Linux, HQ briefly waits for the process from the exact previous
terminal if it is still exiting. Archive also checks for
live provider processes and reuses a verified Rex terminal for the same
conversation. A resumed provider uses the same configuration directory HQ
checked on the host. **Close viewer** closes Collie's
terminal for an active Claude background job and keeps the job running.
Resume it from Archive to reopen that same job. Command shows when the
background job is working, idle, or needs input in Claude, including for a
tracked Claude conversation moved to the background from its terminal. If Claude no
longer lists the exact active job, Archive asks you to check Claude's agent view.

Choose **Hide** to move an archived conversation out of the main archive and
Find. Open **Hidden** in the Archive inspector and choose **Restore to Archive**
to show it again. Its wait, report and pin history stay with the conversation.

The archive covers tracked interactive sessions on the connected Rex host.
Both agents can leave durable questions with `collie-hq ask`. Claude's
`AskUserQuestion` and Codex's `request_user_input` hooks also record
structured questions automatically and clear them when the tool returns.
Codex's asynchronous questions stay open until your next prompt. Questions
from a delegated Codex turn also clear when that subagent returns. A working
Codex task shows how many subagents it delegated and how many returned during
its current turn. Review the Collie `SubagentStart` and `SubagentStop` entries
in Codex's `/hooks` to enable the full lifecycle. Both providers surface
approval requests as attention cards. Claude clears an
approval when the tool completes or the turn ends. Codex clears it when the
turn stops or is interrupted. Open the request to reach the originating
terminal, where you can answer the question or decide the approval.
Approval cards contain the tool name. Chat prose and tool arguments stay
in the terminal.

## Current scope

Rex owns terminal processes, tiled splits, and their identities. Command
sends terminal input to the focused pane. Review can show an agent preview beside an independent
tuicr terminal or a native patch. Passive views leave server focus,
ownership, and terminal dimensions untouched. The terminal data connection restores a
Ghostty snapshot and then renders live output, including scrollback and
ordered resize. The view accepts snapshots up to 64 MiB and grids up to
500 columns by 250 rows. Agent status metadata refreshes on its own
connection. The host service stores questions, waits, and report links.

Command shows existing Rex floating layers at their server bounds with
independent terminal input and split resizing. Open **Panes** to minimize or
restore a layer, or move a live pane between tiled and floating layouts.
Drag the top grip to move a floating layer or its bottom-right corner to
resize it. With either grip focused, use the arrow keys and press **Escape**
to return to the terminal.
Automatic updates are future work.
The macOS packaging script produces a locally installable app.

## Compatibility and verification

See [the Collie design system](DESIGN.md) for interaction patterns, semantic
colors, and the steps to rebuild the component board from Rune captures.

- Rust **1.99.1**; Rune pinned to
  `a32440d3cf787e90bb9eafcf6618ea1b67eadfac`.
- The graphics crates are pinned in `Cargo.lock` to Rune's own **30.0.1**
  wgpu set. Keep the lockfile and use `--locked`.
- Linux desktop builds load xkbcommon at runtime. Install `libxkbcommon0`
  on Debian or Ubuntu, and `libxkbcommon-x11-0` when running under X11.
- Rex control API **revisions 19–24**, exercised against **0.1.0-preview.22**,
  **0.1.0-preview.25**, and **1.0.1**. Rex 1.0.1 advertises revision 31 and
  negotiates a compatible revision with Collie. Native terminal close undo
  and tab transfer use revision 24.
- The separate shell creation connection can negotiate revision 31. If
  it drops right after opening a space, tab, or split, Collie can retry
  once with the same request key on the same running server instance.
  Rex returns the existing terminal if it already created it.
- Real Rex smoke checks exercise snapshot decoding, live output, input, resize,
  scrollback on reattachment, agent progress, and cleanup.
- The worker latency harness also drops its private transport and tests
  reconnecting to the selected terminal. Pass a delay in milliseconds per
  direction to model a slower link.
- Zig builds the pinned Ghostty library. If Zig cannot access its package
  mirrors, set `GHOSTTY_ZIG_SYSTEM_DIR` to a directory of the unpacked packages
  for the Ghostty revision locked in Cargo.
- The current Rune pin can render `--snap` captures on this server's llvmpipe
  Vulkan adapter. The `--proof` harness still uses Rune's CPU renderer to
  exercise layout and input routing without a GPU. macOS Metal and WebKit
  checks require a native Mac build.

Run the backend check against a socket you can already access:

```sh
./scripts/smoke.sh /absolute/path/server.sock
```

It creates a disposable session, exercises the same backend the app uses,
and destroys only that session when finished. No model or agent is invoked.
It reads session metadata from the server to verify discovery.

The UI harness drives the real Collie buttons, terminal input routing, and worker
against Rex, then removes its disposable session. Screenshots stay in the
ignored `artifacts/` directory. Build the desktop binary first, then run:

```sh
# Fast offline HQ fixtures with an isolated home.
python3 scripts/check-offline.py

# Deterministic UI fixture rendered by Rune, without a GPU.
COLLIE_DEMO=1 ./target/debug/collie --proof artifacts

# Real UI-to-Rex integration, using a local or SSH-forwarded socket.
COLLIE_SOCKET=/absolute/path/server.sock ./target/debug/collie --proof artifacts

# Permission completion in sh, bash and zsh, including terminals without a session ID.
python3 scripts/test-permission-guard.py

# Disposable Rex server with both provider launch contracts and the Collie UI.
python3 scripts/test-hq-sessions.py ./target/debug/collie

# Installed Codex against an isolated local model fixture.
python3 scripts/test-codex-questions.py

# Installed Claude CLI and an interactive question in a disposable Rex server.
python3 scripts/test-claude-review.py

# A claude typed in a Rex terminal, through the dotfiles shell, starts with HQ's hooks.
python3 scripts/test-terminal-claude.py

# Installed Claude and Codex together with live prompts in Collie.
python3 scripts/test-provider-pair.py ./target/debug/collie artifacts/provider-pair

# Review with disposable Rex, Git, provider fixtures, and the local review tools.
python3 scripts/test-review.py ./target/debug/collie

# PR waits, outages, restarts, and the notification controls in Collie.
COLLIE_PR_WAIT_PROOF=1 python3 scripts/test-review.py ./target/debug/collie

# Review feedback, seen marks, failure streaks, and notification actions.
COLLIE_REVIEW_ALERT_PROOF=1 python3 scripts/test-review.py ./target/debug/collie

# Today with isolated notes, both provider hooks, real Rex, and the Collie UI.
python3 scripts/test-today.py ./target/debug/collie

# Exact Claude background viewers and both providers' original conversations.
COLLIE_TEST_TODAY_CONVERSATIONS=1 python3 scripts/test-today.py ./target/debug/collie

# Today date races and terminal typing while a brief read is delayed.
COLLIE_TEST_SLOW_TODAY=1 python3 scripts/test-today.py ./target/debug/collie

# Git-backed Today actions, concurrent requests, and recovery after HQ restarts.
COLLIE_TEST_INBOX_COMMITS=1 python3 scripts/test-today.py ./target/debug/collie

# Notes editor scopes, inbox line anchors, and live Rex splits.
COLLIE_TEST_TODAY_EDITOR=1 python3 scripts/test-today.py ./target/debug/collie

# Two disposable Rex servers, overlapping HQ IDs, routing and cold restarts.
python3 scripts/test-multi-server.py target/debug/collie /tmp/collie-multi

# A process exit in the selected terminal, followed by input in a surviving terminal.
python3 scripts/test-terminal-exit.py ./target/debug/collie

# The last terminal exits, then Collie creates and attaches to the next one.
python3 scripts/test-terminal-exit.py ./target/debug/collie --empty

# Terminal focus, size ownership, history and wheel input to full-screen tools.
for mode in focus shared wheel full-screen mouse-tracking copy pan; do
  python3 scripts/test-terminal-exit.py ./target/debug/collie "--$mode"
done
```

Run `python3 scripts/test-terminal-exit.py ./target/debug/collie --render-cost`
to measure terminal redraw and live key-to-frame timing on a disposable Rex
server using Rune's headless runtime.
Run `python3 scripts/test-catalog-recovery.py ./target/debug/collie artifacts/catalog-recovery`
to interrupt only the catalog connection. Add `timeout` to test an
unanswered request while the active terminal keeps accepting input.
Use `preview-retry` to drop a live terminal stream, refuse the first reattach,
and verify recovery with one copy of the typed text and the original control connection.
Use `mutation` to withhold the reply to a saved rename and verify that
Collie reconnects to the original terminal with the updated session name.

Before releasing changes to connection handling, run the full recovery suite
and the multi-server checks against the same debug binary with Rex on `PATH`.

```sh
python3 scripts/test-catalog-recovery.py target/debug/collie artifacts/recovery all
python3 scripts/test-multi-server.py target/debug/collie artifacts/multi-server
```

Each recovery scenario gets a temporary Rex server, an isolated Collie
profile and its own output folder. The suite stops at the first failure.
Pass the printed scenario name in place of `all` to repeat that case.
The multi-server check uses duplicate IDs on two hosts to verify routing,
including server-name search in Finder, Archive and Notifications.

Set `COLLIE_TEST_LARGE_QUEUE=1` to exercise 1,200 PRs. Set
`COLLIE_REVIEW_SOAK_SECONDS` to repeat workspace switches, deep links, and
tuicr attachment while the provider feed refreshes.
`COLLIE_TODAY_SOAK_SECONDS` keeps one Collie instance browsing Today and Review
while the host refreshes the brief and preserves a triage decision.

Source checks (restricted to this package, excluding upstream Rune sources):

```sh
./scripts/bootstrap.sh
export ZIG="${ZIG:-$PWD/.deps/zig-0.17.0/zig}"
rustup run 1.99.1 cargo fmt --package collie -- --check
rustup run 1.99.1 cargo clippy --locked --package collie --all-targets -- -D warnings
shellcheck scripts/*.sh
```

Upstream Rune and its vendored dependencies currently emit compiler warnings.
They are kept intact at their pinned revisions.

References: [Rune](https://github.com/anomalyco/rune),
[Rex API](https://www.superlogical.com/rex/docs/reference/api),
[program status protocol](https://www.superlogical.com/rex/docs/build/program-status),
and [rex-attach](https://github.com/nivox/rex-attach) as a protocol reference.

## Transfer benchmarks

Run from `tools/collie` on Linux with Rex on PATH and the desktop build
prerequisites installed. These commands use disposable servers and synthetic
data. The catalog benchmark also runs a typing and reconnect check.

```sh
cargo build --locked --no-default-features --bin rex-latency
python3 scripts/test-rex-catalog.py "${CARGO_TARGET_DIR:-target}/debug/rex-latency" --typing --limit 1500
cargo test --locked --features android-client --lib repeated_feed -- --nocapture
cargo test --locked --features android-client --lib backend::catalog::live -- --ignored
```

With `--typing`, the probe measures restoration of a saved terminal, key
echoes and recovery after an interrupted connection. The 120 ms default
p95 limit includes the round trip. For a high-latency link, specify the
total budget, for example `--typing --delay 80 --typing-limit 200` for a
160 ms round trip plus 40 ms of overhead. The measured excess includes
the proxy, scheduling and Rex as well as Collie.

The catalog probe counts both directions of a warmed Rex connection before
SSH. It compares 48 sessions and 56 blocks, checking that the reduced service
read preserves display names and status records. It reports separate costs
for full reads, background alert reads and unchanged checks of each.
Set `COLLIE_MEASURE_IDLE=1` when running `test-rex-catalog.py` to also
measure two automatic desktop polls after the initial attach settles.

On Rex API 24 and later, desktop and Android clients check the session list
and process change events before reusing details. A missing event, an
unrecognized change or an explicit refresh triggers a full read. Even
without events, Collie rechecks details after five polling intervals.
Older servers continue to receive full reads. The live catalog test starts a private Rex server to check that changes to
agent status, terminal ownership and the session list invalidate the saved
result. The SSH fixture counts
encrypted downstream bytes over TCP for ten nearly identical snapshots.
It verifies the round trip with and without delayed compression. These two
metrics describe different layers and should not be added together. Neither
measures radio traffic or real-world usage. See [Android data behavior](android/README.md#mobile-data).

## Repeatable client measurements

Use the same build profile, host, viewport set and background load for comparisons.
Run from `tools/collie` with a desktop binary. The device sampler requires
`adb` and an already running Collie app. Replace SERIAL with the test device ID.

```sh
python3 scripts/measure-client.py --layouts "${CARGO_TARGET_DIR:-target}/debug/collie" --rounds 500 --runs 3 --output layouts.json
cargo test --locked --lib large_patch_round_trip -- --ignored --nocapture
python3 scripts/measure-client.py --feeds --output feeds.json
python3 scripts/measure-client.py --android --serial SERIAL --seconds 600 --output device.json
```

Each fresh process measures its first shared layout, then switches among four
workspaces at three sizes. Compare median and p95 CPU layout times, frames
over one 60 Hz frame budget and sampled Linux resident memory after warmup. Display, GPU,
network and application launch time are outside this measurement. The patch
test processes 64,000 lines and checks its result on each pass.

The feed fixture compares unconditional and conditional reads of stable HQ
responses on loopback. It counts HTTP request and response bytes, including
headers, and reports JSON payload sizes separately. The check counts match
one minute at normal foreground intervals for each feed measured separately.
These savings depend on an updated HQ host and exclude SSH overhead. Older
hosts continue to serve full responses. Data saver can reduce the number of
checks with either host.

Repeat Android sampling with the same brightness, radio, terminal output,
notification settings and duration for standard and Data saver modes.
Record idle foreground, background and active typing separately. Android
View counters can omit native surface frames. Compare process IDs to catch
restarts. Battery charge is whole-device usage and can be unavailable on
short runs, plugged-in devices or emulators. Record app traffic deltas in
Settings and check cellular totals separately in Android Settings.
Use [the mobile checklist](android/PARITY.md) for hands-on coverage.

## Typing latency regression check

`rex-latency` sends real key events through the desktop's worker to a disposable
Rex terminal running `/bin/cat`, then measures when each echo appears in the
worker's screen snapshot. Its Unix-socket proxy can add delay in each direction.
It asserts that every key is echoed in order, that frames match their selected
terminal, and that the 95th percentile stays within the supplied budget. Cleanup
destroys its own disposable session even when the latency assertion fails.

```sh
rustup run 1.99.1 cargo run --locked --no-default-features --bin rex-latency -- \
  /absolute/path/server.sock 10 120
```

This adds 10 ms per direction and uses a 120 ms 95th-percentile budget. The 24
key samples include a human typing cadence to span the periodic metadata scan.
In a matched run against local Rex with the same added delay, the original
200 ms/shared-connection worker measured **130 ms median / 413 ms p95**; 0.1.1
measured **40 ms median / 42 ms p95**. These numbers exclude native window
presentation and do not establish the MacBook's end-to-end typing latency.

To check startup with a busy Rex server, run
`python3 scripts/test-rex-catalog.py target/debug/rex-latency --limit 1500`.
This opens 48 disposable spaces and 56 terminals over a simulated 8 ms delay
in each direction. Batching independent catalog requests reduced first load
from about 6.6 seconds to 0.5 seconds in the Hermes fixture. Terminal input
travels over its own ordered connection.

The UI proof also exercises creation, input, confirmed closure of a second
terminal, switching back to the first, cancellation, and reconnect. Background
reads carry a generation so obsolete frames and metadata cannot replace the
current selection. Reader tasks and their connections stop when their worker
reconnects or closes. Input is never replayed automatically.

For a partial outage, run
`python3 scripts/test-catalog-recovery.py target/debug/collie /tmp/collie-preview preview-retry`.
This drops the output stream, rejects its first reattach, and holds the
next screen while the fixture checks the draft and diagnostics. Run the
same script with `COLLIE_TEST_CATALOG_TOUCH=1` and mode `reconnect-catalog`
to interrupt the control connection and let it recover before the screen.
Both cases check that stale output stays read-only.

## Review on the Rex host

Authenticate GitHub CLI on the Rex host. Put a `review.json` file in
`${XDG_CONFIG_HOME:-$HOME/.config}/collie/` on that machine. The repository
list sets the scope for Team PRs and My PRs. Add GitHub teams if you want to
include review requests for those teams.

```json
{
  "repositories": ["owner/repository", "owner/another-repository"],
  "teams": ["owner/platform"]
}
```

Open **Review** in Collie to start reading the queue. Collie checks GitHub every
five minutes during the host's working hours, Monday through Friday from
08:00 through 17:59 by default. Set `"working_hours": null` to poll at any
time, or give `working_hours` a `days` array and inclusive `first` and `last`
hours to set a different schedule. Click the queue's refresh status to read
GitHub immediately, including outside working hours. Press **g** from a
focused review row to refresh without leaving it. The local registry is
read separately every minute.
**Team** shows requests, assignments, and PRs with new activity since your
latest submitted review, including PRs with many recent reviews by other people.
Use `ignored_authors` in the configuration to exclude selected
logins from re-review activity. You can snooze a Team PR to the next
working day or for a week. A new assignment or request returns it to the
queue. Use **Tools** or the command palette for the current pull request's
snooze, restore, and GitHub actions. For My PRs, they also show the available
feedback actions.
**Snoozed** appears below the active Team queue and expands on demand.
For repositories using a review bot, add an optional `bot_gate` object to
`review.json` on the Rex host:

```json
"bot_gate": {
  "repositories": ["owner/repository"],
  "review_labels": ["Needs human review"],
  "approval_labels": ["Bot approved"],
  "other_labels": ["Bot has feedback"],
  "timeout_minutes": 30
}
```

A review label keeps the PR active, including when approvals come solely from
bot accounts or configured ignored authors. An approval label alone moves
a waiting PR into the collapsed **Held by bot** section below Snoozed. Other
configured bot labels put the PR in the active queue. Unlabeled requests wait
from creation, the latest ready-for-review event, or the latest removal of a
configured bot label, whichever is most recent. Set the timeout to `0` to
hold unlabeled requests indefinitely. If GitHub can't verify when a request
started waiting, Review leaves the PR visible and shows a provider message.
**Mine** includes your drafts and prioritizes reviews and feedback you
haven't seen. **Mark feedback seen** records the current feedback locally.
Later comments appear as new, and **Restore feedback** clears the mark.
**Agents** shows worktree reviews projected by `tuicr-reviews`. The agent pane
offers live Claude and Codex conversations from the same Git worktree,
including agents started in its subfolders. Open **Review actions** on an
entry to copy its token or remove it from the queue.
On a legacy review, **Approve** and **Unapprove** record a local decision.
Press **Shift-A** to toggle approval or **X** twice to confirm removal from the
focused row. Pipeline reviews use agent-flow for approval. Removing an
entry leaves the worktree, branch, review files, comments and any running
tuicr terminal in place. A review with recorded base and head commits can open
that pinned range with **Native diff**. The patch follows the recorded commits
when the branch advances. **Tuicr notes** shows saved line, file, and review
comments from the recorded session for that range. Select a line's **Note**
marker to read it in context, or use **Jump to line** from the notes list.
Use **Open tuicr** to write or manage comments.
[tuicr review CLI](https://github.com/agavra/tuicr/blob/v0.27.0/docs/REVIEW_CLI.md)

**Saved** shows PR reviews already recorded by tuicr. Search matches the PR, title,
author, label, or review reason. Click the current sort in Team PRs to choose
repository, author, newest, or oldest. From a Team PR row, **B** cycles these
choices. Collie saves the sort for each profile. Click a Team PR's author to
filter by that exact account. **Esc** clears the filter. In a narrow queue,
hover a PR row for its author, agent, diff terminal, and age. Drag the queue divider or focus
it and use the arrow keys to resize it. **Home** restores the default width. Failed provider reads preserve the last
successful lists. HQ keeps a private cache in its state directory so the queue
survives a service restart.
Paste a GitHub pull request URL or `owner/repository#N` into Review search
and press **Return** to open the PR, including ones outside the queue.
On a **My PRs** row, **Return** opens the already linked agent or looks for
a live Claude or Codex task on the PR’s exact head repository and branch.
If several tasks match, choose one. An unlinked match opens its existing
terminal in Command.

From a Claude or Codex terminal tracked by Collie, associate the conversation
with a PR. The association follows that conversation if you archive and resume
it. Local worktree reviews can also match an agent with the same working
directory.

With the Collie hooks enabled, an explicit Claude or Codex review prompt also
links the task to its PR. Use `/review-flow owner/repository#42`,
`/monitor-pr --repo owner/repository #42`, or start with
`Walk me through PR https://github.com/owner/repository/pull/42`.
A bare number links when the cached Review feed and active waits identify
one PR. The task's **Review** badge opens that PR with its live agent.

Select **Link PR** in the PR inspector to paste a GitHub URL or a
coordinate such as `owner/repository#42`. For an unlinked task, **Find by branch**
is also available directly in the PR inspector. It checks the active checkout
in the selected terminal. Pick an open PR suggestion, then choose
**Link**. Each link opens that PR in Review. **Unlink** removes the association.
PRs named in a Claude or Codex task's wait stay linked after the wait is cleared.
For an open discussion thread, **View in diff** in the PR inspector opens the
commented line in Review. The **GitHub** button opens the discussion itself.
In a native patch, select a **Thread** badge or press **Enter** on a highlighted
line with a discussion. The excerpt stays above the patch. **Esc** returns
focus to the patch. **Copy for agent** on the excerpt includes the original
comment text, code, and exact patch location, then focuses the linked agent
for a manual paste. Long comments that exceed the copy limit include a link
to the full text.

Choose **Start review agent** for a walkthrough. Press **r** on a PR row
for a quick review that starts with findings, or **Shift-R** for a detailed
review. With Claude, a quick review runs `/review-flow <n> --depth quick` and
a detailed one runs `/review-flow <n>`, with **Additional instructions** as
its `--focus`; Codex gets a plain review prompt. Pick Claude or Codex and confirm the
working directory. For a PR without an agent, an empty directory field uses
a matching checkout on the Rex host. Collie opens the agent in that checkout's
project space, gives it a read-only prompt, and links the conversation to the
PR. Opening the same review again reuses its live agent. **Start a separate
agent** opens an independent task.
Review launches use a checkout of the PR's repository. The launch dialog
offers a link to the PR when a matching checkout is unavailable.
In Command, the **Review** chip on a review agent opens its original PR and
keeps that agent selected.

A PR an agent opens with `gh pr create`, itself or through a subagent, links
to its task as it opens: Collie's Claude and Codex hooks read the new PR's URL
from the command's output, including the existing PR's URL when the branch
already has one. PRs a command only mentions, such as `gh pr view` output,
stay unlinked. In Codex, review that hook in `/hooks` once. Link any other PR
with `link-pr`:

```sh
collie-hq link-pr 'owner/repository#42'
collie-hq link-pr --review 'owner/repository#42'   # and show its Review chip
collie-hq link-pr --conversation CONVERSATION_ID 'owner/repository#42'
collie-hq rename --conversation CONVERSATION_ID 'Cache expiry'
collie-hq ask --review 'owner/repository#42' --file 'src/cache.rs' \
  --find 'cache.insert(key, result)' 'Should this entry expire?'
```

### Task links

A task keeps links with its conversation, such as the Slack threads it waits
on, so they can be opened from Collie instead of hunted for. In Activity, the
footer's **Add link** (or **N links**) opens the list: paste a link, give it an
optional label, and press **Return**. A Slack thread without a label is named
by the day it started ("Slack thread · Dec 1"). Choose a link to open it in the
browser, which hands Slack links to Slack. The links follow the conversation
through archive and resume.

A link pasted into a wait's note is kept too. The wait then shows it by name,
on its sidebar row and in Activity, where **Open link** opens it. Agents can
keep links themselves:

```sh
collie-hq link 'https://example.slack.com/archives/C0123/p1764600000123456'
collie-hq link --label 'Rollout plan' 'https://docs.example.test/rollout'
collie-hq link --remove 'https://docs.example.test/rollout'
collie-hq links   # the links this conversation keeps
```

A task also keeps the HTML pages its agent makes, such as an overview of a
review or a design, so you needn't scroll back through the session to find
one. HQ adds a page when Claude Code writes an `.html` file (Write, Edit or
MultiEdit) or Codex adds or updates one with `apply_patch`, and when the
agent's reply at the end of a turn names one as a `file://` link or an
absolute path. Agents launched before the hooks changed still have their
replies read. In Activity, the footer's **N pages** lists them, newest first,
with when each last changed and its folder. Choose a page to open it in the
Browser view, which can hand it to its default app when it needs scripts. A
page whose file is gone drops out of the list. Pages follow the conversation
through archive and resume. The Browser view opens files on this computer, so
pages from a remote Rex host don't open here.

### Session references

To point another agent at a session, copy its reference: **Copy session
reference** in the terminal's **Actions** or the command palette, or **Y** on
its row in the sidebar. It copies the session's name and a command:

```text
Collie session "Cache expiry"
collie-hq session 0f3c9a1e5b7d4c2a8e6f1b0d9c4a7e2f
```

`collie-hq session` takes that ID, six or more of its first characters, or the
Claude or Codex conversation ID, and prints the session's conversation and
transcript, folder, Rex terminal, pull requests, links, epic, wait, where it
stands, open requests and recent notes (`--json` for the same as data).

A question with a review link has a **View diff** button in Command. It selects
the file and centers a unique matching line. Repeated matches open the file
with a message. The linked agent's open questions
are visible below the patch and can jump to their changes directly. Drag that
divider or use its **Up**, **Down**, and **Home** keys to adjust the agent pane.
Use **Questions** (shown as **?** with a count in compact layouts) to give the
terminal more room. Collie remembers this choice for the profile. Choosing a
question marker on a patch line reopens its card.
**Agent · Auto** puts the agent and its questions to the right when the patch
has room for an 80-column code line after allowing for the agent and file
list. Under **Patch options**, set the agent placement to **Beside** or
**Below** for that profile. Resize the right pane with its divider or the
**Left**, **Right**, and **Home** keys. Smaller windows move the agent below
the patch. A shorter reading layout gives more rows to the patch while
keeping the agent and its questions in view.
A linked
PR also appears under **PRs** in the terminal inspector. New human feedback
appears first in the discussion. A thread with unread replies shows and opens
the first unread human reply. **D** marks the selected My PR's feedback seen.
Open **Native diff** from a PR row to navigate its files. Review remembers your
last file and line in recent patches. After a restart, opening Review returns
to the last pull request, its saved line or live tuicr terminal, and the chosen
linked agent. A linked thread or question opens its own location.
When you open a patch from a Review discussion, **Back to thread** returns
keyboard focus to the discussion you were reading.
The **Queue** and **Agent** buttons remember which panes you leave open in
this profile.
Review's dedicated tuicr terminals keep running when you leave Review.
They stay out of the Command space list and shell tabs and reopen on the
same Review item.
The linked agent and tuicr terminals each have a scrollbar for their own
output history.
**Patch options** groups navigation, display, local drafts, copying, and
view changes in one menu. Use **Open view** to return to the overview or
open tuicr where available. Under Display, choose the code layout, file rail visibility, or
agent placement directly.
Press **O** in the diff to open Patch options, or **Return** or **Space**
on the button. Use **Up/Down** to choose a command and **Return** to run it.
Use **Left/Right** within the Layout, File rail, and Agent choice rows.
Press **/** to filter patch actions by name or shortcut. Use **Up/Down**
and **Return** to choose a match. **Escape** returns to Patch options.
**O** or **Escape** closes the menu and returns you to where you opened it.
Click elsewhere or switch panes to close the menu.
**Wrap lines** shows long lines within each column.
In patches backed by an exact Git range on the Rex host, expand the unchanged
lines above, between, or below hunks. The gap controls reveal 20 lines from
either adjacent hunk or all the remaining lines in that gap. Expanded lines
stay open when you switch files or layouts. Staged and tracked working-copy
patches can expand from the original Git blobs used for the patch.
**Find in patch** also searches expanded unchanged lines.
Use **Command-G** and **Command-Shift-G** to step through patch matches
from the highlighted line, even with Find closed. Use Ctrl on Linux.
Switching patch layouts keeps the expanded line you're reading in view.
For pull requests without a
matching checkout, Review can still show the patch from GitHub.
When a refresh moves the highlighted code to a unique line on the same side
of the patch, Review follows it.
If the full-width patch has room for a file rail, automatic agent placement
keeps the rail visible and moves the agent below when space is tight.
The rail reveals the active file when it appears or when you follow a link to a patch.
Scroll through a patch in one view. Each file has a heading with its change
counts and Viewed control. The rail follows the file at the top of the patch.
Selecting a file in the rail jumps to its heading, and hunk navigation
continues across file boundaries.
Press **H**, choose **Focus current hunk** in Patch options, or right-click
a hunk header to read and search just one hunk beside its agent. Press
**H** or **Escape** to restore the previous patch scope on the same line.
While focused, **J/K** move through that scope one hunk at a time.
Drag the changed-file divider to widen or narrow the rail. With the divider
focused, **Left/Right** resize it and **Home** restores the automatic width.
Press **S** in the diff to cycle automatic, split, and stacked layouts.
Press **W** to toggle line wrapping.
The profile remembers layout, wrapping, and the file rail's width and
visibility. In **Patch options**, **Find in patch** (**Command-F** on Mac)
searches the selected file or all files in the patch.
Paste a line to search its source, including leading spaces and tabs.
**Return** and **Shift-Return** move forward and backward through matches.
Press **Escape** to return focus to the patch or button you opened Find from. In
the diff, **Up/Down** highlight one code line at a time. **N/P** change files,
and **J/K** move between hunks.
Press **V** or select **Mark viewed** to track a PR file in this profile.
The mark is cleared from the current progress if that file's patch changes.
Use **U** or the arrow next to the progress count to move to the next unviewed
file. **Unviewed only** in **Patch options** filters the file rail while keeping
the open file in reach. **Go to file** still searches the entire patch.
A wider file rail also shows additions and deletions beside each filename.
When you hide the file rail, the current filename stays above the patch and
follows the scroll. Right-click a filename above the code to copy its path
or change whether the PR file is marked viewed.
The file list shows your drafts and open GitHub discussions tied to verified
lines in the current patch. Use **[** and **]** in the diff, or **Previous
thread** and **Next thread** in **Patch options**, to move between those
discussions across files.
Press **A** on a highlighted line or hunk, or use its context menu to
**Ask agent** from a PR or working-tree diff. **Paste to agent** or
**Command-Shift-Enter** on Mac saves the question as a local draft and pastes
it with the relevant code into the linked Claude or Codex terminal. Review the
prompt and press **Enter** there to send it. **Copy with context**, labeled
**Copy** in a narrow window, saves the draft and copies the question and code
when you want to paste it yourself.
Press **C** on a highlighted line or use the line number's context menu to
write a local review draft. Choose **Issue**, **Suggestion**, or **Nit** to
carry the type into the preview and copied handoff. **Note** keeps the standard
draft. A preview appears below its code on the same side
of the patch. Select the pencil on that line to edit the full note.
Select text in the diff or a task report and press **Command-Shift-M** to
comment on it. In a Linux diff, use **Ctrl-Shift-M**. You can also press **C**
or choose **Comment on selection** in a diff, and choose **Comment** in a
report. Collie keeps the quote and source with the local draft.
A report open beside its terminal in Command takes comments in place: the
comment opens over the report, just below the selected text, and the page
stays in view behind it. The box holds just your note, since the page
highlights what it quotes. **Paste to Claude** (or Codex) pastes the comment
into the task's terminal and shows it, ready for **Enter**; **Escape** cancels.
Copy a comment with its context from **Drafts**. Closing the comment returns
to the report. While you write, the quoted text stays highlighted in blue on
the page. **Drafts** opens over the report too, so Command stays where it was.
While a dialog covers a report or the Browser, Collie shows a still of the
page in its place, and refreshes it when you save or delete a comment.
Drafts follow the report even when its PR links change. Save them for later,
copy them with context, or prepare them in the linked agent terminal.
After selecting expanded unchanged lines, you can reopen the draft from its
pencil on the old or new side. Press **X** to focus the next collapsed gap and
**Enter** to expand it. **Up/Down** moves through code and expanded lines, continuing into the next
file when you reach a boundary. Press **C** on an expanded line to comment.
Press **Z** or choose **Collapse unchanged lines** from its context menu to
fold that gap. **Go to quote** in Drafts can reopen the context.
Press **D** in the diff to open **Drafts**. From the linked agent terminal,
use **Command-Shift-D** on Mac or **Ctrl-Shift-D** on Linux. **Escape**
returns focus to the agent. A question can reopen its original Claude or
Codex conversation and reveal its code, even if the conversation
has moved to another terminal. Use **Up/Down** to choose a draft, **Home/End**
to go to the first or last, and **Enter** to open it. Use **E** to edit, **O**
to go to its source, and **Y** to copy it
with context. When you return to Drafts from the source or agent, Collie
restores the selected draft and your filter. **P** prepares a saved question
in its original conversation, even if it moves to another Rex terminal while
you write.
Press **Enter** in the agent terminal to send it. To discuss
several questions at once, add them to one message with **Space** or **Add
to message** in **More**, then press **P** or **Preview message** to review it before
Collie pastes it into their shared conversation. The message keeps its
questions when you go to a source from Drafts and come back.
Press **Delete** in the list to remove the selected draft. Open **More** or
press **M** for **Delete selected draft**, **Copy all**, and other actions.
**Copy all** includes filtered-out notes. **Delete shown drafts** confirms
the number of drafts that match the filter. With an empty filter, use
**Delete all drafts**. Choose the search icon or press **/** to filter by file,
quote, note, type, or conversation.
Drafts offers **Undo delete** or **Command-Z** (**Ctrl-Z** on Linux) for the
last delete in the current review while Collie is open, including everything
the bulk action removed.
Use **Drafts** or **Command-Shift-D** in the report to return to an existing
comment. **Command-Shift-O** opens the report outline. Filter by a heading
or its parent. Use **Up/Down** or **Page Up/Page Down** to move through the
results and **Enter** to jump to a section. Collie scans the first 2,048 headings.
Reopening the outline on the same report page restores your filter and selection.
**Open Review drafts** in the command palette also works from either view.
**All review drafts** opens the saved notes for this profile. Choose a note
and press **O** to open its source. Collie jumps to the saved passage or code
when it can verify the location. Reopening the library after visiting a source
restores the selected note and filter. Working-copy drafts opened from the library use the
saved Git comparison and terminal or conversation. Drafts on a registered
review worktree reopen while it has the same recorded commit range.
If the draft limit is reached, **Manage saved drafts**
lets you copy existing notes or choose **Delete selected** to remove a note.
**Undo delete** restores the note. **Back to draft** returns to what you were writing.
**Go to quote** brings the original highlighted passage back into view in
the patch or its report page. In split view, Collie scrolls the quoted line
within its own column. Older drafts offer **Open report** to return to their
source page.
Current report drafts mark the quoted passages on the page in purple, and the
pointer becomes a hand over them. Click a marked passage to open its saved
draft; beside its terminal, the draft opens next to the passage. If marks
overlap, Collie opens Drafts so you can choose. **Next comment**, or
**Command-Shift-Down**, scrolls to the next marked passage and selects it;
**Command-Shift-Up** goes back. Closing a draft opened from the page returns
keyboard focus to that page. If the page has changed, the local draft keeps
your original quote and comment. **Find in current report** uses the quote
to search the current version of its page.
Working-tree drafts follow the task that opened the patch.
Choose **Resume conversation** on an archived question to reopen its agent
alongside the diff. **R** resumes the selected archived question from the
draft list.
**Drafts** lists the current patch's notes for editing,
copying, and jumping to their code. **Copy all** collects the current patch's
notes and their line locations for handoff. Saved code questions also include
the original excerpt when you copy them after the patch changes. Notes from
an earlier patch remain available with their original location and text. **Find current line** jumps to the same
code when it has one match on the same side of the file's patch, including
Git-detected renames. **Find current hunk** matches the same additions and
deletions if the hunk moved. Use **Move to selected line…** to confirm a new
line anchor.
Use **Command-S** (**Ctrl-S** on Linux) in the editor to save a draft locally.
Press **?** or choose **Copy line** in **Patch options** to copy the highlighted PR line and
focus the linked agent. Use the line number's context menu for a specific
old or new side.
Press **!**, choose **Copy hunk** in **Patch options**, or right-click a hunk
header or line number to copy its changes and source. For a long hunk, the
excerpt stays around the selected line and shows where rows were omitted.
Use **Refresh patch** in **Patch options** or **G** in the diff to reload the current PR while keeping
your place. Collie keeps the last loaded copy available if the refresh fails.
**Go to file** (**Command-P**) jumps to a changed file by its name or path.
Both **Go to file** and **Find in patch** are also available in the command palette
while reading a native patch.
In the file rail, **Up/Down** and **Home/End** move focus through changed files.
Press **Return** to open the focused file.
In that picker, **Hunks** searches the current file’s changed sections by
function name or line range.
Stacked and split layouts highlight edited text within paired lines.
Supported source files also show syntax colors. The patch opens immediately
while colors are prepared, and large files keep their plain diff view.
A question linked to a line puts a **?** beside it. Select the marker to open
the question next to the patch. Opening its diff from Command follows the
original conversation if it moves to a new Rex terminal. Review closes that
input route while the conversation is unavailable.
Choose **Copy path** in **Patch options** or click a line number to copy its path and line. On
Mac, right-click a line number to copy the source text. With the diff
focused, **y** copies the highlighted location or, with no highlighted
line, the file path. The left side of a rename uses the original path.
To move an earlier note, highlight the intended line in that file, open
**Drafts**, and choose **Move to selected line…**. Compare the locations
and confirm. Collie keeps the old note when the selected line already has
a draft.

A linked PR opens to its agent. Queue rows show linked Claude or Codex terminals
and any open tuicr terminal for the PR. Press **A** on its queue row to focus the agent
terminal. Choose **PR details** from **Tools** beside the agent to see checks, merge status,
GitHub labels, open review threads, and recent conversation. Team rows show
label colors, and the filter matches label names. Select a current thread’s file
location to open its file and side of the patch. Older thread excerpts are
available through their GitHub links.
Press **Down** from the queue filter to enter the results. **Up/Down** or
**J/K** move between reviews while the queue retains keyboard focus.
**Tab/Shift-Tab**, **Left/Right**, or **H/L** jump to the first review in an adjacent lane.
From a row, **/** focuses search, **F** opens the queue scope picker, **Shift-D** opens the native patch,
and **D** marks your PR’s new feedback seen.
Press **Return** or double-click to open the selected row. A Team PR focuses
its linked agent or offers a walkthrough. A My PR opens its linked agent,
offers a read-only reply draft for new feedback, or shows its native patch.
A saved review opens tuicr. **Esc** clears the filter or moves to the
review panes.
Press **B** from a Team PR to change its lane’s sort and keep your selected row.
**U** toggles its author filter. **S** snoozes to the next workday,
**Shift-S** snoozes for a week, and **S** on a snoozed row restores it.
Expand **Snoozed** to see those requests below the active queue.
Use **C** to copy a review reference or **O** to open the PR in GitHub.
Starting a review agent keeps the selected PR open and focuses the new Claude or Codex terminal there.
You can use a new Codex review terminal while its tracking is pending. To enable
tracking, review Collie's hooks with `/hooks` in that terminal and send a prompt.
Reopening Review on the same Rex host can recover the pending terminal from its PR.
When a PR has multiple linked agents, **Switch agent** opens the other conversations
while keeping the diff in view.
On Mac, `Command+\` cycles through the visible Review panes and returns
to the selected queue row. **Page Up** and **Page Down** scroll PR details when that pane has focus.

**Open tuicr** or **T** from a focused queue row opens a review in a separate
Rex terminal beside the linked agent. For a first-time PR, Collie uses the
linked agent's matching checkout or a checkout in the Rex host's projects
directory. Press **T** again from that row to focus the same review terminal.
Drag the divider between tuicr and the agent to adjust their split. With the
divider focused, use **Left/Right** to resize and **Home** to reset. Collie
remembers the width for your profile.
Click either terminal to type or paste while the review stays open. **Command-V**
keeps clipboard text ahead of any keys you press after it. Drag to
select terminal text and press **Command-C** to copy it. Press **Command-F**
in a terminal to search its output, or in the native diff to search the patch.
Right-click either terminal for copy, paste, Find, and actions for a link under the pointer.
The agent pane uses
the terminal size already set in Rex. Both terminals support the
wheel and trackpad, including while running a full-screen terminal program. Collie requests its size without displacing
another Rex client. **Take size** is available when another client owns it. Switching back
to **Command** releases control and keeps the review process available. For a
manifest review, Collie passes the exact base and head commits from the registry.
A stale or missing worktree is visible in the list and cannot be opened.

Review reads GitHub without publishing changes. The Agent Reviews queue can
toggle legacy approvals and remove a registry projection. Pipeline
approvals stay in agent-flow. Actions inside the tuicr terminal use
tuicr's usual behavior. Native patches are limited to 8 MiB, 3,000 files,
and 200,000 lines.

## Today on the Rex host

### Engineering brief

Open **Today → Brief → Morning ▾ → Engineering brief**. At very narrow
widths the selector says **Brief ▾**. You can also search for **Engineering
brief** in the command palette from Command, Today, Review or Epic.
Select **Generate brief**
when you want to spend Codex usage on a fresh web search. There is no schedule.
Opening Today, changing devices, reading an edition or saving an idea never
starts research. You can leave the app and check Collie’s notification center
when you return.

Each edition offers up to six stories and a short theme. It covers AI model
releases and general AI news, coding tools, product design, engineering practice
and career development. **Read**, **Watch** and **Listen** open the original
source. Media stays on the source site. Tap **Save** on a story to keep it
in **Saved**. Open **Details** to see the source domain, copy the original
link, adjust a topic’s priority with **More like this** or **Less like this**,
or choose **Discuss** to prepare a conversation about the story.

**Editor’s pick** highlights the story most worth your time and explains why.
When the research suggests a practical improvement, **Recommendations** opens
up to two proposals for Collie or your workflow. Each includes an action,
the expected benefit, a success check and one or two source links. A brief
can have no recommendations. Older editions retain their original **Story ideas**.

Choose **Save idea** to keep a proposal in **Ideas** or **Review task** to
open an editable agent task. Check the destination server and directory,
choose the agent and press **Start** to run it. Reading, saving or opening
the draft does not launch an agent.

Install the matching HQ scripts on the primary host, including
`hq_engineering.py`, and restart HQ. The host needs a signed-in Codex CLI
with live search and JSON search results. No notes checkout is needed.
The provider runs in an empty temporary directory with read-only access,
shell tools disabled, user configuration ignored and a 15-minute time limit.
The prompt includes public interests, topic scores and up to 180 recent
story titles, topics and event identifiers, plus ideas from the last 30 stories.
It does not include the checkout path, terminal output,
private notes or repository files. Keep optional interests and sources public.

To customize the defaults, create
`${XDG_CONFIG_HOME:-$HOME/.config}/collie/engineering.json` on the primary host.
All fields are optional. Add a `model` string to pin an available Codex model.
Set `collie_checkout` to the absolute directory containing Collie’s
`src/client.rs` and `android/AndroidManifest.xml` to prefill the working
directory for Collie tasks on this host. Workflow tasks keep the usual
directory picker.

```json
{
  "sources": "Include the Rust blog and GitHub Engineering.",
  "interests": "Remote agents, mobile terminal design and engineering leadership."
}
```

Every manual edition asks Codex to check stable [Rex releases](https://www.superlogical.com/rex/changelog) across server and client feeds,
the [server API](https://www.superlogical.com/rex/docs/reference/api), and
[Rune changes](https://github.com/anomalyco/rune/blob/dev/CHANGELOG.md) including
dev commits and merged PRs even without a stable tag. HQ supplies the
Rex server version and Rune pin when available. The [client audit](docs/rex-client-audit.md)
maps ideas to existing controls. Include a change only when it offers a concrete opportunity or
compatibility concern. Rolling changelog links can recur for distinct release
or revision identifiers. See [Rex opportunities](docs/rex-opportunities.md).

The first search covers the past week. Later requests look back to the
last edition, up to 30 days. HQ stores editions, saves and feedback in
its SQLite database and rejects repeated source URLs, headlines and event
identifiers. It checks publication dates against the search window and
recognizes alternate links for YouTube videos, Spotify and Apple Podcasts
episodes, and abstract, PDF and HTML views of the same arXiv paper revision.
This also covers previously saved stories. Different coverage of the same news can still slip through
when the model assigns different identifiers. A source must appear in live
search results. Summaries are model-generated, so follow the link for
details. If no stories qualify, the last edition stays available.
Use **Earlier** and **Later** to browse editions including multiple editions
on the same day. Older clients retain their existing morning brief behavior.

Run `python3 scripts/test-engineering.py` for offline provider and database
checks. Add a desktop binary and an output directory as arguments to exercise
the native reader against an isolated HQ server with simulated news.

### Morning brief and triage

Choose **Today** to read a morning brief and triage your inbox with the active
Rex terminals beside them. Its terminal tabs and splits share the space scope
and shortcuts from Command. If the optional Ctrl-A prefix is enabled, **Ctrl-A O**
cycles between Triage and Brief, and **Esc** returns to the terminal.
In other workspaces, the **Today** tab shows how many items remain to triage.
The count updates after decisions and as the host refreshes the notes.
Drag the dividers to resize the reading pane or give more height to Brief
or Triage. With a divider focused, use the arrow keys to adjust it and
**Home** to reset it. Set `notes_root` in
`${XDG_CONFIG_HOME:-$HOME/.config}/collie/today.json` on the Rex host, or
set `COLLIE_NOTES_DIR` in the HQ service environment.

```json
{"notes_root": "/absolute/path/to/notes"}
```

Today reads `briefs/YYYY-MM-DD.json` and falls back to the corresponding
`.md` file. Use **Earlier** and **Later**, or `p` and `n` while Brief
has focus. **Today** returns to the current host date. Use Up and Down to
move across rows, Left and Right to pick a reference, and Enter to open it.
Older Markdown briefs support the same row navigation. Use **⋯** for Brief
actions. **Copy brief** or `c` copies the selected day's brief as Markdown, with its action items and
clickable source links. This preserves the brief's original commitments as
you handle items in Triage. When you read an earlier brief, **Triage today**
keeps the current action list available. Today's meeting list shows a
current-time line from the Rex host's clock. An example version 1 brief follows.

```json
{
  "version": 1,
  "date": "2026-11-20",
  "window": {
    "from": "2026-11-19T09:00:00-05:00",
    "to": "2026-11-20T09:00:00-05:00"
  },
  "generated_at": "2026-11-20T08:45:00-05:00",
  "did": [
    {
      "title": "Review cache changes",
      "text": "The patch is ready for review.",
      "refs": [
        {"kind": "pr", "label": "Cache PR", "repo": "owner/repository", "number": 42}
      ]
    }
  ],
  "outlook": {"meetings": [], "next": []},
  "items": [
    {"tag": "mine", "text": "Confirm the rollout window", "source": "standup", "refs": []}
  ]
}
```

To write a brief from Today, configure a producer that you already use to
collect and summarize your notes. Choose either `claude` or `codex`. The
relative `brief_skill` points to a `SKILL.md` in your notes directory, and
`wiki/inbox.md` must exist there.

```json
{
  "notes_root": "/absolute/path/to/notes",
  "brief_provider": "codex",
  "brief_skill": "skills/standup/SKILL.md",
  "brief_automatic": false
}
```

Press `g` in the Brief panel, where the key hints list it, to start the
configured agent in a Rex terminal named **standup**. During a run **Show standup
terminal** (or `g`) shows the existing terminal. Set `brief_automatic` to `true` to run once on a weekday
between 07:30 and 16:00 in the Rex host's timezone when that day's file is
missing. The host claims a run once across clients and keeps existing active
tabs selected on automatic starts.

The producer's first message includes the date, notes skill and output
contract. It can get a valid example with `collie-hq brief-example --date DATE`,
check its temporary output with `collie-hq check-brief --date DATE FILE`, then
publish from that exact Rex terminal. Publication validates the whole document
before replacing the day's JSON and sends an in-app notification linking to
that day. The skill and any data sources it uses are configured locally.

Before it writes the brief, the run ingests the notes that came in since the
last ingest: every `raw/**/*.md` in the notes directory changed in the last 30
days that no `wiki/sources` page cites (its `raw_path`), oldest first, through
the notes repo's auto-ingest workflow in `CLAUDE.md` and its commits. That is
mostly yesterday's meeting transcripts, so their action items are in
`wiki/inbox.md` before the brief is gathered. The run is unattended: a source
the workflow would stop to ask about is left out and named in `sources_note`,
and older uncited files are left to a hand ingest. Each note gives the run five
more minutes before it counts as stalled, and the Brief says how many it is
ingesting. Today's triage slice shows the ranking but waits to be picked until
that run has saved its brief, failed or stalled, and, with `brief_automatic`,
on a weekday before 16:00 until the run has started, so the new items rank into
today's slice rather than tomorrow's. What is handled meanwhile keeps its slot.

PR references open native Review. Press **Return** on a focused Triage link
to open it. **Back to Today** returns to the brief date and the reference
that opened Review, including after stepping into Epic and back.
If the brief is rewritten, focus follows a reference that still appears once.
A `session` reference takes the coding
agent's conversation UUID in `session_id` and opens its tracked Rex terminal
or resumes the archived conversation. If you choose another session while the
first is opening, the latest choice gets terminal focus. On a Linux Rex host,
a reference can also reopen an untracked Claude or Codex transcript in its
original working directory. A reference to an active Claude background job opens a viewer
for that exact conversation, even before a project transcript exists.
Closing the viewer leaves the background job running. HQ reuses a verified
live Rex terminal and stops if another conversation process makes the target
uncertain. This uses the host's configured `CLAUDE_CONFIG_DIR` or
`CODEX_HOME`, with the provider defaults otherwise. Web references open
ordinary HTTP and HTTPS links. Meeting times are shown in the Rex host's timezone.

Triage reads unchecked entries under `## Open` in `wiki/inbox.md`. It
freezes up to seven `#mine` and `#waiting` items each day, includes actions
from today's brief, and puts informational entries in **Skim**. The **FYI**
count opens that list. Move down past the last action item to reach the
disclosure, then press **Enter** to open it.
Choose a row to read its full title, scroll its updates, or preview its linked Markdown source.
Select its line number or press **E** to read the original inbox line with its
surrounding entries.
Choose **Edit in terminal** in that preview, or press **Enter** on an inbox
item in Triage, to open the current line in the notes editor. **Edit brief**
or **E** in Brief opens that day's file, including a JSON brief that needs repair.
Collie opens a split beside the notes terminal or creates a notes space.
The host uses Neovim or Vim by default. Set `notes_editor` in `today.json`
to an argument list for another editor. For example, use
`["nvim", "+{line}", "--", "{file}"]`.

In Triage, use arrows or `j` and `k` to select, `d` for **Done today**,
`s` to snooze until tomorrow, **Shift-S** for next Monday, `u` to undo the
latest action, or `f` to toggle skim. The `t` and `w` snooze shortcuts also
work. Press `r` or click the handled count for the last 20 actions
today, with individual undo available for ten minutes.
The short Undo notification follows you when you switch workspaces.

Choose **Draft task…** or press **A** on an item to open an editable agent
task in the configured notes directory. The first message includes the
selected item. Choose Claude or Codex and start it when the draft is ready.

HQ stores dispositions in its private database. **Done today** holds a slot
until the host date rolls over. Snoozes last through the next local midnight
or until the next Monday. Removing a line outside Collie can free its slot.

Set `"inbox_git": true` in the host's `today.json` to enable inbox commits.
Point `notes_root` at the root of a checkout on a Git branch, with a clean
`wiki/inbox.md`.
**Done & commit** moves an inbox entry into `## Done`. **Keep in inbox** or
**Shift-K** adds the selected brief item under `## Open`. Both create a local
commit for `wiki/inbox.md` using the checkout's Git identity and signing
settings. Git hooks check the inbox change in a temporary worktree. A rejected
check keeps the triage item available and shows the hook's reason. Undo creates
a new local commit and keeps other tracked work intact.
Git decisions stay with the notes repository and branch where you made them.
After switching branches, refresh Today before committing from the new branch.
The ordinary Done action on a brief item and both snooze actions stay in HQ.
The recent actions list shows which decisions created Git commits.


## Epic workspace

Open **Epic** from Command or Today. **Command-E** on Mac or
**Control-Shift-E** on Linux also opens it from the keyboard. The workspace
reads `~/.agent-teams/runs/epic-*/epic.json` on the Rex host. Set
`COLLIE_EPIC_ROOT` in the HQ service environment to use another runs
directory. It includes runs touched in the last two weeks and older runs
whose Claude or Codex conversation is still registered.

The graph places stories in dependency waves, distinguishes stacked and
waiting edges, and combines run plans, gate ledgers, reports, and available
Review evidence. An active run with missing progress remains in Building,
and an available completion report establishes that the run ended even if
the gate ledger cannot be read. Choose **Find an epic** in the command palette
or press **/** from the graph to filter the run list by key, title, or driving
agent. Press Return to open a match.
Drag the divider beside the Epic list to resize it. With the divider focused,
**Left/Right** resize it and **Home** returns to the automatic width.
Use **Hide epic list** under **Panels** or press **E** from the graph to give
the waves more room. **Show epic list** or **/** restores the list and focuses
search. The profile remembers the list's visibility and width.
Use the arrow keys to move between stories, **D** to toggle completed stories,
and **G** to reread the current evidence. Choose **Hide story details** under
**Panels** or press **I** from the graph to make more room for the dependency
waves. Both panel controls are also in the command palette. The graph header
offers the current driver while Story is hidden. The profile remembers each
epic's selected story and whether you hid the story pane. The
story pane can open a linked PR, jump from a listed changed file to its
native diff in Review by click or **Return**, or open the terminal driving
the epic. **Browse more files** opens Review's searchable file picker.
Click the open request heading to focus that question or approval
in Command Activity. When several requests are open, click the request
count to go to the oldest one. **Back to Epic** in Review restores the
story and file row you were reading. Epic reads the run data in place.

For a GitHub repository, HQ uses the host's existing `gh` authentication to
read matching PRs, review decisions, checks, and file summaries. Refresh runs
in the background and retains prior evidence if GitHub is temporarily
unavailable. [GitHub pull request fields](https://docs.github.com/en/graphql/reference/pulls)

Set `COLLIE_EPIC_JIRA_URL`, `COLLIE_EPIC_JIRA_EMAIL`, and
`COLLIE_EPIC_JIRA_TOKEN_FILE` in the HQ service environment to add Jira Cloud
story and dependency evidence. The URL is the HTTPS site origin, such as
`https://example.atlassian.net`. The token file stays on the Rex host. Instead,
Epic can read Jira through the Atlassian CLI on its own sign-in, as Herdr does:
sign in on the Rex host (`acli jira auth login`) and put `{"jira": "acli"}` in
`epic.json` in its Collie configuration directory. Epic only
uses read operations against Jira and GitHub. [Jira issue search API](https://developer.atlassian.com/cloud/jira/platform/rest/v3/api-group-issue-search/)

HQ keeps what it last read from Jira and GitHub in its state directory
(`epic-*.json`, readable only by you), so after a restart an epic shows at once
and refreshes in the background. `acli` can't search for links between stories,
so the first read of an epic views each story, which takes about a minute for
twenty stories. Later reads view only the stories a Jira search says changed
since. The Epic list names each epic by its Jira summary, unless its run names it.

```sh
python3 scripts/test-epic.py ./target/debug/collie artifacts/epic
```
