//! Hand-curated registration table for [`PrimitiveEntry`].
//!
//! Lives in this crate (not the runtime) because `PrimitiveEntry`'s
//! private `_seal: ()` field can only be constructed inside this crate's
//! privacy boundary. That's the lock — third-party crates can read every
//! `pub` field but cannot submit their own entries.
//!
//! Most entries correspond 1:1 to a builtin vocabulary primitive, but the
//! table is keyed by the author-facing `ui!`/`jsx!` TAG (see
//! `canonical_primitive` in `crates/runtime/macros-parse/src/primitives.rs`),
//! not by the primitive. So it also carries COMPOSITIONS that are real tags
//! yet have no primitive of their own — `overlay` / `anchored_overlay` lower
//! to a portal item. Conversely, a few entries are NOT author tags
//! (`portal`, `switch`, `repeat`); they're catalogued with a caveat steering
//! to the tag that is. `catalog_primitives_match_the_ui_tag_table` pins
//! both directions, so a primitive cannot be catalogued without a tag (or
//! a stated reason it has none).
//!
//! Each tagged primitive's prop NAMES are pinned to the `ui!` prop
//! surface by `regression_3902_catalog_props_match_the_inline_prop_surface`
//! (`runtime-macros-expand`, ui.rs), which in turn is pinned to the glue
//! setters. Prop types and docs are hand-kept: the design manifest
//! classifies each prop by its `type_str`, so write the glue setter's real
//! parameter type. A `ref` row means the tag takes `bind = r`.
//!
//! Other drift between this table and the framework is caught by the
//! `.claude/audits/mcp-catalog-drift.md` audit. The emission/round-trip
//! coverage lives in `tests/registers_component.rs`, which asserts a core
//! subset is present rather than an exhaustive match — precisely so
//! tag-only compositions like `overlay` can be listed.

use crate::{PrimitiveCategory, PrimitiveEntry, PropFieldSpec};

const ALL_BACKENDS: &[&str] = &["ios", "android", "web", "macos"];

/// The `(primitive, prop)` pairs read once, when the primitive mounts
/// (docs/specs/3868-design-primitives.md §9.5, D-38). Every other value
/// prop of a primitive takes a signal or closure and updates in place.
/// `"*"` stands for every primitive.
pub const SET_ONCE_PROPS: &[(&str, &str)] = &[
    ("*", "test_id"),
    ("view", "anchor"),
    ("view", "container"),
    ("icon", "draw_in"),
    ("icon", "animate"),
    ("image", "loading"),
    ("image", "fetch_priority"),
    ("text_input", "autofocus"),
    ("scroll_view", "horizontal"),
    ("scroll_view", "axis"),
    ("overlay", "layer"),
    ("anchored_overlay", "target"),
    ("anchored_overlay", "layer"),
    ("flat_list", "axis"),
    ("flat_list", "anchor"),
    ("text_area", "autofocus"),
    ("text_area", "code_mode"),
];

/// Whether `prop` of `primitive` is in [`SET_ONCE_PROPS`].
pub fn is_set_once(primitive: &str, prop: &str) -> bool {
    SET_ONCE_PROPS
        .iter()
        .any(|&(p, name)| name == prop && (p == "*" || p == primitive))
}

const COMMON_STYLE_FIELD: PropFieldSpec = PropFieldSpec {
    name: "style",
    type_str: "Option<StyleSource>",
    doc: "Optional reactive style binding. Applied via an independent `Effect` so a content change doesn't re-fire the style effect.",
    constraint: "",
};
const COMMON_ACCESSIBILITY_FIELD: PropFieldSpec = PropFieldSpec {
    name: "accessibility",
    type_str: "AccessibilityProps",
    doc: "Per-primitive accessibility prop bag (label, role override, traits, hint). Default infers everything from the primitive type.",
    constraint: "",
};
const COMMON_REF_FILL_FIELD: PropFieldSpec = PropFieldSpec {
    name: "ref",
    type_str: "Option<Ref<...Handle>>",
    doc: "Optional `Ref` slot the framework fills with the primitive's native handle on mount. Spelled `bind = r` inline in `ui!` (`ref={r}` in `jsx!`), or `.bind(r)` chained after the call.",
    constraint: "",
};

inventory::submit! {
    PrimitiveEntry {
        name: "view",
        pascal_name: "View",
        docs: "Container primitive — holds zero or more child primitives in a layout box. Maps to UIView (iOS), FrameLayout (Android), <div> (web), and NSView (macOS). Supports per-side safe-area opt-in via `safe_area`, container queries via `container = true`, keyboard focus of its own via `focusable` (then `on_key_down`/`on_key_up`/`on_text`/`on_focus_change`), raw touch via `on_touch`, wheel via `on_wheel`, hover via `on_hover`, keyboard focus-within via `on_focus`, and OS file drops via `on_file_drop` — all inline props. Like every primitive, `view` rejects a prop it does not have at compile time (a typo like `on_tuch` is an error naming the valid props), where it used to drop it silently.",
        props: &[
            PropFieldSpec {
                name: "children",
                type_str: "Vec<Element>",
                doc: "Child primitives, written inline in the `{ ... }` block inside `ui!` (`for` / `if` / `match` included).",
                constraint: "",
            },
            COMMON_STYLE_FIELD,
            COMMON_REF_FILL_FIELD,
            PropFieldSpec {
                name: "safe_area",
                type_str: "impl IntoValue<SafeAreaSides>",
                doc: "Per-side opt-in for system safe-area inset padding. Reactive to orientation flips. Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "on_touch",
                type_str: "Fn(&TouchEvent) -> TouchResponse",
                doc: "Optional raw-touch handler. Author-level novel gesture surface — bubbles via the `consumed` flag.",
                constraint: "inline prop or builder method `.on_touch(..)`",
            },
            PropFieldSpec {
                name: "on_wheel",
                type_str: "Fn(&WheelEvent) -> TouchResponse",
                doc: "Mouse-wheel / trackpad scroll delivered to this view (desktop + web).",
                constraint: "inline prop or builder method `.on_wheel(..)`",
            },
            PropFieldSpec {
                name: "on_hover",
                type_str: "Fn(bool)",
                doc: "Pointer enter (`true`) / leave (`false`). No-op on touch-only backends.",
                constraint: "inline prop or builder method `.on_hover(..)`",
            },
            PropFieldSpec {
                name: "on_focus",
                type_str: "Fn(bool)",
                doc: "Keyboard focus entered (`true`) / left (`false`) this view or any descendant — focus-WITHIN, so a wrapping view hears the buttons inside it without becoming a tab stop itself. Counts keyboard focus only (Tab, programmatic focus — the focus a ring shows, CSS `:focus-visible`); a click that focuses a button does not fire it, a text field fires on any focus. Fires only on transitions. What can take keyboard focus is the platform's: pressables/buttons/inputs on web; pressables (Tab with Full Keyboard Access) and text inputs on macOS; native controls and text inputs on Linux (a `pressable` is not a focus target there); text inputs on Windows and iOS; text inputs and keyboard/D-pad-focused pressables on Android. Never fires on the GPU, terminal and SSR backends.",
                constraint: "inline prop or builder method `.on_focus(..)` — also on `pressable`",
            },
            PropFieldSpec {
                name: "on_file_drop",
                type_str: "Fn(&FileDropEvent) -> TouchResponse",
                doc: "OS file drag-and-drop onto this view.",
                constraint: "inline prop or builder method `.on_file_drop(..)`",
            },
            PropFieldSpec {
                name: "preserves_focus",
                type_str: "impl IntoValue<bool>",
                doc: "Focus-preserving press region: presses inside this subtree do NOT blur the focused text input / dismiss the soft keyboard. For surfaces that belong to a focused input — a combobox's anchored option menu, an input adornment — so a close-on-blur can't tear them down mid-press. Delivered on web (canceled capture-phase pointerdown), macOS (outside-click resign exemption), iOS (keyboard-dismiss tap exemption); no-op elsewhere. Takes a value, signal or closure and updates in place.",
                constraint: "inline prop or builder method `.preserves_focus(true)` — also available on `pressable`",
            },
            PropFieldSpec {
                name: "keeps_keyboard",
                type_str: "bool",
                doc: "This view acts as a control for the soft keyboard: on iOS and Android a tap on it or anything in it leaves the keyboard up, as a tap on a button does, where a tap on blank space dismisses it. Web and desktop ignore it, so a press there moves focus as usual (use `preserves_focus` to keep focus there too). For a view that handles a press with `on_touch`, such as a row whose label toggles a checkbox; `button` and `pressable` need no mark. Fixed at mount.",
                constraint: "inline prop or builder method `.keeps_keyboard(true)`",
            },
            PropFieldSpec {
                name: "focusable",
                type_str: "impl IntoValue<bool>",
                doc: "Make this view a keyboard focus target: a tab stop, and a pointer press on it takes focus. Without it the view can't be focused, so `on_key_down`, `on_key_up`, `on_text` and `on_focus_change` never fire. Reactive: turning it off while the view has focus blurs it. Move focus from code with `ViewHandle::focus` (`bind = r`, then `r.with(|h| h.focus())`).",
                constraint: "inline prop or builder method `.focusable(..)`",
            },
            PropFieldSpec {
                name: "on_key_down",
                type_str: "Fn(&KeyEvent) -> KeyOutcome",
                doc: "Every key press (and auto-repeat) while this `focusable` view holds focus, with the same `KeyEvent` a text field's `on_key_down` gets (selection offsets are `0`). Runs before the app's `on_key` listeners, which still hear the key. Return `KeyOutcome::PreventDefault` to stop the platform's default: Tab moving focus, Space and the arrows scrolling the page on web, Escape closing an overlay, and the key becoming `on_text`.",
                constraint: "inline prop or builder method `.on_key_down(..)`",
            },
            PropFieldSpec {
                name: "on_key_up",
                type_str: "Fn(&KeyEvent) -> KeyOutcome",
                doc: "Every key release while this `focusable` view holds focus.",
                constraint: "inline prop or builder method `.on_key_up(..)`",
            },
            PropFieldSpec {
                name: "on_text",
                type_str: "Fn(&TextEvent)",
                doc: "Text put into this `focusable` view while it holds focus: a typed character whose `on_key_down` didn't prevent it, an input method's commit, dictation or a paste. Setting it makes the view a text client, so a phone raises its soft keyboard when the view takes focus, and `text_entry_focused()` is `true` while it has it. The view keeps no text: each event is only the new text.",
                constraint: "inline prop or builder method `.on_text(..)`",
            },
            PropFieldSpec {
                name: "on_focus_change",
                type_str: "Fn(bool)",
                doc: "This `focusable` view's own focus, whatever moved it (a press, Tab, `ViewHandle::focus`): `true` when it takes focus, `false` when it loses it. `on_focus` is different: it is focus-within and counts keyboard focus only.",
                constraint: "inline prop or builder method `.on_focus_change(..)`",
            },
            PropFieldSpec {
                name: "container",
                type_str: "bool",
                doc: "Make this view a container-query context: `container (min_width: …)` blocks in the sheets of nodes inside it resolve against the nearest such ancestor's width (web: `container-type` and `@container`). A node with no container ancestor never applies its container blocks. Fixed at mount. Set once at mount.",
                constraint: "a bool LITERAL inline (`container = true`; `false` is the same as leaving it out; anything else is a compile error), or chain `.container()` after the call",
            },
            PropFieldSpec {
                name: "on_mount",
                type_str: "FnOnce(&ViewHandle)",
                doc: "Runs once when the view mounts on a live host, with its handle, before its first frame. Never runs in a server render (SSR, SSG). Composes with `bind` (both get the handle, `bind` first).",
                constraint: "builder only: chain `.on_mount(..)` after the call",
            },
            PropFieldSpec {
                name: "anchor",
                type_str: "String",
                doc: "Name this view as an in-page anchor: a `link(route = …, anchor = \"team\")` or `navigate(\"/about#team\")` scrolls the nearest vertical scroll view (or the navigator's scroll surface) so this view's top sits at the scroller's top, less `scroll_padding_top` and `scroll_margin_top`. Works on first load and deep links too (`https://site/about#team`). Web and SSR write it as the element's `id`, so the fragment works before the app hydrates. Unique per screen; when two live views share a name, the one mounted last wins. Fixed at mount. Set once at mount.",
                constraint: "inline prop or builder method `.anchor(..)`",
            },
            PropFieldSpec {
                name: "scroll_margin_top",
                type_str: "impl IntoValue<f32>",
                doc: "Gap kept above this view when it is scrolled to as an `anchor`, in logical px (CSS `scroll-margin-top`). Adds to the scroller's `scroll_padding_top`. Live: a closure or signal is read when the scroll happens.",
                constraint: "inline prop or builder method `.scroll_margin_top(..)`",
            },
            COMMON_ACCESSIBILITY_FIELD,
        ],
        category: PrimitiveCategory::Structural,
        backends: ALL_BACKENDS,
        _seal: (),
    }
}

