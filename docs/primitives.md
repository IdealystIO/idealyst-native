# Primitives

Primitives are the framework's **structural vocabulary**. They are the
smallest set of "things the renderer knows about" — every backend
implements them, every component composes them, every higher-level
widget is built out of them.

Application authors don't usually build their own primitives. They
build *components* out of primitives — that's the [`ui-layer.md`](./ui-layer.md)
story. Primitives are the bottom of the stack the framework gives
you. Everything you'd recognize as a UI library — buttons, cards,
modals, tabs, forms, design-system kits — is **your** code,
composed of primitives.

This doc explains what a primitive *is*, what the existing primitives
provide, and how each one's contract is shaped so you can pick the
right one when building.

---

## What is a primitive?

Concretely, a primitive is a **payload type plus a registered mount
handler**. The payload is a plain struct in
`crates/runtime/vocabulary/src/prims/` (`ViewPrim`, `TextPrim`,
`TogglePrim`, …); the handler lives in
`crates/runtime/vocabulary/src/handlers/` and is installed on a
backend's `runtime_scene::Registry` by
`runtime_vocabulary::handlers::register_builtins`. Three views on what
that means:

**Data view.** A `runtime_scene::Element` is an inert tree node. Its
`Item` variant carries a type-erased payload plus children — a
description of "a button with this label, this click handler, this
style," not the button itself. The scene never interprets the payload;
`realize` looks up the handler by the payload's `TypeId` and hands it
the mount context (`crates/runtime/scene/src/realize.rs`).

**Contract view.** A primitive is a contract between its handler and
every backend, expressed as the `runtime_vocabulary::caps` traits the
handler bounds on. `mount_toggle` needs `ToggleOps`; `mount_view` needs
`ViewOps + InputOps + StyleServices + SafeAreaOps + IntrospectionOps`.
Adding a primitive means adding those capability methods, which every
backend either implements or inherits as a documented default
(placeholder, or degradation to a container). See
[`backend.md`](./backend.md).

**Composition view.** A primitive is what composes into other
primitives. Every `Element` can sit in another item's children, be
returned from a `#[component]`, or be the body of a reactive `if` /
`match` arm. The set of primitives defines the set of composable
building blocks.

The framework deliberately keeps this set small. Each primitive is
expensive: every backend pays implementation cost, the capability
surface gets wider, another handler ships in every bundle. So the bar
for adding one is high: a primitive earns its place only when it
**can't reasonably be composed** from existing ones — i.e., it needs
platform behavior that doesn't decompose into smaller primitives.

