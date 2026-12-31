# 3956 Hit slop

| | |
|---|---|
| Status | [Reviewed](reviews/3956-hit-slop.md) as ready; T-14 and T-16 passed on 2026-12-30 |
| Version | 0.3.2 |
| Author | Hit slop coordinator session (Opus), 2026-12-30 |
| LumiTask | [#3956](https://lumitask.app/lumi/idealyst/t/3956); later backends [#4298](https://lumitask.app/lumi/idealyst/t/4298) |
| Design | None needed: nothing is drawn |
| Estimate | Not timed. Five work packages, about 2,500 changed lines. The manager sized the phone-first part at 29 worker-hours with a web `::before` and a layout rule; D-4 removes both. |

## 1 Summary

**Problem.** A control smaller than a fingertip is easy to miss on a
phone. The only fix today is to grow its real box
(`idea_ui::touch::touch_target`), which moves everything around it. Nicho
wants tighter UI without missed presses.

**Who it's for.** App and component authors, and everyone who taps their
apps.

**Goals.**
- A press that lands just past a control's edge presses that control.
- Layout, painting and scroll extents stay exactly as they were.
- The same press gives the same result on web, iOS and Android.
- idea-ui's Button, IconButton, Checkbox and Radio get a 44 pt tap area on
  phones by default.

**Non-goals.**
- Press retention: how far a finger may drift before a press cancels.
- macOS and the GPU, CPU, Windows and Linux backends (#4298). They carry
  the fields and ignore them.
- Hover, cursor and keyboard focus rings past the box.
- An inspector overlay that draws the tap areas.
- Android `pointer_events` outside the slop walk (implemented since, by
  #4355; [styling.md](../styling.md)).
- `roku`, `terminal` and email, which have no touch.

## 2 Feature description

Five style fields say how far a view's tap area reaches past its box.
When a press begins, the backend first checks what is under the finger. If
that isn't already somebody's press, the nearest view whose tap area covers
the point gets it, as if the finger had landed on the view's own edge.

A **press owner** is a node that acts on a press: a pressable, button,
link, toggle, slider, text field or area, focusable view, or a view with
`on_touch`. The **owner at a point** is the nearest press owner at or above
whatever an ordinary hit test finds there.

### 2.1 Business rules

- **BR-1** The fields MUST NOT change layout, painting, scroll extents,
  accessibility frames or `on_layout` reports.
- **BR-2** On each side the tap area reaches past the box by the larger of
  that side's `hit_slop_*` and half of what the box lacks of
  `min_hit_size` on that axis. Reach is at least 0 and at most 64 px.
  Only absolute lengths count; `Percent`, `Auto`, `FitContent` and `Full`
  are 0.
- **BR-3** A view's own box always beats another view's slop. If the point
  has an owner, slop applies only to views inside that owner (a small
  button inside a pressable row beats the row).
- **BR-4** Things that don't take presses (text, images, plain views)
  don't block slop unless they cover the view itself (BR-7).
- **BR-5** Where several tap areas cover the point, the view whose box is
  nearest (straight-line distance) wins, so a gap between two controls
  splits down the middle. On an equal distance, the box with the smaller
  top wins, then the smaller left. If the nearest can't take the press
  (BR-6 to BR-8), the next nearest is tried.
- **BR-6** Slop stops where the view would be clipped. It reaches past
  ancestors that don't clip and MUST NOT reach outside an ancestor that
  does (`overflow: hidden`, any scroller's viewport). The view's own
  `overflow` doesn't limit its slop.
- **BR-7** A slop press counts as a press at the **probe point**: the
  touch point moved into the view's box, a quarter of the shorter side in
  from the edges. If the owner there isn't the view (something covers it,
  `pointer_events: None` lets the press through, or a nested control sits
  there), that view gets no slop press.
- **BR-8** Slop stays within its layer. A layer is the app's root or one
  portal's content. Pressing beside a popover dismisses it, however much
  slop its edge buttons have.
- **BR-9** The press then behaves as one on the box: pressed state, focus,
  press-down activation, long press, a scroll that starts there, and a
  disabled control staying inert. `TouchEvent` positions report where the
  finger is, so view-local ones can fall outside the box.
- **BR-10** Only the primary press uses slop, from a finger, pen or mouse.
  Hover, wheel and secondary presses use the box.
- **BR-11** Slop does nothing on a slider, a scroller or embedded content
  (web view, video, canvas), or on a view that owns no press.
- **BR-12** A press that uses slop is decided once, when it begins. It
  completes if the finger lifts within the tap area.

### 2.2 Use cases

- **UC-1 Near miss.** A 28 px IconButton has `min_hit_size: 44`. A finger
  lands 6 px below it, on empty space. The button shows pressed and
  fires on release.
- **UC-2 Two neighbours.** Two such buttons sit 10 px apart. A finger 4 px
  from the left one presses the left one; one on the right button's box
  presses the right one even though the left one's area covers it.
- **UC-3 Button in a row.** A finger lands on a pressable row, 5 px from
  its trailing button. The button fires, the row doesn't.
- **UC-4 Scrolled edge.** A button is flush with a scroller's bottom edge.
  A finger below the scroller doesn't press it.
- **UC-5 Swipe.** A swipe that starts in slop inside a list scrolls the
  list and presses nothing.
- **UC-6 Covered.** A toast covers a button. A finger on the toast, near
  the button, doesn't press the button.
- **UC-7 Text field.** A finger 5 px above a field with slop focuses it and
  raises the keyboard.

## 3 Data model

No database. The new `StyleRules` fields, placed right after
`pointer_events`:

- **DB-1** `hit_slop_top`, `hit_slop_right`, `hit_slop_bottom`,
  `hit_slop_left` and `min_hit_size`, each `Option<Tokenized<Length>>`,
  default `None` (no slop). None is animatable, so there are no
  `*_transition` fields. Included in the style cache key and merged like
  any other field.
- **DB-2** The same five fields on `WireStyleRules`, `#[serde(default)]`,
  converted both ways. `PROTOCOL_VERSION` stays as it is (its policy: a
  defaulting field needs no bump). Remote components encode `StyleRules`
  by position, so `CODEC_VERSION` goes up by one with a line in its list.

## 4 API

### 4.1 Existing code

| Code | Use | Change |
|---|---|---|
| `runtime/shared/src/style.rs`, `style_properties.rs` | field list, merge, cache key | Extended (DB-1) |
| `macros-expand/src/stylesheet.rs` `expand_field`; `SHORTHANDS` in `macros-declarative/src/sheet/rules.rs` and `design/model/src/v3/def.rs` | shorthands, listed three times | Extended (API-1) |
| `css/src/lib.rs` `rules_to_css_impl`, `state_pseudo`, `base_reset_css`, `resolve_style_tokens` | CSS for web, SSR, premint, email | Extended (API-3) |
| `backend/web/src/primitives/touch.rs` `swallow_ancestor_press`, `install` | already run on every press owner | Extended: mark the element |
| `backend/ios/mobile/src/imp/touch.rs` `z_ordered_hit_test`, `overflow_hit_test` | ordinary hit test | Reused as is |
| `RustActivityWindowCallback` (`RustUserActivity.kt`) | sees each touch before the views | Extended (API-5) |
| `idea_ui::touch::touch_target` | grows the box | Left alone (D-6) |

### 4.2 New and changed

- **API-1 Stylesheet shapes.** `hit_slop: 8.0` sets four sides;
  `hit_slop_horizontal` and `hit_slop_vertical` set two; each side and
  `min_hit_size` can be set alone. They work in every sheet macro,
  declarative component and design file, with tokens and breakpoints.
  Serves UC-1.

- **API-2 `runtime_shared::touch::hit_slop`** (new, pure Rust):

  ```rust
  pub const MAX_HIT_REACH_PX: f32 = 64.0;

  pub struct HitRect { pub x: f32, pub y: f32, pub width: f32, pub height: f32 }

  /// Resolved from a style. `None` from `of` when nothing is set or all 0.
  pub struct HitSlop { pub top: f32, pub right: f32, pub bottom: f32, pub left: f32, pub min_size: f32 }
  impl HitSlop {
      pub fn of(rules: &StyleRules) -> Option<HitSlop>;
      pub fn reach(&self, own: HitRect) -> HitRect;          // BR-2
  }

  pub fn probe_point(own: HitRect, p: TouchPoint) -> TouchPoint;  // BR-7

  pub struct HitAt<N> { pub owner: Option<N>, pub layer: N }
  pub struct SlopCandidate<N> { pub node: N, pub own: HitRect, pub slop: HitSlop }

  pub trait HitSlopTree {
      type Node: Clone + PartialEq;
      /// The ordinary hit test, without slop. `None`: nothing there.
      fn hit_at(&self, p: TouchPoint) -> Option<HitAt<Self::Node>>;
      /// Press owners with slop. May leave out any whose reach misses `p`.
      fn candidates(&self, p: TouchPoint) -> Vec<SlopCandidate<Self::Node>>;
      fn layer_of(&self, n: &Self::Node) -> Option<Self::Node>;
      /// `a` is a proper ancestor of `n`.
      fn is_ancestor(&self, a: &Self::Node, n: &Self::Node) -> bool;
      /// A clipping ancestor of `n` (not `n`) leaves `p` outside its box.
      fn clipped_at(&self, n: &Self::Node, p: TouchPoint) -> bool;
  }

  pub struct SlopPress<N> { pub node: N, pub at: TouchPoint }   // `at` = probe point
  pub fn resolve<T: HitSlopTree>(tree: &T, p: TouchPoint) -> Option<SlopPress<T::Node>>;
  ```

  `resolve` asks for candidates first, leaves out any whose own box holds
  `p`, and returns early when none of the rest covers `p`. Then `hit_at(p)`, sort (BR-5), and for
  each: same layer (BR-8), owner absent or an ancestor (BR-3), not clipped
  (BR-6), and `hit_at(probe).owner == node` (BR-7). All rects and points
  share one space, in logical px. `HitRect` contains its top and left
  edges, not its bottom and right. Serves every UC.

- **API-3 CSS.** `--iy-hit-t`, `--iy-hit-r`, `--iy-hit-b`, `--iy-hit-l`,
  `--iy-hit-min`, emitted by `rules_to_css` (web, SSR, premint). The web
  backend's own sheet registers each with
  `@property { syntax: "<length>"; inherits: false; initial-value: 0px }`,
  so a child never inherits its parent's slop and computed values are px.
  They stay out of `base_reset_css`: only the live web backend reads them,
  and SSR's frozen reset stays byte-identical.
  The pressed selector becomes
  `:is(:active,[data-iy-pressed]):not([disabled])`, same specificity.
  Email drops the five fields.

- **API-4 iOS.** Each framework `hitTest:withEvent:` override
  (`IdealystTouchView`, `IdealystScrollView`, `IdealystAnchorView`,
  `OverlayPassthroughView`, the virtualizer's collection view) goes through
  one helper. A thread-local flag makes only the outermost call run
  `resolve`; it returns the view an ordinary hit test finds at the probe
  point, and UIKit delivers the touch there.

- **API-5 Android.** `RustHitSlop.kt`, called from
  `RustActivityWindowCallback.dispatchTouchEvent`. On each pointer's down
  it asks Rust to `resolve`. For a slop press it moves that pointer's
  coordinates by (probe − touch) for the whole gesture, so Android's own
  dispatch, press state and scroll interception all run as for a press on
  the box. On an axis no ancestor can scroll, the moved point is held near
  the box while the finger is in the tap area and pushed clear of it
  outside, so the press ends where BR-12 says. On a scrollable axis it
  isn't, so a scroll follows the finger; a lift just outside the tap area,
  within Android's touch slop, may still complete there.

- **API-6 `idea_ui::touch::tap_area(slot)`** and `no_tap_area()`:
  `min_hit_size` 44 on the base, 0 from `touch_target_release()` up, and
  the opt-out rules. Four slots call `tap_area`: the Button and IconButton
  roots, Checkbox's `indicator` and Radio's `ring` (the pressable parts).
  Labelled Checkbox and Radio rows keep their 44 pt box; near the square or
  ring, its slop wins over the row (BR-3) and toggles once. Serves UC-1.

## 5 Design

None. Nothing is drawn. Pressed styling already exists and appears for a
slop press as for any other (BR-9).

## 6 Cross-cutting

- Permissions, security, privacy: none.
- Performance: one resolution per press, none per move. With no slop in
  the app, iOS and Android do one empty-registry check. Web queries press
  owners each press; WP-2 measures it with 1,000 of them.
- Offline and sync, logging: none.
- Rollout: no flag. Unset fields mean today's behaviour, except the
  four controls in API-6 on phones.
- Known limit, web: a drag handle pressed in its slop by a finger, inside
  a scroller, can't stop the browser's scroll. The scroll wins and the
  handle hears `Cancelled`. Touch events stay with the element first
  touched, and a page-wide non-passive listener would slow all scrolling.
  Documented in styling.md.
- Known limit, Android: a cover that takes no presses, in the same layer,
  lets a press through to the control under it. That is true of the
  control's own box today, so slop there does the same (BR-7).
- Known limit, web: a browser without `@property` (Safari before 16.4,
  Firefox before 128) uses boxes only.

## 7 Test plan

Shared, unit, in `hit_slop.rs`, over a fake tree of nested rects with
owner, clip, layer and cover flags:

- **T-1** Reach: per-side slop, `min_size` on a small box, a big box
  (none), larger of the two, 64 cap, negative and percent as 0. BR-2.
- **T-2** Own box beats slop; an owner that contains the view loses to it.
  BR-3, UC-2, UC-3.
- **T-3** A plain neighbour doesn't block. BR-4.
- **T-4** Nearest wins either side of a gap's middle; exact middle goes top
  then left; an ineligible nearest falls through. BR-5, UC-2.
- **T-5** A clipping ancestor stops slop; a plain one and the view's own
  clip don't. BR-6, UC-4.
- **T-6** A cover at the probe point blocks; a nested control there blocks;
  the probe point of a pill is inside its rounded shape. BR-7, UC-6.
- **T-7** Another layer blocks both ways. BR-8.

Others:

- **T-8** Style parity, golden and exhaustive-list tests cover the five
  fields; a layout test shows identical frames with and without them.
  BR-1, DB-1, DB-2.
- **T-9** Each shorthand expands the same in all three lists. API-1.
- **T-10** CSS: declarations, the `@property` rules, pressed selector;
  email emits none of it. API-3.
- **T-11** Web, headless Chrome: UC-1, UC-2, UC-3, UC-4, UC-6 and UC-7 with
  a pressable, press-down pressable, `<button>`, link and field. Each
  fires exactly once, `data-iy-pressed` comes and goes, and the app-level
  pointer source reports one `Down`. BR-9, BR-12.
  Real mouse and touch input, with the real Checkbox and Radio, in
  `hit_slop_input_tests.rs`.
- **T-12** Web: `scrollWidth` and `scrollHeight` don't change. BR-1.
- **T-13** iOS, unit: the press-owner decision from plain facts.
- **T-14** iOS, simulator, only on Nicho's go: UC-1 to UC-6, a UIKit
  `button` and a toggle firing from slop.
- **T-15** Android, unit: px and dp conversion, press-owner decision, and
  pointer shifts over a two-finger gesture.
  `tests/hit-slop/run-host.sh` runs the Kotlin over Android's own
  `MotionEvent` and dispatch where Android Studio is installed.
- **T-16** Android, emulator, only on Nicho's go: UC-1 to UC-7.
- **T-17** idea-ui: the four slots in API-6 carry `min_hit_size` 44 below
  the release and 0 above, and none of them has a `min_width` or
  `min_height` floor. Labelled Checkbox and Radio rows still have theirs.
  Text fields, Select and the other controls carry no `min_hit_size`.

## 8 Work breakdown

One implementer at a time, in order. Model: Sonnet for WP-1, WP-2 and
WP-5; WP-3 and WP-4 may need Opus if the first attempt misses, since most
of their behaviour can't be run without a device.

For every WP: other workers have uncommitted edits in some of these files.
Commit only your own hunks and compile the staged tree in a `/tmp` export.
CHANGELOG entry and docs ship in the same commit.

- **WP-1 Shared**
  - Implements: DB-1, DB-2, API-1, API-2, BR-1 to BR-8 (the decision), T-1
    to T-9.
  - Owns: `crates/runtime/shared/src/style.rs`, `style/tests.rs`,
    `style_properties.rs`, `touch/mod.rs`, `touch/hit_slop.rs` (new);
    `runtime/core/tests/style_reexports.rs`;
    `runtime/vocabulary/src/glue.rs` (re-exports) and
    `src/remote/mod.rs` (`CODEC_VERSION`);
    `runtime/macros-expand/src/stylesheet.rs`;
    `runtime/macros-declarative/src/sheet/`;
    `design/model/src/v3/def.rs`; `dev/wire/src/lib.rs` and
    `tests/style_parity.rs`; `dev/client/src/convert.rs`;
    `dev/server/src/convert_out.rs`; a test in `runtime/layout/tests/`;
    `docs/styling.md`; `crates/mcp/catalog/guides/styling.md`.
  - Depends on: none. In `design/model`, change only the shorthand table;
    its review may still add rework there.
  - Done when: those crates build, their tests and T-1 to T-9 pass.
  - Notes: the layout engine needs no change. The exhaustive destructures
    fail to compile until each new field is handled; that is the list of
    places to visit. styling.md gets a `hit_slop` section after
    `pointer_events` with the rules, the per-backend mechanism and the
    #4298 gap.

- **WP-2 Web and SSR**
  - Implements: API-3, BR-9 to BR-12 on web, T-10 to T-12.
  - Owns: `crates/css/`, `crates/backend/web/`, `crates/backend/ssr/`
    tests, `crates/backend/email/` tests, `tools/premint-dump` tests,
    `docs/primitives.md` ("One press, innermost target").
  - Depends on: WP-1.
  - Done when: css, SSR and email tests pass, and the filtered browser
    tests pass once through `scripts/wasm-test-headless.sh`.
  - Notes:
    - New `primitives/hit_slop.rs`, installed once per backend: capture
      listeners on `document` for `pointerdown`, `mousedown`, `click`,
      `pointerup` and `pointercancel`.
    - Candidates: `querySelectorAll` on a marker attribute set in
      `swallow_ancestor_press` and `touch::install` (not on sliders, and
      reaching hydrated nodes too), filtered by rect within 64 px, then
      `getComputedStyle` for the five properties. Read them from CSS, never
      from `StyleRules`: a premint-only bundle has only class names.
    - `hit_at` is `elementFromPoint` plus the nearest marked ancestor. The
      layer is the portal's root element or the mount. Clipping is
      computed `overflow` other than `visible`.
    - On a slop `pointerdown`: `stopPropagation` on the original, then
      dispatch a copy (same `pointerId`, coordinates, modifiers) at the
      probe point's element. `setPointerCapture` works from a copy,
      because the pointer is really down.
    - On that press's `mousedown`: stop and `preventDefault` the original,
      dispatch a copy, and if nothing prevented the copy, focus the view
      with `focus_prevent_scroll`.
    - On its `click`: if the target is already inside the view (captured
      presses), let it through. Otherwise stop and `preventDefault` it, and
      if the release was within the tap area dispatch a copy with the same
      `detail`. Not `.click()`: `detail` 0 makes a press-down pressable
      fire twice.
    - Flag copies with an expando and skip them in the resolver and in
      `app_pointer.rs`, which would otherwise report two `Down`s. Check
      the other `document` and `window` press listeners (`touch.rs` press
      note, observers and window net; `app_state_source.rs`) and say in
      the report why each is safe.
    - `data-iy-pressed` goes on the view and its ancestors, as `:active`
      does, and comes off on release, cancel or click.
    - `:active:not` is spelled in tests in `css` and `tools/premint-dump`.

- **WP-3 iOS**
  - Implements: API-4, BR-9 to BR-12 on iOS, T-13; writes T-14.
  - Owns: `crates/backend/ios/mobile/src/imp/touch.rs`,
    `imp/hit_slop.rs` (new), `src/hit_slop_policy.rs` (new, un-gated),
    the `hitTest:` overrides in `imp/callbacks.rs` and
    `imp/virtualizer.rs`, the style and teardown hooks in `imp/mod.rs`,
    `tests/hit_slop.rs` (new).
  - Depends on: WP-1. Doesn't touch `backend-ios-core` (#4293).
  - Done when: host tests pass and the iOS target type-checks.
  - Notes:
    - Keep a thread-local registry (view key → view, `HitSlop`) filled by
      `apply_style` and cleared in `forget_view_key`. Not on the backend:
      `hitTest:` can run while it is borrowed. It covers `UITextField` and
      `UISwitch`, which aren't framework classes.
    - Rects and points in the outermost view's space, through
      `convertRect:toView:`. That view is the layer.
    - An owner is a `UIControl`, a `UITextView`, an `IdealystTouchView`
      with a handler, an activate action or focusability, or a view with
      an enabled tap recognizer (links). Skip hidden views and `UISlider`.
    - `hit_at` must use the ordinary hit test, so it runs with the flag
      set.
    - UIKit sends touches to whatever `hitTest:` returns, and locations
      stay real, so no coordinates change. A `UIButton` deciding "touch up
      inside" for a touch that began outside it is the one part only
      T-14 can prove.

- **WP-4 Android**
  - Implements: API-5, BR-9 to BR-12 on Android, T-15; writes T-16.
  - Owns: `crates/backend/android/mobile/src/imp/hit_slop.rs` (new),
    `src/hit_slop_policy.rs` (new, un-gated), the style and teardown hooks
    in `imp/mod.rs`, `imp/primitives/touch.rs`, `imp/jni_exports.rs`;
    Kotlin `RustHitSlop.kt` (new), `RustUserActivity.kt`,
    `RustTouchListener.kt`, `RustPressDownLayout.kt`.
  - Depends on: WP-1.
  - Done when: host tests pass, the Android target type-checks, and the
    Kotlin compiles if a local compiler is available (say if it wasn't).
  - Notes:
    - Kotlin answers the tree questions (`hit_at`, candidates, clipping,
      ancestry); Rust runs `resolve`. Convert px to dp at the boundary.
      One call per down, none when the registry is empty.
    - The hit walk visits children from highest `View.z` to lowest, ties
      from last to first, as `ViewGroup` dispatches, and maps the point
      through each child's inverse matrix. It must also fall through to
      the sibling underneath when the top one has no owner, as Android
      does.
    - The layer is that of the owner, or of the topmost view if there is no
      owner. This backend ignores `pointer_events`, so record each style's
      value for this walk alone and skip views where it is effectively
      `None`. Without that, an always-mounted click-through overlay (a
      toast host fills the screen) would count as the layer everywhere and
      turn all slop off.
    - An owner is a clickable or long-clickable view, an `EditText`, or a
      view given a `RustTouchListener`. `RustStateListener` uses the same
      listener slot and is not a mark of ownership, so record `on_touch`
      views when they are installed. Skip `SeekBar`.
    - Clipping: `clipToOutline`, or a scroller class whether or not it can
      scroll now.
    - Shift one pointer only: rebuild the event with
      `MotionEvent.obtain(…, PointerProperties[], PointerCoords[], …)`,
      including its history. A second finger resolves on its own down.
    - Order in the callback: `onMotion` real, `RustKeyboardDismiss`
      shifted (a slop press on a field must not close the keyboard),
      `RustTouchObservers` real, the views shifted.
    - `RustTouchListener.dispatch` and `RustPressDownLayout.reportHeld`
      take the shift back off, so apps see the real position (BR-9).

- **WP-5 idea-ui**
  - Implements: API-6, T-17.
  - Owns: `crates/ui/idea-ui/src/touch.rs`, `components/button.rs`,
    `components/icon_button.rs`, `components/checkbox.rs`,
    `components/radio.rs`, their touch tests, and the touch-target lines in
    `crates/mcp/catalog/guides/`.
  - Depends on: WP-1 to WP-4, and session 9fb7bde7's commit that drops the
    44 pt floor from Button and IconButton. Ask the coordinator first if
    the declarative migration has checkbox.rs or radio.rs open.
  - Done when: idea-ui tests pass and `lint_project` is clean on touched
    files.
  - Notes: `size` arms don't set `min_hit_size`, so the base holds for all
    sizes. Update the module docs' list of floored controls.

Afterwards, a review session (`review` profile, spec-review skill) checks
everything against this spec and asks Nicho before T-14 and T-16.

## 9 Decisions and questions

- **D-1** Style fields, not a view prop. The 44 pt floor depends on the
  breakpoint, which only styles can express, and it must work on every
  primitive and through restyling. By: manager's sizing, confirmed here.
- **D-2** Two concepts: explicit `hit_slop_*`, and `min_hit_size`, because
  a component can't know its final size when it is styled. By: manager's
  sizing.
- **D-3** Clipping and overlap rules are BR-3 to BR-8. Own box first, then
  nearest, gives each point one answer that doesn't depend on tree order.
  By: manager's sizing; BR-7 and BR-8 are the author's.
- **D-4** Web resolves in script when the press begins, with no `::before`
  and no forced `position: relative`. This departs from the sizing. A
  pseudo-element adds to its scroller's scrollable area, so slop at a
  page's right edge would make the page scroll sideways (BR-1). A control
  with `overflow: hidden` would clip its own, inputs can't have one, it
  would still need a script to give presses back to neighbours, and
  `position: relative` would change what absolute children are placed
  against. So the layout engine needs no containing-block rule. By:
  author.
- **D-5** Press retention is out of scope. By: Nicho's approved scope.
- **D-6** Button, IconButton, Checkbox and Radio get the tap area by
  default; inputs and similar controls don't. By: Nicho, 2026-12-30:
  "Checkboxes, Radio, Buttons, Icon Buttons - not inputs and the likes",
  replacing an earlier answer of Button and IconButton only.
  `touch_target` keeps growing the box for the controls that use it,
  labelled Checkbox and Radio rows included, because rows in a tight group
  would share the gap and end up under 44 pt. By: author. Switch wasn't
  named, so it keeps only its 44 pt row.
- **D-7** macOS and the GPU, CPU, Windows and Linux backends come later,
  tracked in #4298. By: Nicho, who approved the phone-first part on
  2026-12-30.
- **Q-1** ~~Which idea-ui controls get the tap area?~~ Answered by D-6.

## 10 Alternatives considered

- **`::before` with negative insets on web:** D-4.
- **Growing each native view's own `pointInside:`:** the parent still
  rejects the point first, and neighbours resolve by tree order.
- **Android `TouchDelegate`:** one per parent, no overlap rule, and it
  can't reach past the parent.
- **Sending Android touches straight to the view:** scrollers above it
  could no longer take over a swipe (UC-5).
- **Splitting an overlap by area or by centre distance:** a large control
  would lose presses right beside its own edge.

## Changelog

- 0.1.0 2026-12-30: first draft.
- 0.1.1 2026-12-30: Nicho answered Q-1 (D-6).
- 0.2.0 2026-12-30: approved by the manager. Checkbox and Radio added (D-6,
  API-6, T-17, WP-5).
- 0.2.1 2026-12-30: API-2 clarified. A candidate whose own box holds the
  point is left out; it doesn't end the search, which would break BR-3.
- 0.2.2 2026-12-30: API-3 and T-10: the web backend registers the custom
  properties, not the shared reset (WP-2).
- 0.3.0 2026-12-30: WP-1 to WP-5 built. API-5: how a moving finger maps on
  Android.
- 0.3.1 2026-12-30: reviewed. T-11 and T-15 name the tests the review added.
- 0.3.2 2026-12-30: T-14 and T-16 run and passed. The review lists what they
  covered and what they left out.