inventory::submit! {
    PrimitiveEntry {
        name: "keyboard_avoiding_view",
        pascal_name: "KeyboardAvoidingView",
        docs: "A `view` whose content the backend keeps clear of the soft keyboard, moving in step with the platform's OWN keyboard animation (iOS: inside UIKit's keyboard animation block; Android: the system IME animation's per-frame progress; mobile web: a CSS transition estimating it). It measures how much of ITS box the keyboard covers, so it only moves by what it actually overlaps. Nothing avoids the keyboard unless wrapped: put one at the app root to avoid it everywhere, and wrap a portal's content (modal, sheet) separately — portals mount outside the root. `Padding` (default) ends the content area at the keyboard's top and collapses `.safe_area(BOTTOM)` insets inside it, so a bottom composer sits flush on the keyboard; `Translate` lifts the whole view with no relayout (cheapest; forms, modals). A plain view on platforms without a soft keyboard. For custom reactions read `keyboard_inset()`.",
        props: &[
            PropFieldSpec {
                name: "children",
                type_str: "Vec<Element>",
                doc: "Child primitives, inline `{ ... }` block inside `ui!`.",
                constraint: "",
            },
            PropFieldSpec {
                name: "behavior",
                type_str: "impl IntoValue<KeyboardAvoidBehavior>",
                doc: "`Padding` (default): pad the bottom by the covered height — the content area shrinks above the keyboard. `Translate`: lift the whole view, nothing re-lays out. Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "animated",
                type_str: "impl IntoValue<bool>",
                doc: "`true` (default): move with the keyboard's own animation. `false`: jump to the final position when the keyboard starts to move. Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            COMMON_STYLE_FIELD,
            COMMON_REF_FILL_FIELD,
            PropFieldSpec {
                name: "safe_area",
                type_str: "impl IntoValue<SafeAreaSides>",
                doc: "Per-side safe-area inset padding, as on `view`. A BOTTOM inset collapses under the keyboard. Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            COMMON_ACCESSIBILITY_FIELD,
        ],
        category: PrimitiveCategory::Structural,
        backends: ALL_BACKENDS,
        _seal: (),
    }
}

inventory::submit! {
    PrimitiveEntry {
        name: "text",
        pascal_name: "Text",
        docs: "Renders a string. A literal interpolates `{name}` placeholders f-string-style — signal slots are LIVE by type, `Display` values bake in (`text { \"count: {count}\" }`); a closure is reactive (`text { move || … }`); plain literals are static. Backends use native text widgets (`UILabel` — a read-only `UITextView` when `selectable`, a self-drawing label on Android — a `TextView` when `selectable`, `<span>`, `NSTextField`). A slot is a binding (`{count}`) or one field of a binding (`{item.name}`, borrowed, typed like a binding: a `Display` field bakes in, a signal field is live). A deeper path, an index or a method call inside braces — `{a.b.c}`, `{items[0]}`, `{obj.field()}` — is NOT a slot and is a COMPILE ERROR (loud, never silent): the message names the fix. Pull the value into a local first (`let name = obj.field(); text { \"{name}\" }`) or, when it must stay reactive, use a closure: `text { move || obj.field() }`.",
        props: &[
            PropFieldSpec {
                name: "content",
                type_str: "TextSource",
                doc: "The `{ … }` body, or `content = …` (one or the other — both is a compile error). Static string, f-string literal (`\"count: {count}\"` — slots live-or-static by type), or reactive closure (`move || format!(…)` for positional/Debug formatting). A slot is a binding (`{name}`) or one field of it (`{item.name}`); a deeper path, index or call (`{a.b.c}`, `{v[0]}`, `{x.y()}`) is a COMPILE ERROR, not a silent literal. Use a reactive closure (`move || format!(…)`) for those.",
                constraint: "brace slots take a BARE identifier only; `{a.b}` / `{a[0]}` / `{a()}` are a COMPILE ERROR (not silently literal) — use a closure",
            },
            PropFieldSpec {
                name: "selectable",
                type_str: "impl IntoValue<bool>",
                doc: "`selectable = true`: the reader can select and copy the text with the platform's own selection (Android and iOS: long-press, handles, the copy menu; web: `user-select: text`, which also overrides a `user-select: none` ancestor). Read when the text mounts. Native labels are not selectable without it; macOS does not select yet. A selectable text takes its own touches, so inside a pressable a press on it selects rather than presses. For text a reader needs to copy — a code, an address, an error message. Takes a value, signal or closure and updates in place.",
                constraint: "static at mount (Android realizes a selectable text as a different widget)",
            },
            PropFieldSpec {
                name: "on_link",
                type_str: "Fn(String) -> LinkAction",
                doc: "Handles this text's link runs (`TextRun::with_link`): gets the activated run's target, returns `LinkAction::Handled` to stop there or `LinkAction::Open` to let the platform default open it. Without one, every link opens. Read when the text mounts.",
                constraint: "inline prop or builder method `.on_link(..)` (a `LinkHandler`)",
            },
            PropFieldSpec {
                name: "runs",
                type_str: "impl IntoTextRuns",
                doc: "Inline-styled runs: one text node whose ranges carry their own style deltas, bold, colour, underline or a link (`TextRun`). A `Vec<TextRun>` is static; a closure returning one is reactive and re-realizes in place when the signals it reads change. Replaces `content`.",
                constraint: "`text(runs = v)` in `ui!` (it lowers to `styled_text(v)`); with `content` or a `{ … }` body it is a compile error, since the runs carry the whole text",
            },
            COMMON_STYLE_FIELD,
            COMMON_REF_FILL_FIELD,
            COMMON_ACCESSIBILITY_FIELD,
        ],
        category: PrimitiveCategory::Display,
        backends: ALL_BACKENDS,
        _seal: (),
    }
}

inventory::submit! {
    PrimitiveEntry {
        name: "button",
        pascal_name: "Button",
        docs: "Native push button. Carries an action plus optional leading/trailing icons; the backend renders the platform-native button (`UIButton`, MaterialButton, `<button>`, `NSButton`). Supports `disabled` reactive prop.",
        props: &[
            PropFieldSpec {
                name: "label",
                type_str: "TextSource",
                doc: "Button label. Same shape as `Text::source` — static or reactive.",
                constraint: "",
            },
            PropFieldSpec {
                name: "on_click",
                type_str: "Action",
                doc: "Press handler. Generated backends ship the method name + input/output signal ids to the device.",
                constraint: "",
            },
            PropFieldSpec {
                name: "leading_icon",
                type_str: "impl IntoValue<IconData>",
                doc: "Icon rendered before the label (left in LTR). Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "trailing_icon",
                type_str: "impl IntoValue<IconData>",
                doc: "Icon rendered after the label (right in LTR). Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "disabled",
                type_str: "impl IntoValue<bool>",
                doc: "Disabled flag, a plain bool or a live source (closure/Signal). Flips the `DISABLED` state bit + tells the backend to mark the widget inert.",
                constraint: "",
            },
            COMMON_STYLE_FIELD,
            COMMON_REF_FILL_FIELD,
            COMMON_ACCESSIBILITY_FIELD,
        ],
        category: PrimitiveCategory::Input,
        backends: ALL_BACKENDS,
        _seal: (),
    }
}

inventory::submit! {
    PrimitiveEntry {
        name: "pressable",
        pascal_name: "Pressable",
        docs: "Tappable region with no native chrome, around arbitrary children — a menu row, an image tile, an icon button. Use `button` if you want the platform's native button (it takes only a label). In `ui!`: `pressable(on_click = move || open(), disabled = busy, a11y_role = Role::MenuItem) { icon(data = lucide::menu) text { \"Menu\" } }`. `on_click` takes the same shapes as `button`'s (a closure, or `method(sig) => out`). Outside `ui!` the builder is `pressable(children, on_click)`. The lowercase tag is the primitive; a PascalCase `Pressable` is whatever component is in scope (idea-ui's styled one). The framework builds `overlay`'s dismiss backdrop with it.",
        props: &[
            PropFieldSpec {
                name: "children",
                type_str: "Vec<Element>",
                doc: "Content rendered inside the pressable region.",
                constraint: "",
            },
            PropFieldSpec {
                name: "on_click",
                type_str: "Action",
                doc: "Tap/press handler.",
                constraint: "",
            },
            COMMON_STYLE_FIELD,
            COMMON_REF_FILL_FIELD,
            PropFieldSpec {
                name: "disabled",
                type_str: "impl IntoValue<bool>",
                doc: "Inert: presses never reach `on_click` on any backend, and the `state disabled` overlay applies. A live source toggles in place.",
                constraint: "inline prop or builder method `.disabled(..)`",
            },
            PropFieldSpec {
                name: "activation",
                type_str: "impl IntoValue<PressActivation>",
                doc: "Which moment of a pointer press fires `on_click`: `Release` (the default, a platform click) or `Down` (a menu button, so its menu is open before release). Keyboard and assistive-tech activation fire once either way. Takes a value, signal or closure and updates in place.",
                constraint: "inline prop or builder method `.activation(..)`",
            },
            PropFieldSpec {
                name: "a11y_state",
                type_str: "impl IntoValue<AccessibilityTraits>",
                doc: "Live accessibility state ORed onto `a11y_traits` (`AccessibilityTraits::checked_if(on.get())` on a checkbox-role pressable). Re-applies in place, keeping focus.",
                constraint: "inline prop or builder method `.a11y_state(..)`",
            },
            PropFieldSpec {
                name: "preserves_focus",
                type_str: "impl IntoValue<bool>",
                doc: "Pressing this pressable does not blur the focused text input (see `view.preserves_focus`). Set on controls that adorn an input — a combobox's disclosure chevron, a clear-text button — so activating them keeps the field focused. Takes a value, signal or closure and updates in place.",
                constraint: "inline prop or builder method `.preserves_focus(true)`",
            },
            PropFieldSpec {
                name: "on_hover",
                type_str: "Fn(bool)",
                doc: "Pointer enter (`true`) / leave (`false`), as on `view`.",
                constraint: "inline prop or builder method `.on_hover(..)`",
            },
            PropFieldSpec {
                name: "on_focus",
                type_str: "Fn(bool)",
                doc: "Keyboard focus entered (`true`) / left (`false`) this pressable — Tab or programmatic focus, not a click. Same contract as `view.on_focus`.",
                constraint: "inline prop or builder method `.on_focus(..)`",
            },
            COMMON_ACCESSIBILITY_FIELD,
        ],
        category: PrimitiveCategory::Input,
        backends: ALL_BACKENDS,
        _seal: (),
    }
}

inventory::submit! {
    PrimitiveEntry {
        name: "image",
        pascal_name: "Image",
        docs: "Bitmap / vector image. Source is platform-aware (declared asset, `http(s)://` URL, or `data:` URI — base64 or percent-encoded). SVG renders on web, iOS, macOS and Android (the native backends rasterize it at the displayed size; SVG `<text>` is not drawn there — outline it). Backends use `UIImageView` (iOS), `ImageView` (Android), `<img>` (web), and a layer-backed image view (macOS). Content fit is controlled by the `object_fit` style property (`Fill` / `Contain` / `Cover`); the default is `Contain` (aspect-fit) on every backend. `object_position` (`Center` default, `Top`, `Bottom`, `Left`, `Right` and the four corners) places the fitted bitmap: under `Cover` it picks the edge kept (`Top` keeps a photo's top), under `Contain` where the gap goes; every backend crops the same pixels. Optional load observers: `on_load = |ev| ...` fires once the bitmap decodes with its natural `ev.width`/`ev.height`; `on_error = || ...` fires on load/decode failure (inline props, or the same-named builder methods). Both are delivered on web, iOS, macOS and Android, and are a no-op on headless backends. Remote URLs on Android need the `internet` capability (`[package.metadata.idealyst] capabilities = [\"internet\"]` in the app's Cargo.toml; the `net` SDK declares it).",
        props: &[
            PropFieldSpec {
                name: "src",
                type_str: "impl IntoValue<String>",
                doc: "URL or path — static, or a closure/signal for a live source.",
                constraint: "give `src` OR `asset`, not both (compile error)",
            },
            PropFieldSpec {
                name: "asset",
                type_str: "&Asset<kinds::Image>",
                doc: "A declared image asset (`asset = &LOGO`).",
                constraint: "give `src` OR `asset`, not both (compile error)",
            },
            PropFieldSpec {
                name: "alt",
                type_str: "impl IntoValue<String>",
                doc: "Accessible description — static, or a closure/signal for a live one (swapped in place).",
                constraint: "",
            },
            PropFieldSpec {
                name: "alt_reactive",
                type_str: "impl Fn() -> Option<String>",
                doc: "Alt text from a closure; `None` leaves it out. `alt` takes a live source too, so prefer it.",
                constraint: "inline prop or builder method `.alt_reactive(..)`",
            },
            PropFieldSpec {
                name: "bytes",
                type_str: "impl IntoValue<ImageBytes>",
                doc: "Encoded image bytes (`Rc<[u8]>`), static or reactive. Each new value replaces the bitmap in place and is never cached by key.",
                constraint: "give one of `src`, `asset`, `bytes` (compile error otherwise); outside `ui!` the constructor is `image_bytes(bytes)`",
            },
            PropFieldSpec {
                name: "srcset",
                type_str: "impl IntoValue<ImageSrcSet>",
                doc: "Other files of the picture: width (`ImageSrcSet::new().width(url, 800)`) or density (`.density(url, 2.0)`) candidates, plus an optional HTML `.sizes(..)`. Web and SSR emit `srcset`/`sizes` and the browser picks; native backends show the candidate the framework picks for the shown width × display scale, re-picked on resize or a move to another screen.",
                constraint: "",
            },
            PropFieldSpec {
                name: "loading",
                type_str: "ImageLoading",
                doc: "`Eager` (default) or `Lazy` — the `<img loading>` attribute on web and SSR. Native loads on mount either way. Set once at mount.",
                constraint: "",
            },
            PropFieldSpec {
                name: "fetch_priority",
                type_str: "FetchPriority",
                doc: "`Auto` (default), `High` or `Low` — the `<img fetchpriority>` attribute on web and SSR. Ignored natively. Set once at mount.",
                constraint: "",
            },
            PropFieldSpec {
                name: "intrinsic_size",
                type_str: "impl IntoValue<ImageSize>",
                doc: "The picture's size in image pixels, known before it loads (`(1600, 900)`). Every backend lays the image out at that intrinsic size and aspect ratio before decode (web/SSR: `width`/`height` attributes); a style width or height still wins.",
                constraint: "",
            },
            PropFieldSpec {
                name: "on_load",
                type_str: "Fn(&ImageLoadEvent)",
                doc: "Fires once the bitmap decodes, with its natural `width`/`height`.",
                constraint: "inline prop or builder method `.on_load(..)`",
            },
            PropFieldSpec {
                name: "on_error",
                type_str: "Fn()",
                doc: "Fires on load/decode failure.",
                constraint: "inline prop or builder method `.on_error(..)`",
            },
            COMMON_STYLE_FIELD,
            COMMON_REF_FILL_FIELD,
            COMMON_ACCESSIBILITY_FIELD,
        ],
        category: PrimitiveCategory::Display,
        backends: ALL_BACKENDS,
        _seal: (),
    }
}

inventory::submit! {
    PrimitiveEntry {
        name: "icon",
        pascal_name: "Icon",
        docs: "Vector icon. `data` is an `IconData` value — typically a constant from an icon set crate (`icons_lucide::CHEVRON_RIGHT`) — so only the icons a build references end up in the binary.",
        props: &[
            PropFieldSpec {
                name: "data",
                type_str: "impl IntoValue<IconData>",
                doc: "The icon's vector paths. Takes a value, signal or closure and updates in place.",
                constraint: "required",
            },
            PropFieldSpec {
                name: "color",
                type_str: "impl IntoValue<Color>",
                doc: "Stroke/fill color — static, or a closure for a live one.",
                constraint: "",
            },
            PropFieldSpec {
                name: "size",
                type_str: "impl IntoValue<f32>",
                doc: "Pin the icon to a `size × size` point square (an icon has no intrinsic size). Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "stroke",
                type_str: "impl IntoValue<f32>",
                doc: "Stroke-draw progress 0.0–1.0.",
                constraint: "",
            },
            PropFieldSpec {
                name: "draw_in",
                type_str: "(u32, Easing)",
                doc: "Mount stroke-draw animation `(duration_ms, easing)`; `animate = StrokeAnimation { … }` is the full form. Set once at mount.",
                constraint: "`draw_in` OR `animate`, not both (compile error)",
            },
            PropFieldSpec {
                name: "animate",
                type_str: "StrokeAnimation",
                doc: "Mount stroke-draw animation, full form (duration, easing, delay…). Drawn natively on web, iOS and Android; other backends show the icon fully drawn. Set once at mount.",
                constraint: "`draw_in` OR `animate`, not both (compile error)",
            },
            COMMON_STYLE_FIELD,
            COMMON_REF_FILL_FIELD,
            COMMON_ACCESSIBILITY_FIELD,
        ],
        category: PrimitiveCategory::Display,
        backends: ALL_BACKENDS,
        _seal: (),
    }
}

inventory::submit! {
    PrimitiveEntry {
        name: "text_input",
        pascal_name: "TextInput",
        docs: "Single-line text-entry widget. Backed by `UITextField` (iOS), `EditText` (Android), `<input>` (web), `NSTextField` (macOS). The `value` signal is the source of truth; `on_change` fires per native input event (typical body: `value.set(new_text)`). Enter-to-submit: chain the builder method `.on_key_down(|e| if e.key == \"Enter\" { submit(); KeyOutcome::PreventDefault } else { KeyOutcome::Default })` after the `ui!` call — see the `input_with_submit` recipe.",
        props: &[
            PropFieldSpec {
                name: "value",
                type_str: "Signal<String>",
                doc: "Two-way bound text value. Reads reflect the widget's current text; writes update it.",
                constraint: "",
            },
            PropFieldSpec {
                name: "on_change",
                type_str: "Fn(String)",
                doc: "Fires for every native input event with the new text. Typical pattern: `value.set(new_text)` (the redundant write-back is optimized away).",
                constraint: "",
            },
            PropFieldSpec {
                name: "placeholder",
                type_str: "impl IntoValue<String>",
                doc: "Static placeholder shown when the value is empty. For a live one use `placeholder_reactive`. Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "placeholder_reactive",
                type_str: "impl Into<Reactive<Option<String>>>",
                doc: "Live placeholder: a Signal/Memo/`rx!` source re-applies in place; `None` shows none.",
                constraint: "inline prop or builder method `.placeholder_reactive(..)`",
            },
            PropFieldSpec {
                name: "placeholder_color",
                type_str: "impl Into<Reactive<Option<Color>>>",
                doc: "The placeholder's ink, a colour or a live source; `None` leaves the toolkit's own. A live source re-applies in place.",
                constraint: "inline prop or builder method `.placeholder_color(..)`",
            },
            PropFieldSpec {
                name: "content_sensitivity",
                type_str: "impl Into<Reactive<ContentSensitivity>>",
                doc: "Whether the field holds something a screen share must not show: ContentSensitivity::{Auto, Sensitive, NotSensitive}. Android 15+ blanks the whole window in a capture while a sensitive field is on screen, and counts every password field as sensitive; `NotSensitive` lets a field show (a kiosk supported over live video). `Auto` follows the app's `content_sensitivity` setting, else Android's rule. A plain value or a live source; the other platforms ignore it.",
                constraint: "inline prop or builder method `.content_sensitivity(..)`",
            },
            PropFieldSpec {
                name: "secure",
                type_str: "impl Into<Reactive<bool>>",
                doc: "Mask entered text (password entry) via each backend's native secure mode. Reactive source allows runtime show/hide.",
                constraint: "",
            },
            PropFieldSpec {
                name: "keyboard",
                type_str: "impl Into<Reactive<KeyboardKind>>",
                doc: "Soft-keyboard hint: KeyboardKind::{Default, Email, Phone, Number, Decimal, Url, SignedDecimal}. Use SignedDecimal for a number that can go negative: Decimal has no minus key on iOS, and SignedDecimal's iOS keyboard can reach letters, so check the value. Picks the on-screen keyboard on iOS (UIKeyboardType + textContentType) and Android (InputType), and sets `inputmode`/`autocomplete` on web; Email/Url also turn off auto-capitalize and auto-correct. A hint, not validation — the field still accepts any text. Composes with `secure`. Desktop backends ignore it. A Signal/rx! source re-applies in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "return_key",
                type_str: "impl Into<Reactive<ReturnKey>>",
                doc: "What the soft keyboard's return key says: ReturnKey::{Default, Next, Go, Done, Send, Search}. Sets `enterkeyhint` on web, `returnKeyType` on iOS and `imeOptions` on Android. A label only: the key still reaches `on_key_down` as Enter, so wire what it does there (focus the next field's handle, submit). Desktop backends ignore it. A Signal/rx! source re-applies in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "on_key_down",
                type_str: "Fn(&KeyEvent) -> KeyOutcome",
                doc: "Keydown hook while focused. Return KeyOutcome::PreventDefault to suppress the platform default — this is how Enter-to-submit is built.",
                constraint: "inline prop or builder method `.on_key_down(..)`",
            },
            PropFieldSpec {
                name: "on_blur",
                type_str: "Fn() -> BlurOutcome",
                doc: "Cancelable blur: runs when the input loses focus (an outside tap/click, a programmatic or robot `blur()`). Return BlurOutcome::Keep to veto a blur that would leave nothing focused — the field keeps focus (keyboard stays up on mobile); moving focus to another field still moves it. BlurOutcome::Allow lets it go. `on_focus(false)` is the plain notification; this is the veto.",
                constraint: "inline prop or builder method `.on_blur(..)`",
            },
            PropFieldSpec {
                name: "on_paste",
                type_str: "Fn(&PasteEvent)",
                doc: "Images and files pasted into the field (a screenshot, a copied file), as the same DroppedFiles a file drop gives: `file_picker::pasted_files(e)` makes them PickedFiles. Runs only for a paste carrying at least one; its text still inserts unless the handler calls `e.skip_text()`. A text-only paste never calls it.",
                constraint: "inline prop or builder method `.on_paste(..)`",
            },
            PropFieldSpec {
                name: "on_focus",
                type_str: "Fn(bool)",
                doc: "Focus-change notification: true on gain, false on loss. No veto — for driving focus-dependent chrome (e.g. a parent's focus ring).",
                constraint: "inline prop or builder method `.on_focus(..)`",
            },
            PropFieldSpec {
                name: "autofocus",
                type_str: "bool",
                doc: "Focus once, right after mount (HTML autofocus). Mount-time only; the last autofocus field mounted wins. Works inside a Modal/portal — no timer needed. Set once at mount.",
                constraint: "plain bool, read at mount only",
            },
            PropFieldSpec {
                name: "disabled",
                type_str: "impl IntoValue<bool>",
                doc: "Make the field inert: not editable, not keyboard-focusable (it drops focus if it held it), on_change never fires, autofocus is skipped, and the style's `state disabled` overlay applies. A plain bool or a live source (closure/Signal) — toggles in place without rebuilding the input. Native: `<input disabled>` (web), `NSTextField.enabled` (macOS), `UITextField.enabled` (iOS), `View.setEnabled` (Android).",
                constraint: "",
            },
            PropFieldSpec {
                name: "ref",
                type_str: "Ref<TextInputHandle>",
                doc: "Imperative handle: focus(), blur(), select_all(), insert_text(text). focus() is attach-safe: called before the field is on screen (right after mount, inside a portal), it applies once the field is attached; a blur() first cancels it.",
                constraint: "`bind = r` inline, or the `.bind(r)` builder method",
            },
            COMMON_STYLE_FIELD,
            COMMON_ACCESSIBILITY_FIELD,
        ],
        category: PrimitiveCategory::Input,
        backends: ALL_BACKENDS,
        _seal: (),
    }
}

inventory::submit! {
    PrimitiveEntry {
        name: "text_area",
        pascal_name: "TextArea",
        docs: "Multi-line text input. Same model as `TextInput` (value signal + on_change) but with native multi-line widgets (`UITextView`, `EditText` with `inputType=textMultiLine`, `<textarea>`, `NSTextView`). Takes `on_key_down` (Enter-to-send: claim Enter without Shift/Alt and not `composing`, as idea-ui's `Textarea(on_submit = ..)` does) and `return_key`; no blur hook. In `ui!`: `text_area(value = notes, on_change = move |s| notes.set(s), placeholder = \"Notes\", min_rows = 3, max_rows = 8)`; `wrap = false` is the code-editor shape (the builder's `.code_mode()`). Outside `ui!` the builder is `text_area(value, on_change)`.",
        props: &[
            PropFieldSpec {
                name: "value",
                type_str: "Signal<String>",
                doc: "Two-way bound text value.",
                constraint: "",
            },
            PropFieldSpec {
                name: "on_change",
                type_str: "Fn(String)",
                doc: "Fires per native input event with the new text; typical body is `value.set(new_text)`.",
                constraint: "",
            },
            PropFieldSpec {
                name: "on_key_down",
                type_str: "Fn(&KeyEvent) -> KeyOutcome",
                doc: "Keydown hook while focused, with modifiers, `composing` (an IME composition is open: leave Enter to it) and `source` (Keyboard or SoftKeyboard). Return KeyOutcome::PreventDefault to keep the key out of the text: Enter-to-send claims Enter without Shift/Alt.",
                constraint: "inline prop or builder method `.on_key_down(..)`",
            },
            PropFieldSpec {
                name: "return_key",
                type_str: "impl Into<Reactive<ReturnKey>>",
                doc: "The soft keyboard's return key. Default keeps the newline key; any other value (ReturnKey::Send on a chat box) labels it and makes it report Enter to `on_key_down`. Desktop backends ignore it.",
                constraint: "inline prop or builder method `.return_key(..)`",
            },
            PropFieldSpec {
                name: "on_selection_change",
                type_str: "Fn(Range<usize>)",
                doc: "The caret or selection moved: a byte range into the value (start == end for a bare caret). Fires for moves that change no text too (arrow keys, a click), so a typeahead can follow the caret.",
                constraint: "inline prop or builder method `.on_selection_change(..)`",
            },
            PropFieldSpec {
                name: "on_paste",
                type_str: "Fn(&PasteEvent)",
                doc: "Images and files pasted into the area — same contract as text_input's `on_paste`.",
                constraint: "inline prop or builder method `.on_paste(..)`",
            },
            PropFieldSpec {
                name: "placeholder",
                type_str: "impl IntoValue<String>",
                doc: "Static placeholder shown when the value is empty. Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "placeholder_color",
                type_str: "impl Into<Reactive<Option<Color>>>",
                doc: "The placeholder's ink, as on `text_input`: a colour or a live source; `None` leaves the toolkit's own.",
                constraint: "inline prop or builder method `.placeholder_color(..)`",
            },
            PropFieldSpec {
                name: "min_rows",
                type_str: "impl IntoValue<u32>",
                doc: "The fewest rows the area shows before it grows with its content. Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "max_rows",
                type_str: "impl IntoValue<u32>",
                doc: "The most rows it grows to; past that it scrolls. Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "wrap",
                type_str: "impl IntoValue<bool>",
                doc: "Soft-wrap long lines (default true). Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "autofocus",
                type_str: "bool",
                doc: "Focus once, right after mount (HTML autofocus). Mount-time only; the last autofocus field mounted wins. Set once at mount.",
                constraint: "inline prop or builder method `.autofocus(bool)`",
            },
            PropFieldSpec {
                name: "disabled",
                type_str: "impl IntoValue<bool>",
                doc: "Make the area inert — same contract as `text_input`'s `disabled`: not editable, not keyboard-focusable, on_change never fires, `state disabled` overlay applies; live sources toggle in place. Native: `<textarea disabled>` (web), non-editable + non-selectable `NSTextView` (macOS), `View.setEnabled` (Android).",
                constraint: "inline prop or builder method `.disabled(..)`",
            },
            PropFieldSpec {
                name: "ref",
                type_str: "Ref<TextAreaHandle>",
                doc: "Imperative handle: focus(), blur(), select_all(), insert_text(text), and the caret: value(), selection() -> Option<Range<usize>>, set_selection(range), replace_range(range, text), caret_rect(), caret_anchor() (an AnchorTarget for an anchored_overlay at the caret). Ranges are byte ranges into the value. focus() is attach-safe (applies once the field is attached).",
                constraint: "`bind = r` inline, or the `.bind(r)` builder method",
            },
            COMMON_STYLE_FIELD,
            COMMON_ACCESSIBILITY_FIELD,
        ],
        category: PrimitiveCategory::Input,
        backends: ALL_BACKENDS,
        _seal: (),
    }
}

inventory::submit! {
    PrimitiveEntry {
        name: "toggle",
        pascal_name: "Toggle",
        docs: "On/off switch. Backed by `UISwitch`, MaterialSwitch, `<input type=checkbox>` (or web `<input type=switch>` polyfill), `NSSwitch`.",
        props: &[
            PropFieldSpec {
                name: "value",
                type_str: "Signal<bool>",
                doc: "Signal → widget binding: the switch reflects the signal. The user's taps arrive via `on_change` — a bare `toggle(value = sig)` renders but never updates the signal.",
                constraint: "",
            },
            PropFieldSpec {
                name: "on_change",
                type_str: "Fn(bool)",
                doc: "Fires with the new state on user interaction. Typical body: `value.set(new_state)`. REQUIRED for the toggle to do anything.",
                constraint: "",
            },
            PropFieldSpec {
                name: "disabled",
                type_str: "impl IntoValue<bool>",
                doc: "Make the switch inert: can't be flipped by pointer or keyboard, not keyboard-focusable (it drops focus if it held it), on_change never fires, and the style's `state disabled` overlay applies. A plain bool or a live source (closure/Signal) — toggles in place. Native: `<input type=checkbox disabled>` (web), `NSSwitch.enabled` (macOS), `UISwitch.enabled` (iOS), `Switch.setEnabled` (Android), GTK `set_sensitive` (Linux), `EnableWindow` (Windows).",
                constraint: "",
            },
            COMMON_STYLE_FIELD,
            COMMON_ACCESSIBILITY_FIELD,
        ],
        category: PrimitiveCategory::Input,
        backends: ALL_BACKENDS,
        _seal: (),
    }
}

inventory::submit! {
    PrimitiveEntry {
        name: "scroll_view",
        pascal_name: "ScrollView",
        docs: "Scrollable container. Backed by `UIScrollView` (iOS), `ScrollView` (Android), CSS `overflow: auto` (web), `NSScrollView` (macOS). Preserves scroll position across layout passes. Sized as a viewport: it fills the available main-axis space of its parent rather than growing to its content. A `height` on a vertical one (a `width` on a horizontal virtualizer) sets its size instead; `max_height`/`max_width` cap it.",
        props: &[
            PropFieldSpec {
                name: "children",
                type_str: "Vec<Element>",
                doc: "Scrolled content.",
                constraint: "",
            },
            PropFieldSpec {
                name: "horizontal",
                type_str: "bool",
                doc: "Scroll on the x axis instead of the y axis. Children of a horizontal scroller are exempt from the default `max-width: 100%` clamp so the content can exceed the viewport. Shorthand for `axis = ScrollAxis::Horizontal`. Set once at mount.",
                constraint: "",
            },
            PropFieldSpec {
                name: "axis",
                type_str: "ScrollAxis",
                doc: "Which axes scroll: `ScrollAxis::Vertical` (default), `Horizontal`, or `Both` — content that overflows in both directions (a wide, tall table) pans freely, `on_scroll` reports both offsets, and `Position::Sticky` children pin on both axes (a `top: 0` + `left: 0` corner stays put either way). Content is laid out unconstrained on every scrolling axis. A `Both` scroller's `on_end_reached` watches the bottom. Every backend implements it. Set once at mount.",
                constraint: "inline prop or builder method `.axis(..)`",
            },
            PropFieldSpec {
                name: "on_scroll",
                type_str: "Fn(f32, f32)",
                doc: "Content offset `(x, y)` in logical px, delivered per scroll event. Reports WHERE the reader is; it cannot say how much is left — for that use `on_end_reached`.",
                constraint: "inline prop or builder method `.on_scroll(..)`",
            },
            PropFieldSpec {
                name: "on_end_reached",
                type_str: "Fn()",
                doc: "Called once when the reader arrives within `end_reached_threshold` of the end of the scroll axis — edge-triggered (not per event), re-armed when they leave, never for content that fits its viewport. The load-on-scroll / infinite-paging hook. Answered on iOS, Android, web, macOS, Linux and Windows; a no-op on the GPU backend, where a list that only grows this way stops growing.",
                constraint: "inline prop or builder method `.on_end_reached(..)`; backends: ios, android, web, macos, linux, windows",
            },
            PropFieldSpec {
                name: "end_reached_threshold",
                type_str: "impl IntoValue<f32>",
                doc: "How close to the end counts as arriving, in logical px. `0` (the default) is the very end; a screenful is the usual choice for prefetching so the next page is there before the reader is. Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "bounces",
                type_str: "impl IntoValue<bool>",
                doc: "May the scroller travel past its content? `false` stops the rubber-band on iOS and, on web, scroll chaining into the page behind it (`overscroll-behavior` on the scroller's own axis). Default: the platform's. Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "always_bounce",
                type_str: "impl IntoValue<bool>",
                doc: "Whether the scroller bounces when its content FITS the viewport — separate from `bounces`, which is whether the spring exists at all. `false` keeps the spring for content that overflows and drops it for content that does not, so a bounded pane sized to its content (a bottom sheet) stops rubber-banding under a finger that meant to dismiss it. Unset: the platform default stands (iOS bounces every scroller, so a short page feels live). iOS only; elsewhere a documented no-op, because no other backend bounces an unscrollable pane. Takes a value, signal or closure and updates in place.",
                constraint: "inline prop or builder method `.always_bounce(..)`; applied after `bounces`; backends: ios",
            },
            PropFieldSpec {
                name: "safe_area",
                type_str: "impl IntoValue<SafeAreaSides>",
                doc: "Opt this scroller into — or explicitly out of — safe-area inset adjustment on the named sides. Unset: the platform default stands (iOS `contentInsetAdjustmentBehavior = .automatic`). Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "scroll_padding_top",
                type_str: "impl IntoValue<f32>",
                doc: "The band at the top of this scroller that a scroll to an `anchor` inside it keeps clear, in logical px (CSS `scroll-padding-top`): the height of a sticky header drawn over it. Adds to the anchor's own `scroll_margin_top`. Live: pass the header's height straight through when it changes at a breakpoint. Web and SSR also write it as CSS, so the browser's own jump to `#name` stops at the same place.",
                constraint: "inline prop or builder method `.scroll_padding_top(..)`",
            },
            COMMON_STYLE_FIELD,
            COMMON_REF_FILL_FIELD,
            COMMON_ACCESSIBILITY_FIELD,
        ],
        category: PrimitiveCategory::Structural,
        backends: ALL_BACKENDS,
        _seal: (),
    }
}

inventory::submit! {
    PrimitiveEntry {
        name: "slider",
        pascal_name: "Slider",
        docs: "Continuous-range scalar input. Backed by `UISlider`, `SeekBar`, `<input type=range>`, `NSSlider`.",
        props: &[
            PropFieldSpec {
                name: "value",
                type_str: "Signal<f32>",
                doc: "Two-way bound value within `[min, max]`.",
                constraint: "",
            },
            PropFieldSpec {
                name: "min",
                type_str: "impl IntoValue<f32>",
                doc: "Lower bound of the value range. Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "max",
                type_str: "impl IntoValue<f32>",
                doc: "Upper bound of the value range. Takes a value, signal or closure and updates in place.",
                constraint: "`min` and `max` go together (one alone is a compile error)",
            },
            PropFieldSpec {
                name: "on_change",
                type_str: "Fn(f32)",
                doc: "Fires with the new value on user interaction; typical body `value.set(v)`.",
                constraint: "",
            },
            PropFieldSpec {
                name: "step",
                type_str: "impl IntoValue<f32>",
                doc: "Snap increment. Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "disabled",
                type_str: "impl IntoValue<bool>",
                doc: "Make the slider inert — same contract as `toggle`'s `disabled`: can't be dragged or moved by keyboard, not focusable, on_change never fires, `state disabled` overlay applies; live sources toggle in place. Native: `<input type=range disabled>` (web), `NSSlider` / `UISlider.enabled`, `SeekBar.setEnabled` (Android), GTK `set_sensitive`, `EnableWindow` (Windows).",
                constraint: "",
            },
            COMMON_STYLE_FIELD,
            COMMON_ACCESSIBILITY_FIELD,
        ],
        category: PrimitiveCategory::Input,
        backends: ALL_BACKENDS,
        _seal: (),
    }
}

inventory::submit! {
    PrimitiveEntry {
        name: "activity_indicator",
        pascal_name: "ActivityIndicator",
        docs: "Platform-native spinner. `UIActivityIndicatorView`, `ProgressBar`, CSS spinner, `NSProgressIndicator`.",
        props: &[
            PropFieldSpec {
                name: "size",
                type_str: "impl IntoValue<ActivityIndicatorSize>",
                doc: "`Small` or `Large`. Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "size_reactive",
                type_str: "impl Fn() -> ActivityIndicatorSize",
                doc: "`size` from a closure, re-read when the signals it reads change.",
                constraint: "",
            },
            PropFieldSpec {
                name: "color",
                type_str: "impl IntoValue<Color>",
                doc: "Spinner tint. Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            COMMON_STYLE_FIELD,
            COMMON_ACCESSIBILITY_FIELD,
        ],
        category: PrimitiveCategory::Display,
        backends: ALL_BACKENDS,
        _seal: (),
    }
}

inventory::submit! {
    PrimitiveEntry {
        name: "flat_list",
        pascal_name: "FlatList",
        docs: "Virtualized (recycled-row) list primitive — the virtualizer. Renders only the items currently in the viewport; intended for long lists where `scroll_view` over `for` would blow up the view tree. Written `flat_list(data = …, render = …)` in `ui!`, or `flat_list(..)` from `idealyst::primitives::flat_list`; the primitive-set name (`primitives = [...]`) is `virtualizer`. Sized as a viewport: it fills its parent's main axis unless it is given a size on its scroll axis (`height`, or `width` when horizontal); `max_height` caps it.",
        props: &[
            PropFieldSpec {
                name: "data",
                type_str: "Signal<Vec<T>>",
                doc: "Items to virtualize. The framework reads `.len()` to size the scroll content and renders a window of children around the current viewport.",
                constraint: "`flat_list` spelling; the raw builder takes `item_count` / `item_key` closures",
            },
            PropFieldSpec {
                name: "render",
                type_str: "Fn(usize, &T) -> Element",
                doc: "Builds one row from its index and item. Runs once per mount. On a data change, a row whose `key` survives is kept as-is if its item is unchanged (`==`) and re-rendered if it changed — so row-local state survives only while its own item is unchanged. Rows are recycled — do not keep state in the closure.",
                constraint: "",
            },
            PropFieldSpec {
                name: "key",
                type_str: "Fn(usize, &T) -> u64",
                doc: "Stable identity per item, so a reorder or insert moves rows instead of rebuilding them; a surviving key keeps its row unless its item changed. Default: the index — content stays correct, but an insert or reorder re-renders every visible row, so pass a stable id.",
                constraint: "",
            },
            PropFieldSpec {
                name: "size",
                type_str: "FlatListItemSize<T>",
                doc: "Row extent along the scroll axis: `fixed_size(px)` or a per-item closure. Default: `fixed_size(48.0)`.",
                constraint: "",
            },
            PropFieldSpec {
                name: "axis",
                type_str: "Axis",
                doc: "Scroll direction. Default vertical. Set once at mount.",
                constraint: "",
            },
            PropFieldSpec {
                name: "lanes",
                type_str: "impl IntoValue<Lanes>",
                doc: "Cross-axis lanes for a uniform grid (`Lanes::Fixed(n)`). Default one lane — a plain list. Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "gap",
                type_str: "impl IntoValue<f32>",
                doc: "Spacing between rows and between lanes, in logical px — shorthand for `main_spacing` + `cross_spacing`. Takes a value, signal or closure and updates in place.",
                constraint: "conflicts with `main_spacing` / `cross_spacing`",
            },
            PropFieldSpec {
                name: "main_spacing",
                type_str: "impl IntoValue<f32>",
                doc: "Spacing between rows along the scroll axis, in logical px. Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "cross_spacing",
                type_str: "impl IntoValue<f32>",
                doc: "Spacing between lanes across the scroll axis, in logical px. Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "overscan",
                type_str: "impl IntoValue<f32>",
                doc: "Extra viewport-fractions to lay out off-screen in each direction so a fling has rows ready. Default backend-chosen. Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "safe_area",
                type_str: "impl IntoValue<SafeAreaSides>",
                doc: "Inset the list's own CONTENT by the safe area on the named sides — the first and last rows clear the notch / home indicator while the scroller itself still runs edge to edge. Unset: no inset. Same three-state contract as `scroll_view`'s. Takes a value, signal or closure and updates in place.",
                constraint: "inline prop or builder method `.safe_area(..)`; backends: ios",
            },
            PropFieldSpec {
                name: "on_scroll",
                type_str: "Fn(f32, f32)",
                doc: "Content offset `(x, y)` in logical px per scroll event. Installed only when given — a listener costs a native crossing per frame of a fling.",
                constraint: "inline prop or builder method `.on_scroll(..)`",
            },
            PropFieldSpec {
                name: "on_end_reached",
                type_str: "Fn()",
                doc: "Called once when the reader arrives within `end_reached_threshold` of the last item — edge-triggered, re-armed on leaving, never for content that fits. The paging hook a virtualizer exists to serve: fetch the next page as they approach the end. Answered on iOS, Android, web, macOS, Linux and Windows; a no-op on the GPU backend, where a list that only grows this way stops growing.",
                constraint: "inline prop or builder method `.on_end_reached(..)`; backends: ios, android, web, macos, linux, windows",
            },
            PropFieldSpec {
                name: "end_reached_threshold",
                type_str: "impl IntoValue<f32>",
                doc: "How close to the end counts as arriving, in logical px. `0` (default) is the very end; a screenful prefetches the next page before the reader gets there. Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "content_inset_end",
                type_str: "impl IntoValue<f32>",
                doc: "Empty scroll range after the last row, in logical px along the scroll axis: room for a reply box or toolbar floating over the list's end. Rows still scroll under it and the scrollbar runs the whole list. An end-anchored list rests its last row this far from the edge, stays pinned while it changes (a reply box growing a line), and keeps a scrolled-up reader's rows where they are. Constant or reactive (a `Signal` following the overlay's height). Added to `safe_area`'s inset.",
                constraint: "inline prop or builder method `.content_inset_end(..)`; backends: web, ios, android, macos, linux, windows, gpu",
            },
            PropFieldSpec {
                name: "content_inset_start",
                type_str: "impl IntoValue<f32>",
                doc: "Empty scroll range before the first row, as `content_inset_end` is after the last: room for a header floating over the list's start. Scroll offsets count from the top of the inset, so the first row sits at offset `content_inset_start`.",
                constraint: "inline prop or builder method `.content_inset_start(..)`; backends: web, ios, android, macos, linux, windows, gpu",
            },
            PropFieldSpec {
                name: "anchor",
                type_str: "ListAnchor",
                doc: "Which edge of its content the list keeps still. `ListAnchor::Start` (default) opens at index 0. `ListAnchor::End` is a chat: index 0 is still the oldest item, but the list opens at its last one, stays pinned there while items arrive and rows grow, keeps the last row in view where it is while the reader has scrolled up (pages prepended, rows above measured), and lays short content against its end. Scroll coordinates still count from index 0. Set once at mount.",
                constraint: "inline prop or builder method `.anchor(..)`; backends: web, ios, android, macos, linux, windows, gpu",
            },
            PropFieldSpec {
                name: "on_start_reached",
                type_str: "Fn()",
                doc: "Called once when the reader arrives within `start_reached_threshold` of index 0 — edge-triggered, re-armed on leaving, never for content that fits. The mirror of `on_end_reached`: page back through older items in an end-anchored list.",
                constraint: "inline prop or builder method `.on_start_reached(..)`",
            },
            PropFieldSpec {
                name: "start_reached_threshold",
                type_str: "impl IntoValue<f32>",
                doc: "How close to the start counts as arriving, in logical px. `0` (default) is the very start. Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "on_at_end",
                type_str: "Fn(bool)",
                doc: "Called with whether the reader is at the end of the list (within 2 px): first with the state the list opens in, then on each change. In an end-anchored list this is \"pinned\" — drive a \"jump to latest\" button from it.",
                constraint: "inline prop or builder method `.on_at_end(..)`",
            },
            COMMON_STYLE_FIELD,
            COMMON_ACCESSIBILITY_FIELD,
        ],
        category: PrimitiveCategory::Advanced,
        backends: ALL_BACKENDS,
        _seal: (),
    }
}

inventory::submit! {
    PrimitiveEntry {
        name: "graphics",
        pascal_name: "Graphics",
        docs: "GPU-rendered drawing surface. Local-render only — emits a placeholder under runtime-server.",
        props: &[
            PropFieldSpec {
                name: "on_ready",
                type_str: "impl FnMut(OnReadyEvent)",
                doc: "REQUIRED. Fires once the GPU surface exists, with what you need to start drawing.",
                constraint: "required",
            },
            PropFieldSpec {
                name: "on_resize",
                type_str: "impl FnMut(OnResizeEvent)",
                doc: "Fires when the surface's size changes.",
                constraint: "",
            },
            PropFieldSpec {
                name: "on_lost",
                type_str: "impl FnMut()",
                doc: "Fires when the surface is lost (the GPU context went away); recreate resources on the next `on_ready`.",
                constraint: "",
            },
            PropFieldSpec {
                name: "on_handle",
                type_str: "FnOnce(GraphicsHandle)",
                doc: "Receives the surface's handle once it mounts.",
                constraint: "builder-only — chain `.on_handle(…)` after the call",
            },
            COMMON_STYLE_FIELD,
            COMMON_ACCESSIBILITY_FIELD,
        ],
        category: PrimitiveCategory::Advanced,
        backends: ALL_BACKENDS,
        _seal: (),
    }
}

inventory::submit! {
    PrimitiveEntry {
        name: "when",
        pascal_name: "When",
        docs: "Reactive two-way branch — what `ui!` lowers an `if` whose condition reads a signal to. **Write `if open.get() { … } else { … }` inside `ui!`**; the macro decides static vs reactive and gives a missing `else` an out-of-flow placeholder so the toggle never shifts layout. The active branch is rebuilt from scratch when the condition flips (dispose-on-hide: state in the hidden branch is lost) and is NOT rebuilt while the condition stays the same. The `when(cond = …, then = …, otherwise = …)` tag and the `idealyst::when(cond, then, otherwise)` fn are the lowering, not the authoring form — the `prefer-ui-control-flow` lint flags hand calls.",
        props: &[
            PropFieldSpec {
                name: "cond",
                type_str: "impl Fn() -> bool + 'static",
                doc: "Reactive predicate; the branch swaps when its value changes.",
                constraint: "",
            },
            PropFieldSpec {
                name: "then",
                type_str: "impl Fn() -> impl IntoElement + 'static",
                doc: "Builds the subtree shown while `cond` is true. Re-run on each flip to true.",
                constraint: "",
            },
            PropFieldSpec {
                name: "otherwise",
                type_str: "impl Fn() -> impl IntoElement + 'static",
                doc: "Builds the subtree shown while `cond` is false.",
                constraint: "",
            },
        ],
        category: PrimitiveCategory::ControlFlow,
        backends: ALL_BACKENDS,
        _seal: (),
    }
}

inventory::submit! {
    PrimitiveEntry {
        name: "switch",
        pascal_name: "Switch",
        docs: "Reactive multi-way branch keyed on a value — what `ui!` lowers a `match` whose scrutinee reads a signal to. **Write `match mode.get() { Mode::A => { … } Mode::B => { … } }` inside `ui!`** (a tuple scrutinee works too). The arm is rebuilt only when the key changes by `PartialEq`, so an equal re-fire keeps the mounted subtree. No `ui!` tag; `idealyst::switch(scrutinee, render)` is the lowering, and the `prefer-ui-control-flow` lint flags hand calls. Two shapes the macro can't express keep the direct call with a reasoned suppression: a static-prop fast path (branching on a value derived from a `Reactive<T>` prop with no reactive hole when the prop is static) and a keyed rebuild of one shape (one subtree rebuilt when a derived key changes).",
        props: &[
            PropFieldSpec {
                name: "scrutinee",
                type_str: "impl Fn() -> S + 'static  (S: PartialEq + 'static)",
                doc: "Reads the signals the branch depends on and returns the key.",
                constraint: "",
            },
            PropFieldSpec {
                name: "render",
                type_str: "impl Fn(&S) -> Element + 'static",
                doc: "Builds the subtree for the current key. Re-run only when the key changes.",
                constraint: "",
            },
        ],
        category: PrimitiveCategory::ControlFlow,
        backends: ALL_BACKENDS,
        _seal: (),
    }
}

inventory::submit! {
    PrimitiveEntry {
        name: "repeat",
        pascal_name: "Repeat",
        docs: "Reactive list rendering — for each item in a signal-backed `Vec`, render one subtree. Use `Virtualizer`/`FlatList` instead for long lists.",
        props: &[
            PropFieldSpec {
                name: "items",
                type_str: "Signal<Vec<T>>",
                doc: "Reactive item list.",
                constraint: "",
            },
            PropFieldSpec {
                name: "render",
                type_str: "impl Fn(&T) -> Element",
                doc: "Per-item subtree builder.",
                constraint: "",
            },
        ],
        category: PrimitiveCategory::ControlFlow,
        backends: ALL_BACKENDS,
        _seal: (),
    }
}

inventory::submit! {
    PrimitiveEntry {
        name: "link",
        pascal_name: "Link",
        docs: "Navigation link — backend-specific URL handling. Native opens via the platform's URL scheme handler; web is `<a href>`; navigates within navigator routes when the URL matches one.",
        props: &[
            PropFieldSpec {
                name: "route",
                type_str: "&Route<P>",
                doc: "In-app destination, resolved against the enclosing navigator (a stack pushes, a swap selects).",
                constraint: "`route` (+ `params`) OR `external`, not both (compile error)",
            },
            PropFieldSpec {
                name: "params",
                type_str: "P: RouteParams",
                doc: "The route's params. Default `()`.",
                constraint: "",
            },
            PropFieldSpec {
                name: "external",
                type_str: "impl IntoValue<String>",
                doc: "Off-app URL: a real `<a href>` on web (a new tab for `http(s)`, this tab for `mailto:` / `tel:` / `sms:`), the platform URL opener on native.",
                constraint: "",
            },
            PropFieldSpec {
                name: "target",
                type_str: "impl IntoValue<LinkTarget>",
                doc: "Where the link opens on web: `Auto` (default: external `http(s)` in a new tab, `mailto:`/`tel:`/`sms:` and in-app links in this one), `SameWindow` or `NewTab`. SSR writes the same `target`. Native ignores it. Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "anchor",
                type_str: "impl IntoValue<String>",
                doc: "The in-page anchor a route link scrolls to: the destination screen's `view(anchor = …)`. The href gains `#name`; activating the link opens the screen scrolled to the anchor, and on the screen already showing it only scrolls (no navigation). On web the address bar keeps `path#name`. Takes a value, signal or closure and updates in place.",
                constraint: "route links only (an `external` link with `anchor` is a compile error: put the `#fragment` in its URL)",
            },
            PropFieldSpec {
                name: "url",
                type_str: "impl IntoValue<String>",
                doc: "Override the `href` (live when given a closure/signal).",
                constraint: "",
            },
            PropFieldSpec {
                name: "on_activate",
                type_str: "Fn()",
                doc: "Called when the link is activated, alongside its navigation.",
                constraint: "",
            },
            PropFieldSpec {
                name: "children",
                type_str: "Vec<Element>",
                doc: "Link content (text, icon, etc.).",
                constraint: "",
            },
            COMMON_STYLE_FIELD,
            COMMON_ACCESSIBILITY_FIELD,
        ],
        category: PrimitiveCategory::Composition,
        backends: ALL_BACKENDS,
        _seal: (),
    }
}

inventory::submit! {
    PrimitiveEntry {
        name: "portal",
        pascal_name: "Portal",
        docs: "Renders children at the root of the view tree regardless of where the portal appears. Used for modals, tooltips, and any UI that should escape layout / overflow clipping. CAVEAT: `portal` is NOT an author `ui!`/`jsx!` tag — there is no `portal` primitive in the macro's tag table, so `ui! { portal() { … } }` will NOT compile. It's the low-level primitive the `overlay` / `anchored_overlay` compositions lower to. For modals/drawers/sheets use `overlay` (viewport-anchored, with backdrop + focus-trap wiring); for popovers/tooltips/dropdowns/menus use `anchored_overlay`. Reach for the builder `runtime_vocabulary::portal(target)` (`.child` / `.children`, `.on_dismiss`, `.on_handle`, then `.build()`) only for a backdrop-less teleport the compositions can't express.",
        props: &[
            PropFieldSpec {
                name: "children",
                type_str: "Vec<Element>",
                doc: "Subtree to teleport to the root.",
                constraint: "",
            },
        ],
        category: PrimitiveCategory::Composition,
        backends: ALL_BACKENDS,
        _seal: (),
    }
}

inventory::submit! {
    PrimitiveEntry {
        name: "presence",
        pascal_name: "Presence",
        docs: "THE canonical primitive for animated show/hide. Wrap children whose mount/unmount should animate — the framework applies the `enter` state before first paint then interpolates to rest, and on hide plays the `exit` state before actually dropping the subtree. This is the DECLARATIVE animation tool (contrast the imperative `animated!` value driver): reach for `presence` whenever a panel/modal/toast should fade or slide in and out. The prop is `present` (a reactive `Fn() -> bool`) — NOT `when` (that's the `when` control-flow primitive; `presence(when = …)` is a compile error naming the valid props). `enter`/`exit` are `PresenceAnim` values built from a `PresenceState` (opacity + 2D translate + uniform scale — the cross-backend-cheap vocabulary) plus a duration and `Easing`. LAYOUT-TRANSPARENT on every backend: presence adds no box of its own, so its child lays out exactly as if it were the direct child of presence's parent — a `position: Absolute` child's insets resolve against presence's parent (put the absolute layer INSIDE presence; no extra absolute-fill wrapper needed), a `flex_grow` child fills, and a column of presence-wrapped toasts keeps its `gap`. The enter/exit transform animates the child itself. Having no box, it takes no style: `presence(style = …)` compiles and is ignored, so style the child.",
        props: &[
            PropFieldSpec {
                name: "present",
                type_str: "impl Fn() -> bool",
                doc: "Reactive presence predicate. Children mount + play `enter` when it flips true; play `exit` then unmount when it flips false. Defaults to always-present if unset — real call sites always bind it. This is the prop, NOT `when`.",
                constraint: "builder method `.present(..)` — set it or the subtree never hides",
            },
            PropFieldSpec {
                name: "enter",
                type_str: "impl IntoValue<PresenceAnim>",
                doc: "Entrance animation: the `PresenceState` applied before first paint, interpolated back to rest over `duration_ms`/`easing`. Build via `PresenceAnim::new(PresenceState::rest().opacity(0.0).translate_y(8.0), 200, Easing::EaseOut)` or the `PresenceAnim::fade(ms, easing)` helper. Takes a value, signal or closure and updates in place.",
                constraint: "builder method `.enter(anim)`",
            },
            PropFieldSpec {
                name: "exit",
                type_str: "impl IntoValue<PresenceAnim>",
                doc: "Exit animation: the `PresenceState` interpolated toward before the scope drops. Same shape as `enter` (mirror it for a symmetric fade/slide). A flip back to `present` mid-exit builds a FRESH child (playing `enter`) while the outgoing one finishes its exit — a crossfade. Takes a value, signal or closure and updates in place.",
                constraint: "builder method `.exit(anim)`",
            },
            PropFieldSpec {
                name: "children",
                type_str: "Vec<Element>",
                doc: "Animated subtree. Built fresh on every false → true flip of `present` (including one mid-exit) — child-local signals/refs do NOT survive a hide/show, so keep state that must persist outside the presence.",
                constraint: "",
            },
            COMMON_ACCESSIBILITY_FIELD,
        ],
        category: PrimitiveCategory::Composition,
        backends: ALL_BACKENDS,
        _seal: (),
    }
}

// `overlay` / `anchored_overlay` are COMPOSITIONS, not primitives of their
// own: the `ui!` macro lowers them to a portal item (adding the backdrop +
// focus-trap wiring around the caller's children — see
// `emit_overlay`/`emit_anchored_overlay` in `crates/runtime/macros-expand/src/ui.rs`
// and the builders in `crates/runtime/vocabulary/src/builders/portal.rs`). They
// ARE first-class author `ui!`/`jsx!` tags (in `canonical_primitive`), which
// is why they're catalogued here even though they have no dedicated variant.
inventory::submit! {
    PrimitiveEntry {
        name: "overlay",
        pascal_name: "Overlay",
        docs: "THE modal / drawer / full-screen-sheet tag. Viewport-anchored composition that teleports its children above everything (lowering to `Element::Portal`) and wires the backdrop scrim + focus trap for you. Use it for confirm dialogs, modals, bottom sheets, drawers — anything centered or edge-pinned over a dimmed background. Gate visibility with reactive control flow (`when(open, || ui!{ overlay(...) { … } })`) or wrap in `presence` for an animated open/close. For popovers/tooltips/dropdowns/context-menus anchored to a specific element, use `anchored_overlay` instead. Defaults: `Center` placement, `Dismiss` backdrop (tap-scrim-to-close), focus-trap ON.",
        props: &[
            PropFieldSpec {
                name: "placement",
                type_str: "impl IntoValue<ViewportPlacement>",
                doc: "Where the content sits in the viewport (`Center`, edges, corners). Default `Center`. Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "backdrop",
                type_str: "impl IntoValue<BackdropMode>",
                doc: "Scrim behavior: `Dismiss` (a press of any button on the scrim — tap, click, right-click — fires `on_dismiss`; default), `Opaque` (scrim swallows taps, host drives close), or `None` (no scrim, viewport behind stays interactive). Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "on_dismiss",
                type_str: "impl Fn()",
                doc: "Called when the backdrop is pressed under `BackdropMode::Dismiss` — with any button: a right- or middle-click dismisses too, and the native context menu is suppressed — and by the framework's dismiss path. Typical body flips your open signal false: `move || open.set(false)`. Runs batched.",
                constraint: "",
            },
            PropFieldSpec {
                name: "on_back",
                type_str: "impl Fn()",
                doc: "Fires for the system Back alone (only Android sends it to an overlay), in place of `on_dismiss`, so Back can go one step while Escape and the backdrop close everything. Unset, Back calls `on_dismiss`. Runs batched.",
                constraint: "",
            },
            PropFieldSpec {
                name: "trap_focus",
                type_str: "impl IntoValue<bool>",
                doc: "Keep keyboard/AT focus inside the overlay while open. Default `true` (modal semantics). Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "backdrop_style",
                type_str: "Option<StyleSource>",
                doc: "Style override for the scrim layer (e.g. tint / opacity). Ignored when `backdrop = None`.",
                constraint: "",
            },
            PropFieldSpec {
                name: "children",
                type_str: "Vec<Element>",
                doc: "The overlay content, rendered above the backdrop. Wrapped in a styleable content view (see `style`).",
                constraint: "",
            },
            PropFieldSpec {
                name: "style",
                type_str: "impl IntoStyleProp",
                doc: "Style for the content wrapper view — the view that holds your children and takes taps (`pointer-events: auto`). The portal root itself never takes a tap.",
                constraint: "",
            },
            PropFieldSpec {
                name: "click_through",
                type_str: "impl IntoValue<bool>",
                doc: "The content wrapper inherits `pointer-events: none` instead of taking taps, so its empty areas pass them to the page beneath (a full-width toast strip); descendants opt back in with `pointer_events: Auto` (ToastHost's cards). Same on every backend. Takes a value, signal or closure and updates in place.",
                constraint: "pair with `backdrop = None` — a `Dismiss`/`Opaque` backdrop covers the window regardless",
            },
            PropFieldSpec {
                name: "layer",
                type_str: "PortalLayer",
                doc: "The stacking layer: `Normal` (default) stacks by mount order among the other portals; `Topmost` keeps the overlay, its backdrop included, above every normal portal, including ones mounted after it (a toast stack). Set once at mount.",
                constraint: "",
            },
            PropFieldSpec {
                name: "on_handle",
                type_str: "FnOnce(PortalHandle)",
                doc: "Receives the portal's handle once it mounts. The overlays take no `bind`: this is how to reach the handle.",
                constraint: "builder-only — chain `.on_handle(…)` after the call",
            },
        ],
        category: PrimitiveCategory::Composition,
        backends: ALL_BACKENDS,
        _seal: (),
    }
}

inventory::submit! {
    PrimitiveEntry {
        name: "anchored_overlay",
        pascal_name: "AnchoredOverlay",
        docs: "Element-anchored overlay for popovers, tooltips, dropdowns, and context menus — content positioned relative to a target element rather than the viewport. Like `overlay`, it's a composition that lowers to `Element::Portal`, but it takes a required `target` (an `AnchorTarget`, typically a `Ref` to the trigger) and positions with `side`/`align`/`offset`. Defaults suit the typical popover: side `Below`, align `Start`, offset `0`, backdrop `None` (page behind stays interactive), focus-trap OFF. For centered/edge modals use `overlay`.",
        props: &[
            PropFieldSpec {
                name: "target",
                type_str: "AnchorTarget",
                doc: "REQUIRED. The element to anchor to (usually a `Ref` filled by the trigger). Passed positionally by the lowering; omitting it is a compile error. Set once at mount.",
                constraint: "required — `target = ...`",
            },
            PropFieldSpec {
                name: "side",
                type_str: "impl IntoValue<ElementSide>",
                doc: "Which side of the target the content prefers (`Above`/`Below`/`Start`/`End`). Default `Below`. If the content doesn't fit on that side and the opposite side has more room, it flips; it is then clamped inside the viewport. The overlay re-places whenever the trigger moves, the viewport resizes, or its OWN content resizes (e.g. a header search filtering a menu's rows), and it keeps the side it is already on while the content still fits there — so a flipped-above menu that shrinks keeps its bottom edge on the trigger instead of jumping across it. Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "align",
                type_str: "impl IntoValue<ElementAlign>",
                doc: "Cross-axis alignment against the target edge (`Start`/`Center`/`End`). Default `Start`. Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "offset",
                type_str: "impl IntoValue<f32>",
                doc: "Gap in px between the target and the content along `side`. Default `0`. Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "backdrop",
                type_str: "impl IntoValue<BackdropMode>",
                doc: "Scrim behavior. Default `None` (page stays interactive — typical popover UX). Set `Dismiss` for a click-away scrim that fires `on_dismiss`. Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "on_dismiss",
                type_str: "impl Fn()",
                doc: "Fired by the dismiss path (and a `Dismiss` backdrop tap). Flip your open signal false here. Runs batched.",
                constraint: "",
            },
            PropFieldSpec {
                name: "on_back",
                type_str: "impl Fn()",
                doc: "Fires for the system Back alone (only Android sends it to an overlay), in place of `on_dismiss`, so Back can go one step while Escape and the backdrop close everything. Unset, Back calls `on_dismiss`. Runs batched.",
                constraint: "",
            },
            PropFieldSpec {
                name: "trap_focus",
                type_str: "impl IntoValue<bool>",
                doc: "Keep focus inside the popover while open. Default `false` (popovers usually don't trap). Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "backdrop_style",
                type_str: "Option<StyleSource>",
                doc: "Style override for the scrim layer. Ignored under `backdrop = None`.",
                constraint: "",
            },
            PropFieldSpec {
                name: "children",
                type_str: "Vec<Element>",
                doc: "Popover / menu content, positioned against `target`.",
                constraint: "",
            },
            PropFieldSpec {
                name: "style",
                type_str: "impl IntoStyleProp",
                doc: "Style for the content wrapper view that holds the children and takes taps. There is no `click_through`: a popover's content is all interactive.",
                constraint: "",
            },
            PropFieldSpec {
                name: "collision_insets",
                type_str: "impl IntoValue<EdgeInsets>",
                doc: "Viewport edges the popover stays clear of: it flips and clamps inside the viewport minus these insets (a fixed header, a tab bar). Overrides the insets an ancestor set with `provide_overlay_insets`. Takes a value, signal or closure and updates in place.",
                constraint: "",
            },
            PropFieldSpec {
                name: "layer",
                type_str: "PortalLayer",
                doc: "The stacking layer, as on `overlay`: `Normal` (default) or `Topmost`. Set once at mount.",
                constraint: "",
            },
            PropFieldSpec {
                name: "on_handle",
                type_str: "FnOnce(PortalHandle)",
                doc: "Receives the portal's handle once it mounts. The overlays take no `bind`: this is how to reach the handle.",
                constraint: "builder-only — chain `.on_handle(…)` after the call",
            },
        ],
        category: PrimitiveCategory::Composition,
        backends: ALL_BACKENDS,
        _seal: (),
    }
}

#[cfg(test)]
mod tests {
    use crate::PrimitiveEntry;

    /// Catalogued entries that are deliberately NOT `ui!` tags, each with
    /// what an author writes instead. Anything else in the catalog must be
    /// a tag.
    const NOT_TAGS: &[(&str, &str)] = &[
        ("portal", "the low-level teleport `overlay` / `anchored_overlay` lower to"),
        ("switch", "what a reactive `match` in `ui!` lowers to; authors write `match`"),
        ("repeat", "what a keyed `for` lowers to; authors write `for`"),
    ];

    /// The tag table: the match arms of `canonical_primitive`, read as
    /// text because the macro-parse crate is not a dependency of the
    /// catalog. Fails loudly if the shape drifts.
    fn ui_tags() -> Vec<String> {
        let src = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../runtime/macros-parse/src/primitives.rs"
        ))
        .expect("read runtime-macros-parse/src/primitives.rs");
        let tags: Vec<String> = src
            .lines()
            .filter_map(|l| l.trim().strip_prefix('"'))
            .filter_map(|l| l.split_once("\" => Some(").map(|(n, _)| n.to_string()))
            .collect();
        assert!(tags.len() >= 15, "parser drifted from canonical_primitive: {tags:?}");
        tags
    }

    /// F-1 of docs/specs/3868-design-primitives.md: `pressable` and
    /// `text_area` were catalogued primitives with no `ui!` tag, so no
    /// tool writing `ui!` (the design export among them) could emit them,
    /// and `pressable(on_click = f) { … }` failed with a parse error about
    /// angle brackets. This pins the two tables together both ways.
    #[test]
    fn catalog_primitives_match_the_ui_tag_table() {
        let tags = ui_tags();
        let catalog: Vec<&str> = inventory::iter::<PrimitiveEntry>().map(|e| e.name).collect();

        for name in &catalog {
            let exempt = NOT_TAGS.iter().any(|(n, _)| n == name);
            let tagged = tags.iter().any(|t| t == name);
            assert!(
                tagged || exempt,
                "catalog primitive `{name}` has no `ui!` tag: add it to `canonical_primitive` \
                 (with a prop surface in macros-expand's `prim_surface`), or list it in NOT_TAGS \
                 with what authors write instead"
            );
            assert!(!(tagged && exempt), "`{name}` is a `ui!` tag now; drop it from NOT_TAGS");
        }
        for tag in &tags {
            assert!(
                catalog.contains(&tag.as_str()),
                "`ui!` tag `{tag}` has no catalog entry in mcp-catalog/src/primitives.rs"
            );
        }
        for (name, _) in NOT_TAGS {
            assert!(catalog.contains(name), "NOT_TAGS names `{name}`, which is not catalogued");
        }
    }
}