**Third-party primitives use the identical contract.** A payload type
declared outside the framework, with a handler registered at the boot
seam, is indistinguishable to the scene from a first-party one — which
is why there is no separate "External" concept any more. See
[`external-export.md`](./external-export.md) and
[`migrating-to-runtime-v2.md` § External SDKs](./migrating-to-runtime-v2.md#external-sdks-the-third-party-primitive-layer).

## Element vs. component

This is the most important distinction in the framework.

| | **Primitive** | **Component** |
| --- | --- | --- |
| Defined in | `runtime-vocabulary` (or an SDK) | Your code |
| Backend capability impls required | Yes | No |
| Cross-platform implementation | One handler + per-backend caps | Shared (compiles for every target) |
| Set is | Small, stable, fixed | Unbounded |
| Lives in | a payload struct + a `Registry` handler | `#[component] fn` |
| Spelled in `ui!` | snake_case (`view`, `text_input`) | PascalCase (`Card`, `LoginForm`) |
| Examples | `view`, `button`, `text_input`, `flat_list` | `Card`, `Modal`, `Tabs`, `LoginForm` |

A **component** is composed Rust — a function that returns a
`Element`, with reactivity and refs wired by `#[component]`. Components
are how you build a design system. You can have thousands.

A **primitive** is the platform-bound substrate components are built
on. The set the framework ships is intentionally narrow — these are the
snake_case tags `ui!` / `jsx!` recognize
(`crates/runtime/macros-parse/src/primitives.rs::canonical_primitive`):

- **Layout / content**: `view`, `keyboard_avoiding_view`, `text`, `scroll_view`
- **Controls**: `button`, `text_input`, `text_area`, `toggle`, `slider`
- **Media**: `image`, `icon`, `link`
- **Feedback**: `activity_indicator`
- **Lists**: `flat_list` (the typed face of the virtualizer)
- **GPU**: `graphics`
- **Layering**: `overlay`, `anchored_overlay`, `presence`
- **Structural conditional**: `when` (and `switch`, reached through
  reactive `match`)

That's it — under twenty tags, all installed by one
`register_builtins` call. Everything else in any app you build — including
everything that has a "look" — is *your* component code, or an SDK
shipping its own payload + handler (`video`, `WebView`, `maps`,
`canvas`, `markdown`, `table`, `codeblock`, `svg`).

**PascalCase is never a primitive.** A PascalCase tag in `ui!` always
routes to `#[component]` dispatch, which is what frees a component
library to define its own `Image` / `Link` / `Toggle` without the
same-named primitive shadowing it.

This is the framework's leverage. The set of primitives is the
cross-platform contract. The set of components is your design.
The two don't fight.

---

## The shape of every primitive

Every primitive payload has the same structural pieces
(`crates/runtime/vocabulary/src/prims/`):

```rust
pub struct ButtonPrim {
    pub label:         Value<String>,            // —┐ primitive-specific data
    pub on_press:      Action,                   // —┤
    pub leading_icon:  Option<Value<IconData>>,  // —┤
    pub trailing_icon: Option<Value<IconData>>,  // —┤
    pub disabled:      Option<Value<bool>>,      // —┘

    pub style:    Option<StyleProp>,             // — universal: any primitive can be styled
    pub a11y:     A11yProp,                      // — universal: accessibility metadata
    pub test_id:  Option<&'static str>,          // — universal: robot/test identity
    pub ref_fill: Option<Box<dyn FnOnce(ButtonHandle)>>,  // — universal: imperative handle
}
```

Four slots are universal:

- **Primitive-specific data**: the props that define what this
  primitive *is*, each wrapped in `Value<T>` (see below).
- **`style: Option<StyleProp>`**: an optional stylesheet application.
  Styling is *orthogonal to structure* — every visible primitive accepts
  a style without each primitive knowing about styling.
- **`a11y` + `test_id`**: accessibility props and the robot-registry
  identity, uniform across primitives.
- **`ref_fill`**: an optional handle sink. Set by `.bind(r)` on the
  builder; the handler calls it with the minted handle at mount so the
  parent can drive the primitive imperatively.

Reactive props are `Value<T>`, a two-arm enum:
`Value::Const(T)` for a statically known value and
`Value::Dyn(Box<dyn Fn() -> T>)` for a reactive one
(`crates/runtime/world/src/lib.rs`). A `Const` prop is applied once and
creates **no reactive machinery at all**; a `Dyn` prop gets a binding
effect whose body calls the matching capability method, so signals read
inside subscribe naturally. The widget exists once and is mutated in
place through e.g. `ButtonOps::update_button_label` — no diff, no
re-render. (See [`reactivity.md`](./reactivity.md) for the model.)

### Live and set-once props

A value prop takes `impl IntoValue<T>`: a plain value, a signal or a
closure. A plain value binds nothing. A signal or closure updates the
mounted widget in place:

```rust
ui! {
    slider(value = volume, on_change = set_volume, max = move || limit.get())
    scroll_view(safe_area = move || sides.get(), bounces = false) { … }
    link(route = home, target = move || link_target.get()) { … }
}
```

That includes the accessibility setters (`a11y_label`, `a11y_hidden`,
`live_region`, …). A few props are **set once at mount**, because the
platform widget is built around them. A signal passed to one of these
does not compile:

| Primitive | Set once at mount |
|---|---|
| every primitive | `test_id` |
| `view` | `anchor`, `container` |
| `icon` | `draw_in`, `animate` |
| `image` | `loading`, `fetch_priority` |
| `text_input` | `autofocus` |
| `text_area` | `autofocus`, `code_mode` |
| `scroll_view` | `horizontal`, `axis` |
| `flat_list` | `axis`, `anchor` |
| `overlay` | `layer` |
| `anchored_overlay` | `target`, `layer` |

The list is `mcp_catalog::SET_ONCE_PROPS`, and the design manifest marks
the same rows `set_once`. To change one, rebuild the primitive under an
`if` or `match`.

Updating in place is implemented on web, SSR, the runtime-server wire,
Android, iOS, macOS, Linux, Windows and the GPU backend.

Where a native backend has nothing to show a value with, a change to it
does what mounting with it does:

| Live value | Backends | What happens |
|---|---|---|
| button icons | Windows | no icons are drawn |
| link `target` | Android, iOS, macOS, Linux, Windows, GPU | there is no new tab |
| keyboard-avoiding `behavior` / `animated` | macOS, Linux, Windows | there is no soft keyboard |
| virtualizer `lanes`, cross spacing | Linux, Windows | rows are laid out in one lane |
| virtualizer `overscan` | iOS, macOS | the list view prefetches on its own |
| slider `step` | iOS, macOS | dragging is continuous |
| `selectable` | macOS, Windows | text has no selection |
| `selectable` | Android, iOS, over the runtime-server wire | text mounted as not selectable stays so; a warning is logged |
| `text_area` `placeholder` | Windows | a multiline `EDIT` draws none |
| `text_area` `wrap` | Windows | set at creation; rows are live |
| portal `trap_focus` | macOS, Windows, GPU | focus trapping is not modelled |
| the accessibility setters | Windows | screen readers see nothing |
| `presence` `enter` / `exit` | Linux, Windows | transitions snap |
| `safe_area` | macOS, Linux, Windows | the window has no safe area |

A live `icon` `data` swaps the glyph on the mounted view, keeping its
colour, size and stroke progress, including between an outlined and a
filled glyph.

### The builders — the author-facing façade

The author doesn't construct payloads directly. Each primitive has a
constructor returning a small builder that exposes a fluent surface
(`crates/runtime/vocabulary/src/glue.rs`, `GlueView` / `GlueText` /
`GlueButton` / …):

```rust
pub fn button(label: impl TextContent, on_click: impl IntoAction) -> GlueButton { … }

button("Save", || save())
    .with_style(primary_button_style())
    .bind(save_button)
    .disabled(move || saving.get())
```

Each builder method fills one of the payload's optional slots and
returns `Self`. `ui!` / `jsx!` emit exactly these calls on the builder
the constructor returned, so the macro form and the fn-call form produce
identical payloads. Every builder also carries the universal setters —
`with_style`, `test_id`, `accessibility`, `a11y_label`, `a11y_role`,
`a11y_hidden`, `live_region`, … — generated once by a shared macro
(`glue_wrapper_common!`).

### Handles and `Ops`

Each primitive that supports imperative actions ships a
**handle type** plus an **ops trait**:

```rust
pub struct TextInputHandle    { node: Rc<dyn Any>, ops: &'static dyn TextInputOps }
pub trait  TextInputOps       { fn focus(&self, node: &dyn Any); … }
pub struct ScrollViewHandle   { node: Rc<dyn Any>, ops: &'static dyn ScrollViewOps }
pub trait  ScrollViewOps      { fn scroll_to(&self, node: &dyn Any, x: f32, y: f32); … }
```

The handle holds a type-erased `Rc<dyn Any>` (the backend's node)
plus a static reference to the backend's `Ops` impl. When the user
calls `handle.focus()`, the handle invokes
`ops.focus(&*self.node)`; the ops impl downcasts the `dyn Any` back
to the concrete backend node type and runs the platform call.

This is the seam that keeps imperative APIs **platform-portable** but
**type-erased at the call site**:

- The author calls `handle.focus()` — one method, one type, works
  across every backend.
- Backends that don't implement an imperative API leave the trait
  default (a no-op handle backed by `Rc::new(())`); the call
  silently does nothing on that platform.

You'd reach into this layer if you were building a primitive that
needs imperative platform actions exposed to authors (think:
`scroll_to`, `play`, `focus`). For most components you compose,
you only **use** existing handles.

---

## The primitives, individually

This section is a guided tour: what each primitive is, why it
exists, what its contract is. Read in the order presented — they
build on each other conceptually.

### `View` — the structural container

```rust
pub fn view(children: Vec<Element>) -> GlueView
```

The framework's default container. Holds an ordered list of children;
the backend decides what "container" means natively (a `<div>` on
web, a `LinearLayout` on Android, a `UIView` on iOS).

**Style controls layout.** The framework's flex-like style vocabulary
(`flex_direction`, `justify_content`, `align_items`, `padding`,
`margin`, `width`, `height`) is the universal way to control how a
View arranges its children. A View is a flex container on every
backend, default direction `Column` (stack top-to-bottom), matching
React Native; on web too, so a child's `flex_grow` or percentage
height fills an unstyled View there exactly as it does on native.
`pressable`, `scroll_view` and `link` share the same default.

A `View` has no native behavior beyond "be a container." It exists
to be the thing components hang structure off of — every layout
component you write is going to compose `View`s.

**Keyboard focus — `on_focus`.** `view(on_focus = |focused: bool| …)`
fires `true` when keyboard focus lands on the view or anything inside
it and `false` when it leaves that subtree. It is focus-*within*: the
view never becomes a tab stop itself; it hears the focusable children it
wraps (a `HoverCard` opens when the button it wraps takes focus). Only
keyboard focus counts — Tab, arrow / D-pad navigation, programmatic
focus: the focus a ring shows, the same `:focus-visible` rule the
`state focused` style uses. A click that focuses a button does not fire
it; a text field fires on any focus. Every call is a transition (the
framework drops repeats). `pressable` takes the same `on_focus`.

What can take keyboard focus is the platform's, and `on_focus` reports
what the platform has:

| Backend | Mechanism | Focus targets |
|---|---|---|
| Web | `focusin` / `focusout` + `:focus-visible` | pressables, buttons, links, inputs |
| macOS | first-responder changes, walked up the superview chain | pressables / links (Tab with Full Keyboard Access), text inputs |
| Linux | the window's `focus-widget` / `focus-visible` | native buttons, toggles, sliders, text inputs (a `pressable` is not a focus target) |
| Windows | the text fields' `EN_SETFOCUS` / `EN_KILLFOCUS` | text inputs (painted pressables take no focus) |
| iOS | `UITextField` / `UITextView` begin / end editing | text inputs (hardware keyboard Tab moves among them) |
| Android | the window's global focus listener; touch mode gates it | text inputs; pressables under keyboard / D-pad focus |
| GPU, terminal, SSR | — | never fires |

A touch-only phone with no keyboard has no keyboard focus beyond the
text field being typed into.

**A view that takes focus, keys and text — `focusable`.** A terminal, a
canvas editor or a game board needs every key while it has focus, and
`on_key` hears keys wherever focus is. `focusable = true` makes the view
itself a tab stop that a press focuses; then:

```rust
ui! {
    view(
        style = TermBox(),
        focusable = true,                      // Value<bool>: turn it off live
        on_key_down = on_key,                  // Fn(&KeyEvent) -> KeyOutcome
        on_key_up = on_key_up,                 // Fn(&KeyEvent) -> KeyOutcome
        on_text = on_text,                     // Fn(&TextEvent)
        on_focus_change = move |f| focused.set(f),
        bind = term_ref,                       // term_ref.with(|h| h.focus())
    ) { … }
}
```

- `on_key_down` / `on_key_up` get the same `KeyEvent` a text field's
  `on_key_down` gets, with selection offsets of `0`. A key reaches the
  view's handler first, then the app's `on_key` listeners (which still
  hear a key the view prevented), then, if nothing prevented it, the
  platform default: Escape closes the topmost overlay, Tab moves focus,
  and a character becomes `on_text`. `PreventDefault` stops all three,
  so vi in a terminal inside a modal keeps the modal open.
- `on_text` gets a `TextEvent { text, source }`, `source` being `Typed`,
  `Ime` (an input method's commit), `Paste` or `Dictation`. Setting it
  makes the view a text client: a phone raises its soft keyboard when the
  view takes focus, and `text_entry_focused()` is `true` while it has it,
  so bare-key app shortcuts stand down. A view with keys but no `on_text`
  doesn't count as typing (a game board's `T` shortcut keeps working).
  The view keeps no text; each event is only the new text. An input
  method's composition is not drawn inline; its result arrives as one
  `Ime` event.
- `on_focus_change(bool)` is the view's *own* focus, by any means (a
  press, Tab, `ViewHandle::focus`). `on_focus` stays focus-within and
  keyboard-only.
- `ViewHandle::focus()` / `blur()` move focus from code, attach-safe like
  `TextInputHandle::focus` (a focus before attach waits for it).

Without `focusable` none of the four fire. The Robot drives such a view
like a field: `click` and `focus` focus it, `key` runs its handlers, and
`type_text` delivers one `Typed` text event.

| Backend | Focus and keys | Text |
|---|---|---|
| Vocabulary, Robot, remote components | handlers, ordering, `text_entry_focused`, robot dispatch | `on_text` through the robot and across the remote codec |
| Web | the `<div>` is the tab stop (`tabindex="0"`) with `keydown` / `keyup` listeners; `PreventDefault` calls `preventDefault()` (Tab stays, Space and the arrows don't scroll) | the view holds one hidden `<textarea>` as its last child, and that is what takes focus: typing, an input method's commit (`compositionend`) and a paste become `TextEvent`s and the textarea is emptied after each; Enter is a key, never text |
| macOS | the view accepts first responder and is a tab stop (not gated on Full Keyboard Access); a press on or inside it makes it first responder; its handlers run in the backend's one key monitor before the app's `on_key` listeners | an `NSTextInputClient`: an unprevented key goes through `interpretKeyEvents:`, so a character arrives as `Typed` and an input method's commit as `Ime` (the composition is held, not drawn); the Edit menu's Paste (⌘V) reads the pasteboard as `Paste`. Without `on_text` the view has no input context |
| runtime-server | the app's handlers run in the sidecar and the client's backend installs the view: its key handler sends each key and, since the app's answer can't come back in time, prevents every key's default except Tab, Ctrl/Meta chords and a key inside a composition; `ViewHandle::focus` / `blur` cross the wire | the client's text reaches `on_text`; a character the app's `on_key_down` didn't prevent is typed into `on_text` on the app side |
| iOS | the view can become first responder, and a touch on or bubbling up to it makes it one (a tap on blank space elsewhere takes focus away, one on or in the view does not); while it is, its `pressesBegan:` / `pressesEnded:` run its handlers, then the app's `on_key` listeners, then Escape's dismissal; a prevented press never reaches UIKit | with `on_text` the view answers `UIKeyInput` (only then, so a pressable or keys-only view never raises a keyboard): the soft keyboard and unprevented hardware keys arrive through `insertText:` as `Typed`, the soft keyboard's return and delete arrive as `Enter` / `Backspace` key downs (`KeySource::SoftKeyboard`), and the edit menu's Paste as `Paste`. Plain `UIKeyInput` has no marked text, so an input method commits straight through `insertText:` |
| GPU engine (winit desktop hosts, iOS and Android GPU shells) | the view takes the engine's focus slot, the one its text fields use: a press focuses it, it is a Tab stop, its handlers run before the app's keys | an unprevented key's text is `Typed`, an input method's commit `Ime` (its composition is not drawn), the platform's paste shortcut `Paste`; a view with `on_text` turns the window's input method on and raises a phone's keyboard, a keys-only view doesn't |
| GPU web canvas host | the canvas takes DOM focus on a press and sends `keydown` / `keyup` to the engine (their defaults prevented, so the page doesn't scroll) | a hidden `<textarea>` beside the canvas holds focus while the engine wants text: an input method's composition and commit, a paste (`paste` event) and a phone keyboard's text reach the focused field or view |
| Android | the view is focusable in touch mode: a press on or inside it focuses it, and Tab reaches it; while it holds focus each key down and release runs its handlers, then the app's `on_key` listeners; a prevented key is swallowed, its release too (so a modal never closes on half an Escape), and an unprevented Escape reaches the modal. Back stays the system's | with `on_text` the view is a text editor to the input method, `TYPE_NULL` (no prediction): taking focus raises the soft keyboard; an unprevented key with a character arrives as `Typed` (after a dead key, the accented letter as `Ime`); the input method's commit is `Typed`, or `Ime` when it ends a composition (held, not drawn); its return and delete arrive as `Enter` / `Backspace` keys; Ctrl+V and the input method's Paste read the clipboard as `Paste`. A keys-only view raises no keyboard |
| Terminal | the view shares the text inputs' focus slot: a click on it, or on anything inside it that isn't a text input, focuses it (a button inside it fires and the view keeps focus); `ViewHandle::focus` / `blur` move focus; its handlers run before the app's `on_key` listeners. There is no Tab traversal on this backend | an unprevented key that types one character, with no Ctrl or Meta, is `Typed`; the host turns on bracketed paste, so a paste arrives whole as `Paste` (and a focused text input inserts it on one line). A terminal has no input method of its own to route: composed text reaches the app as typed characters |
| Linux (GTK) | the widget is focusable (a Tab stop), and a primary press on or inside it grabs focus; while it is the focus widget the window's app-level key controller steps aside and the view's capture-phase controller runs its handlers, then the app's `on_key` listeners; a prevented key stops there (no Escape for an overlay, no Tab move) | with `on_text` the view owns a `GtkIMMulticontext`: an unprevented key goes through `filter_keypress`, so a character arrives as `Typed` and a dead key's letter or an input method's commit as `Ime` (the preedit is held, not drawn); a line break is a key; Ctrl+V, Ctrl+Shift+V and Shift+Insert read the clipboard as `Paste` |
| Windows | views have no HWNDs, so the backend holds the focus: a primary press on or inside the view focuses it (and takes focus back from a field), a field taking focus blurs it; while it is focused the host's message pump runs its handlers, then the app's `on_key` listeners, and a prevented key is never translated or dispatched (no Escape dismissal); the backend has no Tab traversal for any control, so the view is no Tab stop | an unprevented key's `WM_CHAR` is `Typed` (surrogate pairs joined, control characters stay keys), the character a dead key completes is `Ime`, an input method's result string (`WM_IME_COMPOSITION`, `GCS_RESULTSTR`) is one `Ime` event; Ctrl+V and Shift+Insert read the clipboard as `Paste` |

**A view that stands in for a control — `keeps_keyboard`.** On iOS and
Android a tap on blank space puts the soft keyboard away, and a view that
only handles touches (`on_touch`) counts as blank. `view(keeps_keyboard =
true)` makes a tap on it, or on anything in it, leave the keyboard up, as a
tap on a button does. Web and desktop ignore it. `pressable` needs no mark.
See [`keyboard.md`](keyboard.md#when-a-tap-dismisses-it).

**A section a URL can scroll to — `anchor`.** `view(anchor = "team")`
names the view, and `scroll_margin_top = px` leaves a gap above it when a
`#team` URL scrolls to it. SSR and web write it as `id="team"`. See
[In-page anchors](#in-page-anchors--viewanchor-and-fragment-links).

### `keyboard_avoiding_view` — a view that stays clear of the soft keyboard

```rust
pub fn keyboard_avoiding_view(children: Vec<Element>) -> GlueKeyboardAvoidingView
```

A `view` whose content the backend keeps clear of the on-screen
keyboard, moving in step with the platform's own keyboard animation.
`behavior` is `Padding` (default: the content area ends at the
keyboard's top) or `Translate` (lift, no relayout). `animated = false`
jumps instead of animating. It is a primitive rather than a component
because the motion has to come from inside each platform's keyboard
animation (UIKit's animation block, Android's IME insets animation),
which only the backend can reach. Nothing avoids the keyboard unless
wrapped: wrap the app root, and each portal's content. Full reference:
[`keyboard.md`](keyboard.md).

### `Text` — the content leaf

```rust
pub fn text(content: impl TextContent) -> GlueText
```

A leaf of text content. `source` can be:

- A `String` / `&str` — static content.
- A closure `Fn() -> String` — reactive content. Signals read inside
  the closure subscribe naturally.

A `Value::Dyn` source gets a binding effect that calls
`TextOps::update_text` on change. The native widget exists once, its
text is mutated in place.

Text wrapping, font, color, alignment are style concerns —
controlled via the optional `style` slot, not separate props.

#### Styled runs — inline-styled ranges in one paragraph

```rust
pub fn styled_text(runs: impl IntoTextRuns) -> GlueText   // StyledText = GlueText
```

A text node whose content is a list of `TextRun`s, each optionally
carrying a `TextRunStyle` delta (font family / weight / style / size,
foreground, background, underline, strikethrough). This is how mixed-style text that
must wrap as ONE paragraph is expressed — inline code chips in prose
being the canonical case:

```rust
styled_text(vec![
    TextRun::plain("the "),
    TextRun::styled("ui!", TextRunStyle {
        font_family: Some(FontFamily::System("ui-monospace, monospace".into())),
        background: Some(Tokenized::token("color-surface-alt", Color("#eee".into()))),
        ..Default::default()
    }),
    TextRun::plain(" macro"),
])
.with_style(paragraph_style)
```

The node's own style is the paragraph style; run deltas layer over
it. Each backend realizes the runs through its platform's own
attributed-text mechanism (`TextOps::create_styled_text`): nested
`<span>`s on web/SSR, `NSAttributedString` on iOS/macOS,
`SpannableString` on Android, rich spans of the GPU text layer
(`render-text`) on the GPU renderer. Inline wrapping happens INSIDE the platform text engine —
the framework's layout tree has no inline formatting context, which
is exactly why runs live inside one text node instead of being
sibling nodes. Backends without a styled realization fall back to
the concatenated plain text (same words, no styling).

In `ui!` (and `jsx!`) the same node is the `text` tag's `runs` prop,
which lowers to `styled_text(v)` with the tag's other setters
(`selectable`, `on_link`, `style`, the accessibility props):

```rust
ui! {
    text(runs = runs, selectable = true, style = paragraph_style)
}
```

The runs are the whole text, so `runs` with `content` or with a
`{ … }` body is a compile error that says so.

`IntoTextRuns` accepts a `Vec<TextRun>` (static) or a
`Fn() -> Vec<TextRun>` closure (reactive; also `text().runs(...)`).
A reactive list builds once at its initial value, then each change
calls `TextOps::update_styled_text` on the same node — the native
widget is never recreated, and backends mark the label's layout node
dirty so the new runs re-measure:

```rust
styled_text(move || vec![
    TextRun::styled(name.get(), bold),
    TextRun::plain(" #1234"),
])
```

Run colors/sizes are `Tokenized`, so chips track theme swaps: web
emits them as `var(--token)` (CSS cascade); every styled-text node
also registers in the theme cohort, and native backends re-realize
its CURRENT runs on a swap. A `TextRunStyle` deliberately has no
padding/radius (per-range box-decoration can't be expressed uniformly
across attributed-text engines).

**Underlines.** `RunUnderline` carries a line style (`Solid` /
`Dotted` / `Dashed`) and an optional colour of its own, so a
diagnostic's red mark can sit under otherwise normally-coloured text.
Both types sit next to `TextRunStyle` at the root of `idealyst` (and
`runtime_core`) and in its `styled_text` module, so an app needs no
other crate to underline a link run:

```rust
use idealyst::{Color, RunUnderline, TextRun, TextRunStyle, Tokenized, UnderlineStyle};

TextRun::styled("x", TextRunStyle {
    color: Some(Tokenized::Literal(Color("#00f".into()))),
    underline: Some(RunUnderline {
        style: UnderlineStyle::Dotted,
        color: Some(Tokenized::Literal(Color("#c00".into()))),
    }),
    ..Default::default()
})
```

`color: None` follows the run's own text colour. Each backend draws it
with the mechanism it has: `text-decoration-*` longhands on web/SSR,
the `NSUnderlineStylePattern*` bits plus `NSUnderlineColor` on Apple,
`RustUnderlineSpan` on Android (`Spannable` has no patterned or
independently-coloured underline, so the framework draws that one
itself), and tiled rects off the shaped glyph geometry on the GPU
renderer. Wavy is deliberately absent — Apple's public underline enum
has no wavy pattern, and a style that silently flattens to a straight
line on one platform is the divergence [AGENTS.md](../AGENTS.md) §7 rules out.

**Links.** A run can be a link: `TextRun::new("docs").with_link(url)`.
Each host renders it as a real link — an `<a href target=_blank
rel=noopener>` on web and SSR (middle-click, "copy link address" and Tab
focus are the browser's own; a `mailto:` / `tel:` / `sms:` run gets no
`target`), a pressable range with the pointing-hand
cursor and the accessible link role on macOS, iOS, Android, GTK and the
GPU host. The look is the run's `style` alone: a link with no style
looks like the words around it, so give it a colour and an underline.

Activating a link (a click or tap, Enter on a focused link, the screen
reader's activate) opens its target with the platform default
(`open_url`: a new tab on web, the system's URL handler elsewhere). To
handle links yourself, give the text an `on_link` handler; return
`LinkAction::Handled` to stop there or `LinkAction::Open` to let the
default run:

```rust
styled_text(vec![
    TextRun::plain("open "),
    TextRun::styled("session 7", link_style).with_link("app://session/7"),
])
.on_link(handle(move |target: String| {
    if let Some(id) = target.strip_prefix("app://session/") {
        open_session(id);
        LinkAction::Handled
    } else {
        LinkAction::Open
    }
}))
```

The default opens only an `http(s)`, `mailto:`, `tel:`, `sms:` or relative
target (`link_opens_by_default`). A run's target is often text from people
or a model, such as a chat message or markdown, and any other scheme can run
something: `javascript:` in the page, a `file:` or `C:\` program, an OS
handler like `ms-msdt:`. Such a target opens nothing, with a warning. On web
and SSR its `<a>` has no `href`, so the browser can't follow it either; the
target is kept in `data-ilink`, and the link still takes focus. `on_link`
still receives every target. To open a scheme of your own, call `open_url`
yourself and return `Handled`. A relative target is resolved against the
page on web; native platforms have no page, so the URL opener refuses a URL
without a scheme rather than hand it to the system as a file path.

On web only a plain primary click goes to the handler; a modified or
middle click is left to the browser. In a `selectable` text a tap (or
click) on a link opens it and a long press still selects, on every host. A host without styled text
(Windows) renders a link as its plain words, and it can't be opened.

Selecting `selectable` text takes focus from a focused field, as on the web,
so the copy shortcut acts on the selection. The field's `on_blur` runs. On
the GPU hosts a field whose `on_blur` keeps focus, or a press inside a
`preserves_focus` region, leaves the field focused; the copy shortcut and the
touch edit menu still act on the newer text selection until something is
typed, selected or focused in a field.

For an EDITABLE surface with the same per-range styling, see
`codeblock::code_editor` — a scene-registry primitive built on this
one.

### `Button` — interactive trigger

```rust
pub fn button(label: impl TextContent, on_click: impl IntoAction) -> GlueButton
```

A pressable widget with a label and a callback. Label is a
`TextSource` (static or reactive); the callback is `Fn() + 'static`.

The button carries a **`disabled` slot** because being inert is
fundamentally different from being styled "looks disabled": the
backend marks the native widget as non-interactive (`disabled`
attr on web, `setEnabled:NO` on macOS, `setEnabled(false)` on
Android, `set_sensitive(false)` on GTK, `EnableWindow(FALSE)` on
Windows; the GPU, terminal and CPU backends refuse it in their own
hit-testing). A disabled button takes no click and no keyboard focus.
`button` has no separate press block — this native state is what stops
the click — so a backend that skips it leaves the button live. Wired via
`.disabled(move || some_signal.get())` — the closure is reactive.
The disabled flag also flips the `DISABLED` style state bit so any
`state disabled { … }` overlay applies.

The reason `Button` is a primitive rather than "a View with a
click handler" is platform native behavior: accessibility
affordances, keyboard activation, focus rings, haptic feedback,
hit-target sizing. Each backend gets to use its native button
widget, which gives all of that for free. Building it from a View
+ event handler would mean re-implementing native behavior, badly.

A button's own style `color` and typography (`font_size` and the rest) reach
its label and both icons on web, macOS, Linux, iOS, Android and the GPU
backend; a style without them keeps the platform's colour and font. Windows
applies neither.

### `pressable` — a tappable container

```rust
ui! {
    pressable(on_click = move || open.set(true), a11y_role = Role::MenuItem) {
        icon(data = lucide::settings)
        text { "Settings" }
    }
}
// builder: pub fn pressable(children: Vec<Element>, on_click: impl Fn()) -> GluePressable
```

A container with a press callback and no chrome of its own: everything
visual comes from its style and children, so it is the shape for a menu
row, an image tile or an icon button (`button` takes only a label).
`on_click` takes the same shapes as on `button` (a closure, or
`method(sig) => out`). It takes `disabled`, `activation`
(`PressActivation::Down` fires on the press, what a menu button wants),
`a11y_state`, `preserves_focus`, `bind`, the common style and
accessibility props, `on_hover` (pointer enter/leave, as on a `view`),
so a hoverable row is one pressable rather than a pressable wrapped in a
listening view, and `on_focus` (keyboard focus, as on a `view` — see
above). The lowercase tag is the primitive; a PascalCase `Pressable` is
whatever component is in scope.

**One press, innermost target.** A press inside a press (a button in a
clickable row, a pressable in a pressable card) fires only the innermost
target on every backend. Native toolkits deliver a tap to the innermost
view; on web, where `click` bubbles, the innermost pressable, button or
link claims the click and enclosing pressables skip it. The click still
reaches document-level listeners (outside-click dismissal). An `on_touch`
view inside a pressable that claims its gesture (`TouchResponse::CLAIMED`,
a drag handle) also keeps the press on web: the release does not press the
pressable around it.

A press that lands past a control's box but inside its tap area
(`hit_slop_*`, `min_hit_size`; see [styling](styling.md)) goes to that control
on web as if it had landed on the box, and still fires once. The browser sends
that press to the element under the finger, so the web backend stops the
original `pointerdown`, `mousedown` and `click` and sends the control a copy of
each. A release outside the tap area presses nothing, and a press the browser
turns into a scroll fires no click. A control that is disabled stays inert, and
a link keeps its modifier-key and `target` behaviour, because the copy carries
the original's modifiers.

### `TextInput` — controlled text input

```rust
pub fn text_input(
    value: impl IntoValue<String>,
    on_change: impl Fn(String) + 'static,
) -> GlueTextInput
```

A controlled single-line text field. **Controlled** means: the
`Signal<String>` is the source of truth. The framework subscribes
to it and writes its value to the native widget; the native widget
fires `on_change` for every input event with the new text. The
canonical pattern:

```rust
let name = signal(String::new());
ui! {
    text_input(value = name, on_change = move |s| name.set(s))
}
```

Cyclic but stable — backends are required to no-op when set to
their current value, so the round-trip terminates.

`text_area` is the multi-line sibling with the same controlled model
and constructor shape. It adds `min_rows` / `max_rows` (it grows with
its content between them, then scrolls), `wrap` (`false` keeps long
lines unwrapped and scrolling: the code-editor shape) and
`on_selection_change`, and has no `on_blur`:

```rust
ui! {
    text_area(value = notes, on_change = move |s| notes.set(s), placeholder = "Notes", min_rows = 3, max_rows = 8)
}
```

**The soft keyboard covers a field unless something avoids it.** The app
viewport never shrinks for the keyboard on any backend; only a
[`keyboard_avoiding_view`](#keyboard_avoiding_view--a-view-that-stays-clear-of-the-soft-keyboard)
moves out of its way. Wrap the app root once,
`ui! { keyboard_avoiding_view(style = Screen()) { App() } }`, and the
content of any portal that holds text fields. See
[`keyboard.md`](keyboard.md).

Imperative handle: `focus()`, `blur()`, `select_all()`,
`insert_text()`.

**`focus()` works before the field is on screen.** Realize builds a
subtree before it inserts it, and a modal's content lands in a portal
later still, so a `focus()` from `on_handle` right after mount often
reaches a field with no window or document yet. Every backend handles
that the same way: if the field can take focus now it does; otherwise
the backend remembers the request and focuses the field when it is
attached (the DOM insert on web, `viewDidMoveToWindow` on macOS,
`didMoveToWindow` on iOS, `onViewAttachedToWindow` on Android, `map`
on GTK, the insert on Win32, the next microtask on the terminal, and on the GPU engine
the insert or mount that puts the field in the mounted tree). A
`blur()` before then cancels it, and only the latest request is kept:
a later `focus()` on another field wins. No timer is needed.

**`autofocus = true`** focuses the field once, right after it mounts
(HTML's `autofocus`). It is a plain `bool`, read at mount only.
When several autofocus fields mount together the last one mounted
wins. It goes through the same attach-safe `focus()`, so it works
for a field inside a `Modal`:

```rust
ui! {
    text_input(value = query, on_change = move |s| query.set(s), autofocus = true)
}
```

`text_area` takes the same `.autofocus(bool)` setter, and its
handle has the same attach-safe `focus()`. Over a remote bundle,
`autofocus` crosses as a `focus()` call on the app's handle, which
every app version already answers.

**`disabled`** makes the field inert, the way `button`'s and
`pressable`'s `disabled` do. It takes a plain `bool` or a live source
and toggles in place without rebuilding the input. While it is on:

- the field is not editable and cannot take keyboard focus. If it had
  focus, it loses it. Each backend uses its native inert state:
  `<input disabled>` / `<textarea disabled>` on web, a disabled
  `NSTextField` on macOS (or, for `text_area`, an `NSTextView` that can
  neither edit nor select), `UITextField.enabled` on iOS, and
  `View.setEnabled(false)` on Android, which also hides the soft
  keyboard; `set_sensitive(false)` on Linux/GTK (insensitive widgets
  refuse focus, skip Tab and take no input); `EnableWindow(FALSE)` on
  the Windows `EDIT` control. The GPU (wgpu), terminal and CPU
  backends draw their own fields, so their input dispatch does the
  same job: a click does not focus a disabled field, keys are not
  delivered to it, and a field that is disabled while focused loses
  focus (on wgpu the on-screen keyboard also slides away);
- `on_change` never fires. The mount handler drops edits itself, as a
  second guard on top of the native state;
- the `DISABLED` style state bit is set, so a `state disabled { … }`
  overlay applies;
- `autofocus` is skipped when the field mounts disabled.

```rust
ui! {
    text_input(value = email, on_change = move |s| email.set(s), disabled = move || locked.get())
}
```

`text_area` takes the same `.disabled(…)` setter. Over a remote
bundle it crosses as a field of the node (`CODEC_VERSION` 4).

**A text area's caret and selection.** `TextAreaHandle` reads and moves
the caret, and `text_area(..).on_selection_change(..)` reports every
move, including the ones that change no text (arrow keys, a click):

- `selection()` is the caret or selection, `set_selection(range)`
  places or selects it, and `value()` is the text the widget holds;
- `replace_range(range, text)` replaces a range as one edit, through
  the same path as typing (`on_change` fires, and it is one step of the
  platform's undo history; on web, while the field is focused), and
  leaves the caret after the new text;
- `caret_rect()` is the caret's viewport rect, one line tall, and
  `caret_anchor()` wraps it as an `AnchorTarget` that re-reads it each
  time the overlay places itself.

Every range is a **byte range into the value**, the index space of
`str` slicing and of `codeblock` decorations. The native widgets count
UTF-16 units (and a Windows multi-line `EDIT` holds `\r\n`); the handle
converts, so a range means the same thing on every backend. The GPU
engine reports a move once the key, press, input-method step or handle
call that made it has run, and a value the app writes on the next
microtask, as web's `selectionchange` arrives after the change. Together
they make a typeahead:

```rust
let menu_open = signal(false);
let editor: Ref<TextAreaHandle> = Ref::new();
ui! {
    text_area(
        value = formula,
        on_change = move |v| formula.set(v),
        on_selection_change = move |caret: std::ops::Range<usize>| {
            // Open the picker while the caret sits after an unclosed `{`.
            let text = formula.get();
            menu_open.set(text[..caret.start].rfind('{').is_some_and(|i| !text[i..caret.start].contains('}')));
        },
        bind = editor,
    )
}
// The picker, anchored at `editor.get().unwrap().caret_anchor()`, on pick:
// handle.replace_range(open_brace..caret, "{project.rock_density}");
```

Over a remote bundle the handle calls need handle-call level 4 (an
older app answers the defaults: an empty value, no selection, no rect)
and `on_selection_change` crosses in `CODEC_VERSION` 19.

**Pasted images and files.** `on_paste` on a `text_input` or a
`text_area` receives what a paste carried besides text: a screenshot, a
copied file, an image copied from a page. It gets a `PasteEvent` whose
`files` are the same `DroppedFile`s a file drop delivers, so
`file_picker::pasted_files(e)` turns them into the `PickedFile`s the
picker and `FileDropZone` give, and one upload path serves all three:

```rust
ui! {
    text_input(
        value = draft,
        on_change = move |s| draft.set(s),
        on_paste = move |e: &PasteEvent| {
            for f in file_picker::pasted_files(e) {
                attach(f);
            }
            e.skip_text(); // a copied Finder file carries its name as text too
        },
    )
}
```

The contract on every backend:

- It runs **only for a paste that carries at least one image or file**.
  A text-only paste never calls it, and a field without `on_paste`
  pastes exactly as before.
- Text in the same paste still inserts, and `e.has_text()` says it was
  there. `e.skip_text()` keeps it out.
- It runs synchronously, before the text lands, so `skip_text` works.
- A disabled field takes no paste.

A pasted item with no file behind it arrives as bytes
(`DroppedFile { path: None, source: Some(FileBytes) }`), and
`pasted_files` makes it an in-memory `PickedFile` (no `path`; read it
with `open` / `read_all`).

| Backend | How the paste is seen |
| --- | --- |
| web | a `paste` listener on the `<input>` / `<textarea>` reads `ClipboardEvent.clipboardData.files`, the one place a browser hands pasted files over without a permission prompt; each arrives as the browser's `File`, as on a drop. `skip_text` is `preventDefault()` |
| GPU host (`render-wgpu`) | the field's own paste command (Cmd+V, Ctrl+V, Shift+Insert) asks the window shell's clipboard for files (`render_api::Clipboard::read_files`) before it pastes the text. On macOS, `host-winit` reads them with the clipboard SDK's `clipboard::files` (`NSPasteboard`: copied files as their paths, else `public.png`, else `public.tiff` re-encoded as PNG; an image arrives as `image.png`, as from a browser). Linux and Windows shells hand over no files yet |
| iOS | `IdealystTextField` / `IdealystTextView` override `paste:`, reading `UIPasteboard` through the clipboard SDK (`clipboard::files`): file URLs as paths, else the image's PNG or JPEG data, else `UIImage` as PNG. They also offer Paste in the edit menu while the pasteboard holds only an image or a URL (a stock field greys it out without text); `clipboard::has_files` (`hasImages` / `hasURLs`) detects without the "Allow Paste" prompt, and a user's Paste reads without it |
| Android | `RustEditText.onTextContextMenuItem` (the menu's Paste and a hardware Ctrl+V) reads the clip: each item whose content URI isn't text is read into memory then, while the clip grants access, with the provider's display name. The field inserts the clip's text itself, so an image's URI is never typed in as text. An image a soft keyboard inserts (Gboard's clipboard strip, `commitContent`) doesn't reach `on_paste` |
| macOS (AppKit), Linux, Windows, terminal, CPU | not delivered: the op keeps its no-op default and the field pastes text as before |

Over a remote bundle it crosses in `CODEC_VERSION` 26: a file with a
path carries the path, one held in memory carries its bytes, and the
reply says whether the handler skipped the text. A web `File` doesn't
cross.

**`keyboard`** tells a phone or tablet which on-screen keyboard to
show. It takes a `KeyboardKind` (`idealyst::KeyboardKind`), either
plain or as a live source (`Signal`, `rx!`), which changes the keyboard
in place:

```rust
ui! {
    text_input(value = email, on_change = move |s| email.set(s), keyboard = KeyboardKind::Email)
}
```

| Kind | iOS | Android | Web |
| --- | --- | --- | --- |
| `Default` | default keyboard | `TYPE_CLASS_TEXT` | no attributes |
| `Email` | `emailAddress` keyboard, `emailAddress` content type | `TEXT \| VARIATION_EMAIL_ADDRESS` | `inputmode="email"`, `autocomplete="email"` |
| `Phone` | `phonePad`, `telephoneNumber` content type | `TYPE_CLASS_PHONE` | `inputmode="tel"`, `autocomplete="tel"` |
| `Number` | `numberPad` | `TYPE_CLASS_NUMBER` | `inputmode="numeric"` |
| `Decimal` | `decimalPad` | `NUMBER \| FLAG_DECIMAL` | `inputmode="decimal"` |
| `Url` | `URL` keyboard, `URL` content type | `TEXT \| VARIATION_URI` | `inputmode="url"`, `autocomplete="url"` |
| `SignedDecimal` | `numbersAndPunctuation` | `NUMBER \| FLAG_DECIMAL \| FLAG_SIGNED` | `inputmode="numeric"` |

`Email`, `Url` and `SignedDecimal` also turn off auto-capitalization and
auto-correction (on web: `autocapitalize="off"`, `autocorrect="off"`,
`spellcheck="false"`), because a capitalized or "corrected" address is a
wrong address, and `SignedDecimal` is the one number kind that can reach
letters. The content type on iOS and `autocomplete` on web let the
keyboard offer the user's own email, phone number or URL.

**Negative numbers.** Use `SignedDecimal` for a number that can go
negative, such as a field with a negative minimum. `Number` and `Decimal`
have no minus key on iOS. It is the closest each platform offers, and it
isn't the same keyboard everywhere:

- **iOS** has no number pad with a minus key. `numbersAndPunctuation` opens
  on digits and punctuation, and the user can switch it to letters. A `±`
  button above the pad would be the only closer match, and that's a control
  for the app to add, because no other platform needs it.
- **Android** sets the signed flag. The layout belongs to the keyboard app,
  so how it shows the minus varies by keyboard.
- **Web** sets `inputmode="numeric"`, because `decimal` has no minus on iOS
  Safari. Chrome on Android shows a number pad with minus and period. The
  browser and keyboard app choose the layout, so check it on the ones you
  support.

So validate the value on every platform: this kind more than any other can
produce text that isn't a number.

It only picks the keyboard. The field still takes any text (a paste, a
hardware keyboard), and `on_change` reports it as typed. Web uses
`inputmode` and leaves `type` alone: `type` already switches between
`text` and `password` for `secure`, and `type="email"` / `"number"` change
more than the keyboard (they break the selection API that `on_key_down`
reads, `number` drops non-numeric text, and both turn on browser
validation).

It works together with `secure`. iOS and web keep the chosen keyboard on a
masked field. On Android the keyboard and the mask are one setting, so a
masked `Number`, `Decimal`, `SignedDecimal` or `Phone` field gets the masked digit pad (a
PIN pad), and a masked text kind gets the text password keyboard.

The GPU engine's iOS and Android shells raise the same keyboard: the
engine stores the kind, and each shell answers its platform with the
native backend's table (UIKit's `UITextInputTraits` from
`backend_apple_core::keyboard_traits`, Android's `EditorInfo` from
`backend_android::editor_info_policy`), restarting a keyboard that is up
when the focused field's kind changes. `return_key` reaches the same
shells, and a text area's soft return key types a line break there unless
it is labelled, as on the native backends. In a browser tab the GPU
engine's web host types through a hidden `<textarea>` beside its canvas,
and gives it the focused field's attributes from the web backend's own
table (`KeyboardKind::html_attrs`, `ReturnKey::enterkeyhint`), so a phone
browser opens the same keyboard as for a real `<input>`. Where the kind
sets nothing, that textarea keeps auto-complete, auto-correct,
auto-capitalize and spellcheck off, because it is emptied after each
input. macOS, Windows, Linux and the drawn backends without a soft
keyboard (the GPU engine's desktop host, terminal, CPU) ignore it. SSR
writes the same attributes as the web backend, so the server-rendered field already has the right keyboard and
hydrates without a change. Over a remote bundle `keyboard` crosses as a
field of the node (`CODEC_VERSION` 5), and under runtime-server dev as
`Command::UpdateTextInputKeyboard` (`PROTOCOL_VERSION` 24).

**`placeholder_color`** sets the placeholder's ink, on `text_input` and
`text_area` alike: a `Color`, or a live source (`rx!`, a theme token read
in a closure) that re-applies in place on a theme swap. Left unset, each
toolkit draws its own placeholder color, and a native toolkit's follows
the OS appearance rather than the app's theme, so a component library
sets it from its theme (idea-ui's editors use `color.text_muted`).

```rust
ui! {
    text_input(value = name, on_change = move |s| name.set(s),
               placeholder = "Name".to_string(),
               placeholder_color = Some(Color("#64748b".into())))
}
```

| Platform | Mechanism |
|---|---|
| iOS | `UITextField.attributedPlaceholder` (foreground color only, so the field's font still applies); a `text_area` draws its own placeholder label, since `UITextView` has none |
| Android | `EditText.setHintTextColor`; unset restores the theme's hint colors |
| macOS | the field cell's `placeholderAttributedString`, built at draw time in the cell's current font; the `text_area`'s drawn placeholder |
| Web | a `--idealyst-placeholder-color` custom property read by one shared `::placeholder` rule (at full opacity: Firefox dims placeholders) |
| GPU (wgpu) | the engine hands it to the skin (`TextFieldPaint::placeholder_color`), which draws the placeholder in it; unset, the skin's own (a faded text color) |

Linux doesn't apply `placeholder_color`: it draws the placeholder in the
field's text color (the style's `color`, or the inherited one) at 55%
opacity, on `text_input` and `text_area` alike, so it follows the app's
theme. Windows, terminal and CPU don't apply it either and keep their own
placeholder color. Over a remote bundle it crosses as a field of the
node (`CODEC_VERSION` 15), and under runtime-server dev as
`Command::UpdateTextInputPlaceholderColor` /
`UpdateTextAreaPlaceholderColor` (`PROTOCOL_VERSION` 27).

An empty `text_area` is at least as tall as its placeholder wrapped at the
field's width (`text_area_content_height`), within `min_rows` /
`max_rows`, so a long placeholder isn't cut off at one line; once there is
text, only the text's lines count. Android's hint and the GPU engine's
buffer lay the placeholder out as the field's text, and a browser counts it
in the `<textarea>`'s `scrollHeight`; iOS, macOS and Linux measure their
drawn placeholder. Windows draws no text area placeholder.

A `text_area` that has grown to `max_rows` (or to a `max_height`) stops
growing and scrolls its lines inside its box, on every backend: the wheel,
a trackpad and a finger drag scroll it, and typing, arrow keys and a
selection dragged past the edge keep the caret's line in view. A scroll
the reader made stays put while the caret doesn't move. The native
backends get this from their text widget (`<textarea>`, `UITextView`,
`EditText`, `NSTextView` in its `NSScrollView`); the GPU engine scrolls the
area's text buffer itself, through the same wheel and drag chain as a
`scroll_view` (a wheel or drag over an area whose lines fit, or that is at
its end, goes on to the scroller around it), clamps at the first and last
line without overshoot, and draws the `scroll_view`'s overlay scrollbar
thumb along its trailing edge, sized to the share of its lines in view.
Overflow under half a pixel is layout rounding (a box rounds to whole
pixels, a line doesn't), so an area whose lines fit neither scrolls nor
shows a thumb.

**Why controlled?** The rest of the framework's reactive shape
assumes a single source of truth per piece of state. Uncontrolled
inputs would create a parallel universe where the input's "real"
value diverges from the signal. Components can layer validation,
transformation, masking around the controlled signal without
fighting the primitive.

### `Toggle` — controlled boolean

```rust
pub fn toggle(
    value: impl IntoValue<bool>,
    on_change: impl Fn(bool) + 'static,
) -> GlueToggle
```

Same shape as `TextInput`, for boolean state. Native widget per
platform (`<input type="checkbox">` on web, `Switch` on Android,
`UISwitch` on iOS, `NSSwitch` on macOS, `GtkSwitch` on Linux, a
checkbox on Windows). Use it for "is the option on/off."

**`disabled`** works as it does on `text_input`: a plain `bool` or a
live source, flipped in place. While it is on, the switch can't be
flipped by pointer or keyboard and can't take keyboard focus (it loses
focus if it had it), `on_change` never fires, and the `DISABLED` style
state bit is set. Each backend uses its native inert state:
`<input type=checkbox disabled>` on web, `NSSwitch.enabled` on macOS,
`UISwitch.enabled` on iOS, `Switch.setEnabled(false)` on Android,
`set_sensitive(false)` on Linux, `EnableWindow(FALSE)` on Windows; the
wgpu and terminal backends refuse the press in their own hit-testing.

```rust
ui! {
    toggle(value = on, on_change = move |v| on.set(v), disabled = move || locked.get())
}
```

### `Slider` — controlled numeric

```rust
pub fn slider(
    value: impl IntoValue<f32>,
    on_change: impl Fn(f32) + 'static,
) -> GlueSlider
// bounds and step are builder methods: .range(min, max), .step(step)
```

Controlled numeric input with bounds and an optional step. Same
controlled-signal pattern. The framework snaps `on_change` values
to the nearest step before dispatching, so behavior is uniform
across platforms regardless of native step support.

`slider` takes the same **`disabled`** as `toggle`: while it is on the
knob can't be dragged or moved with the keyboard, the slider can't
take focus, `on_change` never fires, and the `DISABLED` state bit is
set (`<input type=range disabled>`, `NSSlider` / `UISlider.enabled`,
`SeekBar.setEnabled(false)`, GTK `set_sensitive(false)`, Win32
`EnableWindow`; on wgpu a press doesn't start a drag, and a slider
disabled mid-drag stops tracking). Over a remote bundle `disabled`
crosses on both `toggle` and `slider` (`CODEC_VERSION` 4).

The three controlled inputs (`TextInput`, `Toggle`, `Slider`) all
share the same reactive shape: parent owns the signal, the
primitive flows changes both ways. This is the framework's
opinionated input model.

### `ScrollView` — scroll container

```rust
pub fn scroll_view(children: Vec<Element>) -> GlueScrollView
```

A scrolling container. Children scroll along the configured axis —
vertical by default, `.horizontal(true)` for left-right, or
`.axis(ScrollAxis::Both)` (`scroll_view(axis = ScrollAxis::Both)` in
`ui!`) for content that overflows in both directions. On a two-axis
scroller:

- the content is laid out unconstrained on both axes (no width clamp);
  content with children keeps its full size. A child that is only a
  declared size with nothing inside it is still a flex item and shrinks
  to the viewport, as on web, unless it sets `flex_shrink: 0`. The
  viewport itself is sized like any scroller (a `height`, a `max_height`
  cap, or a bounded parent to fill);
- `on_scroll` reports both offsets;
- `Position::Sticky` children pin on both axes — `top: 0` + `left: 0`
  keeps a corner cell put whichever way the reader scrolls (a sticky
  element pins against its NEAREST scroller, so a header can only stick
  while a sideways-scrolling table scrolls vertically when one scroller
  owns both axes);
- `on_end_reached` watches the bottom.

Mechanism per backend: `overflow: auto` on both axes (web, SSR), with a
wheel/trackpad gesture on web locked to the axis it starts along — a
diagonal start pans freely, and the wheel passes to the page at the locked
axis' end — matching the native directional lock; a
`UIScrollView` with directional lock (iOS); an `NSScrollView` with both
scrollers (macOS); a two-axis `FrameLayout` scroller,
`RustTwoAxisScrollView` (Android); a `GtkScrolledWindow` scrolling both
ways (Linux); the painted scroller on Windows, the GPU engine and the
terminal.

**Nested scrollers.** On web and Android a drag goes to the innermost
scroller that can move the way the finger drags it, and stays with it until
the finger lifts. An inner scroller already at its edge leaves the drag to the
one around it, unless its `overscroll_behavior` is `Contain` or `None`. (On
Android a virtualized list in a vertical `scroll_view` also hands over the
rest of a drag that reaches its edge.)

Imperative handle: `scroll_to(x, y)`, `scroll_to_top()`.

**Use `ScrollView` for finite content**, `Virtualizer`/`flat_list`
for unbounded or large content. ScrollView mounts every child up
front; on 10,000-item lists the cost will hurt.

**Sticky-header band — `scroll_padding_top`.** `scroll_view(scroll_padding_top = px)`
is the strip at the scroller's top that content scrolls under, such as a
sticky header. A `#name` URL stops an anchor below it. Web writes it as
CSS `scroll-padding-top`. See
[In-page anchors](#in-page-anchors--viewanchor-and-fragment-links).

### `Image` — raster image content

```rust
pub fn image(src: impl IntoValue<String>) -> GlueImage
```

Reactive image source. `src` can be a `String`/`&str` for a static
URL or a closure that reads a signal. A reactive source gets a binding
effect that calls `ImageOps::update_image_src` on change.

`alt` (`accessibilityLabel` / `contentDescription` natively) takes a
string or a closure/signal; a live one is swapped in place
(`ImageOps::update_image_alt`).

Sources follow one contract on every backend — see
[`image-src.md`](image-src.md) for the full rules:

- `http(s)://` URLs, loaded off the UI thread; a non-2xx status is an error.
- `data:` URIs, base64 or percent-encoded, scheme in any case.
- declared assets (`image_asset`), both `embed_asset!` and bundled
  `asset!` files.
- encoded bytes the app holds (`image(bytes = …)` in `ui!`, `image_bytes`,
  `ImageSource::Bytes`): an `Rc<[u8]>` or a signal of one. Each new value
  replaces the image in place and nothing is cached by key, so a stream of
  frames holds one (see [Bytes](image-src.md#bytes)).
- root-relative paths (`/uploads/x.png`), joined to the base
  `server::configure` sets (or `set_image_base_url`). With no base, a
  browser resolves them against the page and other backends reject them.
- anything else — a document-relative path such as `logo.png`, `//host/x`,
  `file:`, `blob:` — is rejected on every backend, web included: `on_error`
  fires and a warning is logged once per src.

PNG, JPEG, GIF (first frame), WebP and SVG decode everywhere. SVG is
rasterized at the view's displayed size × screen density — with resvg on
the native backends, with the browser's own renderer on the web (the wgpu
renderer in the browser included) — re-rasterized when the view resizes,
and measures at its intrinsic size. SVG `<text>` is not drawn by resvg, so
convert text to outlines. An unsized image measures at
its natural size. Changing `src` supersedes the previous load, so a slow
earlier response never replaces a newer image; setting the same `src` again
does nothing. `on_load` / `on_error` fire once per outcome, and a handler
installed after the outcome still gets it. Both handlers belong to the scope
that mounted the image: a load that finishes after that scope was rebuilt or
dropped (the component re-rendered while the image was still downloading)
runs nothing, so the handler can't write a freed signal. The parser is
`runtime_shared::image_src`; native decoding lives in
`backend-image-source`.

Remote URLs load off the UI thread. On Android the app needs the
`internet` capability (`android.permission.INTERNET`), declared in the
app's `Cargo.toml` — an app that depends on the `net` SDK already has it:

```toml
[package.metadata.idealyst]
capabilities = ["internet"]
```

Without it a remote image fires `on_error` (the log names the missing
permission).

#### Responsive sources: `srcset` and `sizes`

```rust
image()
    .src("https://cdn.example/hero-800.jpg")
    .srcset(ImageSrcSet::new()
        .width("https://cdn.example/hero-800.jpg", 800)
        .width("https://cdn.example/hero-1600.jpg", 1600)
        .sizes("(min-width: 900px) 50vw, 100vw"))
```

`srcset` lists other files of the same picture, by width (`800w`) or by
screen density (`2x`), and `sizes` says how wide the image is shown, as in
HTML (`(min-width|max-width: Npx)` conditions, `px` / `vw` / `em` / `rem`
lengths; without it the image is taken to be as wide as the viewport).
Static or live.

- **Web and SSR** emit `srcset` and `sizes` on the `<img>` and the browser
  picks (`ImageOps::picks_image_candidates` is true). Candidates that fail
  the [source contract](image-src.md) are left out, with the same warning.
- **Every other backend** shows one file: the mount handler picks it with
  `image_sources::pick_source` — the smallest candidate with at least
  `slot width × display scale` image pixels (density candidates: the
  smallest density at or above the scale), else the largest — and sends it
  as the `src`. It picks again when the `src`, the set, the viewport or
  the display scale changes, and sends only a pick that changed, so a
  resize doesn't reload the image. With no viewport width yet (email) the
  largest width candidate is shown.

The display scale (device pixels per point) is per world
(`runtime_vocabulary::viewport`, "Display scale"). Each backend reports
it where it creates its window and when it changes: macOS the window's
`backingScaleFactor` (`viewDidChangeBackingProperties`), iOS the root
view's `traitCollection.displayScale`, Android `DisplayMetrics.density`,
GTK the window's `scale_factor` (`notify::scale-factor`), Windows the
window DPI (`WM_DPICHANGED`), the GPU hosts physical surface pixels per
logical pixel. Under `idealyst dev` a native client reports its scale with
its viewport and the session picks for it; a browser client picks itself.

#### Loading hints: `loading` and `fetch_priority`

`ImageLoading::Lazy` and `FetchPriority::High` / `Low` are the `<img
loading>` and `fetchpriority` attributes on web and in SSR output, written
before `src` (an `<img>` that gets its `src` first starts that download
at once, lazy or not). Native backends load an image when it mounts, so
both are no-ops there.

#### Intrinsic size: reserving the space before decode

```rust
image().src(url).intrinsic_size((1600, 900))
```

The picture's size in image pixels, when the author knows it. Every
backend lays the image out at that intrinsic size and aspect ratio before
the file has decoded, so the space is reserved and nothing below moves
when it arrives. Web and SSR write it as the `<img>`'s `width` / `height`
attributes (the browser's own presentational hint); the native backends
hand it to the shared layout (`runtime_layout::LayoutTree::set_image_size_hint`),
where it is the image leaf's measured size and a backend-layer
`aspect_ratio`. A style `width` / `height` / `aspect_ratio` still wins:
with only a width styled, the height follows the hinted ratio. Without an
intrinsic size, native backends reserve the space once the bitmap has
decoded, as before. Email writes `width` / `height` too (Outlook ignores
CSS sizes).

### `activity_indicator` — passive feedback

```rust
pub fn activity_indicator() -> GlueActivityIndicator
```

An indeterminate loading spinner. Size and color are style/builder
concerns; it exposes no methods.

### Glyph colour: `icon` and `activity_indicator`

An icon and a spinner take their colour by one rule on every backend
(`runtime_shared::glyph_tint`):

1. their own `color` prop (`icon(X).color(..)`, `.color_dyn(..)`,
   `activity_indicator().color(..)`), else
2. the `color` their **own** style sets: a sheet, a state or variant arm,
   a theme token, else
3. the backend's default: on web and in SSR/email HTML `currentColor`
   (the inherited text colour), on Linux the ambient text colour, on
   macOS and iOS the theme or label text colour for an icon, and the
   toolkit's own spinner colour.

So a component tints its icon or spinner by putting `color` in that
node's sheet; it never has to resolve a style in Rust and pass the result
as a prop. A style flip that drops the colour (a hover arm ending) brings
the default back. Per backend, the tint lands on: the SVG's
`currentColor` and the spinner ring's `border-top-color` (web, SSR,
email), the icon's `CAShapeLayer` (iOS, macOS), `UIActivityIndicatorView.color`
(iOS), the drawable's tint and `setIndeterminateTintList` (Android), the
icon widget's paint and the spinner's CSS `color` (GTK), the icon paint
and the progress bar's `PBM_SETBARCOLOR` (Windows), the painted glyph
(GPU, terminal spinner).

Three spinners need care to tint:

- **macOS** `NSProgressIndicator` has no tint API. The tint is a Core
  Image `CIFalseColor` content filter on its layer: every spoke takes
  the tint's hue and keeps its own alpha and animation.
- **Windows** draws its marquee bar through the visual-styles theme,
  which ignores a bar colour. While a colour is set the bar's theme is
  switched off for that control, so it draws **flatter** (classic square
  blocks, no gloss) than an untinted bar; with no colour the theme comes
  back.
- **Linux** `GtkSpinner` takes CSS `color` from a class whose name
  carries the colour, so every tint change swaps the class. GTK reuses a
  node's cached style while its classes are unchanged, and before the
  window's first present it never applies a stylesheet reload to it, so a
  reload alone would leave a spinner retinted during mount in its first
  colour.

### Video and WebView are SDKs, not primitives

`video` and `WebView` embed platform functionality — a native player
(`<video>`, `AVPlayer`, `MediaPlayer`) and an embedded browser surface
(`<iframe>`, `WKWebView`, `android.webkit.WebView`). Both ship as SDKs
with their own payload type and per-host handler rather than as
framework primitives, because neither needs anything from the framework
beyond the registry contract:

```rust
ui! { WebView(url = "https://example.com") }     // crates/sdk/client/webview
```

`web_view` was never a first-party primitive tag, and the macro no
longer special-cases it — the SDK ships `type WebView = WebViewProps`
plus its `BuildElement` impl, so the tag is ordinary component dispatch
(`crates/runtime/macros-parse/src/primitives.rs`, the `web_view` note). The
same is true of `maps`, `canvas`, `markdown`, `table`, `codeblock`, and
`svg`. Per-SDK host coverage is tabulated in
[`migrating-to-runtime-v2.md` § External SDKs](./migrating-to-runtime-v2.md#external-sdks-the-third-party-primitive-layer).

### `Virtualizer` — windowed list (used via `flat_list<T>`)

```rust
// Type-erased primitive (rarely called directly):
pub fn virtualizer(item_count, item_key, item_size, render_item) -> VirtualizerBuilder

// Typed wrapper (what you'll actually use):
pub fn flat_list<T, K, S, R>(
    data: Signal<Vec<T>>,
    key: K,                       // Fn(usize, &T) -> ItemKey
    item_size: FlatListItemSize<T>,
    render_item: R,               // Fn(usize, &T) -> Element
) -> GlueFlatList
where T: Clone + PartialEq + 'static
```

A virtualized list — only the visible window plus an overscan
buffer is mounted at any time. Mount/release happens through framework-managed per-row scopes, so
signals and effects inside a row are freed when it leaves the window.

Three concepts to understand:

1. **Stable identity.** `key(idx, &item)` returns a `u64` per item.
   When the data changes, the framework diffs old keys vs new keys
   to decide what to preserve. Items whose key still exists keep
   their mounted subtree intact (signals retain their values, refs
   remain bound). Items whose key is gone get their scope dropped.
   A surviving key whose **item changed** (`!=`, via `T: PartialEq`) is
   re-rendered; one whose item is unchanged keeps its node (focus and
   row state intact). A row that edits its own item — a `text_input`
   writing into `data` — remounts on each edit, so keep such fields as
   signals inside the item. The default key is the index: content stays
   correct, but an insert or reorder re-renders every visible row. The
   raw `virtualizer()` builder has no item to compare and keeps every
   survivor unless given `.item_diff(..)`. (GTK and wgpu
   currently rebuild every visible row on each data change, so row
   state does not survive there even for unchanged items — a known
   divergence.)
2. **Size strategy.** `Known(f)` — author provides exact sizes;
   layout is deterministic. `Measured(f)` — author provides an
   *estimate*, backend measures the actual rendered size after
   mount and updates layout. Use `Measured` when content size
   depends on layout/wrap (e.g. text whose width depends on its
   container). On web and wgpu, a row above the viewport that is measured or
   changes size, and rows inserted or removed above it, move the scroll
   offset with them, so what is in view stays put (see "Scroll position"
   in `runtime_shared::primitives::virtualizer`).
3. **`render_item`** runs **once per mount**, inside a fresh per-row
   ownership scope (`MountCx::realize_detached`). Re-mount happens only
   when a row enters the window, not on every scroll tick; dropping the
   row's `Realized` when it leaves is the whole teardown.

#### Chat lists: `.anchor(ListAnchor::End)`

A chat keeps index 0 as the oldest message and keeps its **end** still:

```rust
flat_list(messages, |_, m| m.id, FlatListItemSize::Measured(Rc::new(|_, _| 64.0)), render)
    .anchor(ListAnchor::End)
    .on_start_reached(move || load_older())     // page back near index 0
    .start_reached_threshold(600.0)
    .on_at_end(move |pinned| show_jump.set(!pinned)) // "jump to latest"
    .on_handle(move |h| list.set(Some(h)))           // h.scroll_to_end()
```

It opens at its end. While the reader is at the end it stays there as
messages arrive, the last one grows (a streamed reply) or a keyboard
shrinks the viewport. Once they scroll up, a prepended page or rows
above being measured leave the rows they are reading where they are.
Short content sits at the bottom, next to the input, with no scroll
range. The reader's own scrolling is never fought. Scroll coordinates
stay start-relative; `on_at_end` (fired with the opening state, then on
each change) and `VirtualizerHandle::is_at_end` / `scroll_to_end` are
how code finds and reaches the end. Every backend with a virtualizer
applies it. The rules
are in `runtime_shared::primitives::virtualizer` ("`ListAnchor::End`").

A row the reader expands (a collapsed tool call, a "show more") would
grow upward in a pinned chat: the list keeps its end still, so the row
they pressed moves away from the pointer. Call `hold_leading(key)` on
the handle just before the change and the row's leading edge stays
where it is instead: the rows below move down, nothing above moves.

```rust
pressable(move || {
    if let Some(h) = list.get() { h.hold_leading(key) }
    expanded.update(|e| !e);
})
```

The hold lasts through every measure that follows (an estimate, the
real size, an image loading) until the reader scrolls. While it holds,
new messages don't pull the reader along; once a change leaves the list
at its end again (a collapse, or growth that still fits), the list is
pinned again. It works in a start-anchored list too, and on every
backend with a virtualizer (rule 7 in
`runtime_shared::primitives::virtualizer_anchor`).

A reply box that floats over the list's bottom edge needs room at the end
of the content, not a shorter list: `content_inset_end` (and
`content_inset_start` for a header) is empty scroll range after the last
row, constant or reactive.

```rust
    .content_inset_end(reply_box_height) // a Signal<f32> following the box's on_layout
```

Rows still scroll under the box and the scrollbar runs the whole list. The
end of the list is the end of the inset: it opens with the last message
that far above the edge, stays pinned while the box grows a line, and a
reader who scrolled up is not moved. Short content sits against the
inset. Offsets count from the top of the start inset, so the first row
sits at offset `content_inset_start`. Both add to `safe_area`'s inset. Every backend with a
virtualizer applies it (`ContentInset` in
`runtime_shared::primitives::virtualizer`).

This is one of the few primitives that *can't* be composed: every
backend has a fundamentally different way of doing recycling
(DOM removal + insertion on web; `UICollectionView.prepareForReuse`
on iOS; `RecyclerView.onBindViewHolder` + `DiffUtil` on Android).
Pretending otherwise would mean re-implementing native recycling
in framework Rust — pointless.

### `Graphics` — GPU surface

```rust
pub fn graphics(on_ready: impl FnMut(OnReadyEvent) + 'static) -> GlueGraphics
// .on_resize(f) / .on_lost(f) are builder methods
```

A backend-provided render target, delivered as
`OnReadyEvent.target`. The author owns the rendering — the
framework just stands up the target, fires lifecycle callbacks,
and otherwise stays out. It doesn't link any GPU crate.

`GraphicsTarget` has two shapes, because not every toolkit can
hand out a per-widget window handle:

| Variant | Backends | How you use it |
| --- | --- | --- |
| `RawWindow(GraphicsSurface)` | web, iOS, macOS, Android | `event.into_surface()`, then `wgpu::Instance::create_surface(&surface)` — or `softbuffer` / `glow` / `vello`, anything taking `HasWindowHandle + HasDisplayHandle`. |
| `Gl(GlTarget)` | Linux (GTK4) | `event.gl()`, then adopt the lent GL context (`wgpu_hal::gles::Adapter::new_external`, `glow::Context::from_loader_function`). |

GTK4 forces the second shape: it removed GTK3's per-widget native
windows, so there is no per-widget `wl_surface`/XID to wrap, and
the toplevel's handle is both the wrong rect and already driven by
GTK's own renderer. `GtkGLArea` lends a context + framebuffer
instead. Making this an enum keeps that visible — an author who
only supports swapchains gets `None` from `into_surface()` and
degrades, rather than a fabricated handle that fails inside
`create_surface`.

**Drawing with wgpu? Use `gpu-surface`** and skip both shapes:
`gpu_surface::connect(ev, Requirements::NONE, alpha, "my-app").await`
brings a device up on whatever the target is (swapchain, GTK's lent
GL context, WebGPU with a WebGL2 fallback on web). Draw into
`gpu.target_view()`, present with `begin_present` / `finish_present`,
call `gpu.resize(size, scale)` from `on_resize`, drop it in `on_lost`.
On GTK it registers the in-signal blit and the vertical flip for
you. Call `gpu.make_current()` before GPU work outside its own
methods — a no-op everywhere but GTK.

Working with a `GlTarget` directly: GtkGLArea only composites what
is drawn inside its own render pass, so register the draw with
`on_render(cb)` — the backend runs `cb` with the context current
and the target framebuffer bound — and call `present()` to schedule
a pass. A frame drawn out-of-band after `make_current()` is not
reliably shown. Two properties must feed your base transform:

- `framebuffer()` — render into this FBO, not the default `0`.
  Re-read after every `make_current()`; it changes on resize.
- `origin()` — `BottomLeft` on GL. A top-left-origin renderer
  must flip vertically or it draws upside down. Reported as data
  on the target (like `scale`) so folding it in is a sign change
  in a matrix you already have, never a platform check.

Lifecycle:

```
mount → on_ready → (on_resize …)* → unmount
mount → on_ready → on_lost → on_ready → … → unmount      // Android backgrounding
```

`on_lost` is critical on Android — the SurfaceView destroys its
surface on backgrounding, then recreates it later. Author code
**must** drop any state derived from the previous surface on
`on_lost`, then expect a fresh `on_ready` when it returns.

Why this primitive exists: rendering custom 2D/3D content is the
one thing no composition of other primitives can express. The
framework gets out of the way and hands you the drawable.

### `anchored_overlay` — a panel attached to an element

Popovers, dropdowns, tooltips. It opens on `side` with `align` and `offset`,
flips to the opposite side when the content doesn't fit, and clamps inside the
viewport. The panel belongs to the viewport overlay layer. Opening it leaves
the anchor's enclosing scroll range and scrollbar thumb unchanged.

The viewport isn't always the room an app has. `collision_insets` makes the
flip and the clamp treat it as smaller on each side:

```rust
ui! {
    anchored_overlay(
        target = target,
        collision_insets = EdgeInsets { bottom: 57.0, ..EdgeInsets::ZERO },
    ) { panel }
}
```

A screen with a sticky bar should set this once rather than on every control.
`provide_overlay_insets` applies to every `anchored_overlay` built while the
calling scope lives, including the ones inside idea-ui's `Select`, `Menu` and
`Autocomplete`:

```rust
#[component]
fn FillScreen() -> Element {
    let bar_height = signal(0.0_f32);
    provide_overlay_insets(move || EdgeInsets { bottom: bar_height.get(), ..EdgeInsets::ZERO });
    // … the sticky bar reports its height into `bar_height` from `on_layout`
}
```

An overlay's own `collision_insets` wins, and `EdgeInsets::ZERO` opts out. The
closure runs when an overlay mounts, so one already open keeps its insets.
Because this is a `provide`, it follows the tree: every overlay the providing
screen (or component) builds uses it, a nested provision overrides it, and a
sibling screen or a dialog at the app root does not see it.

### `link` — in-app and external links

```rust
ui! {
    link(route = DETAIL, params = DetailParams { id: 7 }) { text("Open #7") }
    link(external = "https://example.com") { text("Example") }
    link(external = "/brochure.pdf", target = LinkTarget::SameWindow) { text("Brochure") }
}
```

A route link dispatches through the enclosing navigator (a swap selects,
a stack pushes, or replaces a [detail presented over the link's
screen](#navigation--swap--stack--the-outlet)); an `external` link leaves the app. On web both are a real
`<a href>`, so middle-click, "copy link address" and the link role are the
browser's own; native backends render a tappable container with the link
role and hand an external URL to the OS.

An `external` link opens the same URLs a [link run](#styled-runs--inline-styled-ranges-in-one-paragraph)
opens by default: `http(s)`, `mailto:`, `tel:`, `sms:` and relative ones.
`link(external = user.website)` with a `javascript:` or `file:` value is
mounted in place and opens nothing on activation, with a warning. On web,
SSR and email any link with such a URL, in-app or external, gets no `href`.
On web and SSR it keeps the link role and stays focusable, and a click or
Enter still runs its activation. To open such a URL on purpose, give the
link an `on_activate` that calls `open_url`.

`target` (a `LinkTarget`) picks the tab on web:

| `target` | Opens |
| --- | --- |
| `Auto` (default) | an external `http(s)` link in a new tab; `mailto:`, `tel:`, `sms:` and in-app links in this tab |
| `SameWindow` | this tab: an external link leaves the app, and Back returns to it |
| `NewTab` | a new tab without an opener; for an in-app link, the app at the link's URL |

`mailto:` / `tel:` / `sms:` stay in this tab because the browser hands
them to the mail, phone or messages app without leaving the page; in a new
tab they left an empty tab behind. `open_url` follows the same rule on
web, and so does a [styled-text link run](#styled-runs--inline-styled-ranges-in-one-paragraph).
The target is resolved once, from the link's first URL. Server rendering
and static export write the same `target` and `rel`, so the page behaves
the same before hydration. Native backends ignore `target`: the OS picks
the app for an external URL, and an in-app link navigates in place.

idea-ui's `Link(label, url)` takes the same `target`.

A route link can also scroll to a section of its screen: `anchor = "team"`
([In-page anchors](#in-page-anchors--viewanchor-and-fragment-links)).

### Navigation — `swap` / `stack` + the outlet

Navigation is two primitives, both registered by `register_builtins`
and therefore identical on every host
(`crates/runtime/vocabulary/src/builders/navigator.rs`,
`crates/runtime/vocabulary/src/handlers/navigator.rs`):

```rust
pub fn swap_navigator(initial: &Route<()>)  -> SwapNavigatorBuilder   // flat, co-equal screens
pub fn stack_navigator(initial: &Route<()>) -> StackNavigatorBuilder  // push / pop depth
pub fn navigator_outlet()                   -> …                       // where the screen renders
```

Each declares a route table, and the **author supplies the chrome** as
ordinary layout wrapped around `{nav.outlet}` — the analog of
react-router's `<Outlet/>`. A tab bar is a bar around the outlet; a
drawer is an idea-ui `Drawer` around the outlet. Apps normally reach
these through the SDK faces `SwapNavigator` / `StackNavigator`
(`crates/sdk/client/navigators/{swap,stack}`), which lower to the same
builders:

```rust
SwapNavigator::new(&home)
    .screen(home.clone(),     |_| Screen::new(/* … */))
    .screen(settings.clone(), |_| Screen::new(/* … */))
    .layout(|nav| ui! {
        view {
            { nav.outlet }
            TabBar(active = nav.active_route, on_select = nav.on_select) { /* … */ }
        }
    })
    .bind(nav.clone());
```

Screens build **inside the layout's context**: the navigator builds the
layout first and then every screen in the context frame its outlet sits
in. A screen can `inject` anything the layout (or a component wrapping
the outlet in it) `provide`s, as well as `SwapNav` / `StackNav`. A
navigator inside the chrome, away from the outlet, doesn't see the
launch path; it starts on its configured initial.

**The outlet sizes itself by where it sits.** An outlet with no style
of its own fills a bounded parent: `flex: 1 1 0` with `min-height: 0`,
so it takes the space under a header or above a tab bar, and a tall
screen scrolls inside it instead of pushing the bar off screen. An
outlet in **scroll content** (inside a vertical or two-axis
`scroll_view`, such as a site with one page scroller and a footer after
the outlet) grows with its screen instead: `flex: 1 0 auto`, as tall as
the screen, still filling the page when the screen is short, with the
footer after it. Without that the outlet collapsed and the footer drew
over the page. The screens' own fill follows the outlet. A navigator
nested in a screen follows its parent's outlet. Any style you put on the
outlet replaces both defaults (and its screens then get the bounded
fill). Use that when the choice is wrong: a scroll view holding a
fixed-height box holding the outlet still counts as scroll content, so
style that outlet yourself (`outlet_fill_rules()` is the bounded
default).

Three properties follow from the handler design:

- **Dispatch is handler-safe.** `on_select`, `pop`, and
  `NavHandle::dispatch` never mount a screen directly — they push a
  command onto a queue and bump a tick signal (both handle-routed, legal
  anywhere), and a driver effect drains the queue inside the flush where
  realize is legal. One navigation is therefore one logical update.
- **A screen is `(root node, Realized)`.** A persistent policy keeps the
  pair cached while the node is detached from the tree; returning
  re-inserts the *same* node, so the route builder does not re-run and
  row state survives. Dropping the `Realized` (evict, pop, replace,
  reset, teardown) is the whole screen teardown.
- **URL sync is a seam, not a per-app opt-in.** A URL-bearing host
  installs a `UrlSyncService` and both navigators register at mount;
  hosts without URLs install nothing and the hooks vanish
  (web: `crates/backend/web/src/newcore_url_sync.rs`). On web, every
  history entry the sync writes carries a tag in `history.state` under
  `__idealyst_nav` (the entry's own id and the id of the entry below
  it). A programmatic `pop()` calls `history.back()` and knows which
  entry that lands on, so a `popstate` is treated as the pop's echo only
  when it lands there. Any other landing is the user's Back or Forward
  and the screens follow it, even while the pop's own traversal is
  still in flight. A replace keeps whatever else an app stored in an
  object `history.state`. A non-object state (a string, an array) is
  left as it is, and that entry stays untagged.

**Scroll position.** A navigator moves the scroller around its outlet
(the nearest `scroll_view`, else the outlet itself) the same way on every
backend:

- A new screen starts at its top: a push, a replace, a reset, or a swap
  selecting another screen, including one opened before (that is a new
  history entry).
- Going back to a history entry restores the offset that entry was left
  at. Two entries for the same page each get their own offset: list →
  detail → list (scrolled elsewhere) → detail, then Back twice, then Back
  twice more, brings each list entry back where it was left. This covers
  a stack's pop, a swap's Back (`back_history(true)`), the platform's
  Back (Android's button, a desktop shortcut) and the browser's Back.
- The browser's Forward restores the offset the entry ahead was at when
  you stepped back from it. Native navigators have no Forward step. URL
  sync says which way the browser walked (from the entry tags), so a page
  that is both behind and ahead lands on the right one.
- A swap navigator without `back_history` keeps the same per-entry
  record so the browser's Back and Forward restore it, capped at 50
  entries behind, the browser's own per-tab limit. Back in the app still
  doesn't walk tabs. A kept screen (`LazyPersistent`) the app selects
  again comes back at the offset its URL was left at, so a tab returns
  where it was.
- When the content is shorter by the time you come back, the restore
  stops at the end of the content: every backend's `set_node_scroll`
  clamps to the scrollable range, as a DOM `scrollTop` write does. A
  restore is written again after the next layout pass, once the screen's
  content has its size.
- `scroll_restoration(false)` leaves the scroller alone, and so does a
  stack with a native presenter (each screen has a view of its own).

On web, `history.scrollRestoration` is `"manual"`. The browser's own
restore only restores the document's scroll, but the page scroller is
usually a `scroll_view` element. It also runs at `popstate`, before the
navigator has built the screen it lands on, so it would be clamped to a
page that isn't there yet. And its write and the navigator's would race
on the same scroller. What `"manual"` gives up: the browser keeps its
offsets across a reload, while the navigators' record lives in memory,
so after a reload Back starts each earlier entry at its top. Under
`idealyst dev` the client reports each scroll view's offset to the dev
side, and a restore crosses back, so this works there too (and a scroll
view's `on_scroll` runs).

**Presented screens.** A stack route can be drawn over the screen beneath
instead of pushed, by the window's width. The usual case is a list whose
row opens a detail: pushed on a phone, a dialog or a panel over the list on
a wide window.

```rust
// Build a presenter once: routes that share it share its surface.
let panel = Presenter::new(|p: Presented| {
    let (close, outlet) = (p.dismiss.clone(), p.outlet());
    ui! {
        view(style = PanelSheet()) {
            text(move || p.header().title)
            button(label = "Close", on_click = move || close())
            { outlet }
        }
    }
})
.modal(false);

StackNavigator::new(&PROJECTS)
    .screen(PROJECTS, |_| Screen::new(ui! { ProjectList() }).title("Projects"))
    .screen(PROJECT, |p| Screen::new(ui! { ProjectDetail(id = p.id) }).title("Project"))
    .screen(TASK, |p| Screen::new(ui! { TaskDetail(id = p.id) }).title("Task"))
    .present(PROJECT, Presentation::adaptive(panel.clone()))
    .present(TASK, Presentation::adaptive(panel))
    .layout(|nav| ui! {
        view(style = RowSheet()) { { nav.outlet } { nav.presented } }
    })
```

| `Presentation` | Wide window | Compact window |
| --- | --- | --- |
| `push()` (default) | pushed | pushed |
| `adaptive(presenter)` | the presenter | pushed |
| `adaptive(presenter).compact(sheet)` | the presenter | another presenter |
| `over(presenter)` | the presenter | the presenter |

Wide starts at `Breakpoint::Lg`; `.wide_from(bp)` moves it. Only the width
decides, never the platform. The stack's root is always drawn as pushed.

- **It stays one stack.** The entries, the URL, `depth` and Back are the
  same at every width. Crossing the threshold moves the live screen between
  the outlet and the surface, so its signals, fields and nested navigators
  survive.
- **Surfaces.** Consecutive entries whose routes share a presenter share one
  surface, which shows the last of them. An entry with another presenter
  opens a second surface above. A pushed route on top hides the surfaces
  under it, and popping it brings them back.
- **Where a surface mounts.** `{ nav.presented }` is a slot with no box of
  its own, so the presenter's root is a direct child of the element around
  it. A layout that places no slot gets its surfaces after the layout, which
  suits a presenter that draws in an overlay. Place it where it is there
  from the start: one that first mounts after a surface has opened stays
  empty, with a warning.
- **`Presented`** is what the presenter gets. `outlet()` is where the screen
  goes: place exactly one, in a parent with a height. `dismiss` closes the
  surface (every entry in it) and `back` pops one. `header()`, `depth` and
  `can_dismiss` follow the entry on show. `enter` is `true` only when a
  forward navigation opened the surface, so a cold link, a crossing or a pop
  shows it at rest. With `Presenter::exit_ms(ms)` a closed surface stays
  mounted that long with `open` at `false`, for an exit animation. The stack
  and the URL have changed by then.
- **In the screen.** A presented route's screen can
  `inject::<Presented>()` to draw its own close button. That value follows
  the screen: `open` is `false` while it is drawn as a push. Its `outlet()`
  is empty.
- **Opening one from a list.** A route link in the screen beneath replaces
  what is presented over it, and a link inside the surface pushes. From an
  `on_click`, `handle.show(&PROJECT, params)` does what the link does. With
  nothing presented, both push.
- **The layout's bar.** `can_go_back`, `pop` and `screen_chrome` describe
  the screen in the outlet, so a bar behind an open detail keeps the list's
  title. `active_route`, `active_path`, `query` and `depth` describe the
  front entry and the whole stack. `front_path` is the screen in front,
  which differs from `active_path` only while a default detail shows.
- **The screen beneath** is still on show: its overlays stay up,
  `ScreenNav::is_shown()` is `true` and `active_query()` is its own.
  `ScreenNav::is_front()` is `false`. Its `on_key` handlers run only when
  every surface over it is `.modal(false)`. Trapping focus and catching
  presses outside are the presenter's own work.
- **Escape** closes the topmost thing: a menu opened in the detail first,
  then the surface. An Escape a field used closes nothing. A presenter drawn
  in an `overlay` calls `p.dismiss` from the overlay's `on_dismiss` and
  `p.back` from its `on_back`, so Back goes one step while Escape closes all
  of it. An overlay without `on_back` runs `on_dismiss` for Back too. On
  Android a stack inside the overlay takes Back before either. A menu or
  popover open over the overlay takes Escape and Back before all of them.
- **Locked screens.** `back_enabled(false)` on the front screen stops
  `dismiss`, `back`, Escape, and a link or `show` that would replace it.
  While it is presented, the layout's `nav.pop` does nothing either. The
  handle's `pop`, `push` and `replace` still work, and so does the browser's
  Back.
- On web the detail is a page of its own until the first animation frame.
  Then it is presented, with the same screen.

**Its address.** A presented route's screen is written in the URL's
fragment, over the page it opened on: `/files?sort=name#settings/profile`.
The fragment is the screen's full path without the leading slash, then its
query; the page's path and query stay in front. `active_path`, `query`,
`screen_state` and the navigator commands keep a screen's own path, so
nothing in an app reads the fragment.

- The form is the same at every width, and names the front presented screen.
  A navigator inside it extends its path. A route with no presentation that
  is pushed from one is a page: its own path, no fragment.
- An address with a fragment puts its screen over the page the path names,
  in place of the parent a link brings (below), at every width: a cold or
  warm link, a reload, `navigate`, on every platform. The server renders the
  page alone and the screen opens in the client's first frame, at rest.
- The screen's own path still opens it over its parent, and the address is
  rewritten. A route link's `href` stays the own path.
- Back and Forward open and close it. A tab changing beneath a screen that
  stays up changes the path and keeps the fragment.
- `Presentation::in_fragment(false)` keeps the own path in the address. A
  route whose full path begins with a parameter (`/:slug`) is always written
  that way, and `in_fragment(true)` on one panics in debug.
- The robot snapshot's `href` is the address, on platforms with no address
  bar too.

**A default detail.** `.default_detail(DefaultDetail::new(GENERAL, ()))`
shows one presented route on a wide window when nothing else is over the
stack's first screen, as a settings window opens on its first category.

```rust
StackNavigator::new(&CATEGORIES)
    .screen(CATEGORIES, |_| Screen::new(ui! { CategoryList() }).title("Settings"))
    .screen(GENERAL, |_| Screen::new(ui! { General() }).title("General"))
    .screen(SECURITY, |_| Screen::new(ui! { Security() }).title("Security"))
    .present(GENERAL, Presentation::adaptive(region.clone()))
    .present(SECURITY, Presentation::adaptive(region))
    .default_detail(DefaultDetail::new(GENERAL, ()))
```

The route needs a screen and a presentation with a `.modal(false)` presenter
(such as idea-ui-nav's `present::inline`) at some width, else `build` panics
in debug and drops the default. The default shows only at widths where its
route has such a presenter: it is never drawn as a modal surface or a push.

- **It isn't a navigation.** `depth`, `active_route`, `active_path`,
  `query`, `can_go_back` and the browser history say the list.
  `StackNav::front_path` (and `ScreenNav::active_query` in the screens) say
  the screen in front, so a list marks its open row with it. The robot
  snapshot's `visible` includes it.
- **It mounts at rest.** `Presented::enter` is `false` and focus stays where
  it was.
- **Rows.** Another row opens over it, and Back returns to it. Choosing its
  own row while it shows does nothing. A link or `show` to its path with a
  different query makes it an entry.
- **Escape and Back** on it go to what is outside the stack, such as the
  modal the stack sits in. `dismiss` and `back` on it do nothing, and
  `Presented::keeps_open` is `true` where closing would only bring it back,
  so a surface draws no close button there. A front screen that locks Back
  keeps both: they do nothing.
- **Narrowing** hides it and shows the bare list. Its screen stays mounted
  until the list leaves the stack, so typed text survives widening again.
- **On the server** the list renders bare. The default is there from the
  client's first animation frame.

**Its address.** Where the list is itself in the fragment, the default is
written there while it shows (`/chat#settings/profile`), and the address
changes in place, with no history entry, as it shows or hides. A link to
that address is the default on a wide window and an entry on a compact one,
`fold_own_link` or not. Where the list is a page, the address stays the
list's. `DefaultDetail::in_fragment(on)` chooses either way.

Three options on `DefaultDetail` change what the history holds, each off by
default:

| Option | Effect |
| --- | --- |
| `push_when_narrowed(true)` | narrowing with the default showing pushes it, as an entry |
| `back_leaves(true)` | a detail opened over the default takes the list's place in the history: on a wide window Back from it goes where Back from the default goes, to what is outside the stack or, for a list that isn't the stack's first screen, to the screen under the list. A presenter draws no close button for it on a wide window |
| `fold_own_link(true)` | on a wide window an entry for the default's own path becomes the default, and the URL goes back to the list's |

The reason navigation is a primitive at all: retention policy, screen
scope lifetime, and the outlet's structural swap have to sit next to the
mount machinery. What is *not* in the primitive any more is the
platform-native stack — there is one backend-neutral handler, which is
what keeps behavior uniform across hosts.

### In-page anchors — `view(anchor)` and `#fragment` links

```rust
ui! {
    scroll_view(scroll_padding_top = 72.0) {
        Header()                                   // sticky, 72 px tall
        view(anchor = "team", scroll_margin_top = 8.0) { Team() }
    }
    link(route = HOME, anchor = "team") { text("Our team") }
}
navigate("/about#team");   // another screen's section
navigate("#team");         // a section on the showing screen
```

`view(anchor = "team")` names a section. A URL ending in `#team` scrolls
the nearest vertical scroller around that view until the view's top sits
at the scroller's top:

- **Links.** `link(route = …, anchor = "team")` carries the fragment; its
  web `href` is `/about#team` (the name percent-encoded where it has to
  be). On an `external` link the `anchor` prop is a compile error: put the
  `#fragment` in the URL.
- **Code.** `navigate(url)` takes `path`, `path#name` or `#name` (the
  showing screen) and returns whether a navigator took it. It goes
  through the same routing as an inbound link.
- **First load and deep links.** The launch URL's fragment (a cold start,
  or the page's own URL on web) and a warm deep link's fragment scroll to
  the anchor once its screen has mounted and laid out.
- **Beside presented screens.** A fragment that is the path of a presented
  route opens that screen instead ([Presented screens](#navigation--swap--stack--the-outlet)),
  and `;` joins an anchor to it: `#settings/profile;photo` opens Profile and
  scrolls to `photo`. An anchor followed inside such a screen keeps the
  screen in the address. An app with no presentations sees no change.

**The offset.** Two props move where the anchor stops, with CSS's
meaning, and they add up: `scroll_view(scroll_padding_top = px)` is the
band at the top of the scroller that its content scrolls under (a sticky
header), and `view(scroll_margin_top = px)` is the anchor's own gap above
it. Both are reactive and read when the scroll happens. The header's
height belongs to the scroller because every anchor in it sits under the
same header. The margin is per section. SSR and web also write them as
`scroll-padding-top` / `scroll-margin-top`, so the browser's own jump to
`#team` before hydration stops in the same place.

**Rules.**

- An anchor in a sideways-only scroller moves the vertical scroller
  around it. Its scroller's horizontal offset is left alone.
- The URL keeps the fragment. Going to another screen pushes
  `/about#team`. Going to an anchor on the screen that is already showing
  only scrolls and replaces the current history entry with the fragment,
  so Back doesn't step through sections.
- The scroll waits for its anchor. If the target screen mounts its
  anchor later (after its data loads), the scroll happens when that
  anchor lays out. A navigation without a fragment cancels a pending one,
  and so does Back.
- When two mounted anchors share a name, the one mounted last wins.
- The jump is instant, like the browser's own fragment jump.

**Per backend.** SSR and web emit `id="team"` and the two CSS properties,
so plain `#team` links work before hydration. Native backends keep a
table from name to view and measure both frames in window coordinates
(`absolute_frame`). That covers web, macOS, iOS, Android, Linux,
Windows, the GPU engine, the terminal and the CPU backend. The terminal
and CPU backends lay out when the host composes a frame, so the scroll
runs after the next frame and shows in the one after it; the terminal
measures in layout px (cells times `cell_size`). Roku reports no frames,
so an anchor there sets the URL but doesn't scroll.

**Under `idealyst dev`** the app runs on the dev side and the client lays
out. When the dev side has work waiting for a layout pass (an anchor
scroll, a navigator's scroll restore), it asks the client for a layout
report (`Command::ReportLayout`). After its next pass the client answers
with the window frames of every anchor and scroll view
(`AppToDev::LaidOut`, protocol 38), and the waiting work runs with those
frames. Nothing is reported while nothing waits.

**design-live.** A format-3 `link` with `route` and `anchor` writes
`path#name` as its href (a static export jumps to the section with no
script) and, when clicked, navigates to the route carrying the anchor.
With no navigator to move (a preview, or the route already showing), it
scrolls to the anchor on the screen in place. `anchor` on a link without
`route` is noted and ignored: put the fragment in `url`. Code that
navigates by its own means does the same through
`runtime_vocabulary::handlers::navigate_anchored(anchor, go)`, and
`anchor_href(url, anchor)` builds the href.

Back and Forward restore each entry's scroll position ("Scroll
position" under Navigation above). A history walk is a navigation
without a fragment, so it cancels a pending anchor scroll, and the entry
comes back where it was left, not at its anchor.

### `when` / `switch` — structural conditionals

```rust
pub fn when(cond: impl Fn() -> bool, then: …, otherwise: …) -> Element
pub fn switch<S: PartialEq>(scrutinee: impl Fn() -> S, branches: impl Fn(&S) -> Element) -> Element
```

The framework's two reactive conditionals. `when` is a binary
condition; `switch` keys on any `PartialEq + 'static` value (typically
an enum). Both lower to the scene's **guarded** structural hole
(`runtime_scene::dyn_keyed`), so the key is what decides a rebuild
(`crates/runtime/vocabulary/src/glue.rs::when`/`switch`):

- `when`: rebuilds when the boolean flips. A predicate that reads extra
  signals does not rebuild when only those extras change.
- `switch`: rebuilds only when the new scrutinee fails `PartialEq`
  against the previous. Consequence: `touch()` on a scrutinee signal is
  inert — change the value to force a rebuild.

**State in a hidden branch is gone on toggle.** The outgoing subtree's
`Realized` drops, freeing every signal and effect inside it and running
their cleanups. This is the framework's "dispose on hide" model.
Components that need state to survive visibility hoist it into a parent.

Most authors don't call these directly — the DSLs lower
`if cond.get() { … } else { … }` → `when`, and
`match value.get() { Variant => … }` → `switch`.

These are structural rather than platform primitives: they emit no
capability calls of their own. A hole is realized either anchorless
(spliced into the real parent, when `Host::supports_splice`) or under a
`Host::create_anchor` node — the only host ops involved.

---

## Patterns for building components on top of primitives

Now that you've seen the vocabulary, here's how it actually plays
out when you build something.

### Compose: 95% of components

Most components are pure composition. No new primitive, no new
backend code — just a `#[component] fn` that arranges primitives:

```rust
#[component(children)]
pub fn Card(title: Option<String>, children: Vec<Element>) -> Element {
    ui! {
        view(style = card_outer_style()) {
            if let Some(title) = title.clone() {
                text(style = card_title_style()) { title }
            }
            view(style = card_body_style()) { children }
        }
    }
}
```

`Card` carries no platform-specific code, no backend impl. It
works wherever the primitives it composes work — meaning, every
platform. This is the path you'll take for the overwhelming
majority of UI you build.

### Wrap a primitive with stronger types

The framework's primitives are intentionally generic. Building a
typed wrapper gives you a clean API:

```rust
#[component]
pub fn Avatar(source: AvatarSource, size: f32) -> Element {
    ui! {
        image(src = source.url(), alt = source.label(), style = avatar_style().size(size))
    }
}
```

`Avatar` constrains the `image` primitive's string-typed source to a
type that knows which URLs it owns. Same primitive underneath, much
narrower interface above. Note the component is PascalCase and the
primitive it wraps is snake_case — that separation is what lets a
component library name a component `Image` without shadowing the
primitive.

### Treat a primitive as a slot

`flat_list` and the navigators expose **slot-shaped** APIs — they take
rendering closures (`render`, screen builders) rather than static
children. Components that build on them can layer abstractions on top
without re-implementing the recycling / navigation core:

```rust
#[component]
pub fn UserList(#[prop(static)] users: Signal<Vec<User>>) -> Element {
    ui! {
        flat_list(
            data = users,
            key = |_, u: &User| u.id,
            size = FlatListItemSize::Known(Rc::new(|_, _| 64.0)),
            render = |idx, user: &User| ui! { UserRow(user = user.clone(), index = idx) },
        )
    }
}
```

Same virtualizer underneath. `UserList` is an opinionated wrapper that
fixes the row size, the key, and the row component.

### Build a control out of `Button` + state

Many "controls" (a checkbox-like toggle that looks custom, a
segmented control, a date picker entry point) are really just
styled `Button`s with reactive labels and click handlers. They
don't need their own primitive — they need a component that
composes the primitive smartly:

```rust
#[component]
pub fn Segmented(
    options: Vec<Segment>,
    #[prop(static)] value: Signal<SegmentId>,
    on_change: Rc<dyn Fn(SegmentId)>,
) -> Element {
    ui! {
        view(style = segmented_container_style()) {
            for (i, opt) in options.iter().enumerate() {
                button(
                    label = opt.label.clone(),
                    on_click = {
                        let (id, pick) = (opt.id, on_change.clone());
                        move || pick(id)
                    },
                    style = segment_style()
                        .selected(value.get() == opt.id)
                        .position(position_for(i, options.len())),
                )
            }
        }
    }
}
```

The `for` lives **inside** `ui!` — the macro splats the siblings flat and
sees the reactive reads in the loop body. Building a `Vec<Element>`
outside the macro and splatting it in would defeat that.

No new primitive. The "segmented control" experience is the
component's job; the buttons, click handling, layout — all
primitives.

### Build a control out of `Graphics`

Sometimes a "control" really needs to render custom visuals — a
spinner with a non-platform animation, a sparkline, a color picker
canvas, a chart. `Graphics` is where you go:

```rust
#[component]
pub fn Sparkline(#[prop(static)] data: Signal<Vec<f32>>) -> Element {
    let renderer = Rc::new(RefCell::new(None::<RendererState>));
    ui! {
        graphics(
            on_ready  = { let r = renderer.clone(); move |evt| { *r.borrow_mut() = Some(setup(evt)); } },
            on_resize = { let r = renderer.clone(); move |evt| { /* … */ } },
            on_lost   = { let r = renderer.clone(); move || { *r.borrow_mut() = None; } },
        )
    }
}
```

The renderer state is held in a plain `Rc<RefCell<_>>` captured by the
callbacks — GPU state isn't reactive, so it doesn't need a signal, and
this keeps the lifetime tied to the closures the component owns.

The framework gives you a real platform surface; your code does
the drawing. The component is still pure-Rust; it works on every
platform that implements `Graphics`.

### When should you add a primitive?

You almost shouldn't. The right test is: **is the behavior something
that fundamentally has to come from the platform, and that no
composition of existing primitives can express?**

- A "card with a title and body" — compose `view`s and `text`.
- A "video player with custom controls" — compose the video SDK's tag +
  `button`s + `slider`. Don't add a primitive.
- A "fancy custom-rendered chart" — compose `graphics`. Don't add a
  primitive.
- A "platform-native segmented control" — *maybe* a primitive, if the
  design system actually requires native iOS/Android segmented
  behavior. Usually you'd build it as a component out of `button`s and
  live with the small native-feel sacrifice.
- A "native date picker UI" — probably a primitive, because the
  platform date pickers are massive, opinionated, and not
  realistically expressible in primitives.

If you do conclude that you need one: the path is a payload struct, a
mount handler registered on the `Registry`, and — if it needs platform
work the existing capability traits can't express — new capability
methods with a documented default, implemented in every backend you care
about. Peripheral features should take the third-party route instead: a
payload plus a handler registered at the boot seam, shipped as its own
crate, with no framework change at all. See
[`backend.md`](./backend.md) for the capability contract and
[`external-export.md`](./external-export.md) for the registration seam.

The framework's posture: keep the primitive set small enough that
every backend can plausibly implement all of it, and rich enough
that components don't have to fight to express what they want.
You should rarely need to expand it.

---

## A quick exercise

A useful test of whether the framework's vocabulary fits your
mental model: pick a UI you'd want to build and decompose it.

> **A login screen with email, password, "remember me" toggle, and a
> submit button. Errors appear below each field; the submit button
> disables while the request is in flight.**

- Outer layout: `view` (with vertical flex style).
- "Email" label + field: `text` + `text_input` (controlled, bound to a
  `Signal<String>`).
- Per-field error message (conditional): reactive
  `if email_error.get().is_some()` → `text { … }` → lowers to `when`.
- "Password" — same as email.
- "Remember me" toggle: `toggle`.
- Submit button: `button` with a reactive
  `disabled = move || submitting.get()`.
- Loading state (if needed): `activity_indicator` inside a reactive
  `if submitting.get() { … }`.

No primitive missing. The form's *behavior* (validation rules,
submit flow, error mapping) is your component code. The framework
gives you the structural pieces and gets out of the way.

This decomposition exercise is genuinely the most useful tool for
deciding what the framework owes you: if every UI you can imagine
maps onto the primitives + components without forcing a primitive,
the vocabulary is the right size. If something forces a new
primitive, the framework has a missing piece and we want to know
about it.
