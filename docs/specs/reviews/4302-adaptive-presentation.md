# Review of adaptive presentation (#4302), WP-1 to WP-4

Reviewed 2026-12-30 against
[spec 4302](../4302-adaptive-presentation.md) 0.3.3. Commits: WP-1
25d730997 (#4303), WP-2 645ae6cbb (#4304), WP-3 b7380b42a (#4305), WP-4
d12c2a5a1 (#4306).

**Verdict: ready.** No rework packages. The review found two bugs in how
Back reaches a stack and fixed both here. T-20, the checks on real devices,
still waits for Nicho. The spec had one gap, which Nicho settled (D-19).

## Conformance

### Business rules

| ID | Verdict | Note |
|---|---|---|
| BR-1 | Met | Width only, through the breakpoint table. Default `Lg`, `.wide_from` per route |
| BR-2 | Met | With no presentation the plain stack code runs. The root is a base in `plan()` |
| BR-3 | Met | T-2 compares the native calls with a plain stack's |
| BR-4 | Met | `plan()` groups by presenter identity |
| BR-5 | Met | T-10 |
| BR-6 | Met | Both retentions, T-1 |
| BR-7 | Met | T-1, T-18, and `navigator_kept_screens.rs` for portals |
| BR-8 | Met | T-3 on the recording host, T-15 in a browser. On iOS and Android, T-20 |
| BR-9 | Met | T-3 sees no URL-sync call |
| BR-10 | Met | T-5 |
| BR-11 | Met | Back pops one, Escape and close take the surface. System Back had no test; added |
| BR-12 | Met | Links and `show` hold too (D-18), and the bar's back arrow since D-19 |
| BR-13 | Met | T-9, both halves |
| BR-14 | Met after fixes | Findings 1 and 2 |
| BR-15 | Met | T-6 |
| BR-16 | Met | T-6, modal and not |
| BR-17 | Met | T-7, T-13 |
| BR-18 | Met | T-8 |
| BR-19 | Met | Web in a browser (T-15). iOS, Android and macOS by reading and compiling; T-20 |
| BR-20 | Met | T-17. macOS portals have no focus trap, as section 4 says |
| BR-21 | Met | `UiLabels::{close, back}` and per-presenter labels |
| BR-22 | Met | T-11 |
| BR-23 | Met | T-12. Also fixes reloads of ordinary pushed screens |
| BR-24 | Met | T-14 |

### Use cases

| ID | Verdict | Note |
|---|---|---|
| UC-1 | Met | T-1, T-9, T-15 |
| UC-2 | Met | T-2, T-4 for the locked detail. Native gestures: T-20 |
| UC-3 | Met | T-7, T-18, T-6 for J/K |
| UC-4 | Met | T-3, T-15. Rotation on an iPad: T-20 |
| UC-5 | Met | T-11, T-12, T-14 |
| UC-6 | Met | T-4, T-7, T-17 |
| UC-7 | Met | T-3 keeps the nested stack. That Back takes its steps first had no test; added |
| UC-8 | Met | T-4, and `a_locked_screen_keeps_the_surface_open` for the ready-made presenters |
| UC-9 | Met | The core tests' presenter is an author's own |

### Data, API and design

| ID | Verdict | Note |
|---|---|---|
| DB-1 | Met | The form is worked out in `plan()`, never stored |
| DB-2 | Met | `Surface` in `present.rs` |
| DB-3 | Met | No new field in the tag |
| DB-4 | Met | `CODEC_VERSION` 35, `HANDLE_CALL_LEVEL` 7. The changelog didn't say so; added |
| API-1 | Met | |
| API-2 | Met | Both error cases have tests |
| API-3 | Met | |
| API-4 | Met | |
| API-5 | Met | |
| API-6 | Met | Robot `visible` and its `depth` check have a test under the `robot` feature |
| API-7 | Met | |
| API-8 | Met | Off-device; T-20 for the native side |
| API-9 | Met | |
| API-10 | Met | Leading is left and Trailing right (0.3.3) |
| UI-1 to UI-3 | Met | Sizes, motion, roles and slots read against section 5. Not looked at on a screen |

### Tests

| ID | Verdict | Where |
|---|---|---|
| T-1 to T-5, T-7, T-10 | Met | `navigator_presentation.rs` |
| T-6 | Met | `navigator_kept_screens.rs`, `a_screen_beneath_a_presented_one_stays_on_show` |
| T-8 | Met | stack SDK `tests/navigator.rs` |
| T-9 | Met | Unit half by WP-1. Browser half written in this review: `one_escape_closes_the_menu_then_the_region` |
| T-11 | Met | `inbound_links.rs` |
| T-12, T-13 | Met | `newcore_url_sync.rs`. On the suite's history fake, so entry counts stand in for `history.length` |
| T-14 | Met | stack SDK `ssr.rs` and `hydration_web.rs` |
| T-15 | Met | Written in this review: `focus_returns_to_the_row_when_the_detail_closes`, `a_field_keeps_focus_and_selection_across_a_crossing`, each for a region and a trapping dialog |
| T-16 | Partial | The off-device half passes: iOS `stack_policy`, `walker_ports`, and the native container tests here. On devices, `restack` across a rotation passes; a swipe that pops the base couldn't be checked on iOS (#4327) |
| T-17, T-18 | Met | `idea-ui-nav/tests/present.rs` |
| T-19 | Met | stream-spike `remote_attr.rs` |
| T-20 | Met | Failed 2026-12-30; the failed checks passed 2026-12-31. See [Device checks](#device-checks) |

### Work packages, decisions and section 6

| ID | Verdict | Note |
|---|---|---|
| WP-1 | Met | Its new portal methods weren't in the capability coverage list (finding 4) |
| WP-2 | Met | |
| WP-3 | Met | Bar the nested-stack limit it wrote into `accessibility.md` (finding 2) |
| WP-4 | Partial | `lint_project` is clean on `present/` and the recipes. It still warns on older code in files the WP touched (`modal.rs`, nav-showcase). Accepted: that code isn't part of this feature |
| D-1 to D-18 | Met | Each one is followed in the code |
| Security and privacy | Met | Params stay parsed by the route. Each screen reads its own query |
| Performance | Met | No surface, breakpoint read or key listener without a presentation |
| Logging | Met | One warning, for a presenter with no outlet |
| Rollout, existing users | Met | The changelog names the breaking fields and what changes for apps that present nothing |
| Docs | Met | Every file section 6 names was updated |

Extra: nothing out of scope. The files outside Owns are in the WP reports
and approved.

## Findings

All fixed in this review. The tests for findings 1 to 3 failed before their
fixes.

1. **Medium. `handlers/navigator/present.rs`, `presented_native_pop`: a
   native back over several screens popped the wrong number (BR-14).** The
   native container reports each popped screen before the flush runs any,
   and each report counted from the stack as it was before the first.
   - Failing case: list, three settings screens, a detail over the last. A
     back over two screens (iOS's back-button menu) left the list, not the
     first settings screen. Passing a screen that a surface lies over left
     one screen too many.
   - Fix: it counts from the stack with the queued commands applied.
   - Tests: `regression_a_native_back_over_two_screens_pops_two`,
     `regression_a_native_back_past_a_covered_surface_pops_to_the_root`.
2. **Medium. `handlers/navigator.rs`, `StackBackFallback`, and
   `back_override`: a stack nested in the screen beneath took system Back
   (BR-11, BR-14).** It had registered last, so Back popped a screen under
   the open detail and the detail stayed. `accessibility.md` recorded this
   as a limit. The same order let a stack or swap history in a hidden tab
   take Back, which is older than this feature.
   - Fix: a navigator whose enclosing screen isn't in front passes Back on.
     Beneath a surface, a native container hands it to the topmost surface.
   - Tests: `regression_system_back_closes_a_detail_over_a_nested_stack`,
     `regression_a_native_stack_beneath_a_detail_gives_it_back`,
     `regression_a_stack_in_a_hidden_tab_leaves_system_back_alone`. The
     native one is checked off-device only.
3. **Low. `host-mock`, `forget_handlers` kept portals' Back handlers**, so
   leak checks saw a presented screen as leaked. Cleared, with
   `regression_forget_handlers_drops_portal_back_handlers`. The spike test no
   longer clears them by hand.
4. **Low. `capability-coverage` failed.** `save_focus`, `restore_focus` and
   `set_portal_on_back` were in no list. `on_back` applies to Android only.
   The focus pair is now a recorded gap on Linux, Windows and GPU, which
   section 4's table already says.
5. **Low. Tests missing:** T-9's browser half, T-15, and system Back through
   a nested stack (UC-7). Written.
6. **Low. The changelog** didn't say that remote bundles and apps must be
   rebuilt together, or that a link puts its parent beneath it. Added.
7. **Low. The recipe check failed** on `CHECKED_AGAINST_IDEA_UI` (30, now
   35) and on `crates/mcp/README.md`, which had lost the names of 13 of the
   14 skills, not only `principles`. Both older than this feature.
8. **Nit.** `Presented::chrome` warned as unused in builds without `remote`,
   and T-13's comment cited BR-24 for BR-17.

**Left as they are**

- Reopening a detail from the keyboard while the last one is still playing
  its exit can save the leaving surface's close button as the place to
  return focus to. It needs a press within 240 ms, and focus then falls to
  the page.
- VoiceOver always has focus on something, so iOS can't tell that a person
  moved on. `accessibility.md` says so.

## Verification

Run once, on a snapshot of 96ee9533a plus this review's changes, because
another session's edits kept the shared tree from compiling.

| What | Result |
|---|---|
| runtime-vocabulary, stack-navigator, swap-navigator, host-mock | 1185 passed |
| runtime-vocabulary with `robot` | 1156 passed |
| idea-ui, idea-ui-nav | 1086 passed |
| mcp-catalog, mcp-design-server, recipe check | 113 passed |
| stream-spike `remote_attr` | 39 passed |
| backend-android-mobile, ios-navigator-helpers, backend-ssr | 444 passed |
| scene-parity, capability-coverage | 58 passed, after finding 4 |
| Browser: backend-web | 358 passed, T-9, T-12, T-13 and T-15 among them |
| Browser: stack-navigator `hydration_web` | 2 passed, T-14 |
| `cargo check` for the iOS simulator, Android and macOS | clean |
| `lint_project` on `present/` and the recipes | clean |

Not run then (see Device checks): anything on a device or emulator, or any look at the
presenters on a screen. The rest of stream-spike (#4315) and the
remote-loopback panic (#4313) are filed apart.

## Device checks

T-20, run once on 2026-12-30 at c54227683, on an iPad Air 11-inch (M4)
simulator (iOS 26.5) and an API 34 emulator set to 1200 x 540 dp. The app was
a probe built from `examples/nav-showcase`: a pushed list holding a stack of
its own, and one detail with a field and a nested stack, presented as a
drawer, a modal and an inline region. The verdict in this review predates
these checks.

| Check | iOS | Android |
|---|---|---|
| Rotation: the detail isn't rebuilt, and field text and the nested stack are kept (UC-4, UC-7, BR-8) | Pass | Pass |
| Rotation: focus stays in the field (BR-19) | **Fail**: lost going from push back to drawer or inline (#4328) | Pass |
| Back arrow of the pushed form shows the list (UC-4) | Pass | Pass, by system Back |
| Screen reader stays in a modal or drawer (BR-20) | Pass in the accessibility tree. VoiceOver itself can't run in the simulator | **Fail**: Tab and the tree reach the list (#4331). TalkBack wasn't driven |
| Screen reader reaches an inline region (BR-20) | **Fail**: the region is one element (#4329) | Its contents are in the tree |
| Back over an inline region, with and without a nested step (UC-7) | Not applicable | Pass |
| Back over a drawer or modal with a nested step (UC-7) | Not applicable | **Fail**: closes the surface (#4330) |
| Swipe back on the list beside an inline region (BR-14) | **Fail**: no swipe pops anything, even with no detail open (#4327). Tried by hand | Pass: closes the detail, the list stays |
| Back over a detail whose list screen holds a stack (finding 2) | Not applicable | Pass, opening either first |
| Back-button menu over two screens with a detail open (finding 1) | Not applicable: the native bar is hidden, so there is no menu. A long press on the header's arrow did nothing | Not applicable |

Also found, older than this feature: iOS uses wrong accessibility trait bits
(#4332).

### Rerun, 2026-12-31

The failed checks, once each at 06aa8b76a, after WP-5 and WP-6: an iPad Air
11-inch (M4) simulator (iOS 26.5) and an API 34 emulator at 1200 x 540 dp with
TalkBack. The same probe, plus a field on the list and a menu in the detail.

| Check | Result |
|---|---|
| iOS: a swipe from x = 2 on the list beside an inline region pops it (#4327) | Pass. The list and its detail go together (BR-14) |
| iOS: focus and typing stay in the field from drawer or inline to push and back (#4328) | Pass |
| iOS: an inline region's contents are reachable (#4329) | Pass, by UIKit's own accessibility traversal in the running app. `idb ui describe-all` still shows the region with no children: it lists none for any labelled container, shown by switching the view's container type. VoiceOver can't run in the simulator |
| Android: Back on step 2 of a drawer or modal goes to step 1, then closes; Escape closes it all (#4330) | Pass |
| Android: the same after rotating from push to drawer, modal or inline | Pass |
| Android: Tab, the compressed `uiautomator` dump and TalkBack stay in the drawer or modal (#4331; TalkBack on the modal) | Pass. Tab also stops once on the scrim |
| Android: after closing, the list is reachable and focus returns to the row | Pass |
| Android: a menu inside the modal is reachable and picks by touch | Pass. Back and Escape don't close the menu first (below) |
| Android: rotating keeps focus; Back over an inline region is unchanged | Pass |
| Android: an inline region has its title as pane title, and TalkBack walks into it | Pass |

Found by the rerun, outside the checks:

- Android: with a menu open in a presented modal, one Back or Escape closes the
  menu and the modal, against BR-13 (#4342).
- iOS: opening a region while typing in a list field takes the field's focus
  (#4333, now seen on a device).
- Android, not from this feature: TalkBack skips static text (#4341).

## Rework

None.

## Spec changes needed

- **BR-12 and API-6: the bar's back arrow over a locked detail.** Done as
  D-19 in 0.3.5. With an inline region open over a pushed list, the list's
  back arrow dropped a detail that locks Back, with any unsaved work in it.
  Nicho chose that it does nothing. Test:
  `regression_the_bars_back_arrow_keeps_a_locked_detail`, which failed
  before the change.
- **T-20** should add: Android Back over a detail whose list screen holds a
  stack of its own, and iOS's back-button menu over two screens with a
  detail open (findings 1 and 2).
