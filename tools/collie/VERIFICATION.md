# Collie verification

Use [the component gallery](DESIGN.md), [client measurements](README.md#repeatable-client-measurements)
and [Android parity matrix](android/PARITY.md) to repeat the checks. The
[Collie report](collie://report/af31f177b5dbda54895afd396901ee23118d0e37a26806f6)
has the native captures and interactive comparisons.

## 0.2.208 - Fold sizing, task actions and background reads

The signed ARM64 and x86_64 builds use code 210 and the previous
certificate. The second gallery run matched all 109 reviewed views.
The report gallery loads the full set at widths from 195 to 1080 CSS
pixels. On a narrow display use Prev and Next within a group, or
choose 1:1 to inspect the original image. Escape returns to Fit.

### Terminal and account limits

The Android 16 x86_64 emulator accepted the 0.2.208 update over 0.2.207
after the emulator system server recovered from a restart. The launch
test cleared the test app’s data and used a private Rex session with
synthetic HQ responses. At density 160, switching from 412 × 800 to
932 × 650 sent 49 × 32 and 83 × 18 directly to the shell. The previous
build briefly sent 105 × 18 in between. Tapping Details gave 51 × 18.
Usage made one request and displayed the sample account with 62% left.
System bars can still change the row count. These are simulated display
sizes, with no physical hinge or vendor keyboard.

- Run `python3 scripts/test-terminal-exit.py target/debug/collie --unfold`.
  The disposable shell records every window change. On Linux the first
  unfold sent 57, 104 and 83 columns. The fixed sequence was 57, 83, 77,
  83, 51, 83 and 57 across the cover, inner display, narrower window,
  restored width, Details, dismissal and refold. Five consecutive runs
  passed. The test compares column changes with the settled layouts so
  a transient, incorrect width fails even when the last frame looks right.
- Run `python3 scripts/test-usage.py target/debug/collie artifacts/usage`.
  The first account response used to move Close by 137 points on the
  cover. The proof checks its bounds on load and refresh, captures a
  195-point view and checks both providers, an expired limit, the keyboard,
  the unfolded panel and Commands. The gallery also covers opening Usage
  when the host has only Rex and offers Connection details.
- The gallery includes two sizes of visible task controls. Page and link
  actions on touch used to require a hover or a 20-point target. Test
  the target sizes at 412 and 256 points. At 256, check Copy, missing-file
  guidance and long titles. After resizing to 142, 176 and 294 points,
  a second tap at the same position cancels removal. These checks use disposable examples.

### Launch and Today

- Run `python3 scripts/test-today.py target/debug/collie artifacts/today`.
  Check the full date and day arrows, direct Terminal at 360 points,
  narrow source notes with the keyboard, and Undo with Return. After
  undoing a triage change the restored item must regain keyboard focus.
- Use `COLLIE_TEST_ARCHIVE_RESUME_FOCUS=phone` with
  `python3 scripts/test-hq-sessions.py target/debug/collie`. Repeat with
  `1`, `archive`, `finder` and `find`. All five modes passed with both
  providers in isolated Linux process and network namespaces. Running
  this on a host with unrelated Codex processes can correctly prevent
  resume. Keep the production guard enabled.

### Mobile data

With 24 synthetic Rex sessions on API 24, the alert service's own reader
transferred 74,720 bytes for ten idle checks, down from 282,000. Five
foreground reads, each with one changing terminal, transferred 96,721 bytes
instead of 376,050. Ten idle foreground checks were unchanged at 168,136.
These are bidirectional WebSocket totals before SSH on Linux, with warm
connections and 2.03 seconds between polls. They exclude terminal screens,
HQ, compression and cellular overhead. The periodic full check remains
necessary for changes with no event. A dropped event followed by a later
change recovered on the next check in both scopes.

A separate Linux exercise ran the catalog loop on one connection through
foreground, hidden alerts and resume. The fixture accepted one connection
and removed the listener. An in-flight hidden result stayed separate while
the resumed workspace matched a fresh read, including changed windows and
directories. With one targeted update in each interval, full reads were
still due after 10 seconds normally and 30 seconds with Data saver.

The alert policy needs both the saved preference and current Android
permission. The Rust lease test covers revoke and regrant. An isolated
JVM exercise with synthetic Activities checked the JNI callbacks across
a handoff, a late detach and permission changes. In a separate timeout
simulation, the old service tried one new SSH connection after alerts
were disabled or its owner changed. Both counts fell to zero while the
authorized path made one attempt. Requests already underway can finish.

### Android 16 background checks

On the x86_64 emulator, keep the saved Phone alerts preference enabled.
With a single idle shell, a synthetic attention endpoint and the launcher
in front, compare 40-second windows after the app settles. Count attention
requests on the server and bytes in both directions on a loopback relay
between the emulator and SSH.

| Notification permission | Attention requests | SSH bytes |
| --- | ---: | ---: |
| Denied | 0 | 588 |
| Granted | 10 | 18,280 |
| Revoked again | 0 | 544 |

The service ran in the foreground during the granted check. There were
no new SSH connections during any measured window. Bringing the app back
resumed reads after each denial. Existing connections still carry traffic.
This fixture does not measure carrier billing or all traffic on the device.

### Remaining checks

- Check a physical Fold with the vendor keyboard, system navigation
  modes, a live account and actual mobile data counters. The emulator
  changes display size without a hinge sensor.
- `python3 scripts/test-terminal-exit.py target/debug/collie --floating-controls`
  passed the live-layer checks. Rune also logged an `on_key` view commit
  on six of six scroll frames in the debug build. Profile the handler
  before deciding which updates can skip rebuilding the view. This
  warning does not establish how many frames a phone drops.
- `git diff --check` passed. `cargo fmt --check` reported existing
  differences in `src/terminal_screen.rs` and
  `src/terminal_screen/scroll_edge.rs`. Neither changed in this work.

## 0.2.207 - Editing, workspace navigation and mobile traffic

The gallery now has 105 captures. The second run matched the reviewed
images, including short and wide connection panels, the search handoff
from Tasks to Commands and two notification searches.

### Input and focus

- Run `python3 scripts/test-foldable.py target/debug/collie artifacts/fold`.
  A pasted 26-line draft put the cursor 37 points below the editor after
  opening Keys and 171 below it after collapsing. The proof follows the
  active line through expansion, collapse, Keys and keyboard transitions.
  It also moves to the middle of the draft, keeps Japanese composition
  active over three sizes, and commits it once. Very short windows can
  shrink the shortcut strip to keep the editor and Send reachable.
- Run `python3 scripts/test-usage.py target/debug/collie artifacts/usage`.
  The fixture serves a stale 99% quota, active five-hour windows and
  a weekly limit. The dialog hides the expired percentage and shows
  remaining capacity and reset times. A separate timed run let an active
  limit expire with the dialog open. It disappeared on the local tick.
- `COLLIE_STATUS_MOTION_PROOF=1` in demo mode covers notification
  search across 60 entries. It tests title and body matching, History,
  Back, plain text entry and the unavailable bulk dismissal. Set
  `COLLIE_TEST_NOTIFICATION_SCALE=1` for the 200-card session fixture.
- The live PTY test still measured 57 × 34 on the cover, 83 × 21 on the
  inner display, 51 × 8 with Details and the keyboard open, and 57 × 34
  after folding. These are Rune layout tests on Linux.

### Smaller workspaces

- Today tests touch selection and switching on 280, 320, 390 and 412
  point windows. On a 390 × 430 window the last expanded item used to
  leave its actions offscreen. The test now checks they scroll into view.
- With `COLLIE_TEST_REVIEW_READING=1`, the Review fixture exercises a
  patch search across a hinge with the keyboard open. At 320 points the
  query grew from 16 to 186 points and the selected line stays visible.
  The desktop check covers W to wrap and Escape to restore patch focus.
- With `COLLIE_TEST_EPIC_PHONE=1`, the Epic fixture checks touch access
  to completed stories, locating a selection and refreshing. The graph
  shows a full 75-point card at 640 × 320 and 125% scale. The initial
  layout showed 15 points. A 256-point pane keeps all four workspace
  tabs at least 44 points tall by using two rows.

### Mobile traffic

A local encrypted relay counted downstream bytes through the Android
SSH library on Linux. Both runs used delayed SSH compression, the same
client and 18,000 synthetic archive entries. The only difference was
the HQ host. The initial read includes a failure on page seven followed
by a retry. Later rows measure one change at a time.

| Operation | Previous HQ | Updated HQ |
| --- | ---: | ---: |
| Load and retry | 2,008,642 | 1,429,862 |
| Rename | 1,849,780 | 46,324 |
| Hide | 1,850,764 | 20,464 |
| Resume | 1,851,544 | 20,456 |
| Add | 1,850,608 | 20,568 |
| Total | 9,411,338 | 1,537,674 |

The 83.7% reduction applies to this sequence. Carrier traffic, uplink,
phone CPU and battery were outside the measurement. A matching host is
needed for page revalidation and gzip. `python3 scripts/test-hq-attention.py`
covers authentication, older clients, compression and sparse pages.
Worker tests reproduce an archive arriving ahead of its corresponding
live revision, an interrupted page and a newer revision arriving during
a read. A stale result cannot replace the visible archive.

## 0.2.206 - Fold continuity, terminal input and smaller downloads

### Cover and inner display

The live Rex proof reproduced two issues. An unowned preview kept the
previous 80 × 24 grid even after the terminal pane changed size. An
unexpanded draft switched to the inline desktop controls. To repeat
the check, run `python3 scripts/test-terminal-exit.py target/debug/collie --unfold`.
The final test leaves a 59 × 29 grid behind, releases the other client's
lease and asks the foreground view to fit it before any input. The PTY
program prints its dimensions on resize. Assertions compare that output,
the Rex frame and the space measured by Rune. Ten consecutive reruns
with fresh sessions matched the reference at all nine steps, including
the terminal size, focus, ownership and presence of the docked editor.

| Window in points | Keyboard | Columns | Rows |
| --- | ---: | ---: | ---: |
| 476 × 800 | 0 | 57 | 34 |
| 932 × 650 | 0 | 83 | 21 |
| 932 × 650 | 286 | 83 | 8 |
| 720 × 650 | 0 | 77 | 21 |
| 932 × 650 | 0 | 83 | 21 |
| 932 × 650 with Details | 0 | 51 | 21 |
| 932 × 650 with Details | 286 | 51 | 8 |
| 932 × 650 after closing Details | 0 | 83 | 21 |
| 476 × 800 | 0 | 57 | 34 |

- The same composer stays docked through the sequence. In the short
  inner-screen case it initially left four rows. Moving shell actions
  inline and reclaiming an empty footer restored four more.
- The shared viewport test exercises panning, a manual fit, background
  focus, a second client and the return from Epic. The IME tests also
  check the selected terminal, composition, saved drafts and restart.
- The Usage fixture renders simulated Codex and Claude accounts from
  folded Details, docked Details and Commands. It checks the authorized
  HQ response, usage percentages and reset times.
- The motion proof sampled 357 frames around Keys, including reversals,
  an expanded draft, the inner display and reduced motion. Finder →
  Commands held the backdrop at full strength for 14 frames. Before the
  change the first frame dropped to 22%. The input stayed focused.
- On a 360-point screen, switching Data saver displaced Refresh by 15
  points. The final vertical displacement was zero at 360 and 540 points.
  The 12-point switch transition finished immediately under reduced
  motion. Start, Clear and Refresh kept their positions at four widths.
- The search fixture checks an actual Rex terminal with 400 lines. Up
  now selects line 190 from line 371 and Down returns to 371. The test
  waits for the resized PTY before checking the visible match. The
  original draft survives Done and Android Back.
- The cleanup fixture checks the full worktree path, the extra decision
  for an uncertain task and confirmation at 256 points. The HQ checks
  cover replaced terminals, later assignments, failed steps and recovery.

### Data and releases

`python3 scripts/measure-client.py --feeds` compares the same authenticated
loopback requests with and without revalidation. Each row uses a fresh
client, one initial fetch and unchanged responses at the usual foreground
check count for a minute. HTTP totals include request and response headers.

| Fixture | Checks | Full bytes | Conditional bytes |
| --- | ---: | ---: | ---: |
| Live attention | 60 | 1,746,000 | 56,004 |
| Review | 30 | 980,490 | 45,501 |
| Today | 4 | 69,168 | 18,615 |

These numbers exclude SSH overhead. The savings require a matching HQ
host. Data saver also lowers passive check frequency with a legacy host.
The local JNI checks cover unavailable counters, 64-bit byte counts and
Activity replacement. The UI fixture displays a synthetic 400.0 KB change
over 3m 30s after closing and reopening settings.

### Shared UI and recovery

Run `python3 scripts/test-foldable.py target/debug/collie artifacts/foldable`
to combine the motion, terminal, Usage and input recovery checks. The suite
uses a temporary profile and discards inherited session and test selectors.

- In the zoom test, the last theme could fall outside the menu at 125%.
  The popup now fits within the visible overlay, including the space above
  the keyboard. All seven options were visible. Selection, Escape and
  relaunch passed.
- A full input queue retried the latest size. Held and missing receipts
  kept the unsent draft available for review. The terminal also accepted
  typing during delayed divider, tab order and transfer replies.
- The Android client library passed 134 tests plus three opt-in tests
  run separately. The integration suites recorded 85 passes for HQ
  sessions, 52 for Review, 27 for Today and 25 for Epic. Rune still logged
  two debug diagnostics during keyboard navigation in the HQ suite.
- Three runs of 500 rounds covered 18,000 layouts at three sizes across
  four workspaces on the Linux build host. The highest p95 was 5.03 ms
  in Command. No layout exceeded 16.67 ms. Resident memory was unchanged
  between warm and final samples in each run. This measures CPU layout
  time only and excludes Android presentation, startup and the network.

For the terminal, the same host ran `scripts/test-terminal-exit.py` with
the following options and a disposable local Rex server. These measurements
exclude display latency and the mobile network.

| Mode | Observation | Median | p95 |
| --- | --- | ---: | ---: |
| `--render-cost` | 101 × 34 stationary grid | 2.30 ms | 2.72 ms |
| `--render-cost` | Changed frame | 5.28 ms | 6.74 ms |
| `--render-cost` | Live key to frame | 18.09 ms | 19.67 ms |
| `--paced-echo` | 48 keypresses with 6 ms program delay | 13.54 ms | 15.46 ms |

All 70 ordinary keys took the input-only path. In `--touch-latency`,
the median interval from move to viewport publication was 3.66 ms and
the 90th percentile was 3.94 ms. Trackpad momentum and touch flicks
remained scoped to their terminal.

### Signed build and availability

The ARM64 and x86_64 packages reported 0.2.206, code 208, and matched
the 0.2.205 signing certificate. All 92 shared gallery images matched
the reviewed baseline. The simulated Fold suite also passed with
conflicting inherited proof selectors.

The live loopback manifest offered code 208. The Kotlin transfer check
read 51,925,701 bytes over the original path and 24,131,363 bytes over
the compressed path. Both yielded the exact same signed ARM64 APK.
This saves 53.5% for a client that supports compression. The upgrade
from 0.2.205 still uses the original path. Cancellation, retry and
corrupt downloads were checked separately with disposable inputs.
The browser check covered widths of 256, 360 and 980 pixels. Opening
the checksum kept the download button in place at all three widths.

The reflow and motion results use the shared UI with simulated input,
a desktop renderer and isolated Rex sessions. Physical hinge changes,
Android keyboard timing and installation of this release on a Fold
remain unverified. The desktop installation and running HQ service
were left unchanged.

## 0.2.205 - Android stability, quick switching and mobile data

- With a live terminal open in the Android 16 emulator, changing the
  system font scale from 1.0 to 1.15 recreated the Activity. In 0.2.204
  an SSH channel closed outside Tokio and the app aborted. The regression
  test in `android_ssh.rs` cancelled a real channel and hit the same panic.
  The worker now drops pending readers within the runtime.
- After upgrading to 0.2.205, four scale changes recreated the Activity
  in the same process with no panic. Live HQ reads resumed each time.
  Run `cargo test --locked --features android-client --lib shutting_down_a_worker`
  to exercise the channel shutdown without Android.
- Finder prioritizes the previous live task in All with no query. A real
  two-terminal sequence checked Return, tap and terminal focus. The
  closed-task test, filtering and Archive touch checks run in the gallery.
  The full HQ session suite passed 85 checks. It emitted two Rune debug
  diagnostics for commits during keyboard navigation. The 85 warnings
  about row identity in the earlier run were eliminated.
- The gallery compares 78 renders, including a 180-point Finder, Archive
  with 200 or 280 points above the keyboard and separate touch and keyboard
  request previews.
- Three debug runs of 500 rounds covered 18,000 layouts on this Linux host.
  The highest p95 was 4.16 ms in Command. No layout exceeded the 16.67 ms frame budget.
  These samples exclude GPU presentation, network time and startup.
- With 48 sessions and 56 blocks, a single unchanged catalog check used
  4,500 bytes versus 166,840 for a full read before SSH. The alerts path
  used 4,498 versus 62,714. With 8 ms of delay each way the first catalog
  took 606 ms and the typing p95 was 22.3 ms. A separate disposable Rex
  check covers ownership, status changes and session creation.

### Android 16 SSH relay

Upgrading the same emulator in place cut visible idle traffic by
67.9% with the default settings. Each cell counts both directions
over a separate 60-second period. All three runs resumed live reads.

| x86_64 build | Visible bytes | Hidden bytes | Hidden HQ reads |
| --- | ---: | ---: | ---: |
| 0.2.204 | 469,068 | 832 | 0 |
| 0.2.205 | 150,384 | 732 | 0 |
| 0.2.205 · Saver + alerts | 67,116 | 21,756 | 4 |

The relay forwarded encrypted SSH traffic to a temporary Rex server with
six idle terminals and a fixed HQ response. The response did not support
conditional reads. Activity Manager confirmed the foreground Activity for
each window. Android showed System UI timeout dialogs under software
emulation. We used the Activity Manager and relay counters for these
measurements and excluded interrupted runs. The accepted
pair used a 360×640 display override and a hardware timeout multiplier of 10.
The checks rejected reconnects and missing HQ reads. The device had no
hardware acceleration. VPN overhead and actual workloads limit
what these measurements can tell us about carrier usage.

## 0.2.204 - motion and Android lifecycle

- Command's folded editor moved 38.59 points during the original Keys
  transition. It stayed fixed after the change. The motion proof checks
  315 positions, including reversals, reduced motion, a tall keyboard,
  expanded drafts and a wider viewport.
- The first frame after entering Today or Review used to show the whole
  320-point drawer. Both sides now show 39 points on the first 60 Hz test
  frame and follow the same path on repeat. The proof checks 32 sequences
  across Command, Today, Review and Epic. Reduced motion stays immediate.
- The gallery has 72 reviewed captures, including intermediate frames.
  The checks run the same poll loop as the app. They cannot establish
  physical display timing.
- A live HQ fixture with 48 agents and one question used 290,070 HTTP bytes
  over ten reads. With conditional requests it used 33,014, including
  the first read. This requires the matching HQ host. Older hosts remain
  compatible.

### Android 16 SSH relay

Each cell counts bytes across both directions in a separate 60-second
interval. The same emulator upgraded from 0.2.203 with six idle Rex
terminals and an empty HQ fixture. Android reported the launcher resumed
for hidden intervals. All three runs resumed live reads afterward.

| x86_64 test build | Visible | Hidden | Hidden HQ reads |
| --- | ---: | ---: | ---: |
| 0.2.203, default | 479,117 | 449,580 | 15 |
| 0.2.204, default | 480,164 | 1,128 | 0 |
| 0.2.204, Data saver and Phone alerts | 173,604 | 73,412 | 5 |

The test APK included the lifecycle changes before the final drag handle
and conditional HTTP changes. System UI timeout dialogs appeared under
software emulation. The measurements cover the encrypted SSH relay,
exclude VPN overhead and do not predict battery or carrier usage. Physical
folding, keyboard timing and notification delivery still need a device.

## 0.2.203

| Work | Verified here | Limits |
| --- | --- | --- |
| Navigation and continuity | Same shared tabs and active indicator, immediate focus, drawer handoff and motion on workspace change. Folded, responsive and drawer proofs exercise interruptions, keyboard controls and reduced motion. | Hardware Back and focus with a real IME still need a device. |
| Dialogs, actions and status | Shared dialog surfaces, button sizing, list rows, action feedback, type and status styles. The gallery includes press, disabled and keyboard focus at two scales across seven themes. | Controls with platform-specific responsibilities retain native integrations. |
| State and hierarchy | Native captures for connecting, unavailable, empty, Command, Today, Review and Epic. Current workspace, active request and terminal stay visible in compact layouts. | CPU renders cannot establish actual display timing. |
| Agent attention | Inbox, Pinned and Working filters, request search, reply preview and explicit send, guarded approvals, delegation and return summaries. Checked folded search, desktop replies and delegation fixtures. | Away changes span the current session. Older HQ installations expose counts. Detailed delegated rows require the matching HQ code and remain read-only. |
| Terminal and touch | Drawer cancellation, flick, composition while folding, narrow action targets, clipboard and lost-receipt recovery. Test fixtures exercise keyboard clearance, selection and reconnect without replaying stale input. | Check real selection handles, keyboard behavior, TalkBack traversal and physical posture changes on Android. |
| Android host | JVM tests cover stale Activity callbacks, alert delivery logic, WebView navigation and update integrity. An isolated Android 16 emulator connects to six disposable Rex sessions. | Native Apple WebView, real network handoff, vendor background limits and actual device installation need their respective hosts. |
| Performance and traffic | First shared layout, repeated layout times, Linux memory samples, large diff parsing, delayed Rex typing, catalog bytes and Android encrypted traffic. | Physical frame presentation, cellular accounting and battery draw remain open. |
| Release | Signed ARM64 publication validates the APK and compares 64 shared frames before changing the feed. Feed tests exercise stale manifests, changed bytes and blocked publication. | The release VM verifies HTTP through loopback. The phone's final SSH and package installer steps require that phone. |

### Test environment notes

The normal Today run refused to resume an archived conversation while host
processes were visible. All 27 checks passed with the unmodified suite in
a private PID namespace. Production process checks stayed enabled. On Linux
with Bubblewrap, run this from the Collie directory with an absolute path
in COLLIE_BIN outside /tmp and Rex available in PATH.

```sh
out=$(mktemp -d)
PYTHONDONTWRITEBYTECODE=1 bwrap --ro-bind / / --unshare-pid --proc /proc \
  --dev /dev --tmpfs /tmp --tmpfs "$XDG_RUNTIME_DIR" --setenv TMPDIR /tmp \
  --bind "$out" "$out" -- python3 -u scripts/test-today.py "$COLLIE_BIN" "$out"
```

Review passed 52 checks with the standard
timeout after concurrent builds finished. Epic passed 25 checks.

The Android 16 x86 emulator used software virtualization. It ran a test build
with the same network changes as ARM64, before the final narrow-layout fixes.
Android system processes timed out under emulation. Treat emulator counters
as a controlled traffic comparison and exclude system-dialog interruptions
from gesture, background and timing claims.

### Measurements from 0.2.203

- Three debug processes completed 500 rounds each. Across 18,000 CPU
  layouts the worst per-workspace p95 was 7.8 ms. Three exceeded 16.7 ms.
  Median first layout was 183 ms. All final RSS samples were at or below
  their warmup value. Android process PSS was 67,079 to 67,126 KiB.
- The optimized 64,000-line change benchmark dropped from 79.62 to
  8.84 ms median over seven passes. The terminal harness measured paced
  echo at 30.5 ms p95 and touch to viewport publication at 6.4 ms p90.
- An Android emulator used a loopback SSH relay with six idle Rex terminals
  and an empty attention feed. Counting both directions after startup for
  64 seconds per mode gave 465,352 bytes and 55 attention reads with the
  default policy, versus 160,340 bytes and 18 reads with Data saver.
  The setting was loaded from the emulator profile at launch. There were no additional
  connections in either interval. On a separate lifecycle check, Android
  reported the launcher resumed and then Collie resumed. The relay stayed
  connected. This test does not estimate cellular or battery savings.

## Rex terminal details and previews

- Run `cargo test --locked --lib` and `cargo test --locked --lib -- --ignored --test-threads=2` on a Linux host with Rex. The disposable server test verifies the size owner, empty recovery state, consent, exact file bytes, conditional reuse, changed size and missing file.
- Run `python3 scripts/test-rex-preview.py` with OpenSSH server tools and Rex available. It creates temporary host and client keys, starts an isolated SSH daemon on loopback and serves a sample file in a disposable Rex session. The desktop OpenSSH and Android russh transports forward the same port simultaneously. The test checks the body, then stops one listener at a time and checks each port is released.
- Run `python3 scripts/test-terminal-exit.py target/debug/collie --menu`. Inspect the compact details, file confirmation and text preview captures. The sample includes literal script markup.
- Run `python3 scripts/test-hq-sessions.py`. Both providers must distinguish a missing transcript, an unrelated conversation in the expected filename and a matching transcript. Restart and archive tests use disposable conversations.
- Build `rex-latency` with `cargo build --locked --no-default-features --bin rex-latency`. Run `python3 scripts/test-rex-catalog.py target/debug/rex-latency --typing --delay 22 --typing-limit 350` against the baseline and changed worker. With 48 sessions, 56 blocks and four runs each, median saved-terminal readiness moved from 382 to 273 ms and median recovery from 830 to 723 ms. Worst recovery moved from 832 to 737 ms. The idle catalog exchange stayed at 4,500 bytes before SSH. The proxy adds 22 ms in each direction. These timings measure the worker and exclude phone rendering and physical network variation.

### Android server setup

- Run `python3 scripts/test-collie-setup.py` for the standalone helper’s host discovery, private HQ opt-in and invalid settings. Fixtures use a disposable host key, local Unix socket and fake NetBird and Rex command output.
- The gallery’s `COLLIE_SERVER_UI_PROOF` exercises Add server with a rejecting clipboard and a successful retry, checks that stale callbacks leave a new draft alone, and verifies valid and invalid setup pastes. The memory clipboard simulates write failures. It cannot validate the Android clipboard service.
- On a phone, copy the public key, switch to a trusted text editor and verify the complete public line. Return to the open form, paste a trusted non-secret setup code, verify the fields, then cancel and check the registry stayed unchanged. Repeat with Save on a disposable server. Confirm that the original session remains usable.
- Run `python3 scripts/test-rex-launch.py --android-preflight` to check automatic HQ against the isolated OpenSSH fixture. Its forced command only reads a fake token under the test directory. Test wrong SSH pin, missing Rex socket, malformed, oversized and rejected credentials, manual credentials and terminal-only access. The UI proof switches from automatic to manual and back, preserving the draft.
- Run `python3 scripts/test-collie-setup.py` to check the helper’s authenticated loopback probe, refusal to replace an unexpected listener, explicit install behavior and Linux file installation with a stub systemd user manager.
