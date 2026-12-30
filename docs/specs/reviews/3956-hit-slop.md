# Review of hit slop (#3956), WP-1 to WP-5

Reviewed 2026-12-30 against [spec 3956](../3956-hit-slop.md) 0.3.0.
Commits: WP-1 630ff23b8 and 4153f4bed, WP-2 8662776c5 and 867b8a8bd, WP-3
0550bfee5, WP-4 1df3e2383 and 7c1a6eec9, WP-5 deaab7e7e and 6177201d5,
snapshots eda82b7b1.

**Verdict: ready.** No rework packages. The review fixed one small web bug
and a broken iOS simulator test, and added the missing tests around the
parts nothing had run. T-14 and T-16, the checks on a simulator and an
emulator, passed afterwards ([Device runs](#device-runs)).

## Conformance

### Business rules

| ID | Verdict | Note |
|---|---|---|
| BR-1 | Met | Frames in `hit_slop_no_layout.rs`, scroll extents in T-12. No backend reads the fields for layout, painting or accessibility |
| BR-2 | Met | T-1 |
| BR-3 | Met | T-2, on web with real input too |
| BR-4 | Met | T-3 |
| BR-5 | Met | T-4 |
| BR-6 | Met after fix | Finding 1, web only |
| BR-7 | Met | T-6 |
| BR-8 | Met | T-7. Android also has the portal container cases |
| BR-9 | Met | Web: real mouse and touch (finding 3). Android: the events and Android's own dispatch, off-device (finding 4). iOS: T-14, UIKit's own controls included |
| BR-10 | Met | The iOS event type check is right (see "Checked, no fault found") |
| BR-11 | Met | T-13, T-15, and the web candidate selector |
| BR-12 | Met | On an axis an ancestor can scroll, Android may complete a lift just past the tap area, as API-5 says |

### Use cases

| ID | Verdict | Note |
|---|---|---|
| UC-1 to UC-3 | Met | Shared rules, web in a browser, Android's walk |
| UC-4 | Met | Same, after finding 1 |
| UC-5 | Met | Android: the list moves through the same positions for a swipe from slop as for one from the box. Web: a cancelled pointer fires nothing. iOS: T-14 |
| UC-6 | Met | Shared rules, web, Android's walk |
| UC-7 | Met | Web: the field takes the focus and keeps it, with real input. The keyboard itself: T-14, T-16 |

### Data and API

| ID | Verdict | Note |
|---|---|---|
| DB-1 | Met | |
| DB-2 | Met | `CODEC_VERSION` 34, with its line |
| API-1 | Met | |
| API-2 | Met | As written, 0.2.1 included |
| API-3 | Met | SSR's reset is unchanged |
| API-4 | Met | |
| API-5 | Met | |
| API-6 | Met | |

### Tests

| ID | Verdict | Where |
|---|---|---|
| T-1 to T-7 | Met | `runtime_shared::touch::hit_slop` |
| T-8 | Met | `style/tests.rs`, `style_parity.rs`, the CSS golden, `hit_slop_no_layout.rs` |
| T-9 | Met | One test compares two of the lists, another pins the third |
| T-10 | Met | `css`, and `backend-email` `tests/hit_slop.rs` |
| T-11 | Met | Scripted events in `primitives/hit_slop.rs`. Real input and the real Checkbox and Radio added in `hit_slop_input_tests.rs` |
| T-12 | Met | |
| T-13 | Met | iOS `hit_slop_policy.rs` |
| T-14 | Met | [Device runs](#device-runs). Its test program would have failed at the first press before finding 2 |
| T-15 | Met | `hit_slop_policy.rs`, and now the Kotlin itself (finding 4) |
| T-16 | Met | [Device runs](#device-runs) |
| T-17 | Met | `idea-ui/tests/touch_target.rs` |

### Work packages and section 6

| ID | Verdict | Note |
|---|---|---|
| WP-1 to WP-4 | Met | |
| WP-5 | Partial | `lint_project` is clean on `touch.rs`, `button.rs` and `icon_button.rs`. It warns 9 times on `checkbox.rs` and 3 times on `radio.rs`, none on a line this feature wrote. Accepted |
| D-1 to D-7 | Met | Only the four controls have a tap area, and a test says the others have none |
| Performance | Met | One resolution per press. The 1,000-owner browser test prints the cost of a press |
| Known limits | Met | All in `docs/styling.md` |

Extra: `examples/hit-slop-demo` (57b433233), the screen for T-14 and T-16.
It landed during the review and was not reviewed.

## Findings

All fixed in this review.

1. **Low. `backend/web/src/primitives/hit_slop.rs`, `clipped_at`: a page
   that scrolls lost its tap areas (BR-6).** The check took an `overflow` on
   `<body>` or `<html>` as a clip at that element's box. The viewport takes
   that `overflow`, and those boxes clip nothing.
   - Failing case: `body { overflow-x: hidden; height: 100% }` on a page
     that scrolls. A control below the first screenful has no slop.
     Idealyst's own page template sets no `overflow`, so this needs a host
     page that does.
   - Fix: the root never clips, and `<body>` only when the root has an
     `overflow` of its own.
   - Test: `hit_slop_regression_a_scrolling_page_does_not_clip_at_the_body_box`.
2. **Low. `backend/ios/mobile/tests/hit_slop.rs`, `scene`: T-14's program
   pressed with an event slop refuses.** A bare `UIEvent` answers -1 for
   `type`, not `UIEventTypeTouches` (0), so the first assertion would have
   failed and read as a bug in the feature. It now uses a subclass that
   answers 0. Type-checked for the simulator, not run.
3. **Low. Web had only been tested with events a script made**, and the
   labelled Checkbox only as a stand-in (T-11). The headless test driver now
   sends real mouse and touch input when a test asks for it. New tests press
   a pressable in a row, a press-down pressable, a text field and an
   `on_touch` drag, and check that focus shows no keyboard ring. The real
   `Checkbox` and `Radio`, labelled, change once for a press near the square
   or ring and once for one on the label. No fault found.
4. **Low. Nothing ran Android's event code** (`RustHitSlop.kt`, T-15).
   `tests/hit-slop/run-host.sh` now compiles that file and runs it over
   Android's own `MotionEvent` and view dispatch, using the layoutlib that
   comes with Android Studio. It covers the moved down, history, split-screen
   offsets, two fingers, leaving the tap area, scrolling from slop, positions
   in a scaled view, and the walk against Android's dispatch on 2,000 random
   trees. Seven deliberate faults in the Kotlin were each caught.
   `cargo test -p backend-android-mobile` runs it, and skips it where Android
   Studio is missing. The JNI call and the scan for controls need a window, so
   they stay with T-16.
5. **Nit. `CHANGELOG.md`:** three unreleased entries still said that iOS,
   Android or every backend ignores the fields. Corrected.

6. **Nit, not from this feature. `newcore_url_sync.rs`: three URL tests
   failed in a full browser run.** Two took the first `<input>` on the page
   as the detail's field, and other tests leave fields there. The third
   failed because those two stopped halfway. They now look inside the detail.

**Checked, no fault found**

- iOS, `event_allows_slop`: in the iOS 26.5 UIKit binary a touches event
  answers 0 for `type` and a hover event 11, so the check lets presses
  through. That UIKit hands such an event to `hitTest:withEvent:` for a real
  touch is known behaviour, not something observed here.
- Web, a second finger: it ends the first finger's slop press. By reading,
  this matches the box, where a browser sends no click for a press that a
  second finger joined. Not tested; the driver sends one finger.

## Verification

Run once per suite, on exports of a commit, because other sessions' edits
kept the shared tree from building.

| What | Result |
|---|---|
| Host tests of the shared, CSS, wire, macro, SSR, email and design crates, `runtime-vocabulary`, `backend-ios-mobile`, `backend-android-mobile`, at 6177201d5 | 3,390 passed. One failure is left, older than hit slop (below) |
| `idea-ui`, `idea-ui-layout`, at 6177201d5 | 1,243 passed. This covers 6177201d5, which had only been type-checked |
| `backend-android-mobile`, `backend-ios-mobile` with this review's changes, at c0854a958 | 443 passed, the Kotlin host check among them |
| Browser: `backend-web` with this review's changes, at c0854a958 | 370 passed, after finding 6 |
| Type checks: iOS device and simulator, Android | clean |
| Kotlin runtime, whole, against API 36 and AndroidX | compiles |

Seven more test programs failed in the first run and passed on a second:
six compile-fail suites, because the export lacked its Cargo config, and
`robot_calls_without_robot`, because the combined build turned `robot` on.

Failures that are not from this feature:

- `runtime-macros-expand`: two tests fail because `GlueOverlay::on_back`,
  added in 25d730997 (#4303), is missing from the `ui!` setter tables.
  Filed as #4326.
- Website `ssg_parity`: its goldens predate the palette tokens. It fails the
  same way before 630ff23b8. The new goldens will also need the new pressed
  selector and `--iy-hit-min`. Filed as #4324. It was not run to a result
  with hit slop in.

The review itself ran nothing on a device, simulator or emulator.

## Device runs

Run once each on 2026-12-30 by the coordinator, on Nicho's go, from a clean
export of e18104c0b with `examples/hit-slop-demo`. Input came from `idb`, `adb`
and the emulator's own input devices. Every press was read off its counter.

**T-14, iPhone 17e simulator, iOS 26.5: passed.** `tests/hit_slop.rs` printed
`hit_slop: ok`. UC-1 to UC-7 behave as specified, with the pressed style on while
the finger is in slop. A `UIButton` and a `UISwitch` fire from slop for a touch
that began outside them. A field and an area take focus from slop, the keyboard
comes up, and a second slop press keeps it. Button, IconButton, Checkbox and
Radio fire from their tap area with no style from the app. Press-down, long
press, drags, `on_touch` positions, a disabled control, a slider and a popover's
edge are as on the box. Not run: hover and a secondary click (`idb` has no
mouse), and a screen without any slop.

**T-16, Pixel 7 emulator, API 34: passed.** Steps 1 to 18 and 21 to 24 of
`tests/hit-slop/CHECKLIST.md`, with real two-finger, pen and mouse input, and
split screen with the app in the lower half. Not run:

- Step 19, a scaled or rotated parent: the demo has none. `run-host.sh` covers
  a scaled one.
- Step 20, an app without any slop: the demo always has some.
- Step 14, the look of a hover: the demo's button has no hover style. The press
  and the secondary click passed.
- Step 21 in a list: the page takes a vertical drag from a list inside it
  ([#4336](https://lumitask.app/lumi/idealyst/t/4336)), so it was measured on
  the page instead. It moved as far from slop as from the box, within 1 dp.

The runs found no defect in hit slop. They found three others:
[#4335](https://lumitask.app/lumi/idealyst/t/4335) (iOS: a focus-only view loses
the focus its tap gave), #4336 above, and
[#4337](https://lumitask.app/lumi/idealyst/t/4337) (Android: a horizontal
scroller's border scrolls with its content). The demo's list rows were squashed
until no slop was left between them. Fixed before the presses were run.

## Rework

None.

## Spec changes needed

- T-11 and T-15 could name the new tests: real input on web, and the Kotlin
  host check.
