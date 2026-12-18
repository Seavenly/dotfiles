# Rex client audit - 18 December 2026

The [earlier audit](rex-opportunities.md) tested the server API and consulted
client actions for forwarding. This pass compares the workflows in the
[Mac actions](https://www.superlogical.com/rex/docs/reference/mac-actions),
[iOS actions](https://www.superlogical.com/rex/docs/reference/ios-actions)
and release notes with Collie's shared desktop and Android implementation.
It is a documentation and code review. The upstream apps were not run on hardware.

## Baseline

- [Rex Server](https://www.superlogical.com/rex/changelog?platform=server)
  1.0.1, API 31 on this host. The 1.0.2 previews are outside this baseline.
  The changes here require no change to protocol negotiation.
- [Mac 1.0.1](https://www.superlogical.com/rex/changelog?platform=mac) and
  [iOS 1.0.3](https://www.superlogical.com/rex/changelog?platform=ios)
  provide the stable client references. Compare phone and iPad behavior
  with folded and unfolded Android respectively. Recheck layout and input
  on Android because the keyboard and window lifecycles differ.
- [Windows](https://www.superlogical.com/rex/changelog?platform=windows)
  is alpha. The [download page](https://www.superlogical.com/rex/download)
  lists Android as upcoming. Watch both for stable client releases.
- Rune is pinned in scripts/bootstrap.sh. Compare the checkout with
  [dev commits](https://github.com/anomalyco/rune/commits/dev/) and
  [merged changes](https://github.com/anomalyco/rune/pulls?q=is%3Apr+is%3Amerged).
  Verify integration against the pin before relying on a new API.

## Where the ideas fit

| Rex workflow | Collie decision and verification |
| --- | --- |
| Manage multiple forwarded ports | Extend Terminal details with **Keep open** and Servers with a list that only appears while needed. Individual Stop and Stop all release the worker leases. The phone proof uses two hosts serving the same port. The SSH fixture exercises a real listener. |
| Return to a session on another device | Let the existing reference carry an internal link. Shells use the same action with a session and block ID. Finder resolves IDs locally across servers. Users still choose the result. The desktop proof resolves a secondary server with a device-specific prefix. |
| Upload while composing | Guard submit, Enter and retry in the shared composer while its target has a pending upload. Preserve the draft and let the user send when ready. A different terminal remains usable. |
| Accelerate selection at an edge | Extend the existing gesture in local scrollback, up to five rows per 65 ms. Bound a stationary hold to ten seconds. Test selected text across the boundary and release. No additional Rex reads. |
| Pair with a code | Let the host display the existing setup text as a QR. A phone scanner can copy it for Paste setup code. Preserve fingerprint verification, device key authorization and HQ retrieval over SSH. This is Collie's own format. |
| Activity, attention and quick switching | Finder filters, pinned agents, the unified list and From agents already cover these jobs. Keep server identity in results when resolving a link. |
| Restore, undo close and program resume | Use Archive for resumable conversations and Terminal details for restart trust. Closing a shell can destroy live process state. Offering a generic Undo would promise recovery Collie cannot guarantee. |
| Pane management, quick terminals and scratch windows | Command splits, pinned previews, shells and panel toggles already handle side-by-side work. Avoid another window hierarchy and a second set of tab controls on narrow screens. |
| Search, key sequences, hardware keyboard and IME | Retain Find output, shortcuts, the command palette, mobile Keys and Rune text composition. Keep terminal selection separate from mouse events sent to the running program. |
| Themes, fonts, caret animation and line height | Keep theme, terminal sizing and reduced motion shared. Independent row spacing needs matching size negotiation, hit testing and fold transitions before it can safely change the terminal grid. |
| Diagnostics, permissions and updates | Keep connection details under Servers, updates under About and decisions in the existing attention flow. Remote actions must not silently grant permissions or install updates. |
| Jump hosts, pairing and persistent tunnels | Retain the verified SSH route. A second hop needs its own host verification and failure reporting on Android. Never silently recreate a listener after reconnect when a different process could own its port. |
| Automation and client commands | Rex client actions describe behavior in those clients. They do not automatically provide a Collie UI or a safe RPC. Keep generated recommendations optional and require an explicit launch. |

## Future editions

Each manual Engineering brief asks for platform-specific checks and current
Rune changes. HQ provides only validated version identifiers when available.
An unknown baseline means compatibility needs verification. Checks are
research instructions, not a guarantee that the search provider can reach
every feed. A quiet release need not consume a story slot.

Before acting on an idea, identify the existing owner, compare mobile and
desktop behavior, check the installed server and Rune pin, and describe a
test that would show the improvement. Keep the user's approval boundary
for anything that launches work, transfers credentials or opens a listener.
