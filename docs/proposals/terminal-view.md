# Proposal: what a terminal view needs (LumiTask #3034)

> **Status: accepted; being built.** Parts 3 (`FontFamily::Monospace`, the
> shared stack parser, the bundled mono face) and 2 (`font_metrics`, every
> backend) are built; see `docs/fonts.md`. Part 1's vocabulary, Robot and
> remote-codec side is built; the backends are being added one by one (the
> table in `docs/primitives.md` says which). The text event's source enum
> is `TextEventSource`, not `TextSource` as written below:
> `runtime_shared::TextSource` already names a text's content source.
> Filed by ade for the terminal
> tab in its preview pane (ade #3032). Nicho chose on 2026-12-13 to settle the
> API before any code, and answered the open questions the same day (see
> [Answers](#answers)).

ade draws a terminal itself: a VT parser fills a cell grid, and each row is
one `styled_text`. It works around three gaps, all marked `#3034` in
`ade/app/src/screens/terminal.rs`:

1. **Keys.** A plain `view` can't take keyboard focus or hear keys. ade
   puts a 1×1, opacity 0 `text_area` in the terminal, focuses it on a
   press, sends each key from its `on_key_down` (returning
   `PreventDefault`), and sends and clears whatever text lands in its value
   (a paste, an input method's text).
2. **Cell size.** Nothing reports a font's advance width, so ade lays out a
   hidden run of 100 `M`s and divides its `on_layout` width by 100.
3. **A monospace family.** ade names
   `FontFamily::System("ui-monospace, SFMono-Regular, Menlo, Consolas, monospace")`.
   Whether that resolves to a fixed-pitch face depends on the backend (see
   [part 3](#3-fontfamilymonospace)).

This proposal covers each, and says where a terminal component would live.

Not to be confused with `crates/backend/terminal`, the backend that draws an
idealyst app *into* a terminal (crossterm). That backend appears below only
as one more backend that implements the new capabilities.

---

## 1. A focusable view that hears keys and text

### What exists today

| Piece | Where | What it does |
| --- | --- | --- |
| `text_input` / `text_area` `.on_key_down(KeyEvent -> KeyOutcome)` | `vocabulary/src/builders/widgets.rs`, `runtime_shared::primitives::key` | Every key press while the field has focus, before the field types it. Web `KeyboardEvent.key` vocabulary, `composing`, `source`. |
| `text_input` / `text_area` `.on_paste(PasteEvent)` | `runtime_shared::paste` | Pasted **files and images** only; pasted text is typed by the field. |
| `TextInputHandle::focus()` / `TextAreaHandle::focus()` | `runtime_shared::primitives::{text_input,text_area}` | Take focus; attach-safe. |
| `view(on_focus = …)` | `InputOps::install_focus_handler` | Focus-**within**, keyboard focus only (`:focus-visible`). The view itself is never a tab stop. |
| `on_key` / `add_key_listener` / `key_state()` | `runtime_shared::key_input`, `AppEnvOps::set_keyboard_sink` | App-wide key downs and ups, whoever has focus. No text, no IME. |
| `text_entry_focused()` / `TextEntryFocus` | `runtime_shared::focus` | "Is someone typing?", so bare-key shortcuts stand down. |
| Robot key dispatch | `vocabulary/src/robot/key.rs` | Focused field's `on_key_down`, then app listeners, then Escape-to-dismiss. |

App-level `on_key` is not enough for a terminal: it hears keys wherever focus
is, it has no text path (an input method's commit, dictation, a paste), and
on iOS and Android it only sees hardware keys.

### Author API

Four additions to `view`, all optional, all attached only when given ([idealyst-components](../../.claude/skills/idealyst-components/SKILL.md) §9.6):

```rust
ui! {
    view(
        style = TermBox(),
        focusable = true,                 // a tab stop; a press focuses it
        on_key_down = on_key,             // Fn(&KeyEvent) -> KeyOutcome
        on_key_up = on_key_up,            // Fn(&KeyEvent) -> KeyOutcome
        on_text = on_text,                // Fn(&TextEvent)
        on_focus_change = move |f| focused.set(f),  // Fn(bool), this view's own focus
        bind = term_ref,                  // Ref<ViewHandle>
    ) {
        for i in shown, key = i { Row(line = lines[i]) }
    }
}

// Elsewhere (a toolbar button, a tab switch):
term_ref.with(|h| h.focus());
```

```rust
/// Text the user put into a focused text-taking view: a typed character
/// whose key down was not prevented, an input method's commit, dictation,
/// or a paste.
#[non_exhaustive]
pub struct TextEvent {
    pub text: String,
    pub source: TextSource,   // Typed | Ime | Paste | Dictation
}
```

What each piece means:

- **`focusable = true`** makes the view a keyboard tab stop and lets a
  pointer press on it take focus. Without it, `on_key_*` and `on_text` never
  fire (the view can't be focused). A `Value<bool>`, so it can be turned off
  live (a terminal whose shell exited).
- **`on_key_down` / `on_key_up`** reuse `KeyEvent` and `KeyOutcome` exactly
  as the text fields do. `selection_start`/`selection_end` are `0` on a
  view. `PreventDefault` on a down stops the platform's default for that key:
  focus traversal for Tab, the page scrolling for Space and arrows on web,
  and the key becoming text.
- **`on_text`** is what makes the view a *text client*: the platform's
  input method, soft keyboard and paste are routed to it. A key down that
  was not prevented and produces a character arrives here as `Typed` text.
  A view with `on_key_down` but no `on_text` hears keys only, and never
  raises a soft keyboard. ade's terminal would prevent every key it
  translates (Enter, arrows, Ctrl+letters) and send printable characters
  from `on_text`, which also gets IME commits and pastes right with no
  special case.
- **`on_focus_change`** reports this view's own focus, whatever moved it
  (press, Tab, `focus()`). It is separate from the existing `on_focus`,
  which is focus-within and keyboard-only by design (it drives focus
  rings). A terminal needs it to draw a filled or hollow cursor.
- **`ViewHandle::focus()` / `blur()`** move focus programmatically, with the
  same attach-safe rule as `TextInputHandle::focus` (a focus before attach
  waits for attach; a blur cancels it). A no-op on a view that isn't
  `focusable`.

### Ordering with the rest of the key paths

One order on every backend, the one text fields already follow:

1. The focused view's `on_key_down` / `on_key_up`.
2. The app's `on_key` listeners (`KeyboardSink`). They still hear a key the
   view prevented, as with fields today (a `document` listener on web does).
3. If nothing prevented it: Escape-to-dismiss, then the platform default
   (Tab moves focus, a character becomes `on_text`).

Other rules:

- **`text_entry_focused()`** is `true` while a view with `on_text` holds
  focus, so app shortcuts on bare keys stand down while the user types into
  a terminal. A keys-only focusable view does not count (a game board wants
  its `T` shortcut to keep working).
- **Escape.** A view that prevents Escape (vi in a terminal) keeps the
  overlay open. That is the rule fields already follow.
- **`preserves_focus`** containers keep working: pressing a button inside a
  `preserves_focus` subtree doesn't blur the terminal.
- **Robot.** `robot/key.rs` dispatch learns the focused view's handlers the
  same way it learns a field's (its `KeyTarget`), and `type_text` delivers
  `on_text`. `focus` on a focusable view calls `ViewHandle::focus`.

### Core vocabulary, not a Registry extension

§3 keeps the builtin set to the lowest primitives. This adds no primitive:
it adds props to `view`, beside `on_touch`, `on_wheel`, `on_hover` and
`on_focus`, through the same `InputOps` capability. It has to be core
because what it touches only the backend owns:

- the toolkit's focus chain (first responder, `tabindex`, GTK focus,
  Win32 focus, the GPU host's own focus tracking);
- the order of a view's key handler against the app's key sink. On macOS
  one `NSEvent` monitor runs both, since AppKit gives separate monitors no
  defined order;
- the platform text-input client (`NSTextInputClient`, `UIKeyInput`,
  `InputConnection`, `GtkIMContext`, IMM32/TSF, winit IME), which is how
  input methods and soft keyboards reach anything.

A Registry payload can mount a native view, but it can't join the
framework's focus order, the robot's key dispatch or `text_entry_focused`
without reaching into each of those. A separate `key_surface` primitive was
considered and rejected for the same reasons `interaction-events.md` rejected
`Touchable`: it would be a view with listeners, doubling the surface.

### Capability methods

On `InputOps` (all default no-op, so a backend without keyboard focus still
compiles and renders the view as a plain view):

```rust
fn set_focusable(&mut self, node: &Self::Node, focusable: bool);
fn install_key_handlers(&mut self, node: &Self::Node, down: Option<KeyDownHandler>, up: Option<KeyUpHandler>);
fn install_text_handler(&mut self, node: &Self::Node, handler: TextHandler);
fn install_own_focus_handler(&mut self, node: &Self::Node, handler: FocusHandler);
```

and on `ViewOps`: `focus(&dyn Any)` / `blur(&dyn Any)` for `ViewHandle`.
Handlers are scope-guarded like the field ones (`callback_guard.rs`: a dead
scope answers `KeyOutcome::Default`).

### Per backend

| Backend | Focus and keys | Text (`on_text`) |
| --- | --- | --- |
| **Web** | `tabindex="0"` on the div; `keydown`/`keyup` listeners on it; `pointerdown` focuses (a div with `tabindex` already does); `preventDefault` from the outcome. `focus` / `blur` events drive `on_focus_change`. | A plain div gets no IME, no soft keyboard and no `paste` text it can trust. When `on_text` is set, the backend puts one hidden, `aria-hidden` `<textarea>` inside the view and moves focus into it: `beforeinput` / `compositionend` / `paste` (`clipboardData.getData("text")`) become `TextEvent`s and the textarea is cleared after each. This is ade's workaround, done once in the backend and invisible to authors. |
| **iOS** | A `UIView` subclass with `canBecomeFirstResponder = YES` when focusable; `pressesBegan`/`pressesEnded` give hardware keys with modifiers (the code the app key responder already has). A tap makes it first responder. | Adopt `UIKeyInput` (`insertText:`, `deleteBackward`, `hasText`) when `on_text` is set: that is what raises the soft keyboard. `insertText:` → `on_text`; `deleteBackward` → an `on_key_down` of `"Backspace"` with `source: SoftKeyboard`. Paste: `paste:` via `canPerformAction`, reading `UIPasteboard`. Full `UITextInput` (marked text) is only needed for inline IME composition; see open question 4. |
| **Android** | `setFocusable(true)` + `setFocusableInTouchMode(true)`; `View.OnKeyListener` for `ACTION_DOWN`/`ACTION_UP`, normalized by the existing `RustKeyListener.kt` table. | `onCreateInputConnection` returning a `BaseInputConnection` (`TYPE_NULL` keeps the IME from predicting, as terminals on Android do): `commitText` → `on_text`, `deleteSurroundingText` → Backspace. `InputMethodManager.showSoftInput` on focus. Paste comes through `commitText` from the IME's clipboard, or the long-press menu. |
| **macOS** | An `NSView` subclass returning `acceptsFirstResponder = YES`; `mouseDown` makes it first responder. Keys go through the backend's single key monitor, which already runs field handler then sink: it gains "first responder is a focusable view". | Implement `NSTextInputClient` (`insertText:replacementRange:`, `setMarkedText:…`) and call `interpretKeyEvents:` for unprevented keys, which is how AppKit runs the input method. `paste:` from the Edit menu reads `NSPasteboard` through the clipboard SDK's macOS function ([AGENTS.md](../../AGENTS.md) §7a). |
| **Linux (GTK4)** | `set_focusable(true)` + `set_can_focus`; a `GtkEventControllerKey` on the widget; a `GtkGestureClick` that grabs focus. | `GtkIMMulticontext` attached to the key controller (`set_im_context`): `commit` → `on_text`. Paste: a `Ctrl+Shift+V` / Edit menu action reading `Gdk.Clipboard` text through the clipboard SDK. |
| **Windows** | The view's HWND gets `WS_TABSTOP`; `WM_LBUTTONDOWN` → `SetFocus`; `WM_KEYDOWN`/`WM_KEYUP` already pass the host's pump, which now routes them to the focused view first. | `WM_CHAR` (with surrogate pairs joined) → `Typed`; `WM_IME_COMPOSITION` with `GCS_RESULTSTR` → `Ime`; paste reads `CF_UNICODETEXT` through the clipboard SDK. |
| **GPU engine** (`gpu-backend/engine`) | The engine already tracks focus for its own text fields; a focusable view becomes a focus target in the same table, Tab order included, and a pointer down on it focuses it. Keys from `Host::key` go to the focused view's handlers before the keyboard sink. | Text arrives from the host as winit `KeyEvent.text` and `Ime::Commit`; the engine routes it to the focused view. `Ime::Preedit` is held as composition (open question 4). |
| **GPU hosts** (winit desktop, iOS and Android shells, web canvas) | Nothing new per host for keys: each already feeds `Host::key`. | Each host must enable IME for the focused text client: winit `set_ime_allowed(true)` and `set_ime_cursor_area`; the iOS and Android shells raise their native keyboard the way they already do for a focused GPU text field. The web canvas host (`gpu-backend/host/web`) has no IME path of its own that I found; it needs one (a hidden input, as the DOM backend uses) for `on_text` and for its own text fields alike. |
| **Terminal backend** (crossterm) | The backend's focus ring gains views; keys go to the focused one. | crossterm key events with a character → `Typed`; bracketed paste (`Event::Paste`) → `Paste`. |
| **SSR** | Renders `tabindex="0"` when focusable; no handlers. | Nothing. |
| **runtime-server (wire)** | New `Command`s carry `focusable` and "has key/text handlers"; events come back as `AppToDev` messages. `PreventDefault` can't cross the wire synchronously, so the client prevents by a declared policy (open question 3). | Same, as text events. |

### Tests

- **Vocabulary, mock backend** (`crates/dev/mock-backend`): the view handler
  calls `set_focusable` / `install_key_handlers` / `install_text_handler`
  only when the prop is given; `focusable` as a `Value` re-applies; dead
  scope answers `Default`.
- **Ordering:** a focused view's handler runs before `on_key` listeners;
  listeners still hear a prevented key; Escape-to-dismiss skipped when the
  view prevents it (`escape_dismiss` tests).
- **`text_entry_focused`** true for an `on_text` view, false for a keys-only
  one, released when the focused view unmounts.
- **Robot:** `robot/key.rs` dispatch reaches a focused view; `type_text`
  delivers `on_text` (this is also how backends without `native_key` get
  covered).
- **Per backend:** a native key injection (`native_key`) reaches the view's
  handler and `PreventDefault` suppresses the default (Tab doesn't move
  focus). Web: wasm test that a paste and a `compositionend` reach `on_text`
  once and the inner textarea is left empty. GPU engine: headless test that
  `Ime::Commit` reaches the focused view.
- **Regression for ade's case:** a test that a press on a focusable view
  takes focus without an extra element, named after the bug it prevents.

---

## 2. Font metrics

### What exists today

Every backend measures text internally for layout (`LayoutTree::set_text_measure_fn`,
`TextStore::measure` in the GPU engine, `measure_text_gdi` on Windows,
`text::measure` on GTK, `measure_textview` on Android, the browser's own
layout on web). None of it reaches authors. The only route is what ade does:
lay out a hidden text and read `on_layout`.

### Author API

```rust
use idealyst::{font_metrics, FontSpec, FontFamily};

let m = font_metrics(FontSpec {
    family: FontFamily::Monospace,
    size: 12.5,
    ..FontSpec::default()          // weight Normal, style Normal
});

let grid = memo(move || {
    let m = m.get()?;               // None until the font is ready
    let (w, h) = area.get();
    Some(((w / m.advance).floor() as usize, (h / m.line_height).floor() as usize))
});
```

```rust
#[non_exhaustive]
pub struct FontMetrics {
    /// Advance of one `M` (for a monospace face, every cell's width), px.
    pub advance: f32,
    /// What a `text` in this font lays a line out at, px: the same number
    /// the text primitive uses, so rows line up with real text.
    pub line_height: f32,
    pub ascent: f32,
    pub descent: f32,
    /// Whether the resolved face is fixed-pitch.
    pub monospace: bool,
    /// The family the backend resolved to (for diagnostics and tests).
    pub resolved_family: String,
}
```

`font_metrics(spec) -> ReadSignal<Option<FontMetrics>>`:

- **A signal, not a plain return.** On web a font may still be loading; a
  `Typeface` registers asynchronously; under `idealyst dev --runtime-server`
  the app runs in a sidecar and can't ask the client a synchronous question.
  The signal is `None` until the backend answers and updates when fonts
  change (web `document.fonts` `loadingdone`, a typeface registered later,
  the system font scale on platforms that apply it to `font_size`).
- **Numbers match what `text` draws.** The backend measures with the same
  font resolution and line height its text primitive uses. The test below
  holds every backend to that.
- **Only metrics, no `measure_text(text)`.** A width for arbitrary text
  isn't needed for a grid, and for real text a laid-out `text` with
  `on_layout` is exact (wrapping, fallback, shaping). Open question 2.

### Core, as a backend capability

Only the backend knows which face a family resolves to and how it lays a line
out; the GPU backend owns its own font system. So it is a backend capability
(`TextOps::font_metrics(&self, &FontSpec) -> Option<FontMetrics>` plus a
"fonts changed" notification), wrapped in a signal by the vocabulary. It is
not a platform service in the §7a sense (the GPU backend on macOS must answer
from its own `fontdb`, not from Core Text), so it doesn't go in an SDK crate.

### Per backend

| Backend | How |
| --- | --- |
| **Web** | An offscreen canvas 2D context: `ctx.font = "<weight> <style> <size>px <family stack>"`, `measureText("M").width`, `fontBoundingBoxAscent/Descent`. `line_height` from the same rule the backend's text CSS uses. Re-measure on `document.fonts.onloadingdone`. |
| **iOS / macOS** | Shared in `backend/apple/core`: resolve the `CTFont` the text path resolves (`parse_font_stack`), `CTFontGetAdvancesForGlyphs` for `M`, `CTFontGetAscent/Descent/Leading`. |
| **Android** | A `Paint` with the `Typeface` the text path resolves and `setTextSize` in px: `measureText("M")`, `getFontMetrics()`; divide by density for logical px. |
| **Linux (GTK4)** | A `pango::Layout` of `M` with the widget's font description: `pixel_extents` for the advance; `FontMetrics` ascent/descent; `line_height` from the layout. |
| **Windows** | `GetTextExtentPoint32W` on `M` and `GetTextMetricsW` with the `HFONT` `font.rs` builds (DirectWrite equivalents if the backend moves to it). |
| **GPU engine** | `cosmic-text`: shape `M` with the resolved `Family` (`resolve_stack`), read the glyph's advance and the buffer's line height. Same `FontSystem`, so the hosts need nothing. |
| **Terminal backend** | `advance = 1`, `line_height = 1`, `monospace = true` (one cell). |
| **SSR** | `None`. The client hydrates and answers. |
| **runtime-server** | A request (`Command::QueryFontMetrics { id, spec }`) and an `AppToDev::FontMetrics { id, metrics }` reply fill the signal. |

### Tests

- **Parity test per backend:** for a few specs, `100 × advance` is within
  1 px of the laid-out width of a `text` of 100 `M`s in the same style, and
  `line_height` equals one line's laid-out height. This is the check that
  keeps metrics and text in step; it runs in each backend's test harness
  (native-parity for the natives, wasm tests for web, headless for GPU).
- Vocabulary: the signal starts `None`, fills, and updates on the "fonts
  changed" notification; dropped with its scope.
- Wire round trip in `crates/dev/wire` tests.

---

## 3. `FontFamily::Monospace`

### What exists today

`FontFamily` has `System(String)` (a CSS-style name or stack) and
`Typeface(...)`. How a stack like ade's resolves:

| Backend | Today |
| --- | --- |
| Web | The browser resolves the stack. Fine. |
| iOS / macOS | `apple/core/src/styled_text.rs::parse_font_stack` maps `monospace`/`ui-monospace` to a system mono face (Menlo / SF Mono). Fine. |
| Windows | `font.rs::resolve_family_stack` maps generics to `MONOSPACE_FACES` (Consolas first). Fine. |
| GPU engine | `text.rs::resolve_stack` maps generics to fontdb's `Family::Monospace`, pointed at the first installed face in `MONOSPACE_FACES` by `install_generic_families`. Fine **where the system scan finds one** (macOS, Windows, Linux). The only bundled face is Inter, so where no system mono face is loaded (the web canvas host, where wasm has no system fonts, and the iOS and Android shells if their scan finds none) monospace falls back to fontdb's default, a proportional face. ade's terminal on the web GPU host would then draw ragged columns. |
| Android | **Inconsistent.** `styled_text` runs map a stack containing `monospace` to the `monospace` family alias. A plain `text` hands the whole stack to `Typeface.create(name, style)`, which doesn't know `"ui-monospace, SFMono-Regular, …"` and returns the default sans face. |
| Linux (GTK4) | The stack goes to Pango as-is. Pango takes comma-separated family lists and fontconfig aliases `monospace`, so it resolves; `ui-monospace` is skipped. Works, by luck of Pango's syntax. |

### Author API

```rust
pub enum FontFamily {
    System(String),
    Typeface(Typeface),
    /// The platform's fixed-pitch face: SF Mono/Menlo, Consolas, Roboto
    /// Mono/Droid Sans Mono, DejaVu Sans Mono, or the GPU engine's bundled
    /// face where none is installed.
    Monospace,
}
```

```rust
style! { pub TermText<T> { base(_) { font_family: FontFamily::Monospace, font_size: 12.5 } } }
```

- `"monospace"` as a string literal in a style keeps working (it is still a
  `System` stack); the variant is the typed, discoverable spelling.
- Serde (`remote-serde`): serialized as the string `"monospace"`, which every
  backend resolves, so the wire format doesn't change.

### One stack parser for every backend

Today four backends each parse stacks their own way and Android has two.
Per §7, the fix is one shared resolver: `runtime_shared::font_stack::parse(&str) -> Vec<StackEntry>`
with `StackEntry::{Monospace, SansSerif, Serif, Named(String)}`, moved up
from `apple/core`'s `parse_font_stack`. Every backend maps `Monospace` (the
variant and the generic in a stack) through it. That fixes Android's plain
`text` and makes GTK's behavior deliberate rather than accidental.

### The GPU engine needs a bundled mono face

Where there are no system fonts, the engine has to carry one. Candidates
(all permissively licensed): **JetBrains Mono** (OFL, ~270 KB regular,
good box-drawing coverage), **DejaVu Sans Mono** (Bitstream Vera licence,
~340 KB, wide coverage), **Noto Sans Mono** (OFL, ~500 KB). A subset to
Latin + box drawing + block elements is ~60–90 KB. It is installed as the
last entry of `MONOSPACE_FACES`, so an installed system face still wins.
Whether it is always bundled or behind a feature is open question 1.

### Tests

- Shared parser unit tests (the `apple/core` ones move with it).
- Per backend: a `text` styled `FontFamily::Monospace` resolves to a face
  whose `FontMetrics::monospace` is `true` (this uses part 2's capability).
- GPU engine: with only Inter and the bundled face loaded (no system scan),
  `resolve_stack("monospace")` and `FontFamily::Monospace` pick the bundled
  face; `i` and `M` have equal advances.
- Android regression: a plain `text` with ade's exact stack gets the
  monospace typeface (`regression_android_text_font_stack_falls_to_sans`).

---

## 4. A terminal component

It fits as an **SDK crate**, `crates/sdk/client/terminal` (crate name
`terminal`, no prefix), built only from parts 1–3 plus `styled_text`. It
needs no backend code, so per §3 it doesn't belong in the vocabulary, and it
isn't a Registry payload either: there is no native terminal widget to mount
on most platforms.

The shape, not a design:

- A VT parser and screen model (cell grid, scrollback, modes such as
  application cursor and bracketed paste). ade's `term::Screen` is a working
  start; the `vte` crate is the usual parser.
- I/O is the app's: the component takes bytes in (`feed(&[u8])`) and hands
  bytes out (keys, pastes, replies to queries) and size changes through
  callbacks. ade's WebSocket, crewforge's boxes and a local PTY all plug in
  the same way.
- Drawing as ade does it (one `styled_text` per row) works when every glyph
  has the cell's advance. Wide characters (CJK, some emoji) and fallback
  faces break that; the component would place each run at `column × advance`
  rather than trusting the run's own width.
- Selection and copy, links, and a GPU fast path (drawing the grid directly)
  are later questions, for when it's built.

---

## Open questions

1. **The GPU engine's bundled mono face.** Always bundled (every GPU app
   pays ~60–90 KB subset, more for full coverage, including wasm), or behind
   an engine feature an app turns on? *Recommendation:* a subset of JetBrains
   Mono, bundled by default on the web canvas host and the iOS and Android
   shells (where system lookup can miss), and not on desktop hosts, where the
   system scan finds one.
2. **`measure_text(text, style)` as well as `font_metrics`?** *Recommendation:*
   `font_metrics` only for now; a laid-out `text` with `on_layout` is exact for
   real text, and a sync `measure_text` can't work over runtime-server.
3. **`PreventDefault` over runtime-server.** The view's handler runs in the
   sidecar, too late to prevent the client's default. *Recommendation:* a
   declared rule: a view with `on_text` prevents every key's
   default on the client (it owns its keys) except Tab while not handled and
   the platform's shortcut chords (⌘C/⌘V/⌘Q); keys-only views prevent
   nothing. Documented as a dev-mode limit.
4. **Inline IME composition.** Is commit-only text enough (the input method's
   candidate window shows the composing text, and the view only gets the
   result), or should `on_text` also report the composing text so the view can
   draw it inline? *Recommendation:* commit-only now. `TextSource` is
   `non_exhaustive`, so a `Composing` event can come later without a break.
5. **Name of the own-focus callback.** `on_focus` is taken (focus-within,
   keyboard-only, for focus rings). *Recommendation:* `on_focus_change(bool)`
   for this view's own focus, any cause. Alternative: change `on_focus` to
   any-cause, which breaks the focus-ring use.
6. **Scope of the terminal SDK.** *Recommendation:* the framework ships parts
   1–3; the `terminal` SDK is filed as its own Feature Request and built when
   a second app (crewforge's boxes) needs it, starting from ade's `term`
   module.

## Answers

Nicho, 2026-12-13, in answer to the questions above. He took every
recommendation:

1. **Mono face:** bundle a JetBrains Mono subset by default on the web canvas
   host and the iOS and Android GPU shells; desktop hosts use the system face.
2. **Metrics:** `font_metrics` only. No `measure_text(text)`.
3. **runtime-server:** a view with `on_text` prevents every key's default on
   the client except Tab and the platform's shortcut chords; keys-only views
   prevent nothing.
4. **IME:** commit-only text now; inline composition later, through the
   `non_exhaustive` `TextSource`.
5. **Naming:** `on_focus_change(bool)` for the view's own focus; `on_focus`
   stays focus-within.
6. **Terminal SDK:** its own Feature Request, built later, when a second app
   needs it, starting from ade's `term` module.
