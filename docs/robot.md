# The robot bridge

The robot is the framework's built-in automation surface: an E2E test, the
MCP server or the Inspector finds elements in a running app, acts on them and
reads them back — with the same verbs on every backend. It is compiled into
dev builds only (`robot` features); release builds carry none of it.

An app gets it from `idealyst dev`, or from `idealyst run <platform> --robot`
(macOS, Linux, Windows, terminal) when only the app is wanted: no watcher, and
not the project's own server. Either way it registers in `~/.idealyst/apps`.

The goal is Playwright-style tests that run unchanged on web, iOS, Android,
macOS, Linux and Windows: one suite, every platform, and any difference in
the results is a real difference between the backends. A behavior a test
cannot drive or observe through the robot is a gap in the robot's surface,
and is treated as one.

## Where it lives

- `crates/runtime/vocabulary/src/robot.rs` — the element registry (every
  builtin primitive registers on mount and deregisters on teardown), the
  [`Robot`] API, and `bridge::invoke_command`, the verb dispatcher.
- `robot_methods.rs` (components and `#[method]`s), `robot_watch.rs`
  (`watch_signal`), `robot_props.rs`, `robot_ext.rs` (SDK nodes),
  `robot_fn.rs` (functions a test calls by name, `#[robot_fn]`).
- `crates/runtime/shared/src/robot/` — the transport (TCP bridge, relay
  client) and the registry-independent verbs (`get_logs`, `screenshot`, …).
- Clients: `crates/dev/robot-test` (`#[idea_test]` host-side tests),
  `crates/dev/robot-e2e` (in-app suites, which drive `Robot` directly: their
  `click` is the robot's `click`, with no native tier), the MCP server.

## In the app

What an app does to be testable compiles in every build, so it needs no
`cfg`: `test_id = "…"` on an element, `robot::watch_signal("name", sig)`
(and `watch_signal_writable`), `robot_fn::register(f::robot())`, an SDK's
`register_robot_controls()`, and `robot::is_test_driven()`. Outside a robot
build each is inert — `is_test_driven()` is `false`. An app can't gate them
itself: `idealyst dev` and `idealyst test` turn on the framework's `robot`
features, never the app crate's own, so an app-side
`#[cfg(feature = "robot")]` is off in dev builds too.

The same holds for component libraries: idea-ui forwards every component's
`test_id` prop in every build and leaves registration to the runtime, so
its ids work in dev builds without its own `robot` feature (that feature
only turns on `runtime-core/robot`). A component puts the id on the primitive a
test acts on — the text input, the pressable, a picker's trigger — never on
a layout wrapper, and a component that rebuilds that primitive (a `Button`
with a live `loading`) re-registers the id on each rebuild; the registry's
removal of one registration leaves other live holders intact. Primitive
setters and `with_test_id` accept literals, owned strings and `Cow<'static, str>`.
For example, `view(test_id = format!("tab_{key}"))` needs no interner. A setter
also takes an `Option` of any of them, so a component forwards an optional
`test_id` prop as `view(test_id = test_id)`; `None` sets nothing.

An element built elsewhere (a component's output, which can't take
`.test_id(…)` after the fact) takes one with
`runtime_vocabulary::robot::with_test_id(element, "id")`: the first node
registered inside it gets the id, over an id of its own. It adds no node or
layout, and an id with nothing inside to land on is dropped, never handed
to a sibling. A live design model tags each component node with its model
id this way. Without the `robot` feature it returns the element unchanged.
Coverage list: the testing guide (`crates/mcp/catalog/guides/testing.md`,
§1).

## Elements

`find_element` / `find_all_elements` / `count_elements` take a query
object; every field given must match (AND), and with none every element
matches:

- `test_id` — exact; `kind` — the `ElementKind` name (an unknown kind is an
  error); `label` — exact; `label_contains` — a substring, or an array of
  substrings that must all appear; `role` — the `Role` name (`"Header"`,
  `"ListItem"`, `"Cell"`), matching elements whose mount gave one (an
  unknown role is an error).
  A label is the one on screen now: a live `a11y_label`, `placeholder` or
  text is re-read at each query. So is a text, button label or placeholder
  literal that a hot-reload overlay patch rewrote on screen.
- `within` — only descendants of a container, never the container itself:
  an element id, or a nested query object whose own optional `nth` picks
  one of the containers it matches (document order). `{"kind": "TextInput",
  "label": "Email", "within": {"test_id": "login"}}` is the field in the
  login form — not its "Email" caption, not a field elsewhere.

`count_elements` returns the number of matches; `find_all_elements` a list
of elements in document order. Mounting a duplicate id warns. A single
`find_element` query with a test id must be unique. Scope it with `within`
or select an index using a locator's zero-based `nth`. Other single queries
return the first matching element. A result looks like this.

```json
{"id": 7, "kind": "Toggle", "test_id": "wifi", "label": null,
 "visible": true, "in_viewport": true,
 "visible_frame": {"x": 16, "y": 120, "width": 51, "height": 31},
 "state": {"checked": true, "disabled": false}}
```

`visible` and `in_viewport` are on every element, `visible_frame` on every
element whose frame is known; `state` on elements that have any (below).
`get_snapshot` nodes carry the same fields.

An element an SDK registers itself (`robot_ext::ExtensionElement`) can
carry a `"role"` (the `Role` name). The markdown SDK registers its whole
document this way: each block by its role (`Header`, `Text` for a
paragraph, `List`/`ListItem`, `Table`/`ColumnHeader`/`Cell`,
`Separator`, `Group` for a quote or code block), each block's text as a
`Text` element labelled with its words, and each link as a `Link` inside
its text element, labelled with the link's words, which `click` opens
through the document's `on_link`. A link is a run inside its text node,
so its frame is that text node's.

### Visibility

`visible` means a user could see the element: the toolkit shows it, its
laid-out box is not empty, and no ancestor that clips without scrolling
(`overflow: hidden`) cuts that box away entirely — text inside a drawer
collapsed to 0 pt is not visible. "Shown" is the backend's own answer
(`IntrospectionOps::is_shown`): in a window, not hidden by itself or an
ancestor, not fully transparent (opacity 0 on it or any ancestor).
Content a scroller or the window cuts off (scrolled away, beyond the
window) is still visible, as in Playwright — scrolling reveals it.

`visible_frame` is the part of the element's box left on screen: its
window frame cut by the window and by every registered ancestor that clips
its content — `overflow: hidden`, a `scroll_view`, a list (a virtualized
row is cut by its list). Zero-sized when nothing is left or the element is
not visible. `in_viewport` is whether it is non-empty (absent when the
frame or the window size is unknown).

How an ancestor clips is the backend's read of the live object
(`IntrospectionOps::content_clip`), computed once in the vocabulary:

| Backend | Scrolls | Cuts (`overflow: hidden`) |
|---|---|---|
| Web | computed `overflow-x`/`-y` `auto` or `scroll` | `hidden` or `clip` |
| macOS | an `NSScrollView` | the layer's `masksToBounds` |
| iOS | a `UIScrollView` (`scroll_view`, list, `text_area`) | `clipsToBounds` |
| Android | `canScrollVertically`/`Horizontally` either way | a `ViewGroup` with `getClipChildren()` (Android's default) |
| Linux | a `GtkScrolledWindow` | an `IdealystView` whose snapshot clips (`overflow: hidden` or a radius) |
| Windows | a view with a scroll | `overflow: hidden` — the painters' clip |
| GPU (`--gpu`, every host) | a scroll view (`scroll_view`, a list's or grid's scroller) | `overflow: hidden` — the clip the renderer draws children with |
| Terminal | not yet: nothing counts as clipping |  |

| Backend | "Shown" means |
|---|---|
| Web | `isConnected` and `checkVisibility({opacityProperty, visibilityProperty})` |
| macOS | in a window, not `isHiddenOrHasHiddenAncestor`, `alphaValue` × layer opacity up the chain above ~0 |
| iOS | in a window, no `isHidden` up the chain, `alpha` × layer opacity above ~0 |
| Android | `isShown` (attached, `VISIBLE` up the chain), `getAlpha` up the chain above ~0 |
| Linux | `is_drawable` (visible and mapped), `opacity` up the parent chain above ~0 |
| Windows | reachable from a root through no hidden node, opacity product above ~0 — the painters' walk |
| GPU (`--gpu`, every host) | on the subtree the renderer draws (under the window's root, a navigator's shown screen, not in a portal hidden behind another screen), animated or tweened opacity product above ~0 |
| Terminal | not yet: the robot falls back on the box alone |

An element with no answer and no frame (a headless host) is visible:
mounted is all that's known.

### State

`get_state {element_id}` returns the element's own state — what a user
would see on screen — with no help from the app:

| Field | Primitives | Meaning |
|---|---|---|
| `value` | `text_input`, `text_area` (string), `slider` (number) | The text the field shows; the slider's value, snapped to `step` |
| `checked` | `toggle`, a `pressable` with `a11y_state` or an authored checkable role | What the switch shows; for a pressable, what a screen reader is told (mixed reads as `false`) |
| `disabled` | toggle, slider, text input/area, pressable, button | Whether it refuses input |
| `focused` | `text_input`, `text_area` | Whether it holds keyboard focus, read from the toolkit at query time: web `document.activeElement`, iOS `isFirstResponder`, Android `View.isFocused()`, macOS the window's first responder (the field editor for a `text_input`), Linux the window's focus widget, Windows `GetFocus()`. A background or headless window, which gets no focus events, still reports it. A backend that can't read it falls back on the field's last focus/blur notification |
| `scroll` | `scroll_view` | `{x, y}` content offset, read from the native scroller |
| `hovered`, `pressed` | any element whose style has `state hovered` / `state pressed` variants | Whether that style state is on, as the backend set it |
| `keyboard` | `text_input` | The soft-keyboard kind the app asked for (`keyboard = KeyboardKind::…`): `"default"`, `"email"`, `"phone"`, `"number"`, `"decimal"`, `"url"`, `"signed_decimal"` |
| `native_keyboard` | `text_input` | The kind the native widget holds, read back from it: web `inputmode`, iOS `keyboardType`, Android `inputType` (a masked type several kinds share reads as the first, the keyboard actually shown); on the GPU engine under an iOS or Android skin, the kind the phone shell raises. Absent on desktop backends, which have no soft keyboard |

It is the primitive's view, not the author's: an uncontrolled toggle reports
what it was last flipped to, a controlled one the author's value after each
write-back. Fields a primitive doesn't have are left out; a view, text or
image reports `{}`.

`value` is the robot's own record of the field: it follows both the user's
edits and the bound value, so it reads the new text even on a backend that
never pushed a value written from code into the widget. To check what the
widget itself shows, read `introspect_native` (robot-e2e:
`expect(…).to_show_native_text(…)`).

`hovered` / `pressed` come from the style's state machine, so they are
absent on web (CSS `:hover` / `:active` own those states there, and the
page can't read them) and on elements whose style has no state variants.

## Actions behave like a user

`click`, `type_text`, `set_toggle`, `set_slider`, `focus`, `blur`,
`set_scroll` and `drag` act on a control the way a person would:

- **A disabled control refuses.** The action fails with
  `action 'set_toggle' refused: the element is disabled`, and nothing
  reaches the author — so a test can assert that `disabled` blocks input.
- **`focus`, `blur` and `key Tab` run the focus handlers in a background
  page.** A browser page without OS window focus moves `activeElement` and
  fires no event, so a robot build delivers `blur` / `focus` itself there, and a
  field that commits on blur commits. A robot `key Enter` reaches `on_key_down`.
- **The native widget moves first, then its own change callback reports
  it.** `set_toggle` flips the switch; `set_slider` clamps to the track,
  snaps to `step` and moves the thumb; `type_text` puts the text in the
  field. The author's `on_change` sees what a real interaction would
  produce.
- **`click`** runs a pressable/button/link's press, or delivers a synthetic
  touch (Began → Ended at the element's center) to the nearest view with an
  `on_touch` handler, bubbling to ancestors.

These actions run inside the app, through the framework: they test the
framework's logic and the backend's widget updates, not the OS's event
delivery or hit testing. For that, use the native tier below.

## Waiting until the app has settled

A screen draws first and fills in its data a moment later, so a tap aimed
where a control was can land on whatever slid into that spot. Before it
acts, the robot waits **in the app** until the app has settled, the way
Espresso waits for its idling resources and Playwright for a "stable"
element:

- **Named work.** App code holds a `robot::busy(id)` guard across work a
  test may wait on by name. Hold it in the future that does the work, so a
  dropped future releases it too (a `resource` drops its fetch on a dep
  change, `refetch()` and unmount; `mutation(…).named(id)` holds one for a
  user action until its runs settle):

  ```rust
  let period = resource(month, move |m, _| async move {
      let _b = robot::busy("sheet-period-load");
      load_period(m).await
  });
  ```

  An id is a name like a `test_id`: stable, saying what a person would call
  the work. `busy(id).background()` leaves the work out of "everything"
  below (one round of a poll, a socket's first sync): only a wait that
  names it waits for it. Both compile to nothing in a build without the
  robot.
- **Everything** is no foreground `busy` guard, no `net` request on the
  network (every `#[server]` call and resource fetch; not a request a test
  holds with `net.intercept`, nor one sent with `RequestBuilder::background()`),
  and no animation that finishes running (`AnimatedValue` tweens, springs,
  sequences; a `Repeat::Forever` loop such as a spinner is left out).
  A `#[component(lazy)]` chunk still loading counts too, held by the
  component it sits in: the screen it carries (and any navigator in it)
  is not up yet.
  Sockets, SSE, subscriptions and plain timers are never counted: most
  never finish in a way a test waits for (a poll re-arms, a toast's
  dismissal is seconds away). A **debounce** does count: a
  `Debounce::new(ms, action)` (`runtime_core::Debounce`) holds a busy
  guard from each `trigger()` until its action has run or it is
  cancelled, so a debounced save is waited for and "nothing was saved" is
  `wait_settled_all()` plus one read. `.named(id)` puts it under an id a
  test can wait on by name, `.background()` leaves it out of everything. Live stylesheet transitions count on backends that interpolate
  styles. The web backend queries CSS transitions on each registered node.
  GPU, Linux and Windows consult their tween state, macOS checks its color
  tweens and layer transform, iOS reads finite layer animations and Android
  checks its animators. Renderers that snap styles have no transition to wait for.

The app has settled when two looks a frame apart both find nothing pending
and nothing new started between them. An action also needs its element's
frame to be the same on both looks, then works out its point from where
the element rests. Each look first commits staged writes (the host's
flush), so they are never waited on.

| Verb | |
|---|---|
| `wait_settled {selector?, ids?, timeout_ms?}` | wait for a subtree (`selector`), named work (`ids`), or everything; answers `{waited_ms}` |
| `click`, `tap_native`, `press_native`, `context_click`, `hover_native`, `drag_native`, `drag`, `key`, `type_text`, `set_toggle`, `set_slider`, `focus` | wait for everything (or `settle: [ids]`) and for the element to hold still, then act; `wait: false` acts at once (a test of the moment mid-load) |

One wait lasts at most `timeout_ms` (3000 by default, capped at 4000: the
relay and the TCP bridge hold a request open 5 s). When it runs out the app
answers an error starting `not settled` that names what is still pending,
and the action has **not** run, for example
``not settled after 3000 ms: still pending: `sheet-period-load`, GET http://…/api/period, 1 animation``.
robot-test sends the call again until the test's own timeout, then fails
with that message. It asks each wait for no longer than the test has left,
and short enough to answer inside the call's I/O timeout (less a second),
so an action the client gave up on never runs late. When a test fails,
fix it by waiting on a named id, or mark the work `background`. In
process (`invoke_command`, with no transport to answer later)
`wait_settled` is one look and the actions do not wait.

### Waiting on a component

Use a locator to wait for one component. For repeated rows, select an
instance in document order or scope it to a container. Parts use local ids.

```rust,ignore
let mut editor = app.test_id("editor").nth(1);
editor.wait_settled();
editor.part("panel").assert_visible();
editor.find(Selector::test_id("save")).click();
```

`find(selector)` scopes a query with `within`. `part(name)` is shorthand for
`find(Selector::test_id(name))`. Each call resolves the current tree. For
example, the bridge accepts `{"selector":{"test_id":"editor","nth":1}}`
on `wait_settled`. The root must exist. Two looks a frame apart must agree on
the mounted nodes and their rectangles, with no pending foreground work.
This includes anonymous children, finite animations, requests started by
the component and live stylesheet transitions. A sibling's work does not
block this wait. Actions still wait globally by default.

Hold `robot::busy_owned()` for component work without a tracked animation
or request, such as an external loading flag. A locator wait supersedes
using a component's name as a busy id. Existing `app.wait_settled(&["load"])`
and `after_settled` still wait on exact `robot::busy("load")` names, including
background guards. A named wait can succeed with no mounted element.
`app.wait_settled_all()` waits for all foreground work.

See the [idea-ui component table](../crates/ui/idea-ui/TESTING.md#robot-ids-and-settling)
for local names and loading flags. For example, `app.test_id("pages").part("tab_summary")`
selects the tab keyed `summary` unless the app supplied an explicit tab id.

## Native input: `tap_native`, `drag_native`, `hover_native`, `press_native`, `context_click`, `key`

`tap_native {element_id}` taps the element's center with real platform
input, through the toolkit's own event path — hit testing, overlays,
gesture recognizers, the native disabled state and the app pointer sink
all take part. `drag_native {element_id, points}` does the same for a
path (points relative to the element's top-left, as `drag` takes them).

It refuses as a finger would fail, with a retryable error: the element is
not visible, its center is outside the window or cut off by a scroller
that clips it, such as a sheet's button below the fold ("scroll the element
into view"), or the backend's hit test finds something else on top ("another
element covers the point … — View test_id=\"scrim\" would receive the
tap"). It answers `{mechanism}`:

| Backend | Mechanism | How |
|---|---|---|
| Web | `native` | DOM `pointerdown`/`mousedown`/…/`click` at `elementFromPoint` (moves and the up go to the down target, a touch's implicit capture); a focusable target takes focus. On a page with touch input (`navigator.maxTouchPoints > 0`, e.g. `idealyst test --device`) it is a touch: `pointerdown`+`touchstart`, `pointermove`+`touchmove`, `pointerup`+`touchend`, then the compatibility `mousedown`/`mouseup` and `click`, which a prevented `touchstart`/`touchend` suppresses |
| macOS | `native` | `NSEvent` mouse events posted to the app (`postEvent:`), so tracking loops get their mouse-up |
| Android | `native` | `MotionEvent`s to the decor view's `dispatchTouchEvent` |
| Windows | `native` | `WM_LBUTTONDOWN`/`WM_MOUSEMOVE`/`WM_LBUTTONUP` posted to the child window a real click lands on |
| iOS | `hit_test` | An app can't create touches: UIKit's hit test checks the point, then the press runs as `click` on the deepest element that hit test finds there |
| Linux | — | Not yet (XTest); `unsupported` |
| GPU (`--gpu`, every host) | `native` | The steps queued on the engine and delivered through `Host::pointer_*` on its next frame, the path a window's real pointer takes (a touch on a phone skin) |

The hit test (`IntrospectionOps::hit_contains`) is the toolkit's own:
`elementFromPoint`, `-[NSView hitTest:]`, `-[UIWindow hitTest:]`, the
Windows scene's hit walk, the GPU engine's pointer path (open overlays first,
`pointer_events: none` passing through). UIKit's never returns a view with
`userInteractionEnabled = NO` — every label and image — so on iOS a tap
on a text that lands on its interactive ancestor (the pressable or row
around it) reaches the text, as the event bubbles there on web. A text
with links counts as declining the touch off its link runs, as UIKit
treats it: a tap on the rest of it goes to the row behind it. A tap that
lands there through an interactive view that accepts the point but was
skipped by the hit test (`pointer_events: none`), or outside a view's
bounds on the way (a row overhanging its cell), does not reach the text.
Android has none (Android delivers a touch to
the deepest clickable view, which geometry can't tell), so there the
injected event is the whole check.

Every tier presses what is under the point, not the element the test
addressed: `tap_native` on a wrapper view whose child is the pressable
presses the pressable, as a finger at the wrapper's center would. The real
input tiers get this from the toolkit; the `hit_test` tier presses the
deepest element in the addressed subtree whose hit test contains the
point, then bubbles up from there as `click` does.

robot-test's `Locator::click()` is native-first: it waits for the element
to be visible and enabled, scrolls it into view when it is out of it (below),
then `tap_native`, falling back to the robot's `click` only where the backend
answers `unsupported`. `tap_native()` has no fallback; `dispatch_click()` is
the robot's `click` on purpose.

### Resolved style

`get_style {element_id}` reports the element's resolved visual style:
`{source, style: {color, background, opacity, font_size, font_weight,
font_style, font_family, text_decoration, text_align, border_width,
border_color, corner_radius}}`. Colors are sRGB `[r, g, b, a]` in `0..=1`,
lengths logical px, `font_weight` the CSS number, `text_decoration` one of
`"none"`, `"underline"`, `"line-through"`, `"underline line-through"`.

`source` says where it was read. `"native"`: the toolkit resolved it
(`IntrospectionOps::computed_style` — the web's `getComputedStyle`, where
CSS decides state pseudo-classes, `@media`, inheritance and preminted
classes, none of which the framework resolves itself). `"framework"`: the
rules the framework resolved and last handed the backend
(`style_attach`'s style mirror, kept current through reactive styles and
theme swaps) — on every native backend that IS what was applied. A field the
framework's rules don't set is absent (no inherited values on native); the
web reports every computed value. robot-test: `Locator::style()` returns a
typed `Style` (`is_line_through()`, `is_underline()`, `is_bold()`), and
`assert_style(|s| …)` waits for a style that lands late. For what the
native widget draws, beside what it was handed, use `introspect_native`.

### Scrolling into view

`scroll_into_view {element_id}` does what Playwright's
`scrollIntoViewIfNeeded` does: every scroll view the element sits in,
innermost first, moves by the least that shows the whole element inside it —
and, for the outermost, inside the window. Each moves only along the axes it
scrolls (a horizontal tab strip never gets a vertical offset); an element
bigger than its scroll view is aligned to the start; an element already in
view moves nothing. A scroller that moves lands on a whole logical pixel,
rounded so the whole element shows, so it may move up to a pixel more than
the least. Toolkits keep scroll offsets on a pixel grid (the web keeps whole
CSS pixels at any pixel ratio). An exact fractional offset would be rounded
back and leave a sliver of the element outside, and every later call would
ask for the same offset. It answers `{scrolled: [{element_id, x, y, page?}]}`, the
scrollers it moved and their new offsets.

`visible` and `in_viewport` answer different questions. An element scrolled
below the fold of a scroll view is still `visible`, because only an
`overflow: hidden` ancestor or a hidden element counts against that, so a
helper that waits for `visible` returns at once. To know whether it is on
screen, read `in_viewport` (overlap), or compare `visible_frame` with the
frame for the whole element.

A released GPU target returns `RobotError::ElementGone` for frame queries
and `scroll_into_view`, even during teardown while its registration still
exists. No ancestor scrolls in that case. A live zero-sized frame remains
valid geometry.

On the GPU engine, geometry comes from its layout, which a windowed host
runs when it draws a frame, and a window the OS reports covered draws none.
So every Robot verb first lays out a tree that changed since the last
layout, at that layout's viewport (`render_wgpu::lay_out_if_stale`), as a
browser does before a geometry read. Text set or nodes added while the
window is covered report their real frames, as the `screenshot` (drawn
offscreen) shows them (#3510).

The scrollers are every registered ancestor the toolkit scrolls — a
`scroll_view`, and any other element whose native object scrolls
(`IntrospectionOps::scroll_port`: a virtualizer's own scroller, a web element
whose CSS `overflow` scrolls) — and then the scroller above the app's tree
(`ScrollTarget::Host`). That last one is the web page: when the app's root
outgrows the window and no `scroll_view` holds it, the document scrolls, and
an element below the fold is reached by scrolling it (`page: true` in the
answer, with the root element's id). A native window doesn't scroll, so
there is none off the web. Each scroller moves only within its range, and
one with no range (a `scroll_view` that grew to its content) is passed over
for the one outside it.

It is implemented once, in the vocabulary (`Robot::scroll_into_view`), over
what every backend reports — the window frames of the element and its
scrollers (`IntrospectionOps::absolute_frame`) and each scroller's offset and
range (`scroll_port`; web, macOS, iOS, Android, Windows, Linux and the GPU
engine report one) — and moves a `scroll_view` through the same route as
`set_scroll`, any other scroller through `IntrospectionOps::set_scroll_offset`
(web, macOS, iOS, Android, the GPU engine). The shifts
come from one read of the frames (scrolling a view by `d` moves its content
by `-d`), so a backend that settles a scroll's frames a pass later is not
scrolled twice.

robot-test's `click()` and `tap_native()` use it before tapping an element
that is outside the window, and again — then tap at once — when the tap is
refused as outside the window or covered (an element in the window but
clipped by its scroll view: the point lands on what is beside it). Every
other real-input action does the same before it sends: `long_press`,
`context_click`, `secondary_click`, `press_native`, `hover_native` and
`drag_native` (`release_native` scrolls nothing: it lifts where the press
went down). Opt out
per locator with `.no_scroll()`, or for the app with
`App::set_auto_scroll(false)`; `Locator::scroll_into_view()` scrolls without
tapping. An app from before the verb answers `unknown command`, and the tap
goes ahead as before.

A virtualized list (`flat_list`, `virtual_grid`) is an element of kind
`Virtualizer` (`flat_list(test_id = …)` anchors it), and its rows register
under it — each row sits in its own native cell on every backend, but
`get_parent`, `get_children`, `within` and the snapshot see it inside the
list. Only a mounted element can be scrolled to: a virtualized list's rows
beyond its window aren't elements yet, so `scroll_into_view` can't name
them. Scroll the list itself instead: `set_scroll` on the `Virtualizer`
element moves it through its own handle (a grid on both axes, so a test
can bring a far column in), its state reports `scroll`, and the rows or
columns now in view mount and can be found.

`hover_native {element_id}` moves a real mouse over the element's center
with no button held (`on_hover`, the `state hovered` style).
`press_native` / `release_native {element_id}` split a tap in two so a test
can check the `state pressed` style in between, or hold a long press: the
press stays down for the real time between the two verbs. Same point
checks as `tap_native`. Both answer `{mechanism}`: `native` with real input
(web, macOS, Windows, Android: one gesture, one `downTime`), `hit_test`
where the backend can't inject input (iOS, Linux). There the robot holds
the press itself: `press_native` sends `Began` to the touch handlers under
the point (as `tap_native`'s `hit_test` tier finds them), `release_native`
sends `Ended` stamped with the time that passed, so a long-press
recognizer's timer fires while the press is held and a pressable fires on
the release. `hover_native` has no fallback:

| Backend | Hover |
|---|---|
| Web | `pointerout`/`mouseout`, `pointerleave`/`mouseleave`, `pointerover`/`mouseover`, `pointerenter`/`mouseenter`, then `pointermove`/`mousemove`, as a mouse sends them. Untrusted events don't move CSS `:hover` |
| macOS | AppKit enters a view from its tracking areas, driven by the window server's cursor, which a posted event doesn't move. The injection hit-tests the point, sends `mouseExited:` / `mouseEntered:` to the tracking areas it left and reached (the events the tracking manager would send), then posts the mouse-moved event |
| Windows | `WM_MOUSEMOVE` with no button, posted where a real move lands |
| iOS, Android, Linux | `unsupported` (no hovering pointer; Linux needs XTest) |

macOS posts its mouse events, so a pressed state lands on the next run-loop
turn: poll for it.

### Right click and long press

`context_click {element_id}` sends a secondary (right) click to the
element's center, with the same point checks, and answers `{mechanism}`:

| Backend | Right click |
|---|---|
| Web | `pointerdown` + `mousedown` (`button: 2`), `contextmenu` (skipped when the `mousedown` was prevented, as a browser skips it), `pointerup` + `mouseup`: Chrome's order on macOS and Linux. Always a mouse, also on a touch page |
| macOS | posted `rightMouseDown` / `rightMouseUp` events |
| Windows | `WM_RBUTTONDOWN` (`MK_RBUTTON`) / `WM_RBUTTONUP`, posted where a real click lands |
| Android, iOS, Linux | `hit_test`: the robot sends a `PointerButton::Secondary` `Began` into the touch handlers under the point. It bubbles past handlers that ignore it and stops at a pressable, as a right click does on a desktop backend |

An app handles both gestures in one touch handler: a press whose
`pointer_button().opens_context_menu()` is the right click, any other
press goes to a `long_press` recognizer.

robot-test's `Locator::context_click()` opens a context menu the way the
platform's user does: the `context_click` verb on web and desktop, a long
press on iOS and Android (`press_native`, `LONG_PRESS` (800 ms) of real
time, `release_native` on the same element). `long_press(hold)` holds a
press for `hold` on every platform; `secondary_click()` is always the
`context_click` verb.

### Keys: `key`

`key {key, modifiers?, element_id?}` presses a key as a user at the keyboard
would: a key down and up, to whatever holds keyboard focus. With
`element_id` the element is focused first (Playwright's `locator.press`; a
disabled field refuses); without, the key goes to the current focus or the
window (`page.keyboard.press`). `key` takes Playwright's names: `Enter`,
`Escape`, `Tab`, `Backspace`, `Delete`, `Insert`, `Home`, `End`, `PageUp`,
`PageDown`, `ArrowUp`/`Down`/`Left`/`Right`, `Space`, `F1`–`F24`, `Shift`,
`Control`, `Alt`, `Meta`, `KeyA`–`KeyZ`, `Digit0`–`Digit9`, or any single
character. Modifiers are `Shift`, `Control`, `Alt`, `Meta` and
`ControlOrMeta` (Command on Apple platforms and on a web page in a Mac
browser, Control elsewhere), given in `modifiers` or joined to the key with
`+` (`"Meta+K"`, `"Shift+Tab"`). Every press carries the `key` and `code` a
US keyboard reports, a capital or shifted symbol carries Shift, and a
capital with a shortcut modifier means the letter (`"Meta+K"` reports
`key: "k"`, as Cmd+K does). An unknown name is an error. The answer is
`{mechanism}`:

| Backend | Mechanism | How |
|---|---|---|
| Web | `native` | `keydown` / `keypress` / `keyup` `KeyboardEvent`s on `document.activeElement` (or `<body>`), bubbling, so the field's `on_key_down`, `on_key` listeners and the portals' Escape listener (which closes the topmost overlay) hear them. Script-dispatched events are untrusted and the browser performs no default action, so the backend performs the ones a test relies on when `keydown` isn't prevented: typing, Backspace/Delete, arrows/Home/End and Ctrl/⌘+A in a field (then its `input` event, so `on_change` runs), a newline for Enter in a `text_area`, Tab/Shift+Tab focus traversal, Enter/Space clicking a focused button or link |
| macOS | `native` | `NSEvent` key events posted to the app (`postEvent:`), with `flagsChanged` for each modifier around them, after making the window key: the key window's first responder types or deletes, the app key monitor hears them. Shift+Tab carries the back-tab character (U+0019), as AppKit types it, so the field editor moves focus back |
| Windows | `native` | `WM_KEYDOWN` / `WM_KEYUP` (`WM_SYS*` with Alt) posted to the focused child, the modifier bits set in the thread's keyboard state while they're delivered; `TranslateMessage` makes the `WM_CHAR` |
| Android | `native` | `KeyEvent` down and up to the decor view's `dispatchKeyEvent`, the hardware-keyboard path; a character no key types goes as `ACTION_MULTIPLE` text. That call enters below `ViewRootImpl`'s input stage, so a Tab the view tree leaves unhandled gets that stage's focus navigation from the injection itself: `focusSearch(FOCUS_FORWARD / FOCUS_BACKWARD)` from the focused view, then `requestFocus` |
| GPU (`--gpu`, every host) | `native` | A press and a release queued on the engine and delivered through `Host::key` on its next frame, the path a window's real keys take: the focused field's `on_key_down`, the app's `on_key` listeners, then the field's editing (caret, selection, the platform's shortcuts with the skin's shortcut modifier, the clipboard), Tab/Shift+Tab moving focus among the enabled text fields in tree order, Escape closing the topmost overlay |
| iOS, Linux | `dispatch` | An app can't create key events (no public API on iOS; Linux needs XTest). The framework's key paths run instead: the focused field's `on_key_down`, the app's `on_key` listeners, then, unless either prevented it, the field's text edit (a typed character appended, Backspace removing the last one, Enter a newline and Tab a tab character in a `text_area`: the caret is taken to be at the end), any other Tab or Shift+Tab moves focus through the platform's own traversal (`IntrospectionOps::move_focus`), and Escape closes the topmost overlay's `on_dismiss` — then the release. A window-level press (no `element_id`) edits the `text_input` that reports focus |

A single-line field's Enter has no default anywhere: submitting is the
field's `on_key_down` seeing `"Enter"`. An Escape nothing consumed closes
the topmost shown overlay with an `on_dismiss`, and only that one, on every
backend: through the toolkit's key routing on web, macOS, Windows, Android
and Linux, and on `dispatch` through the framework's stack of open
dismissable portals (`runtime_vocabulary::escape_dismiss`) — the same
stack an iPad's hardware-keyboard Escape uses, since UIKit has no Escape
handling for the window-level views a portal mounts as.

Tab and Shift+Tab move focus in the toolkit's own order on every backend.
On `dispatch` the backend runs it: Linux emits `move-focus` on the GTK
window — the signal its Tab bindings emit — which walks the widget focus
chain and, past the last focusable widget, leaves focus where it is (GTK4
doesn't wrap); iOS moves first responder among the window's enabled text
fields and editable text views in view-tree order, skipping hidden,
transparent and interaction-disabled subtrees, wrapping past the last —
the stops a real hardware-keyboard Tab moves between on iPhone, which
UIKit's text fields do on their own. Pressables are Tab stops where the
toolkit makes them ones (web always; macOS, Windows, Android, GTK per
their keyboard-navigation settings); iOS moves Tab among text inputs only.

## Functions

Some things a test needs have no element to act on: seed data, fake a
location, take the device offline, read what notifications the app posted.
The app or an SDK registers them as robot functions, and a test calls them
by name.

```rust
/// Fill the inbox with `count` sample messages.
#[robot_fn(name = "demo.seed")]
fn seed_inbox(count: u32) -> Result<Vec<String>, String> { … }

// At boot, on the UI thread (no cfg: inert outside robot builds):
idealyst::robot_fn::register(seed_inbox::robot());
```

`#[robot_fn]` keeps the function as written and adds `<name>::robot()`, its
record (name, doc comment, parameters, return type). The name defaults to
the function's; SDKs namespace theirs. Arguments arrive as a JSON object
keyed by parameter name, each decoded with `serde` (a missing `Option` is
`None`); the return value is encoded back, and a `Result`'s `Err` fails the
call with its `Display`. Free functions only, no generics or borrowed
parameters. Only robot builds compile the adapter, so a release build
carries none of it.

| Verb | Answers |
|---|---|
| `list_functions` | `[{name, doc, args: [{name, type}], returns, async}]` |
| `call_function {name, args}` | `{done: true, value}`, or for an `async fn` `{done: false, call}` |
| `poll_function {call}` | `{done: false}` while it runs; then `{done: true, value}` (or its error), once |

An async function runs on the backend's executor and never holds the
bridge: every transport answers each request within its own timeout, and a
function may take longer. Functions run on the UI thread outside any
`World`, like an event handler, and the robot settles after each call.

A pending call lives in the app instance that started it. Each instance
numbers its calls from its start time, apart from every instance before
it, so a poll that reaches a newer instance (on web, the page reloaded
between `call_function` and `poll_function`) fails with `call N did not
start in this app instance: the app restarted after the call began …`:
the call's result is lost, and the test calls it again if it needs it.
A second poll of a collected call fails with `call N was already
collected`. Read call ids as opaque: they are not small counters.

### The clock: `clock.*`

Every robot build has these; nothing to register. A test sets the app's
wall clock to the moment a time rule applies instead of waiting for it:

| Function | Does |
|---|---|
| `clock.set {epoch_ms, frozen?}` | read `epoch_ms` (ms since 1970 UTC) now; run on from there unless `frozen` |
| `clock.advance {ms}` | move it `ms` forward (negative: back); a frozen clock stays frozen |
| `clock.freeze {frozen?}` | stop it where it reads (`frozen: false` lets it run again) |
| `clock.zone {offset_minutes?}` | report that UTC offset as the device's zone; omit for the real one |
| `clock.clear` | the real clock and zone again |
| `clock.now` | `{epoch_ms, offset_minutes}` as the app reads them |

Both clocks an app reads follow the fake: the framework's
(`idealyst::time::epoch_millis`, a date picker's "today") and the
`datetime` SDK's (`now_utc`, `now_chrono_utc`, `local_offset`). The fake
lives in the `test-clock` crate below both. The monotonic clock and timers
keep real time (`after_ms(60_000)` still waits a minute), and the app's
server keeps its own clock: a rule the server evaluates needs its own test
seam. In `robot-test`:

```rust
app.clock().set_utc("2026-11-17T22:30:00Z").freeze();
app.test_id("check-in").click();                     // late: asks for a reason
app.clock().advance(Duration::from_secs(2 * 3600));  // the shift rolls past midnight
app.clock().clear();
```

### The network: `net.*`

Also in every robot build. A rule matches the app's HTTP requests by URL
(containment; `*` matches any run, `/_srv/*search`) and optionally method,
and the newest matching rule decides:

| Function | Does |
|---|---|
| `net.intercept {url, method?, action, ms?, status?, body?, error?, times?}` | `action`: `hold` (parked until released), `delay` (held `ms`, then sent) or `fail` (answered at once with `status` [+ `body`] or `error`: `network` / `timeout` / `offline`; never sent). `times` retires the rule after that many requests. Returns `{rule}` |
| `net.held` | the requests held now: `[{request, rule, method, url}]` |
| `net.release {request? \| rule?, status?, body?, error?}` | send held requests on (one, a rule's, or all), or answer them with a failure |
| `net.remove {rule}` | drop a rule; what it holds stays held |
| `net.clear` | drop every rule and send every held request on |

Every request the `net` SDK sends is matched before it reaches the
platform, server functions included (`/_srv/<name>`). WebSockets and SSE
are not. The rules live in the `test-net` crate below `net`, which stays
free of the framework. With `runtime-vocabulary` 17.0.0, resolve `net` 2.3.0
or later on the 2.x line. `cargo tree -i test-net` should show one copy of
`test-net` 0.3.x, shared by both crates. With two copies, the SDK reads a
different rule registry and `wait_held` times out (#3458).

In `robot-test`:

```rust
let search = app.net().hold("/_srv/*search");
app.test_id("search").type_text("copper");
app.net().wait_held(search);               // the search is in flight
app.test_id("filter-status").click();      // the filter bar rebuilds
app.net().release(search);
app.net().fail_status("/_srv/save", 503, "down");
app.net().clear();
```

One rule can catch several requests in turn. While it holds them all,
`app.net().wait_held_count(rule, 3)` waits until it holds three and
returns them, oldest first (a board's load, the editor's read, the
refetch on close). `wait_held_after(rule, &seen)` waits for one sent
after a request already seen, released or not. Both are traced and
bounded by the timeout, like `wait_held`.

```rust
let board = app.net().hold("/_srv/day_log_board");
app.net().wait_held(board);                     // the board's load
app.test_id("crew-hours").click();
app.net().wait_held_count(board, 2);            // and the editor's read
```

### External URLs: `urls.*`

Also in every robot build. `open_url` leaves the app: a phone app goes to
the background, where the OS suspends it, and every call after that times
out. While capturing, `open_url` and `open_url_in_place` record the URL
instead and the app stays in front, on every backend.

| Function | Does |
|---|---|
| `urls.capture {on}` | `true`: record instead of opening. `false`: open again and drop the record. Returns `{capturing}` |
| `urls.opened` | the URLs recorded, oldest first: `[String]` |
| `urls.opened_in_place` | the ones `open_url_in_place` recorded (on web: this tab), oldest first: `[String]` |
| `urls.clear` | forget them; capturing stays as it was |

The `#[idea_test]` harness turns capture on and clears it before each
test, so a suite never leaves the app by accident. In `robot-test`:

```rust
app.test_id("download-pdf").click();
let pdf = app.wait_opened_url(".pdf");    // waits up to set_timeout
assert!(app.opened_urls().iter().any(|u| u.contains("/generated_document/")));
```

An MCP session does not capture: there `open_url` opens the URL as in the
app.

### SDK test controls

| SDK | Register | Functions |
|---|---|---|
| `location` | `location::register_robot_controls()` | `location.set {latitude, longitude, accuracy_m?, …}`, `location.clear` |
| `connectivity` | `connectivity::register_robot_controls()` | `connectivity.set {online, transport?}`, `connectivity.clear` |
| `notifications` | `notifications::register_robot_controls()` | `notifications.log`, `notifications.clear_log`, `notifications.respond` (act as the user tapping, pressing an action, replying or dismissing) |
| `permissions` | `permissions::register_robot_controls()` | `permissions.set {permission, status}`, `permissions.clear`, `permissions.requests` |
| `file-picker` | `file_picker::register_robot_controls()` | `file_picker.queue {files: [{name, mime?, base64? \| text?}]}`, `file_picker.cancel_next`, `file_picker.requests`, `file_picker.clear`, `file_picker.drop {test_id? \| element_id?, files?, phase?: enter\|leave\|drop}` (drives a `FileDropZone` with no OS drag) |
| `camera` | `camera::register_robot_controls()` | `camera.fake {width, height, rgba}` (every `open` streams the image), `camera.clear`, `camera.status` |

Anything that asks the OS — a permission prompt, a sensor, the network —
should be fakeable, so a test assumes the answer it needs instead of
meeting a dialog it can't drive. A fake replaces the platform for the
SDK's whole surface: `location.set`
makes `current()` resolve the fix (with no permission prompt) and sends it
to every live `watch`, and the platform's own updates are dropped until
`location.clear`. The fakes and their hooks compile only into robot builds
(`robot_only!` / `robot_select!`). Each SDK's README has the details.

Deep links need no SDK: `open_link {url}` delivers a URL as the OS would
(below).

## Other verbs

| Area | Verbs |
|---|---|
| Tree | `get_snapshot`, `get_children`, `get_parent`, `count_elements` |
| Geometry / rendering | `get_frame`, `get_absolute_frame`, `get_device_frame`, `get_style`, `introspect_native`, `introspect_subtree`, `screenshot` |
| Navigation | `list_navigators`, `get_navigator_state`, `navigate {nav_id, action: push\|replace\|reset\|pop, path}`, `open_link {url}` (a deep / universal link, as the OS delivers one: observers, interceptors, then the navigators; answers `{reached, complete, routed}` — the deepest path the shown navigators reached, whether that is the whole link, and whether a navigator took it at all; a nested navigator that mounts later (a lazy screen, a data fetch) is moved by `open_link {url, resume: true}`, which routes again without re-running observers or interceptors (its `routed` says whether that call moved a navigator); a client waits for `wait_settled` between resumes, and a link still short once the app has settled and a resume moves it no further has stopped for good). Navigator entries carry `query` (the active screen's decoded query parameters) and `href` (`active_path` plus the encoded query); `active_path` itself is path-only |
| Components | `list_components` (mounted instances), `get_component {instance_id}` (live props), `invoke_method {instance_id, method, args}` |
| Signals | `list_watched_signals`, `read_signal`, `write_signal` (`watch_signal_writable` only), `get_signal_history` |
| Functions | `list_functions`, `call_function`, `poll_function` (above) |
| Orientation | `set_orientation {orientation: "portrait"\|"landscape"}` turns the app's screen where the app can turn it itself (an iPhone app: `UIWindowScene.requestGeometryUpdate`, on the UIKit backend and the iOS GPU shell alike through `backend_apple_core::scene_orientation`, and the shell's `Host::set_orientation_hook`), through `IntrospectionOps::set_orientation`; elsewhere an error naming the alternative — a desktop window resizes instead. Under `idealyst test` the relay asks the runner when the app refuses (see "The runner, behind the relay" below), which turns an Android display (adb), an iPad simulator (Simulator.app) or a web page. The turned size reaches `get_viewport` after the platform's rotation |
| Viewport | `get_viewport` → `{width, height, breakpoint}` (logical px; `breakpoint` is `xs`…`xl`, what the app's responsive layout sees); `set_viewport {width, height}` resizes the window so its content area is that size — desktop backends only (macOS `setContentSize:`, Windows `SetWindowPos` on the top-level window, Linux the GTK window's default size, the GPU engine's windowed host (`--gpu`) winit's `request_inner_size` through `Host::set_window_resize_hook`, refused for a fixed device screen), through `IntrospectionOps::resize_window`; on web the page refuses and the relay resizes it instead, from robot-test and from the MCP alike: under `idealyst test --web` through the runner's own control session (pixel ratio, touch and user agent kept), and in an `idealyst dev --headless-client` session through a DevTools session the relay holds open on the tab (see "The runner, behind the relay"). Either way nothing reloads, so the app sees a window resize, and the size holds through `load_url`. A page in a browser the session did not launch (the user's own) stays unsized, and on mobile it is an error naming the alternative. A maximized or full-screen window refuses; the new size reaches `get_viewport` through the window's ordinary resize path |
| Appearance and situation | `get_app_state` → `{focused, visible, reduce_motion, color_scheme, text_scale, text_scaling, held}`: what the app sees (`app_focused()`, `app_visible()`, `reduce_motion()`, `color_scheme()` as `"light"`, `"dark"` or `"auto"`, the OS text-size setting's `factor()`, and the app's `set_text_scaling` as `{follow, min, max}`, an unbounded side `null`), and under `held` the values the Robot holds (`null` follows the platform). `set_text_scale {factor}` holds the OS text size at `factor` (a positive number) and `{factor: null}` releases it; the held setting follows the platform's curve where the backend installed one (`runtime_shared::text_scale::install_text_scaler_for_factor`), else it is linear, and every mounted text restyles with no rebuild. It answers as `get_app_state` does. `set_appearance {color_scheme?, reduce_motion?}` and `set_app_state {focused?, visible?}` hold each value given, release one given as `null` back to the platform, and leave one not given alone; both answer as `get_app_state` does. Answered inside the app, the same on every backend, device and simulator: the held value is laid over the platform's reports (`runtime_shared::host::force_color_scheme`, `runtime_shared::app_state::set_overrides`), which are kept and come back on release. The OS is not changed: the platform's own chrome (a keyboard, a system dialog, a browser's form controls) keeps its look, and a held `visible: false` neither suspends the app nor throttles its timers, so a test can still drive it |
| Page (relay) | Answered by the relay, never forwarded to the app (as `screenshot`'s `cdp` is), so `call_verb` reaches them too. `load_url {url}` boots the app again at `url` and answers `{url}` once the new instance has said `hello`: on web the relay navigates the driven tab over DevTools (`url` resolves against the page's address; a change of `#fragment` only reloads); on Android it relaunches the app with the link through the dev session's hook (`am start -S -W -a VIEW -d <link>`; an app path `/x` becomes `https://localhost/x`, whose route is `/x`); iOS and desktop apps answer that the session can't relaunch them (the session has no link relaunch for the simulator; a desktop dev session ends with its app). `set_cookie {name, value, url?, domain?, path?, http_only?, secure?, same_site?, expires?}` (default: the page's origin; HttpOnly allowed), `get_cookies` (the cookies sent to the page's address, HttpOnly included), `clear_cookies {name?}`: web only, a native app's HTTP stack keeps its own cookie store. All four need a tab in a browser the dev session launched (`idealyst test --web`, the headless web client); on a Firefox or WebKit row of `idealyst test` the relay hands them, with `open_page` and `screenshot`, to the runner, which holds that browser's one WebDriver session. For Chromium: the relay finds it by the page's pairing nonce, among the pages of the browser context the runner named (`runner_control {devtools}`) under `idealyst test`, else among the browser profiles in the session's state directory. Every DevTools command on the tab, the nonce check included, waits as long as the request does (`load_url`: 60 s unless `timeout_ms` says otherwise) — a debug build's navigation, or a page whose main thread is busy, can take far longer than a few seconds — and when no tab matches, the error says what each tab searched answered (another page, no robot client yet, no answer in time) |
| Runner (relay) | `runner_control {addr, engine?, devtools?: {port, context}}`: the `idealyst test` runner names its control socket, the row's engine (`chromium`, `firefox`, `webkit`; none on a device row) and, on a Chromium row, the DevTools port of its browser and the browser context the page is in, before each size's suite; `{addr: null}` forgets it. See below |
| App | `get_logs`, `clear_logs`, `get_identity`, `ping`, `get_platform` → `{platform}` (`web`, `ios`, `android`, `macos`, `linux`, `windows` — the `idealyst test --<platform>` names — or `tvos`, `androidtv`, `roku`, a custom backend's own name, `unknown`) |

### The runner, behind the relay

An `idealyst test` run's runner owns what the app cannot drive itself:
the browser a web row runs in (its one DevTools, WebDriver BiDi or
WebDriver session) and a phone or tablet row's screen (adb,
Simulator.app). It serves those on a control socket
(`robot_test::browser_control`) and tells the run's relay with
`runner_control`. From then on the relay (`robot_relay::runner`)
forwards to it:

- `set_viewport` and `set_orientation`, when the app answers them with an
  error. For a page's `set_orientation` the relay adds the turned size
  (the current viewport's sides swapped). An error from the runner too
  names both refusals.
- On a Firefox or WebKit row, `load_url`, the cookie verbs, `open_page`
  and `screenshot`. `load_url` and `open_page` still answer only once the
  new page has dialed the relay.

On a Chromium row the runner also names the page's browser and browser
context (`devtools`). The relay then serves the browser verbs over
DevTools inside that context only (`robot_relay::cdp::Reach`): it finds
its tab among that context's pages, opens a non-isolated `open_page` tab
in it, adds the context an isolated `open_page` makes, and
`clear_cookies` empties that context's jar alone. Under `--workers`
several workers' pages share one browser, and this is what keeps each
relay to its own worker's.

So a suite (through robot-test) and an agent (through the MCP) reach the
same answerer with the same call. An app that hosts its own bridge, with
no relay in front, never hears of the runner: there only what the app can
do itself is reachable.

With no runner (a plain `idealyst dev --web --headless-client` session),
the relay sizes and turns a page itself, over DevTools
(`Emulation.setDeviceMetricsOverride`, the browser's own pixel ratio
kept). Chrome drops a metrics override when the DevTools session that set
it detaches, so the relay keeps one session open per tab it resized
(`robot_relay::cdp::HeldSessions`), keyed by the tab's target id: the
size outlasts `load_url` and reloads. A turn is the page's long side
across for `landscape`, down for `portrait`; asking for the orientation
the page already has changes nothing.

### Screenshots on web

`screenshot` takes a `source`; a web app answers three, and names the one it
used in the result:

- `dom` — `backend-web/src/robot_screenshot.rs` copies the DOM (live input
  state, scroll offsets, 2D canvas pixels and open shadow roots, such as an
  `Svg`'s drawing, included) into an SVG
  `<foreignObject>` and rasterizes it. No user step; WebGL, plugin content
  (a PDF viewer) and exact font rendering can differ. The GPU engine's
  in-page canvas (`host-web`) is the exception among WebGL canvases: it
  registers with `backend_web::canvas_capture`, and the copy draws its frame
  again and reads it in the same task, before the browser clears it.
- `tab` — a frame of the tab's screen-share stream (`dev-http`'s
  `tab_capture.js`). A browser opens `getDisplayMedia` only from a click,
  so the user starts it from the "allow capture" chip on the dev
  overlay's robot line; the browser then asks them for permission. Until
  then `tab` errors and the chip lights up as "agent wants capture ·
  allow" (and lights the overlay's glyph if they collapsed it). Only a
  browser tab — this one, where capture handles can tell — is accepted.
- `cdp` — `robot_relay::cdp`: the relay captures the driven tab with
  `Page.captureScreenshot`, for a tab in a Chromium the dev session
  launched with `--remote-debugging-port` (the headless web client). It
  finds the tab by the nonce the page sent in its `hello` and left on
  `window.__idealyst_robot_nonce`.
- `auto` — `cdp` if reachable, else `tab` if shared, else `dom`.

## Who may connect

An app's TCP bridge and the relay listen on loopback, and they trust
whatever reaches them, as they trust any other process on the machine. (The relay's TCP
side listens on every interface inside a container when its port is
pinned.) A web page is not trusted that way, but the developer's browser
connects wherever a page tells it to:

- A line that isn't JSON closes a bridge connection without a reply. A
  page's `fetch` to a bridge port arrives as an HTTP request line and
  headers before its body, so a page can never get a verb run.
- The relay accepts an app's WebSocket when it has no `Origin` header (a
  native app's client; browsers always send one), or when it comes from a
  page served from loopback (`localhost`, `*.localhost`, `127.0.0.0/8`,
  `[::1]`), or from the IP address the page dialled (a phone on the LAN, or
  an emulator's `10.0.2.2`, through `/__idealyst/relay`). Any other page is
  closed with code 1008 before it counts as an app: another site, or a DNS
  name that resolves to this machine. The page's robot status line shows
  `close 1008: origin not allowed: add it to IDEALYST_ROBOT_ALLOWED_ORIGINS`.
  A dev setup served from a DNS name (Codespaces' `*.app.github.dev`, a
  tunnel, an `/etc/hosts` alias) lists its exact origins, comma-separated,
  in `IDEALYST_ROBOT_ALLOWED_ORIGINS` in the environment of `idealyst dev`:

  ```sh
  IDEALYST_ROBOT_ALLOWED_ORIGINS=https://box-3100.app.github.dev idealyst dev --web
  ```

## Clients

### robot-test (`#[idea_test]`)

Host-side tests over the bridge (`crates/dev/robot-test`), run by
`idealyst test`. Playwright-shaped, and **auto-waiting**: an action waits for
its element to exist and accept it (a disabled control refuses, so it waits
for it to be enabled), an assertion retries until it holds — both for up to
`App::set_timeout` (5 s), then panic with the last thing they saw. A test
never sleeps for a reactive update, a load or a navigation to land.

```rust
#[idea_test]
fn sign_in(app: &mut App) {
    app.navigate("/login");
    app.test_id("email").fill("me@example.com");
    app.test_id("submit").assert_disabled();     // waits for the rule to apply
    app.test_id("password").fill("hunter2");
    app.test_id("submit").click();               // waits for it to be enabled
    app.assert_path("/home");
    app.role("Toggle").nth(0).assert_checked(false);
}
```

- Locate: `test_id`, `text` (label substring), `label` (exact), `role` (kind),
  then narrow with `.with_label(..)`, `.with_text(..)`, `.with_role(..)`,
  `.with_test_id(..)`, `.within(container)` and `.nth(i)` —
  `app.role("TextInput").with_label("Email").within(Selector::test_id("login"))`.
  `.visible()` keeps only the elements a person can see and `.last()`
  takes the last match (the most recently mounted copy), so
  `app.label("Save").visible().last()` is the Save button on the top
  screen of a stack or in the open overlay, not a copy under it. robot-test
  applies both to what the query returned, so they work with every app;
  a container that has them is found first and searched by id.
  Use `.find(selector)` or `.part("panel")` for descendants. Each look sends one query. A
  `Selector` is the same thing without the app borrowed (to keep in a
  variable, or pass to `within`); `locator.selector()` detaches one, and
  `app.locate(selector)` turns it back into a locator.
- Act: `click` (native tap first, see above), `tap_native`,
  `dispatch_click`, `fill` / `type_text`, `set_toggle`, `set_slider`,
  `focus`, `blur`, `scroll_to`, `scroll_into_view`, `drag`,
  `drag_with_hold`, `drag_native`, `hover_native`, `press_native`,
  `release_native`, `context_click`, `long_press(hold)`,
  `secondary_click` (above); `.no_scroll()` before `click` / `tap_native` /
  any other real-input action acts without scrolling first. Every action
  waits until the app has settled (above); `.after_settled(&["id"])` waits
  for that named work instead of everything, `.no_settle()` acts at once.
- Settle: `locator.wait_settled()` waits for one subtree, `app.wait_settled(&["sheet-period-load"])` waits for named work,
  `app.wait_settled_all()` for everything; both ask again until the test's
  timeout, then fail naming what is still pending.
- Wait on anything else: `app.wait_until("the stored rule", |app| …)`
  runs the closure until it returns `Ok(value)` (every 50 ms, up to the
  timeout) and returns the value, or panics with the description and the
  last `Err`. For a condition the suite checks itself (a database row,
  several elements at once) instead of a `sleep` loop; read the app
  inside with the reads that don't wait (`count()`, `is_visible()`,
  `signal(..).value()`).
- Either way: `app.first_of(&[Selector::label("Continue"),
  Selector::label("Submit")])` waits until one of the selectors matches a
  visible element and returns its index (the earlier one when both show),
  for a flow that ends one of two ways; it panics naming them all after
  the timeout.
- Read: `state()` ([`ElementState`]), `is_visible()`, `label()`, `count()`.
- Assert: `assert_visible`, `assert_hidden`, `assert_in_viewport`, `assert_text`,
  `assert_text_contains`, `assert_value`, `assert_checked`,
  `assert_enabled`, `assert_disabled`, `assert_focused`, `assert_hovered`,
  `assert_pressed`, `assert_count`.
- Platform: `platform()` (`Platform::Ios`, … with `is_mobile()` /
  `is_desktop()` / `is_native()`; `try_platform()` for an app too old to
  say) — pair with `viewport().breakpoint` for the form factor.
- Viewport: `viewport()` (`width`, `height`, `breakpoint`;
  `.orientation()`), `set_viewport(w, h)` (waits for the app to report the
  size; panics where the app can't resize itself) / `try_set_viewport`
  (returns why instead).
- Orientation: `set_orientation(Orientation::Landscape)` turns the screen
  as a person turns the device and waits until the app's viewport has
  turned — a rotation reflows the app, and that reflow is its own place
  for bugs. Who turns it: an iPhone app turns its own interface
  (`requestGeometryUpdate`); under `idealyst test` the runner turns the
  rest — an Android device's display over adb (`user_rotation`, emulator
  or device: an Android app can only *request* an orientation, which a
  large screen answers by letterboxing it), an iPad simulator from
  Simulator.app's Device ▸ Orientation menu (a multitasking iPad app
  can't choose its orientation; this needs the terminal allowed to
  control the computer, under Privacy & Security ▸ Accessibility), and a
  web page by swapping its width and height. A desktop window has no
  orientation: it panics saying to use `set_viewport`
  (`try_set_orientation` returns why instead).
- Appearance and situation: `set_color_scheme(ColorScheme::Dark)`,
  `set_reduce_motion(true)`, `set_app_focused(false)`,
  `set_app_visible(false)` hold what the app sees, as if the user had
  switched the OS to dark mode, asked for less motion, switched to
  another window or sent the app to the background; `app_state()` reads
  it back. The app is told and the OS is not, the same on every
  platform (see `set_appearance` above).
- Text size: `set_text_scale(2.0)` holds the OS text-size setting, as if
  the user had moved Dynamic Type or Android's Font size slider; every
  styled text restyles at the scaled size (see `set_text_scale` above).
- Whatever a test resized, turned or held is put back after it: when it
  passes, as it ends (failing to is that test's failure); when it fails,
  before the next test starts.
- App: `navigate` / `navigate_with` / `back` / `assert_path` /
  `assert_query(key, value)` / `assert_href(href)` / `navigators()`
  (each with `query` and `href`), `open_link(url)` (waits until the whole
  path shows, nested navigators that mount late included, and panics
  naming the path it reached otherwise; `try_open_link` returns the
  `LinkOutcome` instead, for a link meant to stop short. Between resumes
  it lets the app settle, and a link that has stopped short comes back
  once the app has settled and a resume moves it no further, not after
  the timeout), `call_function(name, args)` /
  `try_call_function` / `functions()` (waits for the function to register
  and for an async one to finish), `component(name).invoke(method, args)` / `.prop(name)`,
  `signal(name).assert_eq` / `.value()` / `.set(v)` /
  `.wait_ne(&before)` (waits until the value is no longer `before`, read
  before the action that moves it, and returns the new one), `logs()`,
  `screenshot()`, and `call(verb, args)` for any other verb.
- Page: `load_url(url)` boots the app again at `url` and waits for the new
  instance to answer (web and Android; up to the larger of the timeout and
  `LOAD_URL_TIMEOUT`, 60 s; `try_load_url` returns the error), and
  `set_cookie(Cookie::new(name, value).http_only())`, `cookies()`,
  `clear_cookie(name)`, `clear_cookies()` on web. Set a cookie before
  `load_url` for the server to see it at boot.

`assert_visible` needs the element mounted and `visible`; `assert_hidden`
passes when nothing matches or the match is not visible (a closed overlay,
a navigated-away screen).

A busy app is "not yet". When a query goes unanswered — the relay replies
`app response timed out: the relay waited N ms for the app to answer …`
(the app is connected but its UI thread is busy; or the app is in the
background — a native app tells the relay when it leaves the screen, and
a phone suspends it there), a direct bridge replies
the same about its UI thread, or no reply reaches the client within
`App::set_io_timeout` (default 8 s; the client then says it gave up waiting
on the relay/bridge) — or the relay has no app for a moment (a reload),
every waiting path asks again until `set_timeout`'s deadline, then fails
with the last error. `count()`, `label()`, `is_visible()` and the other
reads that don't wait for a condition still wait out a busy app. An
action is never sent twice: one the app did not answer may yet run, so it
fails at once, saying so. Each request carries `timeout_ms` (the I/O
timeout less 0.5 s), which the relay and the app's bridge use as their
wait, so the app side reports first; a late reply is skipped by id. The
typed error is `robot_test::CallError` (`AppTimedOut`, `ClientTimedOut`,
`NoApp`, `Verb`).

A test that only means something on some platforms declares them:
`#[idea_test(platforms = [ios, android])]` (names `web`, `ios`,
`android`, `macos`, `linux`, `windows`; groups `mobile`, `desktop`,
`native`). Elsewhere it is never reported passed. libtest can't skip at
run time, so the macro puts the platforms in the test's name and its
`#[ignore]`: the test is `<fn>::robot_only_ios_android`, ignored with the
reason. `idealyst test` lists the binary's tests, asks the app
`get_platform`, and runs the ignored tests that belong there by name
(`--include-ignored --exact …`), so the others count as `filtered out`
and are named in a `[test] not on web: …` line; when none belong, the
run is the plain one and they show `ignored`. Under a bare `cargo test`
they show `ignored, runs on ios, android only: …`; `cargo test --
--include-ignored` runs them, and one whose app is on another platform
prints `SKIP` and returns. The body sits in a module (`use super::*`),
so it names the file's items through `crate::`, not `super::`.

A bare `cargo test` drives the running app of the suite's **own project**:
the registration under `~/.idealyst/apps` whose `project_root` is the
suite package's directory, or the app its manifest names (below). It never
attaches to another project's app, even when that is the only one running —
a suite types, navigates and resets state. With no app of its project, or
one that doesn't answer, each test **fails**, naming the project it looked
for; it is never a quiet pass. `IDEALYST_ROBOT_BRIDGE=host:port` (what
`idealyst test` sets) is the one way to name a bridge outright.

The app an `idealyst test` run launched is that run's alone: its relay
marks the registration `under_test`, a bare `cargo test` never discovers
it (it finds your own `idealyst dev`, or fails), and the MCP's robot tools
refuse it. A second driver would interleave its steps with the suite's —
its `set_count(0)` landing between the suite's tap and its assertion.

Tests can be grouped into named suites: `#[idea_test(suites = [smoke,
checkout])]` (lowercase words joined by single `_`). Membership is a label
only — without `--suite` every test runs as before. `idealyst test --suite
smoke,checkout` runs the tests in any of the named suites (with
`--filter` and the platform rules still applying), naming them to libtest
`--exact` since libtest can't filter by suite; a name no test declares
fails the run, listing the suites there are, and a suite with nothing to
run on the app's platform is a `SKIP` for that run. `idealyst test
--list-suites <project>` builds the test target, prints each suite with
its tests and the tests in none, and exits. As with platforms, the suites
live in the test's name: `<fn>::idea_suites_checkout__smoke` (sorted, `__`
between names), or `<fn>::idea_suites_smoke::robot_only_ios` with
platforms; `robot_test::suites_of_test` reads them back.

`#[robot_test]` is the attribute's former name: it expands the same and
warns that it is deprecated.

Per-test setup is a `Fixture` the test asks for by type
(`fn t(app: &mut App, user: &SignedIn)`, by `&` or `&mut`): `setup(app)`
runs before the body in parameter order, `teardown(&mut self, app)`
after it in reverse — also when the body panics. A fixture can build on
another by calling its `setup`. See `crates/dev/robot-test/src/fixture.rs`
and the testing guide.

**Where a test's time goes.** With `IDEALYST_ROBOT_TRACE=<dir>` set,
robot-test writes a trace per test to `<dir>/<test>.jsonl` (the libtest
name, `::` as `.`): one JSON line per bridge call (the verb, its
`element_id` or arguments, when it started, its round trip, and `ok`,
`busy` or `error`), one per sleep (the 50 ms poll between a waiting
action's or assertion's attempts, with whether the look before it was
`not_yet` or `busy`; a long press's hold), and a summary last: the test's
total, its calls and retries, and how much of it went to round trips,
polls, holds and the test's own work between calls (`host_ms`). A call
made inside a waiting action or assertion names it (`wait`) and its
`attempt`; above 1 is a retry. `app.wait_until(desc, …)` is traced the
same way under `desc`, so a suite's own waits show by name rather than
as `host_ms`. `idealyst test` gives each run its own
directory, `<dir>/<run label>`, and prints each run's per-test summary,
slowest first, before the results. Nothing is traced without the variable.
`crates/dev/robot-test/src/trace.rs` has the line format.

### Two apps in one test

A test can hold more than one [`App`], each its own connection driving
its own app:

- `app.open_page(url)`: another tab of the same web app, in its own
  browser context (its own cookies, so a second user signs in beside the
  first); `open_page_shared(url)` shares this tab's. The relay serves it
  (`open_page {url, isolated?}`) over CDP, so it needs a browser the dev
  session launched (`idealyst test --web`). The new tab joins as a
  secondary app: it never becomes the relay's default, so `app` keeps its
  own tab.
- `app.apps()` / `select_app(id)`: the apps on this relay (`apps`), and
  which one this connection drives (`select_app {app}`; `null` for the
  default, the newest app not opened by `open_page`). A selected app
  that disconnects fails that connection's requests, saying so.
- `App::connect_project(dir)`: the running app of another project (a
  kiosk beside the main app), found in `~/.idealyst/apps` like the main
  one. The suite starts it (`idealyst dev` there); `idealyst test`
  launches only its own project.

```rust
let mut bob = app.open_page("/forms/claim");
let mut kiosk = App::connect_project("../app-checkin");
```

### Running a suite on each platform

`idealyst test --web | --macos | --ios | --android | --linux | --windows
<project>` (`--suite <names>` for some suites only) builds and launches the app (`idealyst dev --local`), waits for
THIS project's app to register — a registration from another project or an
earlier run is ignored — and runs the `tests/robot.rs` suite against it
(compiled before the app launches, then run directly). The suite can be
another workspace package's test target — `[package.metadata.idealyst.test]
package = "<crate>"` (and `test = "<target>"`) on the app, or
`--test-package` / `--test` — so it needn't build the app's library for
the host; it then runs in that package's directory (its
`CARGO_MANIFEST_DIR`), and the package names the app a bare `cargo test`
of it drives (`[package.metadata.idealyst.test] app = "../app"`, or a
table by test target). `--plan` builds nothing and needs no test target. The dev session's
output goes to a log file named on failure. `--windows` runs on a remote
machine with `IDEALYST_WINDOWS_REMOTE` (docs/windows.md); `--linux` needs a
Linux host. `--attach` drives an app already running — never one another
`idealyst test` run launched (its registration is `under_test`).

The session runs with `--no-watch`: the run builds the tree once and
tests that build to the end. A save during the run (yours, or another
session's in a shared checkout) does not rebuild or reload the app under
the suite; the next run picks it up.

#### Headless GPU tests

Run the same Robot target against a native GPU app on Linux or macOS.
For example, use this as a merge check and keep the browser suite for
scheduled and pre-deploy runs.

```sh
idealyst test --gpu --workers 4 --plan
idealyst test --gpu --workers 4 --junit gpu.xml
idealyst test --gpu --mobile --viewport 390x844 --filter checkout
```

The runner reads the matrix's `web` sizes, including presets, without
checking for a browser. `--devices phone,tablet` selects classes.
Phone, tablet, touch presets and `--mobile` use the Android skin's
finger input and report `android` to platform filters. Desktop rows
report the host OS and use a mouse. Dimensions are logical pixels.
A one-off `--viewport` or `--device` replaces the matrix.

The CLI builds one native wrapper around the project's `app` and
`register_scene_extensions`. Each active worker runs its own app
process, reused until the size changes. Test binaries connect directly
to that process's loopback Robot bridge. The runner passes worker
environment variables and runs the same setup and teardown hooks as
on web. Supply any required API server separately. There is no web
server, browser, relay or display connection.

Input, layout, timers and app tasks run without drawing. Only
`screenshot` opens a graphics device. On a CPU-only Debian Linux host
install `libvulkan1` and `mesa-vulkan-drivers` for Mesa lavapipe. The
direct bridge returns PNG data in memory. The clock, file picker fixtures
and network interception use the app's Robot controls. Use
`--env IDEALYST_GPU_LINK=/projects/7` to seed a cold launch.
`load_url` sends a deep link to the running app and preserves its state.
Use the web tier for browser navigation with a fresh page, cookies and tabs.

The Robot's reads answer from the engine as they do from a native toolkit:
`visible` and `visible_frame` from what the renderer draws and clips, the
`tap_native` hit check from the engine's pointer path, and
`scroll_into_view` from each scroll view's offset and range (the tables
above).

#### The lean test build

On web the session is `idealyst dev --lean`: nothing edits the app during
a run, so it is built for loading, not for hot patching. The hot-patch tier
is off, so the `hot-reload` feature is not compiled and no function is
promoted into the table (a hot-patch base roots every function there, and
the linker can drop none of them); the wasm carries no debug info; and
the served module goes without its `name` section, which on CrewForge's
263 MB dev bundle was 130 MB. `robot` and the dev overlay stay in, and a
panic message keeps its `file:line` (a `Location` string in the module's
data, not debug info). What the run gives up: a browser stack frame reads
`wasm-function[N]` instead of the function's name. Every test loads the
app at least once, and a `--workers` page, in a browser context with no
disk cache, fetches and compiles the wasm on every load, so the bundle's
size is paid per test.

Measured on this repo (Chrome, loopback, a fresh context per load; warm
caches):

| | `--dev-build` | lean |
|---|---|---|
| `websites/website` served wasm | 37.6 MB | 12.8 MB |
| `websites/website` load to first render | 186–201 ms | 131–144 ms |
| `websites/website` build after an app-crate edit | 4.4–6.1 s | 2.4–3.0 s |
| robot-e2e demo served wasm | 16.5 MB | 3.7 MB |
| robot-e2e demo suite, `--workers 4`, 3 sizes | 10.1–11.4 s | 9.5–9.7 s |

The lean build lives in a target directory of its own (its configuration
differs), so the first run after switching compiles the dependencies
once. An isolated session (`idealyst test` defaults to `--isolated test`)
had its own directory already; a web-only project, which runs unisolated,
no longer shares the developer's `idealyst dev` build directory.
`--dev-build` builds as a plain `idealyst dev` does: for readable stack
frames, or to reuse that directory.

#### Optimized test builds

`idealyst test --optimized` (or `--optimized=2`, `=3`; `optimized = true`
or a level in `[package.metadata.idealyst.test]` makes it the project's
default) builds the app for running rather than rebuilding. The session
runs as `idealyst dev --optimized=LEVEL`, which builds the web wasm and a
full-stack project's server with:

- the project's dependencies at `opt-level = 3`. They compile once and
  rarely change. (The web build already does this by default; the server
  did not.)
- its own workspace crates, the app and a path-sourced framework, at
  LEVEL, default 1, whatever the workspace's `[profile.dev]` says. Only
  these rebuild after an edit, so LEVEL is the knob that trades rebuild
  time for speed.
- debug assertions and overflow checks as the dev profile has them, so
  the suite still trips them, and line tables on the server, so a panic
  names its `file:line`. The wasm stays lean otherwise (no debug info, no
  `name` section), and dev builds run no `wasm-opt`.

Native apps build as before. The lean build stays the default: a laptop
that rebuilds after every edit pays a longer first build and a little
more per edit for `--optimized`, and gets back CPU per test, which lets
more `--workers` pay off on one machine.

Where the builds live, to cache and restore them as a unit:

- web: `<target>/idealyst-web-<key>`, the optimized key per LEVEL, under
  the same root as the lean build (`<target>/isolated/test/` for an
  isolated session). `idealyst-web-keys/<app>.dev.optimized` records
  which key is live. The optimized build is a slot of its own, so lean and
  optimized runs of one app keep both warm, and the per-root trim of old
  web builds spares it.
- server: `idealyst-dev-server-opt<LEVEL>` beside the dev server's
  `idealyst-dev-server` (under `<workspace target>` with
  `--shared-target`).

Cargo decides what to rebuild from file mtimes and its own fingerprints:
restore a cache with the tree's mtimes kept (`tar` keeps them), into the
same absolute project path, built with the same rustc, CLI version and
`Cargo.lock`. A fresh checkout's sources are newer than the restored
build, so the app's own crates recompile once while the dependencies'
units are reused, which is most of the build. Key the cache on rustc +
CLI version + `Cargo.lock`, per architecture.

Measured on this repository, single runs on a shared Mac. This
workspace's own `[profile.dev]` is `opt-level = "z"` for every crate, so
its lean build is already size-optimized. On a project at cargo's default
(0), where CrewForge's test pages and servers spend most of their CPU,
the runtime gain is the part to measure there.

| | lean | `--optimized` |
|---|---|---|
| robot-e2e demo wasm, cold cargo build | 3 min 37 s | 1 min 16 s |
| … after an app-crate edit | 3.95 s | 3.32 s |
| … raw wasm before the `name` section goes | 7.09 MB | 7.73 MB |
| … suite at `--workers 4`, 3 sizes, warm | 19.7 s | 19.8 s |
| `server-fn-demo` server, cold build | 3 min 22 s | 3 min 39 s |
| … after an app-crate edit | 4.5 s | 2.5 s |

Lean and optimized runs alternated four times without either build
recompiling more than the edited crate.

The session gets its own port (`--port`, else a free one) on every
platform, so a full-stack app's server — and the `IDEALYST_SERVER_URL` a
native app dials — is the run's, never the developer's `idealyst dev`.
The session also runs as `idealyst dev --isolated test` (`--isolated
<key>` / `--no-isolated` to change it): its build dirs, log, lock and
`.idealyst/isolated/test/` relay files are its own, so it runs beside the
developer's session of the project. The runner drives the registration the
session it launched wrote, never another session of the project: only a
registration under the dev process's pid (its relay's — web, macOS, iOS,
Android) or a process it started (a Linux app's own bridge) is taken, and
until it appears the runner keeps waiting rather than falling back to
another new one. `--windows`, whose app (under Wine, or remote) registers
under a pid that is no local process, takes a new registration no other
live `idealyst dev` wrote. A launched session that exits before
registering (a refusal, a failed build) ends the wait with the reason it
printed. `--web`
on a project without a server can't be isolated (it stages into the
project's own `pkg/`) and runs unisolated.

By default the runner removes its generated native wrappers after use,
including when a test fails. The GPU tier also removes its
`idealyst-gpu-test` build cache. Use `idealyst test --keep-build` to
reuse these builds. Attached sessions retain their own builds. Web
builds share the [web cache](hot-reload.md).

`--workers N` (web) runs the suite on N copies of the app at once, each
test on whichever copy is free, the results in one report. The app builds
once: the dev session is worker 0, and it writes
`.idealyst/[isolated/<key>/]test-workers.json` saying how it serves its
page, from which the runner starts workers 1…: for a full-stack project,
the session's own server command again on the worker's port, serving a
copy of the staged bundle (hard links, with an `index.html` naming the
worker's relay and environment); for static web, `dev_http` serving the
project. Each worker has its own robot relay — a page it reloads joins
its own relay, as in a one-worker run, and the runner's page is its only
client: the session runs with `--no-headless-client`, so on a host with
no display `idealyst dev` starts no headless browser of its own beside
the runner's (#3461) — and its own cookie jar (cookies
are scoped by host, not port, so pages of one jar would share a sign-in
across workers). On Chromium the workers share one headless browser, and
each worker's page is a browser context of its own
(`Target.createBrowserContext`): its own cookies, storage and renderer
process, its own device emulation, and the browser, GPU, network and
zygote processes shared, which are about three quarters of a lone
browser's memory. The runner tells each worker's relay its context
(above). The browser launches with background and occlusion throttling
off and without Chrome's built-in extensions that run a background page
(they add renderers to every context), each context's tab is a window of
its own, and a page that still
reports itself hidden fails the size: a hidden page's timers clamp to
once a second and its animation frames stop. A context is off the record,
so its HTTP cache is in memory and keeps no large entry: a worker's page
fetches the app's wasm on every load (see the cache paragraph below).
Firefox workers still get a browser each.

For a web matrix, `--workers 3` can start phone, tablet and desktop tests
together. The limit covers all sizes combined. Each worker stays at its
size while tests remain there, then takes work from the size with the
most tests left. On a switch the runner applies the new emulation and
reloads the app. A worker can reuse its browser storage and server across
sizes, so tests should set up their own state. The report groups results
by size in matrix order. One worker runs sizes in sequence.

Each test runs as its own test-binary process (`--exact
<name>`): tests can't share state through the binary. A worker's
environment is the run's `--env` with `{worker}` replaced by its number
(`--env DATABASE_URL=postgres://…/app_{worker}` gives each worker's
server its own database), plus `IDEALYST_TEST_WORKER` (0 in a plain
run); the `--before`/`--after` hooks run once per worker with it.
Native platforms run one app per device (use the device matrix and
`--jobs`); Safari has one automation window, so `webkit` sizes can't.

Every Chromium the CLI launches gets `--disk-cache-size` at its maximum,
and the runner's Firefox profile the matching cache prefs: a debug
bundle's wasm is hundreds of MB, more than the browsers' default cache
keeps, so every page load fetched and compiled it again — and a load
waited on the previous load's cache write first — before the app could
mount and join the relay. This holds for a run's own browser tab, not for
`--workers` pages in Chromium: their contexts' in-memory cache is out of
the flag's reach, so each load fetches the wasm again from the worker's
server. That costs little: Chrome caches no entry larger than an eighth
of the flag's ceiling (256 MiB) even with it, so a bigger bundle was
fetched on every load before too, and a context's load is the quicker one. Measured on Chrome
159 with a debug `tower-http` `ServeDir` on loopback, a load that streams,
instantiates and calls a 752 MB wasm took 0.64–0.76 s in a context against
0.89–1.26 s in a browser's own tab. Under the cap a context pays a little:
a 263 MB wasm loaded in 0.19–0.22 s from a context against 0.14–0.17 s
from a tab's cache, and an 89 MB one in tens of ms either way (V8
compiles wasm lazily). A server that is slow to send a large file pays
that on every load. What a large bundle does cost is memory: the renderer
of a page that loaded the 752 MB wasm held 0.65–0.8 GB, one per worker.

One session runs per key and project, so two runs with the default key
can't both launch. Before building anything the runner looks up the
session registry (`~/.idealyst/dev-sessions/`): if a live session already
holds the run's key (another `idealyst test`, or an `idealyst dev
--isolated test`), the run is refused with that session's pid, launcher
and age. Runs in parallel take a key each — `--isolated <key>`, or
`--isolated auto` for the first free one of `test`, `test-2`, … (a
`--parity` run suffixes each key with the platform). An entry whose
process is gone (a crashed run) holds nothing.

### Device matrix

A project declares, once, which device each class runs as on each
platform:

```toml
[package.metadata.idealyst.test.devices]
phone   = { web = "chromium:iphone-15", ios = "iPhone 17 @ iOS 26", android = "Pixel_6_Pro_API_34" }
tablet  = { web = "chromium:ipad-air",  ios = "iPad Pro 13-inch (M5)", android = "pixel_tablet @ 34" }
desktop = { web = "1440x900", macos = "1440x900", linux = "1440x900", windows = "1440x900" }
```

- `web`: `[engine:]preset` or `[engine:]WxH`. The engine is `chromium`
  (the default), `firefox` or `webkit`:
  - `chromium`: headless Chrome over DevTools, emulating everything a
    preset names (viewport, pixel ratio, touch, mobile layout, user agent).
    The browser is `IDEALYST_CHROME` (a path, or a command on `PATH`), else
    the first Chrome/Chromium/Brave/Edge install found. On Linux it starts
    with `--no-sandbox --disable-dev-shm-usage`, as `idealyst dev`'s headless
    web client does: a host that restricts unprivileged user namespaces
    (Ubuntu 24.04's `kernel.apparmor_restrict_unprivileged_userns = 1`, most
    containers) otherwise aborts Chromium's sandbox ("No usable sandbox!")
    before DevTools opens, and Docker's 64 MB `/dev/shm` kills the renderer.
    `IDEALYST_CHROME_ARGS` adds arguments to both launches, after the CLI's
    own: whitespace separates them, single or double quotes keep spaces in
    one (`IDEALYST_CHROME_ARGS='--lang=fr --user-agent="My Agent"'`), with no
    backslash escapes; an unclosed quote is an error, and an empty value adds
    nothing.
  - `firefox`: headless Firefox over WebDriver BiDi (Firefox ships it; no
    geckodriver). Viewport and pixel ratio change in place; touch, the
    coarse pointer and the user agent are launch preferences, so a size
    that changes them restarts Firefox (the app's server stays up).
  - `webkit`: Safari through `safaridriver`, macOS only, in a real window
    (not headless). Only the viewport is emulated (no touch, user agent or
    pixel ratio), and its one cookie jar means `open_page` must share it
    (`open_page_shared`). Safari's remote automation must be on once:
    `safaridriver --enable`.

  Web rows of different engines still share one app launch; the browser
  is swapped between them. For Firefox and WebKit the runner, which holds
  the browser's one WebDriver session, answers `load_url`, the cookie
  verbs, `open_page` and `screenshot` (the relay forwards them there; see
  "The runner, behind the relay"; suites see the engine as
  `IDEALYST_TEST_ENGINE`, which only web rows get). Every row's suite sees its platform as `IDEALYST_TEST_PLATFORM`
  (`web`, `ios`, `android`, `macos`, …).
- `ios`: a simulator name, `@ iOS <version>` to pin its runtime.
- `android`: an AVD name, `<hardware profile> @ <API level>`, or
  `serial:<adb serial>` for an attached device. A profile spec runs on
  the runner's own AVD for it, `idealyst_<profile>_<api>` (made when
  missing), never on another AVD that shares the profile: that one is
  someone's (a kiosk setup, an app's data). Name an existing AVD to use
  it. The plan prints the AVD or serial each Android row runs on.
- `macos` / `linux` / `windows`: the window size.

With a matrix, `idealyst test <project>` runs every class on every
platform this machine can run. `--devices phone,tablet` and `--platforms
ios,web` (or the `--web` / `--ios` / … flags) narrow it. Before building,
it prints the plan: each class × platform either runs or is skipped with
the reason, and the reasons repeat in the final summary (`SKIP`). The
reasons are:

- the project doesn't build for that platform (`[package.metadata.idealyst.app]
  targets`);
- the host can't run it (iOS needs a Mac, Windows a Windows host or
  `IDEALYST_WINDOWS_REMOTE`);
- a runtime, system image, simulator, AVD or browser isn't installed (with
  the command that makes it);
- an image is for another CPU architecture.

A simulator or AVD the matrix names that doesn't exist yet is made when
its row runs, from what's installed: `xcrun simctl create` on the newest
installed runtime that runs that device (the `@ iOS` version pins it), or
`avdmanager create avd` from the API level's Google APIs system image for
this machine's architecture (an AVD spec must be `<profile> @ <api>` for
that; a bare AVD name can only be found). The plan shows such a row as
`run … creates … first`. A missing runtime or system image is a multi-GB
download the runner never starts: that row is a skip naming the install
command. `--no-create` reports missing devices instead of making them.
`idealyst dev` boots the device; after the row, the runner shuts down a
simulator or emulator this run booted (one already running is left as it
was; `--keep-devices` leaves them all). A physical device (`serial:`) is
never shut down.

Phone and tablet rows start upright: a device's own default differs (an
iPad simulator boots in portrait, a `pixel_tablet` emulator in landscape,
and a quick-boot snapshot keeps whatever it was saved in), which would make
`tablet` a different class on each platform. Once the app is up, the runner
turns it to portrait the way `set_orientation` does; a test that wants
landscape turns it itself. The Android rotation settings the run changed
are put back after the row.

Every web row runs in one launch: the app builds and boots once and the
page is resized and re-emulated between classes. Each run's tests are
logged one by one (libtest's `--logfile`): the summary names a failed
run's failing tests, and `--junit <path>` writes the whole run as JUnit
XML for CI, a suite per run and a case per test (a test that didn't apply,
and a run this machine couldn't make, are `skipped` with the reason; a run
that never reached its tests is an `error`).

`--jobs N` runs up to N platforms at once (default 1). Native rows on
the same platform run in sequence. Web sizes can overlap with `--workers`.
Each platform
gets its own port and isolation key (`test-<platform>`), and its suites'
output goes to a log file the run names. Progress lines from a platform's
worker say which it is (`[test ios] …`), as they interleave. Builds and
emulators are heavy,
so raise it only on a machine with room.

`idealyst test --plan` prints the plan and exits, creating nothing. A run
where nothing could run fails; skips alongside runs that passed don't. The one-off
flags below (`--viewport`, `--device`, `--simulator`, `--emulator`,
`--mobile`, `--attach`) still work and replace the matrix for that run.
Tests see their class as `IDEALYST_TEST_CLASS`.

Tests target classes rather than devices: `#[idea_test(form = phone)]`
(breakpoint xs/sm; `tablet` is md, `desktop` lg/xl, from the app's own
breakpoint table) and `#[idea_test(input = touch)]` (a coarse primary
pointer; `pointer` is fine). The class is checked against what the app
reports when the test runs, so one test covers an iPhone, a Pixel and a
phone-sized browser. Where it doesn't match, the test is listed under that
run as `n/a` with the reason, never as a pass. `app.device_class()` reads
the class directly.

One run can cover several configurations, each a full pass of the suite
with its own line in the summary (any failure fails the run):

- `--viewport 390x844,1440x900`: web launches once and resizes the page
  over the DevTools protocol (`Emulation.setDeviceMetricsOverride`, so
  390 is 390 — headless Chrome's window can't go below 500 px); desktop
  apps relaunch per size via `IDEALYST_WINDOW_SIZE`.
- `--device iphone-14,pixel-7` / `--mobile` (web): device metrics, pixel
  ratio, touch emulation and user agent, on one DevTools session held for
  the whole run (an override ends when its session detaches). The page is
  reloaded for each size, so the app boots on the screen it is tested on.
- `--simulator "iPhone 15,iPad Air 11-inch (M2)"` (iOS) /
  `--emulator Pixel_8_API_35,emulator-5556` (Android): launch, run, stop,
  next.

Tests read `IDEALYST_TEST_VIEWPORT`, `IDEALYST_TEST_DEVICE` and
`IDEALYST_TEST_PORT`. `--env KEY=VALUE` reaches the app on every platform
(as `idealyst dev --app-env`), the dev session (a full-stack server), the
tests and the hooks; `--before` /
`--after` shell hooks run around the whole run (a failing `--before` stops
it; `--after` always runs). See the testing guide.

Without `--port`, the run picks each session's and worker's port below
the OS's ephemeral range (Linux `ip_local_port_range`, macOS
`net.inet.ip.portrange`; 49152 and up elsewhere), from a random place in
it, checked free, and never the same one twice in a run. The ports are
picked before the build and bound after it, and the run, its session and
its workers bind many listeners on port 0 in between: an ephemeral pick
could be handed to one of them (#3410). If another process still holds
the session's server port, the session exits naming it (`the server's port
… is already in use by pid … (…)`) and the run fails with that, instead of
waiting for a page that never comes.

The same suite passes unchanged on web, macOS, iOS (simulator), Android
(emulator) and Windows — `crates/dev/robot-e2e/examples/robot-e2e-demo`.

An app with an in-app self-test should stand it down when a driver owns
it: `idealyst::robot::is_test_driven()`. `idealyst test` sets
`IDEALYST_TEST_DRIVER`, which the tooling carries to every platform — a
child process inherits it; Android gets it through the manifest
(`io.idealyst.env`), iOS through `simctl`, a remote Windows app through its
launch environment, and a web page as a global the dev server injects.

### Watching a run: `--interactive`

`idealyst test --interactive` shows the run in a terminal panel: every test
in every column (a platform and size, one line of the summary) as a box, a
line per worker with the test it is on, and the build's stages while nothing
runs yet. It stays open when the run ends. `IDEALYST_TEST_UI=panel` asks for
it too, and `IDEALYST_TEST_UI=plain` turns the flag off. It needs stdin and
stdout to be terminals and `TERM` not to be `dumb`; otherwise the run prints
`[test] plain output: <why>` and goes on. `NO_COLOR`, set and not empty,
draws it without colour. It can't be combined with `--plan`, `--list-suites`
or `--parity`, which ignore the variable.

| Box | Means |
|---|---|
| `·` | waiting |
| spinner | running |
| `✓` | passed |
| `✗` | the test ran and failed |
| `!` | it never got a result (the app didn't come up, the suite died first) |
| `–` | skipped: the column can't run on this machine, or `#[ignore]` |
| `/` | not applicable to this device or platform |

| Key | Does |
|---|---|
| Arrows, Home, End | move the cursor |
| Enter | opens or closes the log of the test at the cursor |
| PageUp, PageDown | scroll the log if it is open, else the grid |
| `n`, `N` | next and previous failure |
| `s`, `S` / `p`, `P` / `t`, `T` | step through suites, platforms and states |
| `0` | clears the filters |
| `f` | follows the running test again |
| `l` | opens or closes the run's log: notes, cargo's and the hooks' output |
| `r` | once the run is over, reruns the failed tests the filters show |
| `q` | quits; while tests run it asks first |
| Esc | closes the log or cancels the question |
| Ctrl-C | quits at once |

`r` builds the suite and the app again and runs just those tests, so you can
fix one and press it. It runs `--before` and `--after` again. A column passes
when the latest result of each of its tests is a pass; the summary names the
tests that failed and then passed (`reran <name>: passed`), and the JUnit
file is written again after each rerun.

The panel draws on stdout, and the run's plain summary is printed once it
closes.

### Stopping a run

Ctrl-C, SIGTERM, or quitting the panel while tests run stops the run: cargo,
the `--before` hooks and the running tests are ended, the apps, browsers and
servers the run started are torn down, `--after` runs, and the exit code is
**130**. The summary and the JUnit file name each column it cut short
(`stopped before it finished`). A second Ctrl-C kills everything at once. On
Windows the tests in progress finish first.

### The test run's events

`idealyst test --events-file <path>` writes each step of the run to `<path>`
as one JSON object per line, in the envelope `idealyst dev --events-file`
uses (`v`, `seq`, `at_ms`, `type`). A step of the run has `"type": "test"`
and says which in `event`; the lines the run prints are `log` and `output`
objects in the same file. `--plan`, `--list-suites` and `--parity` write
nothing to it.

```json
{"v":1,"seq":88,"at_ms":102031,"type":"test","event":"case_finished","column":1,
 "case":"adds_an_item","worker":"web 1","outcome":"failed",
 "message":"expected 1 row (tests/robot.rs:41)","ms":4100}
```

A **column** is one run of the suite (a platform, class or device, and
size), one line of the summary. A **case** is one test in one column, named
by its full libtest name. A **worker** is a copy of the app under
`--workers` (`web 0`), else the platform's app (`ios`).

| `event` | Says |
|---|---|
| `run_started` | the round (1), `runner`, the app's name, how many workers run at once, every column (with `skip` for one this machine can't run), and `log_file` |
| `stage_started` / `stage_finished` | `build_tests`, `before`, `create_device`, `build_app`, `start_workers` or `after`, with the platform (`on`) and the stage's own `log` |
| `column_planned` | a column's tests: `id`, `name` (without the markers `#[idea_test]` adds), `groups` (its suites), and `skip` when it is ignored or doesn't apply there. Sent again if the app reports another platform than planned. Not sent when the tests couldn't be listed |
| `worker_changed` | a worker is `starting`, `preparing` for a column, `ready` or `stopped` |
| `case_started` / `case_finished` | a test started (with its `log`) and ended: `passed`, `failed` (with its first panic as `message`), `error` (it never got a result), `ignored` or `not_applicable` |
| `column_finished` | `passed`, `failed`, `error`, `skipped` or `stopped` |
| `run_finished` | after `--after`: the exit code, and `error` when no column ran |

The schema is part of `idealyst dev --events-schema`.

With `--events-file`, or under the panel, the run captures its children's
output. Cargo's and the
hooks' lines become `output` objects (`cargo`, `hook`; `app` for the
`--gpu` app, `device` for stopping a simulator or emulator), and the
terminal still shows them, on stderr. Cargo's compile errors are printed
too. Each test's output goes to a file of its own in a log folder,
`<temp dir>/idealyst-test-<pid>/` (readable by you alone), with every event
in its `run.log`. A passing run deletes the folder; a failed one keeps it
and prints `[test] logs: <folder>` last. A suite's stderr reaches the
terminal on stdout, since the two are read as one stream.

Without `--events-file` or the panel nothing is captured: every child writes
to the terminal itself.

### MCP server

Every verb is reachable: dedicated tools for the element verbs (`find_element`, `click`,
`find_element` with `mode: "all"` / `"count"`, `inspect_element` (state / frame / absolute_frame / children / parent / native), `pointer_native` (tap / drag / hover / press / release / context_click), `set_scroll`, …), `list_navigators` / `get_navigator_state` /
`navigate`, `list_watched_signals` / `read_signal` / `write_signal`,
`list_component_instances` / `get_component_instance` / `invoke_method`
(`list(kind: "component")` is the *catalog*), `open_link`, `list_functions` /
`call_function` (which polls an async function to completion), and
`call_verb` for any verb without
its own tool (`get_device_frame`, `get_signal_history`, an SDK's custom verb).
