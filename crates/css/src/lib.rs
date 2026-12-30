//! Platform-neutral `StyleRules` → CSS string conversion.
//!
//! Each framework style enum (`FlexDirection`, `AlignItems`, …) has a
//! tiny `fn _css(v) -> &'static str` mapping it to the matching CSS
//! keyword. The top-level [`rules_to_css`] walks every `StyleRules`
//! field and produces a CSS declaration body suitable for one class
//! (or an inline `style="…"` attribute).
//!
//! This lives in its own crate — not the runtime (CSS is not a core
//! primitive; core stays platform-agnostic) and not `backend-web` (which
//! links the wasm-only `web-glue` JS boundary and cannot build for a
//! native server). Both the web backend and the SSR backend depend on
//! it so a node's first-paint CSS is byte-identical across the two.

use runtime_shared::StyleRules;
use std::fmt::Write as _;

// ---------------------------------------------------------------------------
// Base reset + per-primitive default styles — single source of truth
// shared by the web backend (applied at create/init time) and the SSR
// backend (emitted in `<head>` / set inline on the same nodes), so the
// SSR first paint inherits the same primitive defaults the live app has.
// ---------------------------------------------------------------------------

/// Universal `box-sizing: border-box`. The framework's box model is
/// React-Native-style — padding/border live INSIDE the declared
/// width/height. Without this the browser's default `content-box` adds
/// padding OUTSIDE the size, so e.g. a 100%-height sidebar with padding
/// ends up taller than the viewport and overflows/scrolls. Specificity 0,
/// so any author class rule that sets `box-sizing` still wins.
pub const BOX_SIZING_RESET: &str = "*, *::before, *::after { box-sizing: border-box; }";

/// `<button>` element reset. `:where(button)` is specificity 0 so author
/// `apply_style` classes win; this just strips the browser's chunky
/// default chrome and restores flex centering. Cursor is intentionally
/// NOT set here — it's an author/component style property
/// (`StyleRules::cursor`) now, so the framework imposes no default
/// pointer; component libraries opt their buttons into `Cursor::Pointer`.
pub const BUTTON_RESET: &str = ":where(button) { all: unset; box-sizing: border-box; \
    font: inherit; color: inherit; display: inline-flex; \
    align-items: center; justify-content: center; }";

/// Form-control font reset. The browser UA stylesheet gives `<textarea>`
/// a `font-family: monospace` default (and form controls in general don't
/// inherit the document font the way `<div>`/`<span>` do). Left alone, a
/// framework `<textarea>` renders in a monospace face while every other
/// piece of UI text uses the host's sans body font — so the idea-ui
/// Textarea came out monospace even though nothing in its stylesheet asked
/// for it. `:where(...)` is specificity 0, so the fiddle's code-editor
/// stylesheet (which explicitly pins `font-family: ui-monospace, …`) and
/// any other author class still win; this only supplies a sane default for
/// controls that don't set their own family. Author origin beats the UA
/// origin regardless of specificity, so this defeats the UA monospace rule.
///
/// Also resets the UA **focus outline**: framework primitives are unstyled
/// leaves and components own their focus indication (idea-ui's Field draws its
/// own border-color focus ring), so the browser's default focus outline is at
/// best a redundant double-ring and at worst unwanted chrome on a bare,
/// transparently-styled input (e.g. an in-canvas text editor). `:where(...)`
/// is specificity 0, so a component that *does* want a UA outline can still
/// opt back in via any author class; nothing in the framework currently does.
pub const FORM_FONT_RESET: &str =
    ":where(input, textarea) { font-family: inherit; outline: none; }";

/// `<img>` object-fit default. The browser's UA default is `fill` (stretch),
/// but the framework's cross-backend default for [`ObjectFit`] is `Contain`
/// (aspect-fit) — the native backends letterbox, so web must not stretch or
/// the same author code looks different per platform. `:where(img)` is
/// specificity 0, so a minted author class that sets `object-fit` (e.g.
/// `ObjectFit::Cover`, specificity 0,1,0) always wins; this only supplies the
/// default for images whose sheet leaves `object_fit` unset.
///
/// [`ObjectFit`]: runtime_shared::ObjectFit
pub const IMG_FIT_RESET: &str = ":where(img) { object-fit: contain; }";

/// `<pre>` margin reset. The UA stylesheet gives `<pre>` a `1em` top and
/// bottom margin, which no native backend has: a `code_block` (rendered as
/// a `<pre>`) sat a font-height lower on the web than on iOS, Android or
/// macOS, and a line-number gutter beside a code editor drifted off its
/// lines by exactly that much. `:where(pre)` is specificity 0, so an author
/// margin still wins.
pub const PRE_MARGIN_RESET: &str = ":where(pre) { margin: 0; }";

/// Default text color: the installed theme's `color-text`
/// ([`runtime_shared::THEME_TEXT_COLOR_TOKEN`]), falling back to the
/// framework light theme's text color
/// ([`runtime_shared::THEME_TEXT_COLOR_FALLBACK`]) when no theme set it.
///
/// This is web's half of the cross-backend rule in
/// `runtime_shared::text_defaults`: content with no color of its own takes
/// the theme text color. The native backends resolve that token for an
/// unstyled `text()` and for an icon with no `color` (macOS: "the analogue
/// of web's `currentColor`"). On web both simply inherit CSS `color`, and
/// nothing supplied one, so they inherited the browser's black. Every
/// untinted idea-ui `Icon` in a dark theme rendered black (the Inspector's
/// sidebar icons). Declared on `html` it reaches every node by
/// inheritance, and `var()` re-tints on a theme swap through the cascade
/// with no per-node work. `:where(html)` is specificity 0, so an author
/// color anywhere below still wins.
pub const DEFAULT_TEXT_COLOR_RESET: &str = ":where(html) { color: var(--color-text, #1a1a1f); }";

/// Default size for a `graphics` surface's `<canvas>` (what GPU renderers such
/// as `canvas-vello` draw into): a block that fills its parent, so an unstyled
/// surface shows up at all instead of the HTML default 300×150.
///
/// It is a zero-specificity rule, NOT an inline style, so the author's sheet
/// wins: an inline `width/height: 100%` beats every class rule, so a sized
/// canvas (`.with_style` → a minted class) would keep 100% × 100% — under an
/// auto-height parent a 180 px square QR code rendered full-width and half
/// as tall. Scoped by the `data-graphics-id` attribute the web backend sets on
/// every graphics canvas, so other `<canvas>` elements are untouched.
///
/// Web-only: NOT part of [`base_reset_css`]. Only the live web backend stamps
/// `data-graphics-id`; an SSR page's canvas never carries it, so the rule
/// would match nothing there.
pub const GRAPHICS_FILL_RESET: &str =
    ":where(canvas[data-graphics-id]) { display: block; width: 100%; height: 100%; }";

/// A portal root's base stacking: above the app's own content, which lives
/// in `#app` beside the portal roots under `<body>`. Zero specificity, so a
/// `z_index` in the portal's style (a minted class) replaces it — how a
/// `PortalLayer::Topmost` portal (`TOPMOST_PORTAL_Z`) stays above the
/// normal portals mounted after it. Keyed on the `data-portal-id` the web
/// backend stamps on every portal root, and on [`SSR_PORTAL_ATTR`], which
/// marks a portal root in a server-rendered page.
///
/// NOT part of [`base_reset_css`]: the web backend installs it with its
/// stylesheet, and SSR adds it to `<head>` only when the page holds a portal.
pub const PORTAL_ROOT_RESET: &str =
    ":where([data-portal-id], [data-ssr-portal]) { z-index: 1000; }";

/// The attribute SSR stamps on a portal root. Not `data-portal-id`: the live
/// web backend reads that as its own portal's mount order and instance key,
/// and a server-rendered root is neither.
pub const SSR_PORTAL_ATTR: &str = "data-ssr-portal";

/// Inline style every portal root starts from: pinned to the viewport,
/// outside document flow. `pointer-events` and `z-index` stay off it so the
/// portal's own style (a minted class) can set them; the base `z-index` is
/// [`PORTAL_ROOT_RESET`].
pub const PORTAL_ROOT_BASE_STYLE: &str = "position: fixed;";

/// Inline placement CSS for a viewport portal root, written after
/// [`PORTAL_ROOT_BASE_STYLE`]. The web backend and SSR both use it, so a
/// server-rendered overlay sits where the live one will.
///
/// `Center` uses `top: 50%; left: 50%; transform: translate(-50%, -50%)`
/// rather than `inset: 0; margin: auto`, which needs an explicit size the
/// root does not have. `width: max-content; max-width: 100vw` keeps the
/// root from shrink-fitting against the space right of `left: 50%`
/// (content wrapped at half the viewport, where every native backend
/// centers it at natural width). The native containers implement the same
/// table (`runtime_shared::primitives::portal::viewport_container_rules`).
pub fn portal_viewport_placement_css(
    placement: runtime_shared::primitives::portal::ViewportPlacement,
) -> &'static str {
    use runtime_shared::primitives::portal::ViewportPlacement;
    match placement {
        ViewportPlacement::Center => PORTAL_CENTER_CSS,
        ViewportPlacement::Top => "top: 0; left: 0; right: 0;",
        ViewportPlacement::Bottom => "bottom: 0; left: 0; right: 0;",
        ViewportPlacement::Left => "top: 0; bottom: 0; left: 0;",
        ViewportPlacement::Right => "top: 0; bottom: 0; right: 0;",
        // A one-column grid stretches its content over the whole root,
        // the box the native containers give it.
        ViewportPlacement::FullScreen => "inset: 0; display: grid; grid-template-columns: 1fr;",
    }
}

/// `Center` placement, also where an anchored portal sits before its
/// anchor has been measured.
pub const PORTAL_CENTER_CSS: &str = "top: 50%; left: 50%; right: auto; bottom: auto; transform: translate(-50%, -50%); width: max-content; max-width: 100vw;";

/// A portal whose screen is behind the one shown (`PortalOps::set_portal_hidden`)
/// is neither drawn nor hit-tested, and stays mounted. The web backend marks
/// its root `data-portal-hidden`. `!important`, because the root carries
/// inline `display` for some placements (`FullScreen`'s `display: grid`)
/// and an author class may set one; a marker rule, not an inline
/// `display: none`, so showing it again restores whatever was there.
///
/// Web-only: NOT part of [`base_reset_css`]. A server-rendered page never
/// hides a portal.
pub const PORTAL_HIDDEN_RESET: &str = "[data-portal-hidden] { display: none !important; }";

/// Every framework container (`view`, `pressable`, `scroll_view` content,
/// `link`) is a flex COLUMN, as it is on every native backend, where Taffy
/// lays out every node as a flex column. The backends mark those elements
/// with `data-iv` and this one zero-specificity rule gives them the native
/// default, so an author class (display, direction) always wins.
///
/// Without it a container whose style sets no flex-container property was
/// a block box on web only, and its children's `flex-grow` and percentage
/// heights did nothing there: the same layout filled on native and
/// collapsed on web (nav-showcase's navigator outlets). A rule on a marker
/// attribute rather than a per-node class, so the style engine's `className` writes never clear it.
pub const VIEW_FLEX_RESET: &str = ":where([data-iv]) { display: flex; flex-direction: column; }";

/// The marker attribute [`VIEW_FLEX_RESET`] matches.
pub const VIEW_MARKER_ATTR: &str = "data-iv";

/// The content of a horizontally scrolling `scroll_view` (horizontal or
/// two-axis) is as wide as what it holds: `width: max-content` on each
/// child, reached through up to two nested reactive anchors
/// ([`REACTIVE_ANCHOR_STYLE`], `display: contents`, so their children are
/// the scroller's flex items).
///
/// A scroll view's children stack in a flex column, so a horizontal
/// scroller's content is a cross-axis child that `align-items: stretch`
/// would make exactly the viewport's width, with everything past the
/// viewport overflowing it. The native backends get the same default from
/// `runtime_layout` (Taffy `width: max-content` on horizontal-scroll
/// content), where an overflowing child cannot be clicked: AppKit and
/// UIKit hit-test a view only inside its superview's bounds. Zero
/// specificity, so an author `width` wins; an author `min_width: 100%`
/// floors short content at the viewport.
pub const HSCROLL_CONTENT_RESET: &str = ":where([data-ihx] > *, \
[data-ihx] > [style=\"display: contents\"] > *, \
[data-ihx] > [style=\"display: contents\"] > [style=\"display: contents\"] > *) \
{ width: max-content; }";

/// The marker attribute [`HSCROLL_CONTENT_RESET`] matches: set on every
/// `scroll_view` that scrolls along X.
pub const HSCROLL_MARKER_ATTR: &str = "data-ihx";

/// `touch-action: manipulation` on every element: a touch browser does not
/// wait for, or act on, a double tap, so two quick presses on a button are
/// two presses, as on native. iOS Safari ignores `user-scalable=no` and
/// zooms the page on a double tap anywhere `touch-action` is `auto`.
///
/// On every element rather than the root alone: the browser takes the
/// allowed touch behaviours from the touched element and its ancestors only
/// up to the nearest scroll container, and an app scrolls inside its own
/// `scroll_view`s, so a value on `html` never reaches a button inside one.
/// `manipulation` still allows panning (scroll views scroll) and pinch zoom
/// (the user can zoom), on a node with a touch handler too: a handler that
/// claims its gesture (drag, pan, pinch) stops the browser's pan through
/// a cancelled `touchmove` instead (`backend_web::primitives::touch`), so
/// a tap-only handler leaves a swipe to the scroller, as on native.
pub const TOUCH_ACTION_RESET: &str = ":where(*) { touch-action: manipulation; }";

/// The document fills the visible viewport: `100dvh`, which follows a phone
/// browser's toolbars as they show and hide, with `100%` first as the
/// fallback a browser without dynamic viewport units keeps (it drops the
/// declaration it can't parse).
///
/// `height: 100%` on `html` alone resolves to the large viewport in iOS
/// Safari, the height with its toolbars collapsed. An app scrolls inside its
/// own `scroll_view`, so the document never scrolls and the toolbars never
/// collapse: the bottom of every screen sat under the toolbar. The mount
/// (`#app`, `height: 100%` in the index.html) resolves against `body`, so it
/// follows.
///
/// Plain `html, body` (specificity 0,0,1), not `:where`: the web backend's
/// sheet is appended to `<head>` after the page's own `<style>`, so this
/// replaces the `height: 100%` an app's index.html sets for the same
/// elements. Web and SSR only (a native backend has no document).
pub const ROOT_VIEWPORT_RESET: &str = "html, body { height: 100%; height: 100dvh; }";

/// A word wider than its line (a path, a URL, an id) breaks inside the
/// line instead of running past its box, as every native label breaks it
/// (UIKit/AppKit word wrapping, Android's `TextView`, Pango on GTK).
/// Without it a long unbroken value overflowed its column on web only and
/// an ancestor's clip cut it off (idea-ui-layout's `LabelValue`, LumiTask
/// #2872). `break-word`, not `anywhere`: it breaks only a word that cannot
/// fit a line of its own, so it never changes a text's min-content width
/// and a flex row sizes its items as before.
///
/// `overflow-wrap` inherits, so one zero-specificity rule on `html` reaches
/// every text node, and an author's own `overflow-wrap` wins. Text that
/// does not wrap (`white-space: pre`, a one-line `max_lines`) is untouched.
pub const TEXT_WRAP_RESET: &str = ":where(html) { overflow-wrap: break-word; }";

/// The attribute the web backend sets on a control and its ancestors while a
/// press that went to the control through its hit slop is held. The pressed
/// rules ([`state_pseudo`]) match it as they match `:active`.
pub const PRESSED_ATTR: &str = "data-iy-pressed";

/// The custom properties `rules_to_css` writes a view's hit slop to
/// (`hit_slop_top`, `_right`, `_bottom`, `_left`, `min_hit_size`), in that
/// order. The web backend reads them back with `getComputedStyle` when a
/// press begins, so a bundle whose styles are only class names (preminted)
/// carries the slop too.
pub const HIT_SLOP_PROPERTIES: [&str; 5] = ["--iy-hit-t", "--iy-hit-r", "--iy-hit-b", "--iy-hit-l", "--iy-hit-min"];

/// One `@property` rule per entry of [`HIT_SLOP_PROPERTIES`], in the same
/// order. Registering each as a non-inheriting `<length>` with an initial
/// value of `0px` does three things: a child never inherits its parent's
/// slop, the computed value is always px, and a value that is not a length
/// (a percentage, `auto`, `fit-content`, a token that resolves to one) falls
/// back to the initial `0px`, which is the rule for the lengths that don't
/// count (only absolute lengths do). A browser without `@property` (Safari
/// before 16.4, Firefox before 128) keeps boxes only; the backend reads
/// nothing then.
///
/// Web only: NOT part of [`base_reset_css`]. Only the live web backend
/// reads the properties (a server-rendered page runs no press script), so it
/// inserts these with its stylesheet, one `insertRule` each, and a hydrated
/// or preminted page registers them there. Keeping them out of the SSR
/// reset also keeps that reset byte-identical for every existing page.
pub const HIT_SLOP_PROPERTY_RULES: [&str; 5] = [
    "@property --iy-hit-t { syntax: \"<length>\"; inherits: false; initial-value: 0px; }",
    "@property --iy-hit-r { syntax: \"<length>\"; inherits: false; initial-value: 0px; }",
    "@property --iy-hit-b { syntax: \"<length>\"; inherits: false; initial-value: 0px; }",
    "@property --iy-hit-l { syntax: \"<length>\"; inherits: false; initial-value: 0px; }",
    "@property --iy-hit-min { syntax: \"<length>\"; inherits: false; initial-value: 0px; }",
];

/// The full base reset stylesheet ([`BOX_SIZING_RESET`] + [`BUTTON_RESET`]
/// + [`FORM_FONT_RESET`] + [`IMG_FIT_RESET`] +
/// [`DEFAULT_TEXT_COLOR_RESET`] + [`VIEW_FLEX_RESET`] + [`PRE_MARGIN_RESET`] +
/// [`HSCROLL_CONTENT_RESET`] + [`TOUCH_ACTION_RESET`] + [`TEXT_WRAP_RESET`]).
/// The SSR backend emits this
/// once in `<head>`; the web backend inserts the rules at low sheet indices.
///
/// Host-surface theming (body background, scrollbar) is **not** part of
/// the reset — it's owned by the theme SDK and routed through
/// `AppEnvOps::set_app_background` / `AppEnvOps::set_scrollbar_theme`, which
/// each backend applies however native (DOM rules on web/SSR, UIWindow
/// background on iOS, etc.). Keeping the reset theme-agnostic means a
/// vanilla framework user with no theme SDK still gets a sensible
/// `box-sizing` + `<button>` baseline without inheriting opinions about
/// color tokens that may not exist. The one color it does carry, the
/// default text color, names the token every backend already defaults to
/// and falls back to a concrete color when that token isn't installed.
pub fn base_reset_css() -> String {
    format!("{BOX_SIZING_RESET}{BUTTON_RESET}{FORM_FONT_RESET}{IMG_FIT_RESET}{DEFAULT_TEXT_COLOR_RESET}{VIEW_FLEX_RESET}{PRE_MARGIN_RESET}{HSCROLL_CONTENT_RESET}{TOUCH_ACTION_RESET}{TEXT_WRAP_RESET}")
}

/// Default inline style for a `Link` primitive's `<a>`: strip the
/// browser's blue/underlined anchor defaults so the wrapping content's
/// styling shows through (authors override via their own style).
pub const LINK_RESET_STYLE: &str = "color: inherit; text-decoration: none; display: inline-flex;";

/// Default inline style for a `Button`'s content box (icon + label row).
pub const BUTTON_CONTENT_STYLE: &str = "display:inline-flex;align-items:center;gap:0.4em;";

/// Default inline style for an `Icon`'s `<svg>`.
///
/// `display:block`, so the icon is a box the size of its glyph, as it is on
/// every native backend. Not `inline-block`: an icon whose parent view has
/// no flex property would sit on a line box, so the parent grows to the
/// inherited line-height and the glyph lands about 2px low beside a
/// centred label.
pub const ICON_STYLE: &str = "display:block;";

/// The old name of [`ICON_STYLE`], kept so a release that renamed it isn't
/// a breaking one. Its value is the new one: an icon is a block box now.
#[deprecated(note = "renamed to `ICON_STYLE` (and now `display:block`)")]
pub const ICON_INLINE_STYLE: &str = ICON_STYLE;

/// Inline style for a reactive `when`/`switch`/`each` anchor placeholder:
/// `display: contents` makes it **layout-transparent** so the branch's
/// children inherit the surrounding flex/sizing context (and form their
/// containing block from the real parent, not the anchor). Without it an
/// opaque `<div>` collapses widths, breaks `flex:1`/`width:100%`, and —
/// critically — gives a `position: sticky` child a too-short containing
/// block so it stops sticking. Both backends stamp this on anchors.
pub const REACTIVE_ANCHOR_STYLE: &str = "display: contents";

/// Mint the deterministic class name for a resolved style — `"ui-"` plus
/// the 16-char hex of a `DefaultHasher` over `content_key`. **Single
/// source of truth shared by the web backend and SSR**, so a given style
/// gets the *same* class name on both: the SSR first paint stamps the
/// identical `class="ui-…"` the live web backend would, and ships a
/// matching `.ui-…{…}` rule — structurally identical to the WASM render,
/// not approximated with inline styles.
pub fn hash_class_name(content_key: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    content_key.hash(&mut h);
    let n = h.finish();
    let mut s = String::with_capacity(19);
    s.push_str("ui-");
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for shift in (0..16).rev() {
        let nibble = ((n >> (shift * 4)) & 0xf) as usize;
        s.push(HEX[nibble] as char);
    }
    s
}

/// The class name for a resolved `StyleRules` (`hash_class_name` over its
/// `content_key`). The matching rule body is [`rules_to_css`].
pub fn style_class_name(rules: &StyleRules) -> String {
    hash_class_name(&rules.content_key())
}

/// Stable single-letter tag for an interaction-state bit, used only as a
/// disambiguator inside [`variant_class_key`] (NOT a CSS selector — that's
/// [`state_pseudo`]). Kept separate from the pseudo so the cache key stays
/// compact and never changes if the CSS pseudo spelling does.
fn state_key_tag(state: runtime_shared::StateBits) -> &'static str {
    use runtime_shared::StateBits;
    match state {
        StateBits::HOVERED => "h",
        StateBits::PRESSED => "p",
        StateBits::FOCUSED => "f",
        StateBits::DISABLED => "d",
        _ => "?",
    }
}

/// Canonical combined class/cache key for a styled element carrying
/// interaction-state and/or breakpoint overlays. **SINGLE SOURCE OF
/// TRUTH** — every CSS backend (web + SSR) MUST build the key through
/// this, so the same `(base, states, breakpoints)` mints the IDENTICAL
/// `ui-<hash>` class on both. Without it the server-rendered class and
/// the client-computed class diverge for any stateful/responsive style
/// (e.g. a hover button), and SSR→web hydration can't reuse the server's
/// styling — the adopted node's class gets swapped, re-painting it.
///
/// `base_key` is the caller's already-computed `base.content_key()`
/// (the web backend computes it once for its fast-path caches, so it's
/// passed in rather than recomputed here). Overlays are appended in a
/// fixed order: every state overlay (`;<tag>:<overlay-key>`), then every
/// breakpoint overlay (`;@<axis>:<overlay-key>`). Callers pass overlays
/// in the style-attach pass's stable order, so the key is deterministic.
pub fn variant_class_key(
    base_key: &str,
    overlays: &[(runtime_shared::StateBits, std::rc::Rc<StyleRules>)],
    breakpoint_overlays: &[(runtime_shared::Breakpoint, std::rc::Rc<StyleRules>)],
    container_overlays: &[(f32, std::rc::Rc<StyleRules>)],
) -> String {
    let mut key = String::with_capacity(base_key.len() + 64);
    key.push_str(base_key);
    for (bit, overlay) in overlays {
        key.push(';');
        key.push_str(state_key_tag(*bit));
        key.push(':');
        key.push_str(&overlay.content_key());
    }
    for (bp, overlay) in breakpoint_overlays {
        key.push(';');
        key.push('@');
        key.push_str(bp.axis_name().unwrap_or("__bp_xs"));
        key.push(':');
        key.push_str(&overlay.content_key());
    }
    // Container overlays carry their px threshold in the key (via the
    // `__cq_minw_<bits>` axis name) so two sheets that differ only in a
    // `container (min_width: …)` block mint distinct classes.
    for (threshold, overlay) in container_overlays {
        key.push(';');
        key.push('@');
        key.push_str(&runtime_shared::container_axis_name(*threshold));
        key.push(':');
        key.push_str(&overlay.content_key());
    }
    key
}

/// Whether a text node's style must mint a text-shadow class variant.
/// The CSS pseudo-class suffix for an interaction-state bit, so a state
/// overlay becomes `.ui-<hash><pseudo> { … }`. Shared by the web backend
/// (`apply_styled_states`), SSR and the premint dump so
/// hover/press/focus/disabled styles resolve identically. `None` for
/// unsupported / empty bits.
///
/// The interaction pseudos carry `:not([disabled])`: that is the CSS form
/// of the resolver's DISABLED-suppresses-interaction rule
/// (`runtime_shared::StateBits::PRECEDENCE`). The browser keeps matching
/// `:hover` on a disabled element, so without the guard a disabled
/// control painted its hover border (idea-ui `Select(disabled)`) while
/// every native backend — whose resolver drops the bits — did not. The
/// guard's `[disabled]` is the same attribute the disabled overlay itself
/// selects on. Specificity: the guarded rules are (0,3,0) against the
/// disabled rule's (0,2,0), which is moot (they can never match the same
/// element at once); among themselves they tie, so source order — the
/// precedence-sorted overlay list — ranks hovered < focused < pressed.
///
/// PRESSED matches `:active` and the [`PRESSED_ATTR`] attribute. The browser
/// sets `:active` on the element a press lands on; a press that reaches a
/// control through its hit slop lands on something else, so the web backend
/// marks the control and its ancestors with the attribute for as long as the
/// press lasts. `:is()` takes the specificity of its most specific argument,
/// so the rule weighs the same as the plain `:active` form did.
///
/// FOCUSED lowers to `:focus-visible`, not `:focus`. `:focus` also matches
/// an element focused by a mouse click or a tap, so every pressable control
/// (a `Button`, a `Switch`, a segment) wore its focus ring after being
/// clicked — it read as a stuck "selected" state. `:focus-visible` is the
/// browser's own heuristic for "show a focus indicator": keyboard focus
/// matches, a pointer click on a button does not, and a text field matches
/// however it was focused (the caret is what you type into), so the field
/// ring is unchanged. Native backends drive the same rule from their own
/// input source — see `runtime_shared::StateBits::FOCUSED`.
pub fn state_pseudo(state: runtime_shared::StateBits) -> Option<&'static str> {
    use runtime_shared::StateBits;
    match state {
        StateBits::HOVERED => Some(":hover:not([disabled])"),
        StateBits::PRESSED => Some(":is(:active,[data-iy-pressed]):not([disabled])"),
        StateBits::FOCUSED => Some(":focus-visible:not([disabled])"),
        // Attribute selector, NOT the `:disabled` pseudo-class.
        // `set_disabled` marks the node with the HTML `disabled`
        // *attribute*, and a pressable renders as a `<div>`. The
        // `:disabled` pseudo only matches real form controls, so
        // `.cls:disabled` is inert on a `<div disabled>` and the
        // overlay silently never applies. `[disabled]` matches any
        // element carrying the attribute — div pressables AND form
        // controls alike.
        StateBits::DISABLED => Some("[disabled]"),
        _ => None,
    }
}

/// CSS custom property carrying the installed theme's default text font
/// (see `runtime_shared::style::set_default_text_font`). Preminted rule
/// bodies whose sheet sets no `font_family` reference it as
/// `font-family: var(--iy-default-font, inherit)`; the runtime's premint
/// host driver defines it (web: inline on the document element, SSR: in
/// the head CSS) via `StyleOps::apply_default_text_font`. The `inherit`
/// fallback makes an unthemed app behave like plain CSS cascade — which
/// is also what the live engine does when no default font is installed.
pub const DEFAULT_TEXT_FONT_VAR: &str = "--iy-default-font";

/// The OS text size, as the factor every text length on a node is drawn at:
/// the browser's default font size over 16, under the app's
/// `set_text_scaling` clamp, set on the document element by the web
/// backend (`StyleOps::apply_text_scale`) and overridden on a node by its
/// `font_scale`. Each px `font-size`, `line-height` and `letter-spacing`
/// lowers to `calc(<px> * var(--iy-ts, 1))`, so a change is one variable
/// write, theme-token sizes scale too, and a page with no backend (SSR
/// before hydration, email) draws the designed sizes.
pub const TEXT_SCALE_VAR: &str = "--iy-ts";

/// The app-wide factor [`TEXT_SCALE_VAR`] starts from on the document
/// element. A node's `FontScale::Max(m)` sets its own `--iy-ts` to
/// `min(var(--iy-ts-root, 1), m)`; it reads the root's value, not its
/// parent's, because a custom property cannot refer to itself.
pub const TEXT_SCALE_ROOT_VAR: &str = "--iy-ts-root";

/// `len` (a CSS length) at the node's OS text size: see [`TEXT_SCALE_VAR`].
pub fn text_scaled_css(len: &str) -> String {
    format!("calc({len} * var({TEXT_SCALE_VAR}, 1))")
}

/// The `--iy-ts` a node's `font_scale` sets, or `None` for one that
/// follows the app (see [`TEXT_SCALE_VAR`]).
pub fn font_scale_css(cap: runtime_shared::text_scale::FontScale) -> String {
    match cap {
        runtime_shared::text_scale::FontScale::Fixed => "1".to_string(),
        runtime_shared::text_scale::FontScale::Max(m) => {
            format!("min(var({TEXT_SCALE_ROOT_VAR}, 1), {})", css_num(m))
        }
    }
}

/// Whether a `font-size` scales with the OS text size: a px size (literal
/// or a token with a px value). A `%` size is relative to the parent's,
/// which already scaled.
fn font_size_scales(t: &runtime_shared::Tokenized<runtime_shared::Length>) -> bool {
    matches!(t.value(), runtime_shared::Length::Px(_))
}

/// The CSS `font-family` value for a resolved [`runtime_shared::FontFamily`]
/// — `System` names are full fallback stacks, written family by family
/// (`system_font_stack_css`), `Typeface` family names are quoted
/// ([`css_string`]) and followed by their declared
/// [`SystemFallback`](runtime_shared::assets::SystemFallback) as a generic
/// stack. Single source for `rules_to_css`, the styled-text run emitter,
/// and `StyleOps::apply_default_text_font` impls, so a family formats
/// identically everywhere.
///
/// The generic stack is what the browser draws while the typeface's font
/// file is still downloading (and if it fails): without it the fallback is
/// the browser's default font, a serif, so a sans typeface's text showed
/// in Times until its weight arrived.
pub fn font_family_css_value(ff: &runtime_shared::FontFamily) -> String {
    match ff {
        runtime_shared::FontFamily::System(name) => system_font_stack_css(name),
        runtime_shared::FontFamily::Monospace => MONOSPACE_STACK.to_string(),
        runtime_shared::FontFamily::Typeface(tf) => {
            format!("{}, {}", css_string(tf.family_name), generic_font_stack(tf.fallback))
        }
    }
}

/// What [`runtime_shared::FontFamily::Monospace`] emits: the platform's own
/// fixed-pitch faces before the generic. Not `monospace` alone: browsers
/// shrink a font whose family list is exactly `monospace` to 13px when its
/// size is inherited from a keyword (the legacy fixed-pitch size quirk).
pub const MONOSPACE_STACK: &str =
    "ui-monospace, SFMono-Regular, Menlo, Consolas, \"Liberation Mono\", monospace";

/// The CSS generic families a typeface falls back to — see
/// [`font_family_css_value`]. `None` is the platform's UI font.
pub fn generic_font_stack(fallback: runtime_shared::assets::SystemFallback) -> &'static str {
    use runtime_shared::assets::SystemFallback;
    match fallback {
        SystemFallback::Serif => "serif",
        SystemFallback::SansSerif | SystemFallback::None => "system-ui, sans-serif",
        SystemFallback::Monospace => "ui-monospace, monospace",
    }
}

/// One `.class { body }` rule string.
pub fn class_rule(class_name: &str, body: &str) -> String {
    let mut rule = String::with_capacity(class_name.len() + body.len() + 6);
    rule.push('.');
    rule.push_str(class_name);
    rule.push_str(" { ");
    rule.push_str(body);
    rule.push_str(" }");
    rule
}

/// Assemble the ordered rule group for one minted class (the live engine:
/// the web backend's stylesheet insert and SSR's `<head>`): the base rule,
/// then breakpoint overlays as `@media (min-width: …)` rules (callers pass
/// them ascending by rank), then container overlays as
/// `@container (min-width: …)` rules (ascending by threshold), then each
/// state overlay as a pseudo-class/`[disabled]` rule.
///
/// Every overlay is a LAYER SHARE — only the properties its own block sets
/// (`runtime-vocabulary`'s `layer_share`) — and lowers through
/// [`layer_css`]. That is what makes the cascade reproduce
/// `StyleSheet::resolve`'s precedence (base < breakpoints < containers <
/// author axes < states): the `@media`/`@container` rules are (0,1,0) and
/// stack by source order, and the state rules are (0,2,0), so a state wins
/// exactly the properties it sets. Author axes need no rules here; they
/// are folded into the base and into each share's values. When the
/// overlays were FULL resolutions every rule re-stated the base: a hovered
/// chip lost its `breakpoint sm { min_height: 0 }` (the (0,2,0) `:hover`
/// rule put back the base 44px — CrewForge want_c5b3c05a) and an `md` rule
/// reset an `sm` rule's properties.
///
/// A layer that turns the element into a flex container (a `gap`-only
/// breakpoint) gets its inferred `display: flex` and the framework's
/// `flex-direction: column` default from a specificity-(0,0,0) `:where()`
/// companion scoped to the same condition ([`layer_companion`]), as in the
/// premint dump: inside the layer's own rule they would stomp an explicit
/// `display: none` or `row` from another layer.
///
/// ORDER IS LOAD-BEARING: the base's physical index must sit below every
/// overlay's and the responsive overlays must stack ascending, because
/// the equal-specificity mobile-first cascade resolves conflicts by sheet
/// order. Callers must insert the returned rules contiguously, in order.
pub fn class_rule_group(
    class_name: &str,
    base: &StyleRules,
    state_overlays: &[(runtime_shared::StateBits, std::rc::Rc<StyleRules>)],
    breakpoint_overlays: &[(runtime_shared::Breakpoint, std::rc::Rc<StyleRules>)],
    container_overlays: &[(f32, std::rc::Rc<StyleRules>)],
) -> Vec<String> {
    let locked = display_locked(base);
    let mut group_rules: Vec<String> = Vec::with_capacity(
        1 + 2 * (state_overlays.len() + breakpoint_overlays.len() + container_overlays.len()),
    );
    group_rules.push(class_rule(class_name, &rules_to_css(base)));
    for (bp, overlay) in breakpoint_overlays {
        // `None` only for `Breakpoint::Xs` (the base, no media query) —
        // which style attach never emits as an overlay.
        let Some(query) = breakpoint_media_query(*bp) else { continue };
        group_rules.push(format!("{query} {{ .{class_name} {{ {} }} }}", layer_css(overlay, locked)));
        if let Some(companion) = layer_companion(overlay, locked) {
            group_rules.push(format!("{query} {{ :where(.{class_name}) {{ {companion} }} }}"));
        }
    }
    for (threshold, overlay) in container_overlays {
        let query = container_query_prelude(*threshold);
        group_rules.push(format!("{query} {{ .{class_name} {{ {} }} }}", layer_css(overlay, locked)));
        if let Some(companion) = layer_companion(overlay, locked) {
            group_rules.push(format!("{query} {{ :where(.{class_name}) {{ {companion} }} }}"));
        }
    }
    for (bit, overlay) in state_overlays {
        let Some(pseudo) = state_pseudo(*bit) else { continue };
        group_rules.push(class_rule(&format!("{class_name}{pseudo}"), &state_layer_css(*bit, overlay, locked)));
        if let Some(companion) = layer_companion(overlay, locked) {
            group_rules.push(format!(":where(.{class_name}{pseudo}) {{ {companion} }}"));
        }
    }
    group_rules
}

/// The framework's default flex direction, as the body of the `:where()`
/// companion a flex-promoting overlay layer gets (see [`class_rule_group`]).
pub const COLUMN_PIN: &str = "flex-direction: column";

/// Whether `base` declares a non-flex `display` (a `display: grid`
/// container, say). Its overlay layers then lower with the `display: flex`
/// auto-promotion suppressed and get no column pin: the merged set's
/// explicit display wins, so a `gap`-only layer must not turn the grid
/// back into a flex box. Shared by the live engine and the premint dump.
pub fn display_locked(base: &StyleRules) -> bool {
    matches!(base.display, Some(d) if d != runtime_shared::DisplayKind::Flex)
}

/// One overlay LAYER's rule body — only what the layer sets. An explicit
/// `display` is emitted; the inferred `display: flex` and the
/// flex-direction pin are not: they ride the layer's [`layer_companion`]
/// rule. Shared by the live engine, SSR and the premint dump so all three
/// lower a layer identically.
///
/// The promotion stays out of the layer rule because it sits at the
/// layer's own specificity and source position: a `gap`-only `breakpoint
/// md` would stomp `display: none` from `breakpoint sm` (or from a variant
/// arm, a state) and show a node every native backend keeps hidden, since
/// native merges the layers and an explicit display wins there (#3860).
///
/// `_display_locked` is kept for the callers' symmetry with
/// [`layer_companion`]; the layer rule is the same either way.
pub fn layer_css(layer: &StyleRules, _display_locked: bool) -> String {
    rules_to_css_delta_unpromoted(layer)
}

/// The body of an overlay layer's `:where()` companion rule, scoped to the
/// layer's own condition, or `None` when the layer needs none: for a layer
/// that makes the element a flex container ([`flex_promoted`]),
/// `display: flex` when the layer only infers it, plus the framework's
/// [`COLUMN_PIN`] when it names no direction. At specificity (0,0,0) both
/// lose to every explicit value from any layer — a `display: none` or
/// `grid` anywhere in the cascade, a `row` direction — and still beat the
/// browser's default `display: block`: the merged-set decision native
/// makes, expressed in CSS. Nothing when the base locks `display`
/// ([`display_locked`]).
pub fn layer_companion(layer: &StyleRules, display_locked: bool) -> Option<String> {
    if display_locked || !flex_promoted(layer) {
        return None;
    }
    let mut body = String::new();
    if layer.display.is_none() {
        push_decl(&mut body, "display", "flex");
    }
    if layer.flex_direction.is_none() {
        push_decl(&mut body, "flex-direction", "column");
    }
    (!body.is_empty()).then_some(body)
}

/// A STATE layer's body: [`layer_css`], plus `outline:none` on a focus
/// layer. A component that declares its own `__state_focused` overlay owns
/// the focus indicator; without this the browser's ring double-draws with
/// the themed one. Elements without a focus layer keep the default ring.
pub fn state_layer_css(bit: runtime_shared::StateBits, layer: &StyleRules, display_locked: bool) -> String {
    let body = layer_css(layer, display_locked);
    if bit == runtime_shared::StateBits::FOCUSED {
        format!("outline:none;{body}")
    } else {
        body
    }
}

/// Whether an overlay layer needs the `:where()` [`COLUMN_PIN`]: it makes
/// the element a flex container and names no direction. The pin is one
/// half of [`layer_companion`], which is what the lowerings emit.
pub fn layer_needs_column_pin(layer: &StyleRules, display_locked: bool) -> bool {
    !display_locked && flex_promoted(layer) && layer.flex_direction.is_none()
}

/// The `@media (min-width: …)` prelude for a breakpoint overlay, using
/// the app's active [`runtime_shared::breakpoints`] threshold table.
/// `None` for `Breakpoint::Xs` (the mobile-first base, which has no
/// media query) and for any breakpoint with no installed threshold.
///
/// Reads the *installed* table so a custom `install_breakpoints(...)`
/// shifts the emitted query to match — and so the web `@media`
/// boundary lands at exactly the same width the native classifier uses
/// for the same bucket. Single source of truth shared by the web
/// backend (`apply_styled_variants`) and SSR.
pub fn breakpoint_media_query(bp: runtime_shared::Breakpoint) -> Option<String> {
    let px = runtime_shared::breakpoints().min_width(bp)?;
    Some(format!("@media (min-width: {})", px_value(px)))
}

/// A full breakpoint-overlay rule: the `@media (min-width: …)` query
/// wrapping `.<class_name> { <body> }`. `None` for `Breakpoint::Xs`
/// (no media query — its rules are the base class itself). `body` is
/// the overlay's [`rules_to_css`] output.
///
/// Single source of truth shared by the web backend (which inserts this
/// into the live stylesheet) and SSR (which emits it into `<head>`), so
/// a `breakpoint md { … }` overlay produces a byte-identical rule on
/// both — the SSR first paint already carries the responsive layout the
/// hydrated web build would, no JS round trip needed.
pub fn breakpoint_media_rule(class_name: &str, bp: runtime_shared::Breakpoint, body: &str) -> Option<String> {
    let query = breakpoint_media_query(bp)?;
    Some(format!("{query} {{ .{class_name} {{ {body} }} }}"))
}

/// Shared class name that marks a node as a container-query containment
/// context (`container-type: inline-size`). Used by both the web backend
/// (live stylesheet) and SSR (`<head>`) so the rule is byte-identical and
/// hydration reuses the server's class. Set by `StyleOps::mark_container`
/// in response to the `.container()` modifier.
pub const CONTAINER_TYPE_CLASS: &str = "ui-cq-container";

/// The CSS body for [`CONTAINER_TYPE_CLASS`]. `inline-size` containment
/// is the only mode v1 supports — descendants may query the container's
/// width only, which is what makes the query non-cyclic.
pub const CONTAINER_TYPE_BODY: &str = "container-type: inline-size";

/// A full container-query overlay rule:
/// `@container (min-width: <threshold>px) { .<class_name> { <body> } }`.
/// The browser resolves it against the nearest ancestor carrying
/// `container-type: inline-size` (set by the `.container()` modifier via
/// `StyleOps::mark_container`), so the overlay activates on
/// the *container's* width, not the viewport's. `body` is the overlay's
/// [`rules_to_css`] output.
///
/// Single source of truth shared by the web backend (live stylesheet
/// insert) and SSR (`<head>` emit), so a `container (min_width: N) { … }`
/// block produces a byte-identical rule on both — the SSR first paint
/// already carries the container-responsive layout.
pub fn container_query_rule(class_name: &str, threshold_px: f32, body: &str) -> String {
    format!(
        "{} {{ .{class_name} {{ {body} }} }}",
        container_query_prelude(threshold_px)
    )
}

/// The `@container (min-width: …)` prelude alone — for callers that wrap
/// a selector [`container_query_rule`] can't express (a compound with a
/// `__cq_*` leg wraps its multi-class selector in this).
pub fn container_query_prelude(threshold_px: f32) -> String {
    format!("@container (min-width: {})", px_value(threshold_px))
}

/// Format a `min-width` threshold (always carried as `f32` dp) as a CSS
/// `px` length, trimming a redundant `.0` so `768.0` renders as `768px`
/// — both for byte-stable SSR/web class dedup and for readable output.
fn px_value(v: f32) -> String {
    format!("{}px", css_num(v))
}

/// Fixed-precision CSS number formatter: at most 3 decimals, trailing
/// zeros (and a bare `.0`) trimmed, so `768.0` → `768`, `1.5` → `1.5`,
/// `0.6666667` → `0.667`.
///
/// Exists because `f32: Display` drags core's shortest-representation
/// float machinery (`flt2dec` dragon + grisu, ~12–15 KB of wasm) into
/// every web bundle. CSS never needs more than millipixel/millidegree
/// precision, so this formats through pure integer math and the cheap
/// integer `Display` path instead. Every CSS-value float in this crate
/// must go through it — a single `{}` on an `f32` reinstates the whole
/// flt2dec stack.
///
/// Deterministic, which keeps minted-class content keys byte-stable
/// across web and SSR (both route through this crate). Non-finite
/// values render as `0`.
pub fn css_num(v: f32) -> CssNum {
    CssNum(v)
}

/// See [`css_num`].
pub struct CssNum(pub f32);

/// sRGB `[r, g, b, a]` (channels `0..=1`) as CSS `rgba(r, g, b, a)`: the
/// channels clamped, RGB expanded to `0..=255`, alpha left in `0..=1`. The
/// form an animated color is written inline in, by the web backend and SSR.
pub fn rgba_css(value: [f32; 4]) -> String {
    let byte = |c: f32| (runtime_shared::num::clamp_f32(c, 0.0, 1.0) * 255.0).round() as u8;
    let a = runtime_shared::num::clamp_f32(value[3], 0.0, 1.0);
    format!("rgba({}, {}, {}, {})", byte(value[0]), byte(value[1]), byte(value[2]), css_num(a))
}

impl core::fmt::Display for CssNum {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let v = self.0;
        if !v.is_finite() {
            return f.write_str("0");
        }
        // Scale to thousandths in f64 (every f32 is exact in f64) and
        // round half-up. `as u64` saturates, so absurd magnitudes clamp
        // instead of wrapping.
        let scaled = (v.abs() as f64 * 1000.0 + 0.5) as u64;
        let int = scaled / 1000;
        let frac = (scaled % 1000) as u32;
        if v.is_sign_negative() && (int != 0 || frac != 0) {
            f.write_str("-")?;
        }
        core::fmt::Display::fmt(&int, f)?;
        if frac != 0 {
            let (width, frac) = if frac % 100 == 0 {
                (1, frac / 100)
            } else if frac % 10 == 0 {
                (2, frac / 10)
            } else {
                (3, frac)
            };
            write!(f, ".{frac:0width$}")?;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Values from data: colours, token names, font names, URLs
// ---------------------------------------------------------------------------
//
// A colour, a token name, a font family or a font URL can come from data: a
// stored accent colour, a theme-editor token, a remote bundle's styles. Each
// lands in CSS text: an inline `style` attribute, a rule `insertRule` parses,
// SSR's `<style>` element. Written as given, `red;position:fixed;inset:0`
// adds declarations, `red}…{` adds rules, an `insertRule` of the result
// throws, and `</style><script>` ends the SSR style element. Every such
// value reaches CSS text through one of the helpers below.

/// What [`color_value_css`] writes for a colour that is not safe to write:
/// `unset`, as if the declaration were absent (an inherited property
/// inherits, `background-color` is transparent, and a token holding it
/// makes `var(--token, fallback)` take the fallback).
pub const UNSAFE_COLOR_CSS: &str = "unset";

/// The functions a colour value may call: CSS colour functions, plus `var`
/// and the math functions they nest. No other function can fetch, read or
/// run anything from a colour (`url()`, `image-set()`, `attr()`, `env()`).
const COLOR_FUNCTIONS: [&str; 17] = [
    "rgb", "rgba", "hsl", "hsla", "hwb", "lab", "lch", "oklab", "oklch", "color", "color-mix",
    "light-dark", "var", "calc", "min", "max", "clamp",
];

/// Whether `value` can be written into CSS text as a colour as it is: ASCII
/// letters, digits, whitespace and `# ( ) , . % + - _ /` only, parentheses
/// balanced, and every function one of [`COLOR_FUNCTIONS`]. That admits
/// every colour CSS accepts (`#rgb`, `rgb(0 0 0 / 50%)`, `white`,
/// `currentColor`, `hsl()`, `var(--accent)`, `color-mix()`) and nothing
/// that ends a declaration, a rule, a string, a comment or an HTML element.
/// It does not check the value is a colour: the browser still drops an
/// invalid one, as before.
pub fn is_css_safe_color(value: &str) -> bool {
    let mut depth = 0usize;
    let mut word_start: Option<usize> = None;
    for (i, c) in value.char_indices() {
        match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' => {
                word_start.get_or_insert(i);
            }
            '(' => {
                // A bare `(` (inside `calc()`) calls nothing.
                if let Some(start) = word_start.take() {
                    let name = &value[start..i];
                    if !COLOR_FUNCTIONS.iter().any(|f| f.eq_ignore_ascii_case(name)) {
                        return false;
                    }
                }
                depth += 1;
            }
            ')' => {
                let Some(d) = depth.checked_sub(1) else { return false };
                depth = d;
                word_start = None;
            }
            '#' | ',' | '.' | '%' | '+' | '/' | ' ' | '\t' | '\n' | '\r' | '\x0c' => word_start = None,
            _ => return false,
        }
    }
    depth == 0 && !value.trim().is_empty()
}

/// A colour as CSS text: as written when [`is_css_safe_color`], else
/// [`UNSAFE_COLOR_CSS`].
pub fn color_value_css(color: &runtime_shared::Color) -> &str {
    if is_css_safe_color(&color.0) {
        &color.0
    } else {
        UNSAFE_COLOR_CSS
    }
}

/// A token's custom property name (without the leading `--`) as CSS text:
/// letters, digits, `-`, `_` and non-ASCII as written, anything else
/// escaped (`color.surface` becomes `color\.surface`, which names the same
/// property `setProperty("--color.surface", …)` sets). A remote bundle's
/// styles bring their token names across as text, so a name can hold `)`,
/// `;` or `}`.
pub fn custom_property_name_css(name: &str) -> std::borrow::Cow<'_, str> {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_' || !c.is_ascii();
    if name.chars().all(plain) {
        return std::borrow::Cow::Borrowed(name);
    }
    let mut out = String::with_capacity(name.len() + 8);
    for c in name.chars() {
        if plain(c) {
            out.push(c);
        } else if c.is_ascii_punctuation() && c != '<' {
            out.push('\\');
            out.push(c);
        } else {
            // `<`, whitespace and control characters: a hex escape, ended
            // by the space CSS reads as part of it (no `<` in the text, as
            // in `css_string`).
            let _ = write!(out, "\\{:x} ", c as u32);
        }
    }
    std::borrow::Cow::Owned(out)
}

/// `s` as a double-quoted CSS string: `"` and `\` escaped, and `<`, line
/// breaks and control characters as hex escapes, so the text can't end the
/// string, the declaration or an HTML `<style>` element around it.
pub fn css_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '<' | '\u{0}'..='\u{1f}' | '\u{7f}' => {
                let _ = write!(out, "\\{:x} ", c as u32);
            }
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A token reference or a literal colour as CSS text, with no fallback:
/// `var(--<name>)` for a token, so a later `:root` change repaints it, else
/// [`color_value_css`]. What the host-surface rules (app background,
/// scrollbar) write on web and SSR alike.
pub fn color_ref_css(color: &runtime_shared::Tokenized<runtime_shared::Color>) -> String {
    match color.name() {
        Some(name) => format!("var(--{})", custom_property_name_css(name)),
        None => color_value_css(color.value()).to_string(),
    }
}

/// CSS text made safe to put in an HTML `<style>` element: every `</`
/// becomes `<\/`, so no `</style` can end the element (the HTML tokenizer
/// reads a `<style>` body without regard to CSS strings). Inside a CSS
/// string `\/` is `/`; outside one a `<` is never valid CSS. Borrowed when
/// there is nothing to change.
pub fn style_element_text(css: &str) -> std::borrow::Cow<'_, str> {
    if css.contains("</") {
        std::borrow::Cow::Owned(css.replace("</", "<\\/"))
    } else {
        std::borrow::Cow::Borrowed(css)
    }
}

/// A [`runtime_shared::FontFamily::System`] stack as CSS: each family as
/// written when it is plain identifiers (`Georgia`, `Courier New`,
/// `-apple-system`), otherwise as a [`css_string`] (a family written in
/// quotes keeps them), joined by `, `. The stacks the framework ships come
/// out byte for byte; a name holding `;`, `}` or a quote can't end the
/// declaration.
fn system_font_stack_css(stack: &str) -> String {
    let mut out = String::with_capacity(stack.len() + 4);
    let mut push = |family: &str, quoted: bool| {
        let family = if quoted { family } else { family.trim() };
        if family.is_empty() {
            return;
        }
        if !out.is_empty() {
            out.push_str(", ");
        }
        if !quoted && family.split(' ').all(is_css_ident) {
            out.push_str(family);
        } else {
            out.push_str(&css_string(family));
        }
    };
    let mut chars = stack.chars().peekable();
    let mut name = String::new();
    loop {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        match chars.peek().copied() {
            None => break,
            Some(q @ ('"' | '\'')) => {
                chars.next();
                while let Some(c) = chars.next() {
                    match c {
                        '\\' => name.extend(chars.next()),
                        c if c == q => break,
                        c => name.push(c),
                    }
                }
                push(&name, true);
                // Anything between the closing quote and the next comma is
                // not part of a family.
                for c in chars.by_ref() {
                    if c == ',' {
                        break;
                    }
                }
            }
            Some(_) => {
                for c in chars.by_ref() {
                    if c == ',' {
                        break;
                    }
                    name.push(c);
                }
                push(&name, false);
            }
        }
        name.clear();
    }
    out
}

/// Whether `word` is a CSS identifier: a letter, `_` or non-ASCII first (or
/// `-` and one of those, or `--`), then those, digits and `-`.
fn is_css_ident(word: &str) -> bool {
    let start = |c: char| c.is_ascii_alphabetic() || c == '_' || !c.is_ascii();
    let rest = |c: char| start(c) || c.is_ascii_digit() || c == '-';
    let mut chars = word.chars();
    let ok_start = match chars.next() {
        Some('-') => chars.next().is_some_and(|c| start(c) || c == '-'),
        Some(c) => start(c),
        None => false,
    };
    ok_start && chars.all(rest)
}

/// Format a single theme token value as a CSS value string. Shared by
/// the web backend (`setProperty` on `:root`) and the SSR backend
/// (`:root { … }` in the document head) so a token resolves identically
/// across both — single source of truth, like [`NAVIGATOR_LAYOUT_CSS`].
pub fn token_value_css(v: &runtime_shared::TokenValue) -> String {
    use runtime_shared::TokenValue;
    match v {
        TokenValue::Color(c) => color_value_css(c).to_string(),
        TokenValue::Length(l) => length_css(*l),
        TokenValue::Number(n) => css_num(*n).to_string(),
    }
}

/// Serialize a theme's tokens into a `:root { --name: value; … }` rule.
/// Empty string when there are no tokens (so the caller can skip an
/// empty `<style>`). The SSR backend emits this in `<head>` so the
/// server's first paint resolves `var(--token, fallback)` to the real
/// theme value — matching the live web build, which installs the same
/// variables at runtime via `install_tokens`.
pub fn tokens_to_root_css(tokens: &[runtime_shared::TokenEntry]) -> String {
    if tokens.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(tokens.len() * 32 + 16);
    out.push_str(":root{");
    for entry in tokens {
        out.push_str("--");
        out.push_str(&custom_property_name_css(entry.name));
        out.push(':');
        out.push_str(&token_value_css(&entry.value));
        out.push(';');
    }
    out.push('}');
    out
}

/// Attribute a statically-rendered document reads to force a specific
/// palette, overriding the reader's system preference:
/// `<html data-theme="dark">`. Written by app-supplied code (typically a
/// tiny inline `<head>` script restoring a stored choice); the framework
/// only emits the CSS that responds to it.
pub const THEME_ATTR: &str = "data-theme";

/// Serialize every declared [`ThemePalette`] into the extra rules a
/// static document needs to paint the RIGHT theme before any script
/// runs. Returns `""` when there is nothing to add, so the caller can
/// skip it entirely.
///
/// [`tokens_to_root_css`] emits the ACTIVE palette as a plain `:root`
/// block; this appends, in order:
///
/// 1. `:root{color-scheme:…}` naming every system scheme covered, so the
///    browser paints its own surfaces — canvas, form controls,
///    scrollbars — to match. Without it a dark page still flashes a
///    white canvas before the first paint, no matter how correct the
///    tokens are.
/// 2. `@media (prefers-color-scheme: light|dark){:root{…}}` for each
///    palette that declares a scheme — the zero-JavaScript default.
/// 3. `:root:where([data-theme="<name>"]){…}` for every palette,
///    including ones with no scheme, so an app that restores a stored
///    choice can force any variant.
///
/// # Two deliberate details
///
/// **Deltas, not whole palettes.** Each block carries only the tokens
/// whose value differs from `base`. A theme pair typically shares most
/// of its scale (spacing, radii, type) and differs in colour, so this is
/// a large size win on a block that ships inline in every page.
///
/// **`:where()` around the attribute selector.** It contributes zero
/// specificity, so the override blocks stay at `(0,1,0)` — the same as
/// the plain `:root` the live web backend writes into its own stylesheet
/// at boot. Order then decides: pre-boot the attribute block wins (it is
/// later in this sheet than the media blocks), and post-boot the app's
/// runtime theme wins (its sheet is appended after this one). Without
/// `:where()` the attribute block would be `(0,2,0)` and would outrank —
/// and permanently pin — every theme the running app installs.
///
/// The app owns the attribute: if it stamps `data-theme` it must keep it
/// in sync when the user toggles, exactly as it must with the equivalent
/// machinery in any other framework.
pub fn theme_palettes_css(
    base: &[runtime_shared::TokenEntry],
    palettes: &[runtime_shared::ThemePalette],
) -> String {
    use runtime_shared::ColorScheme;

    if palettes.is_empty() {
        return String::new();
    }

    // `color-scheme` lists the system schemes actually covered. Claiming
    // `dark` when no dark palette exists would darken the browser's own
    // surfaces under a light-only page — worse than saying nothing.
    let has_light = palettes.iter().any(|p| p.scheme == Some(ColorScheme::Light));
    let has_dark = palettes.iter().any(|p| p.scheme == Some(ColorScheme::Dark));

    let mut out = String::new();
    match (has_light, has_dark) {
        (true, true) => out.push_str(":root{color-scheme:light dark;}"),
        (false, true) => out.push_str(":root{color-scheme:dark;}"),
        (true, false) => out.push_str(":root{color-scheme:light;}"),
        (false, false) => {}
    }

    for palette in palettes {
        let delta = palette_delta_css(base, &palette.tokens);
        if delta.is_empty() {
            continue;
        }
        match palette.scheme {
            Some(ColorScheme::Light) => {
                out.push_str("@media (prefers-color-scheme: light){:root{");
                out.push_str(&delta);
                out.push_str("}}");
            }
            Some(ColorScheme::Dark) => {
                out.push_str("@media (prefers-color-scheme: dark){:root{");
                out.push_str(&delta);
                out.push_str("}}");
            }
            // `Auto` is "no preference reported" — not a thing a media
            // query can match, so such a palette is attribute-only.
            Some(ColorScheme::Auto) | None => {}
        }
    }

    // Attribute overrides last, so they beat the media blocks at equal
    // specificity. Emitted for EVERY palette (schemed or not) — that is
    // what makes a stored user choice expressible.
    for palette in palettes {
        let delta = palette_delta_css(base, &palette.tokens);
        if delta.is_empty() {
            continue;
        }
        out.push_str(":root:where([");
        out.push_str(THEME_ATTR);
        out.push_str("=\"");
        out.push_str(palette.name);
        out.push_str("\"]){");
        out.push_str(&delta);
        out.push('}');
    }

    out
}

/// `--name:value;` declarations for each token in `tokens` whose value
/// differs from `base` (or that `base` lacks entirely). Empty when the
/// palette is identical to the base — the caller skips the block.
fn palette_delta_css(
    base: &[runtime_shared::TokenEntry],
    tokens: &[runtime_shared::TokenEntry],
) -> String {
    let mut out = String::new();
    for entry in tokens {
        let value = token_value_css(&entry.value);
        let same_as_base = base
            .iter()
            .find(|b| b.name == entry.name)
            .is_some_and(|b| token_value_css(&b.value) == value);
        if same_as_base {
            continue;
        }
        out.push_str("--");
        out.push_str(&custom_property_name_css(entry.name));
        out.push(':');
        out.push_str(&value);
        out.push(';');
    }
    out
}

// ---------------------------------------------------------------------------
// Assets + @font-face — single source of truth shared by web + SSR
// ---------------------------------------------------------------------------

/// Directory under which non-font `Bundled` assets are served — the CLI
/// build stages each declared asset at `{ASSET_ROUTE}/{path}` and the
/// URL is root-absolute (`/assets/{path}`, see `docs/image-src.md`).
/// Fonts are the exception: they're served at `/{path}`. Both are
/// root-absolute so they resolve under any SPA route — a
/// document-relative `assets/x.png` on `/settings/profile` would fetch
/// `/settings/assets/x.png`.
pub const ASSET_ROUTE: &str = "assets";

/// Resolve the served-file URL for an asset, shared by the web backend
/// (`@font-face`/`<img>` links) and the SSR backend. Returns `None` for
/// `Embedded` sources — those need a runtime blob URL (web-only); a
/// headless server has no served path for them.
pub fn asset_url(
    kind: runtime_shared::assets::AssetTag,
    source: &runtime_shared::assets::AssetSource,
) -> Option<String> {
    use runtime_shared::assets::{AssetSource, AssetTag};
    match source {
        // Fonts link root-absolute so the URL is stable under any SPA
        // route; other bundled assets live under the asset route.
        AssetSource::Bundled { path } | AssetSource::BundledEmbedded { path, .. }
            if kind == AssetTag::Font =>
        {
            Some(format!("/{path}"))
        }
        AssetSource::Bundled { path } | AssetSource::BundledEmbedded { path, .. } => {
            Some(format!("/{ASSET_ROUTE}/{path}"))
        }
        AssetSource::Remote { url } => Some((*url).to_string()),
        AssetSource::Embedded { .. } => None,
    }
}

/// Media type for an asset's file extension (case-insensitive). Drives the
/// web backend's `Blob` type and the `data:` URIs SSR and email inline;
/// unknown extensions are `application/octet-stream`.
pub fn asset_mime(extension: &str) -> &'static str {
    match extension.to_ascii_lowercase().as_str() {
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "avif" => "image/avif",
        "ico" => "image/vnd.microsoft.icon",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    }
}

/// The extension of an asset path (`images/logo.png` → `png`), for
/// [`asset_mime`]. Empty when the file name has none.
pub fn path_extension(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rfind('.') {
        Some(dot) if dot > 0 => &name[dot + 1..],
        _ => "",
    }
}

/// `data:<mime>;base64,<bytes>` — how SSR and email inline an image asset
/// that has no served URL (an `embed_asset!`, or every asset in an email).
pub fn data_uri(mime: &str, bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(mime.len() + 13 + bytes.len().div_ceil(3) * 4);
    out.push_str("data:");
    out.push_str(mime);
    out.push_str(";base64,");
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16
            | (*chunk.get(1).unwrap_or(&0) as u32) << 8
            | *chunk.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 0x3f) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Format one `@font-face { … }` rule for a single weight/style face,
/// linking the served `url`. Used by both the web backend (injected at
/// `register_typeface`) and the SSR backend (emitted in `<head>`), so a
/// face resolves identically across the two. The family name and the URL
/// go out as [`css_string`]s.
pub fn font_face_css(
    family_name: &str,
    face: &runtime_shared::assets::TypefaceFace,
    url: &str,
) -> String {
    let weight = font_weight_css(face.weight);
    let style = font_style_css(face.style);
    let format_hint = font_format_hint(&face.source);
    let mut s = String::with_capacity(family_name.len() + url.len() + 96);
    s.push_str("@font-face{font-family:");
    s.push_str(&css_string(family_name));
    s.push_str(";font-style:");
    s.push_str(style);
    s.push_str(";font-weight:");
    s.push_str(weight);
    // `swap`: text paints at once in the typeface's generic fallback
    // (`font_family_css_value` appends it) and takes the face when its
    // file arrives. The browser default (`auto`, ~`block`) hides the text
    // for up to 3s per weight, then shows the fallback anyway.
    s.push_str(";font-display:swap");
    s.push_str(";src:url(");
    s.push_str(&css_string(url));
    s.push(')');
    if let Some(format) = format_hint {
        s.push_str(" format(\"");
        s.push_str(format);
        s.push_str("\")");
    }
    s.push_str(";}");
    s
}

/// `@font-face` `format()` hint from an asset source's file extension.
pub fn font_format_hint(source: &runtime_shared::assets::AssetSource) -> Option<&'static str> {
    use runtime_shared::assets::AssetSource;
    let path = match source {
        AssetSource::Bundled { path } => *path,
        AssetSource::BundledEmbedded { path, .. } => *path,
        AssetSource::Remote { url } => *url,
        AssetSource::Embedded { extension, .. } => extension,
    };
    let ext = path.rsplit('.').next()?;
    Some(match ext.to_ascii_lowercase().as_str() {
        "ttf" => "truetype",
        "otf" => "opentype",
        "woff" => "woff",
        "woff2" => "woff2",
        "eot" => "embedded-opentype",
        "svg" => "svg",
        _ => return None,
    })
}

/// Render a `Length` as a CSS value string.
pub fn length_css(l: runtime_shared::Length) -> String {
    use runtime_shared::Length;
    match l {
        Length::Px(v) => format!("{}px", css_num(v)),
        Length::Percent(v) => format!("{}%", css_num(v)),
        Length::Auto => "auto".to_string(),
        // The CSS spelling of "fully round". `calc(infinity * 1px)` is a real
        // value the browser clamps to half the shorter side on every paint,
        // which is what `Length::Full` means — so the pill stays a pill at any
        // size, with no magic number on this side either.
        Length::Full => "calc(infinity * 1px)".to_string(),
        Length::FitContent => "fit-content".to_string(),
        // The viewport units go out as themselves, so a server-rendered
        // page sizes against the screen before any script runs.
        Length::Vw(v) => format!("{}vw", css_num(v)),
        Length::Vh(v) => format!("{}vh", css_num(v)),
        Length::Vmin(v) => format!("{}vmin", css_num(v)),
        Length::Vmax(v) => format!("{}vmax", css_num(v)),
        Length::Dvh(v) => format!("{}dvh", css_num(v)),
        Length::Svh(v) => format!("{}svh", css_num(v)),
        Length::Lvh(v) => format!("{}lvh", css_num(v)),
    }
}

pub fn tokenized_color_css(t: &runtime_shared::Tokenized<runtime_shared::Color>) -> String {
    use runtime_shared::Tokenized;
    match t {
        Tokenized::Literal(c) => color_value_css(c).to_string(),
        Tokenized::Token { name, fallback } => {
            format!("var(--{}, {})", custom_property_name_css(name), color_value_css(fallback))
        }
    }
}

/// Inline reset at the head of a link run's `<a>` (see
/// [`text_run_markup`]): the run's look is its own `TextRunStyle`, never
/// the browser's blue underline, so a link run with no style looks like
/// the text around it (as on every native host). The run's own
/// declarations follow it and win.
pub const LINK_RUN_RESET_STYLE: &str = "color: inherit; text-decoration: inherit";

/// Where a link run keeps a target the browser must not follow (see
/// [`text_run_markup`]), in place of its `href`. The web text's link
/// handler reads it before `href`.
pub const LINK_TARGET_ATTR: &str = "data-ilink";

/// Every link run's anchor, whichever of `href` and [`LINK_TARGET_ATTR`]
/// [`text_run_markup`] gave it.
pub const LINK_RUN_SELECTOR: &str = "a[href], a[data-ilink]";

/// What an `<a>` carries in place of `href` when its URL is one a link
/// must not open by default
/// ([`link_opens_by_default`](runtime_shared::primitives::link::link_opens_by_default)):
/// the URL in [`LINK_TARGET_ATTR`] for the framework's own activation, and
/// `role="link"` and `tabindex="0"`, because an `<a>` without `href` is
/// neither a link to assistive technology nor focusable. A link run and the
/// `link` primitive both use it, on web and SSR, so hydration adopts the
/// server's markup as-is.
pub fn inert_link_attrs(target: &str) -> [(&'static str, String); 3] {
    [(LINK_TARGET_ATTR, target.to_string()), ("role", "link".to_string()), ("tabindex", "0".to_string())]
}

/// The element one styled-text run renders as on web and SSR — shared so
/// both emit byte-identical markup and hydration adopts it as-is.
#[derive(Debug, PartialEq, Eq)]
pub struct TextRunMarkup {
    /// `span`, or `a` for a link run.
    pub tag: &'static str,
    /// Extra attributes in emission order: a link's `href`, `target` and
    /// `rel`, or for a link the browser must not open, [`LINK_TARGET_ATTR`],
    /// `role` and `tabindex`.
    pub attrs: Vec<(&'static str, String)>,
    /// The inline `style` attribute, when there is one.
    pub style: Option<String>,
}

/// How one styled-text run renders on web and SSR. A plain or styled run
/// is a `<span>` with its deltas inline ([`text_run_style_css`]); a link
/// run ([`TextRun::link`](runtime_shared::TextRun::link)) is a real
/// `<a href target=_blank rel=noopener>`, so the browser's own link
/// behaviour works (middle-click, "copy link address", the link role,
/// the pointer cursor, Tab focus). Its click is intercepted only for a
/// plain primary click, which goes to the text's link handler. A
/// `mailto:` / `tel:` / `sms:` run gets no `target`: the mail or phone
/// app takes it, and a new tab would be left blank (#3863).
///
/// A run whose target a link must not open by default
/// ([`link_opens_by_default`](runtime_shared::primitives::link::link_opens_by_default):
/// `javascript:`, `file:`, an OS handler) gets no `href`, so no click,
/// middle-click or click before hydration can make the browser follow it.
/// Its target rides in [`LINK_TARGET_ATTR`] instead, for the text's link
/// handler: the app's `on_link` still gets it, and the default opens
/// nothing. `role="link"` and `tabindex="0"` keep it a focusable link
/// ([`inert_link_attrs`]).
pub fn text_run_markup(run: &runtime_shared::TextRun) -> TextRunMarkup {
    let decl = run
        .style
        .as_ref()
        .filter(|s| !s.is_empty())
        .map(text_run_style_css)
        .filter(|d| !d.is_empty());
    match &run.link {
        Some(target) => TextRunMarkup {
            tag: "a",
            attrs: if !runtime_shared::primitives::link::link_opens_by_default(target) {
                inert_link_attrs(target).into()
            } else if runtime_shared::primitives::link::hands_off_to_another_app(target) {
                vec![("href", target.clone())]
            } else {
                vec![
                    ("href", target.clone()),
                    ("target", "_blank".to_string()),
                    ("rel", "noopener".to_string()),
                ]
            },
            style: Some(match decl {
                Some(d) => format!("{LINK_RUN_RESET_STYLE}; {d}"),
                None => LINK_RUN_RESET_STYLE.to_string(),
            }),
        },
        None => TextRunMarkup { tag: "span", attrs: Vec::new(), style: decl },
    }
}

/// CSS declaration body for one styled-text run's deltas
/// (`runtime_shared::TextRunStyle`) — the inline `style` attribute the
/// web + SSR backends stamp on a run's `<span>`. Shared here so both
/// emit byte-identical declarations (the same reason `rules_to_css`
/// lives in this crate). Tokenized values emit as `var(--token,
/// fallback)`, so run colors ride the CSS cascade on theme swaps —
/// no per-node re-realization needed on web (see
/// `TextOps::update_styled_text`).
pub fn text_run_style_css(style: &runtime_shared::TextRunStyle) -> String {
    let mut out = String::new();
    if let Some(ff) = &style.font_family {
        push_decl(&mut out, "font-family", &font_family_css_value(ff));
    }
    if let Some(w) = style.font_weight {
        push_decl(&mut out, "font-weight", font_weight_css(w));
    }
    if let Some(s) = &style.font_size {
        let css = tokenized_length_css(s);
        let css = if font_size_scales(s) { text_scaled_css(&css) } else { css };
        push_decl(&mut out, "font-size", &css);
    }
    if let Some(c) = &style.color {
        push_decl(&mut out, "color", &tokenized_color_css(c));
    }
    if let Some(b) = &style.background {
        push_decl(&mut out, "background-color", &tokenized_color_css(b));
    }
    if let Some(s) = style.font_style {
        push_decl(&mut out, "font-style", font_style_css(s));
    }
    // The longhands, never the `text-decoration` shorthand: the shorthand
    // resets `text-decoration-color` to `currentColor` whenever it omits a
    // color, which would silently drop a themed underline color emitted as
    // `var(--token)` by the declaration that follows it. One
    // `text-decoration-line` carries both lines; a strike shares the
    // underline's style and color, as CSS draws them.
    let line = match (style.underline.is_some(), style.strikes()) {
        (true, true) => Some("underline line-through"),
        (true, false) => Some("underline"),
        (false, true) => Some("line-through"),
        (false, false) => None,
    };
    if let Some(line) = line {
        push_decl(&mut out, "text-decoration-line", line);
    }
    if let Some(u) = &style.underline {
        push_decl(&mut out, "text-decoration-style", underline_style_css(u.style));
        if let Some(c) = &u.color {
            push_decl(&mut out, "text-decoration-color", &tokenized_color_css(c));
        }
    }
    out
}

/// CSS `text-decoration-style` keyword for a run underline.
pub fn underline_style_css(v: runtime_shared::UnderlineStyle) -> &'static str {
    use runtime_shared::UnderlineStyle;
    match v {
        UnderlineStyle::Solid => "solid",
        UnderlineStyle::Dotted => "dotted",
        UnderlineStyle::Dashed => "dashed",
    }
}

/// Render a `Gradient` as a CSS `linear-gradient(...)` / `radial-gradient(...)`
/// value suitable for the `background-image` property.
pub fn gradient_css(g: &runtime_shared::Gradient) -> String {
    let stops: Vec<String> = g
        .stops
        .iter()
        .map(|s| format!("{} {}%", tokenized_color_css(&s.color), css_num(s.offset * 100.0)))
        .collect();
    let stops_joined = stops.join(", ");
    match g.kind {
        runtime_shared::GradientKind::Linear { angle_deg } => {
            // CSS `linear-gradient(angle, stops)`: `0deg` is
            // bottom→top, matching the framework's convention.
            format!("linear-gradient({}deg, {})", css_num(angle_deg), stops_joined)
        }
        runtime_shared::GradientKind::Radial { center, radius, extent } => {
            // CSS doesn't allow percentage sizing with the `circle`
            // keyword, so we use the `ellipse` form with two
            // percentages (relative to box width/height).
            // - ClosestSide: `radius * 50%` → inscribed ellipse.
            // - FarthestCorner: `radius * 70.71%` → corner-passing ellipse.
            let base_pct = match extent {
                runtime_shared::RadialExtent::ClosestSide => 50.0,
                runtime_shared::RadialExtent::FarthestCorner => 70.7106781,
            };
            let pct = (radius * base_pct).max(0.0);
            format!(
                "radial-gradient(ellipse {pct}% {pct}% at {x}% {y}%, {stops})",
                pct = css_num(pct),
                x = css_num(center.0 * 100.0),
                y = css_num(center.1 * 100.0),
                stops = stops_joined,
            )
        }
    }
}

/// Render a tokenized length: literal as `{n}px` / `{n}%` / `auto`,
/// token as `var(--name, fallback)`.
pub fn tokenized_length_css(t: &runtime_shared::Tokenized<runtime_shared::Length>) -> String {
    use runtime_shared::Tokenized;
    match t {
        Tokenized::Literal(l) => length_css(*l),
        Tokenized::Token { name, fallback } => {
            format!("var(--{}, {})", name, length_css(*fallback))
        }
    }
}

/// Render a tokenized raw number (used for `opacity`, `flex_grow`).
pub fn tokenized_f32_css(t: &runtime_shared::Tokenized<f32>) -> String {
    use runtime_shared::Tokenized;
    match t {
        Tokenized::Literal(v) => css_num(*v).to_string(),
        Tokenized::Token { name, fallback } => {
            format!("var(--{}, {})", name, css_num(*fallback))
        }
    }
}

/// Render a tokenized number with the `px` suffix (border widths,
/// line-height, letter-spacing). Token form uses `calc(... * 1px)` so
/// the unit applies regardless of how the variable resolves.
pub fn tokenized_border_width_css(t: &runtime_shared::Tokenized<f32>) -> String {
    use runtime_shared::Tokenized;
    match t {
        Tokenized::Literal(v) => format!("{}px", css_num(*v)),
        Tokenized::Token { name, fallback } => {
            format!("calc(var(--{}, {}) * 1px)", name, css_num(*fallback))
        }
    }
}

/// Same shape as `tokenized_border_width_css` — kept as a separate
/// helper so semantic call sites read clearly.
pub fn tokenized_px_f32_css(t: &runtime_shared::Tokenized<f32>) -> String {
    tokenized_border_width_css(t)
}

pub fn flex_direction_css(v: runtime_shared::FlexDirection) -> &'static str {
    use runtime_shared::FlexDirection;
    match v {
        FlexDirection::Row => "row",
        FlexDirection::Column => "column",
        FlexDirection::RowReverse => "row-reverse",
        FlexDirection::ColumnReverse => "column-reverse",
    }
}

pub fn flex_wrap_css(v: runtime_shared::FlexWrap) -> &'static str {
    use runtime_shared::FlexWrap;
    match v {
        FlexWrap::NoWrap => "nowrap",
        FlexWrap::Wrap => "wrap",
        FlexWrap::WrapReverse => "wrap-reverse",
    }
}

pub fn justify_content_css(v: runtime_shared::JustifyContent) -> &'static str {
    use runtime_shared::JustifyContent;
    match v {
        JustifyContent::FlexStart => "flex-start",
        JustifyContent::FlexEnd => "flex-end",
        JustifyContent::Center => "center",
        JustifyContent::SpaceBetween => "space-between",
        JustifyContent::SpaceAround => "space-around",
        JustifyContent::SpaceEvenly => "space-evenly",
    }
}

pub fn align_items_css(v: runtime_shared::AlignItems) -> &'static str {
    use runtime_shared::AlignItems;
    match v {
        AlignItems::FlexStart => "flex-start",
        AlignItems::FlexEnd => "flex-end",
        AlignItems::Center => "center",
        AlignItems::Stretch => "stretch",
        AlignItems::Baseline => "baseline",
    }
}

pub fn align_content_css(v: runtime_shared::AlignContent) -> &'static str {
    use runtime_shared::AlignContent;
    match v {
        AlignContent::FlexStart => "flex-start",
        AlignContent::FlexEnd => "flex-end",
        AlignContent::Center => "center",
        AlignContent::Stretch => "stretch",
        AlignContent::SpaceBetween => "space-between",
        AlignContent::SpaceAround => "space-around",
    }
}

pub fn align_self_css(v: runtime_shared::AlignSelf) -> &'static str {
    use runtime_shared::AlignSelf;
    match v {
        AlignSelf::Auto => "auto",
        AlignSelf::FlexStart => "flex-start",
        AlignSelf::FlexEnd => "flex-end",
        AlignSelf::Center => "center",
        AlignSelf::Stretch => "stretch",
        AlignSelf::Baseline => "baseline",
    }
}

/// Lower a `grid-template-columns` track list to its CSS value
/// (space-separated tracks, e.g. `1fr 1fr 1fr`).
pub fn track_list_css(tracks: &[runtime_shared::TrackSize]) -> String {
    tracks
        .iter()
        .map(track_size_css)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Lower a single [`runtime_shared::TrackSize`] to a CSS track sizing
/// function. `Fr(1.0)` → `1fr`, `Minmax(a, b)` → `minmax(a, b)`.
pub fn track_size_css(t: &runtime_shared::TrackSize) -> String {
    use runtime_shared::TrackSize;
    match t {
        TrackSize::Auto => "auto".to_string(),
        TrackSize::MinContent => "min-content".to_string(),
        TrackSize::MaxContent => "max-content".to_string(),
        TrackSize::Fr(v) => format!("{}fr", css_num(*v)),
        TrackSize::Px(v) => format!("{}px", css_num(*v)),
        TrackSize::Minmax(lo, hi) => {
            format!("minmax({}, {})", track_size_css(lo), track_size_css(hi))
        }
        TrackSize::FitContent(v) => format!("fit-content({}px)", css_num(*v)),
    }
}

/// Lower a [`runtime_shared::GridPlacement`] to its `grid-row` /
/// `grid-column` CSS value: `Line(3)` → `3`, `Lines(1, -1)` → `1 / -1`.
pub fn grid_placement_css(p: runtime_shared::GridPlacement) -> String {
    use runtime_shared::GridPlacement;
    match p {
        GridPlacement::Line(l) => l.to_string(),
        GridPlacement::Lines(a, b) => format!("{a} / {b}"),
    }
}

/// `scrollbar: Hidden` → `scrollbar-width: none`. `Auto` emits nothing
/// (the shorthand's own default), so a rule that never sets the property
/// stays out of the generated CSS.
pub fn scrollbar_css(v: runtime_shared::ScrollbarVisibility) -> &'static str {
    use runtime_shared::ScrollbarVisibility;
    match v {
        ScrollbarVisibility::Auto => "auto",
        ScrollbarVisibility::Hidden => "none",
    }
}

pub fn overscroll_behavior_css(v: runtime_shared::OverscrollBehavior) -> &'static str {
    use runtime_shared::OverscrollBehavior;
    match v {
        OverscrollBehavior::Auto => "auto",
        OverscrollBehavior::Contain => "contain",
        OverscrollBehavior::None => "none",
    }
}

pub fn position_css(v: runtime_shared::Position) -> &'static str {
    use runtime_shared::Position;
    match v {
        Position::Relative => "relative",
        Position::Absolute => "absolute",
        Position::Sticky => "sticky",
    }
}

pub fn font_weight_css(v: runtime_shared::FontWeight) -> &'static str {
    use runtime_shared::FontWeight;
    match v {
        FontWeight::Thin => "100",
        FontWeight::ExtraLight => "200",
        FontWeight::Light => "300",
        FontWeight::Normal => "400",
        FontWeight::Medium => "500",
        FontWeight::SemiBold => "600",
        FontWeight::Bold => "700",
        FontWeight::ExtraBold => "800",
        FontWeight::Black => "900",
    }
}

pub fn font_style_css(v: runtime_shared::FontStyle) -> &'static str {
    use runtime_shared::FontStyle;
    match v {
        FontStyle::Normal => "normal",
        FontStyle::Italic => "italic",
    }
}

pub fn text_align_css(v: runtime_shared::TextAlign) -> &'static str {
    use runtime_shared::TextAlign;
    match v {
        TextAlign::Left => "left",
        TextAlign::Right => "right",
        TextAlign::Center => "center",
        TextAlign::Justify => "justify",
    }
}

pub fn text_transform_css(v: runtime_shared::TextTransform) -> &'static str {
    use runtime_shared::TextTransform;
    match v {
        TextTransform::None => "none",
        TextTransform::Uppercase => "uppercase",
        TextTransform::Lowercase => "lowercase",
        TextTransform::Capitalize => "capitalize",
    }
}

pub fn overflow_css(v: runtime_shared::Overflow) -> &'static str {
    use runtime_shared::Overflow;
    match v {
        Overflow::Visible => "visible",
        Overflow::Hidden => "hidden",
    }
}

/// CSS `object-fit` keyword for a [`runtime_shared::ObjectFit`]. Meaningful
/// only on `<img>` (replaced content); harmless on other elements.
pub fn object_fit_css(v: runtime_shared::ObjectFit) -> &'static str {
    use runtime_shared::ObjectFit;
    match v {
        ObjectFit::Fill => "fill",
        ObjectFit::Contain => "contain",
        ObjectFit::Cover => "cover",
    }
}

/// CSS `object-position` keywords for a [`runtime_shared::ObjectPosition`].
/// Two-keyword values put the horizontal keyword first. A single keyword
/// centres the other axis, as [`runtime_shared::ObjectPosition::anchor`]
/// does for the native backends.
pub fn object_position_css(v: runtime_shared::ObjectPosition) -> &'static str {
    use runtime_shared::ObjectPosition as P;
    match v {
        P::Center => "center",
        P::Top => "top",
        P::Bottom => "bottom",
        P::Left => "left",
        P::Right => "right",
        P::TopLeft => "left top",
        P::TopRight => "right top",
        P::BottomLeft => "left bottom",
        P::BottomRight => "right bottom",
    }
}

/// CSS `cursor` keyword for a [`runtime_shared::Cursor`].
pub fn cursor_css(v: runtime_shared::Cursor) -> &'static str {
    use runtime_shared::Cursor;
    match v {
        Cursor::Auto => "auto",
        Cursor::Default => "default",
        Cursor::Pointer => "pointer",
        Cursor::Text => "text",
        Cursor::Wait => "wait",
        Cursor::Progress => "progress",
        Cursor::Help => "help",
        Cursor::NotAllowed => "not-allowed",
        Cursor::Move => "move",
        Cursor::Grab => "grab",
        Cursor::Grabbing => "grabbing",
        Cursor::Crosshair => "crosshair",
        Cursor::ColResize => "col-resize",
        Cursor::RowResize => "row-resize",
        Cursor::EwResize => "ew-resize",
        Cursor::NsResize => "ns-resize",
    }
}

/// CSS `border-style` keyword for a [`runtime_shared::BorderStyle`].
pub fn border_style_css(v: runtime_shared::BorderStyle) -> &'static str {
    use runtime_shared::BorderStyle;
    match v {
        BorderStyle::Solid => "solid",
        BorderStyle::Dashed => "dashed",
        BorderStyle::Dotted => "dotted",
    }
}

/// The declarations for `max_lines` (see [`runtime_shared::StyleRules::max_lines`]):
/// one line truncates with `text-overflow`, which only applies to a single
/// unwrapped line; more uses the (universally supported, still prefixed)
/// line clamp. Both clip with `overflow: hidden`, which also lets the text
/// shrink below its content width in a flex row (its automatic minimum
/// width becomes 0). Nothing for `None` / `0`.
pub fn max_lines_decls(max_lines: Option<u32>) -> Vec<(&'static str, String)> {
    match max_lines {
        None | Some(0) => Vec::new(),
        Some(1) => vec![
            ("overflow", "hidden".into()),
            ("white-space", "nowrap".into()),
            ("text-overflow", "ellipsis".into()),
        ],
        Some(n) => vec![
            ("overflow", "hidden".into()),
            ("display", "-webkit-box".into()),
            ("-webkit-box-orient", "vertical".into()),
            ("-webkit-line-clamp", n.to_string()),
        ],
    }
}

/// CSS `user-select` keyword for a [`runtime_shared::UserSelect`].
pub fn user_select_css(v: runtime_shared::UserSelect) -> &'static str {
    use runtime_shared::UserSelect;
    match v {
        UserSelect::Auto => "auto",
        UserSelect::None => "none",
        UserSelect::Text => "text",
        UserSelect::All => "all",
    }
}

/// CSS `pointer-events` keyword for a [`runtime_shared::PointerEvents`].
pub fn pointer_events_css(v: runtime_shared::PointerEvents) -> &'static str {
    use runtime_shared::PointerEvents;
    match v {
        PointerEvents::Auto => "auto",
        PointerEvents::None => "none",
    }
}

pub fn transform_css(t: &runtime_shared::Transform) -> String {
    use runtime_shared::Transform;
    match t {
        Transform::TranslateX(l) => format!("translateX({})", length_css(*l)),
        Transform::TranslateY(l) => format!("translateY({})", length_css(*l)),
        Transform::Scale(v) => format!("scale({})", css_num(*v)),
        Transform::ScaleXY { x, y } => format!("scale({}, {})", css_num(*x), css_num(*y)),
        Transform::Rotate(v) => format!("rotate({}deg)", css_num(*v)),
        Transform::SkewX(v) => format!("skewX({}deg)", css_num(*v)),
        Transform::SkewY(v) => format!("skewY({}deg)", css_num(*v)),
    }
}

pub fn easing_css(e: runtime_shared::Easing) -> String {
    use runtime_shared::Easing;
    match e {
        Easing::Linear => "linear".to_string(),
        Easing::Ease => "ease".to_string(),
        Easing::EaseIn => "ease-in".to_string(),
        Easing::EaseOut => "ease-out".to_string(),
        Easing::EaseInOut => "ease-in-out".to_string(),
        Easing::CubicBezier(a, b, c, d) => {
            format!(
                "cubic-bezier({}, {}, {}, {})",
                css_num(a),
                css_num(b),
                css_num(c),
                css_num(d)
            )
        }
    }
}

/// Compile a `StyleRules` to a CSS declaration body (`;`-joined,
/// no surrounding braces). Suitable for a class body or an inline
/// `style="…"` attribute.
///
/// **Display** — an explicit `display` always wins. `Some(Grid)` emits
/// `display: grid` and lowers `grid_template_columns` to
/// `grid-template-columns`; `Some(Flex)` emits `display: flex`. Only
/// when `display` is `None` does the **flex auto-promotion** kick in: if
/// the rules use any flex-container property (`gap`, `flex_direction`,
/// `align_items`, `justify_content`, `align_content`, `flex_wrap`,
/// `row_gap`, `column_gap`), `display: flex` is emitted. Either way
/// `flex-direction: column` is pinned when unset (the framework's
/// mobile-first default). Nodes with no `display` and no flex property
/// stay normal blocks — no flex-tracker cost for unstyled rows.
///
/// `shadow` lowers to `box-shadow` and `text_shadow` to `text-shadow` —
/// one field per CSS property on every node kind, so shadowed text and
/// box nodes share one content-keyed class and stay premintable.
pub fn rules_to_css(rules: &StyleRules) -> String {
    rules_to_css_impl(rules, true, true, true)
}

/// Append one `name: value` declaration, `"; "`-separated — the direct-write
/// equivalent of collecting `format!("{name}: {value}")` strings and
/// `join("; ")`-ing them (the writer's original shape). Shared by every
/// declaration site so the `format!` expansion machinery appears once,
/// not once per property (see [`rules_to_css_impl`]'s size note).
fn push_decl(out: &mut String, name: &str, value: &str) {
    if !out.is_empty() {
        out.push_str("; ");
    }
    out.push_str(name);
    out.push_str(": ");
    out.push_str(value);
}

/// DELTA lowering for premint arm/overlay rules: identical to
/// [`rules_to_css`] except the `flex-direction: column` framework
/// default is NEVER pinned — only an explicit `flex_direction` emits.
///
/// Why: the pin is a decision about the element's MERGED rules. A full
/// per-node rule (live minting) pins correctly because it *is* the
/// merge; a delta rule that happens to set a flex-container prop (`gap`,
/// `align_items`) but no direction would pin `column` from later in the
/// source order and stomp an explicit `row` contributed by the base or
/// a sibling axis — the "Stack rows collapse to columns" premint bug.
/// The framework default is instead supplied per sheet by a
/// specificity-(0,0,0) rule (`:where(.iy-<hash>) { flex-direction:
/// column }`, see the premint dump), which loses to every explicit
/// direction from any layer regardless of order. The `display: flex`
/// auto-promotion stays: any layer contributing a flex prop makes the
/// merged set flex-promoted, and repeated `display: flex` declarations
/// are idempotent.
pub fn rules_to_css_delta(rules: &StyleRules) -> String {
    rules_to_css_impl(rules, false, true, true)
}

/// [`rules_to_css_delta`] with the `display: flex` AUTO-PROMOTION also
/// suppressed. For arm/overlay deltas of a sheet whose BASE declares a
/// non-flex `display` (a `display: grid` container with per-arm `gap`,
/// say): the promotion is a MERGED-SET decision, and the merged set's
/// explicit display wins — a promoting delta would land later in source
/// order and stomp the base's `grid` back to `flex` (and its
/// `flex-direction: column` pin companion would diverge from the live
/// engine, which never pins a grid). A delta that sets `display`
/// EXPLICITLY still emits it — only the inference is off.
pub fn rules_to_css_delta_unpromoted(rules: &StyleRules) -> String {
    rules_to_css_impl(rules, false, false, true)
}

/// `true` when this rules layer, applied to an element, makes it a flex
/// container under [`rules_to_css`]'s lowering — explicit
/// `display: flex`, or the auto-promotion (any flex-container property
/// with `display` unset). The premint dump uses this to scope the
/// framework's `flex-direction: column` default to exactly the layers
/// that promote (see `rules_to_css_delta` for why the pin can't live in
/// the delta rule itself).
pub fn flex_promoted(rules: &StyleRules) -> bool {
    match rules.display {
        Some(runtime_shared::DisplayKind::Flex) => true,
        Some(_) => false,
        None => {
            rules.flex_direction.is_some()
                || rules.flex_wrap.is_some()
                || rules.justify_content.is_some()
                || rules.align_items.is_some()
                || rules.align_content.is_some()
                || rules.gap.is_some()
                || rules.row_gap.is_some()
                || rules.column_gap.is_some()
        }
    }
}

/// **Size note.** This is the framework's largest single wasm function,
/// so it's written as a tag-dispatched property table in emission order
/// rather than ~85 straight-line `if let … parts.push(format!(…))`
/// blocks: each inline `format!` expands its own `Arguments` pieces +
/// argument marshalling (~130 B of wasm), and 85 of those dominated the
/// function (~12.6 KB post `-Oz`). The table form pays a few stores per
/// entry and shares one formatting path per value shape (~5 KB). Output
/// is byte-identical — pinned by `tests/golden_rules_to_css.rs`, which
/// matters beyond size: class names are minted from this output, so a
/// byte change splits web/SSR class identity.
///
/// `scale_text`: lower px text lengths through [`TEXT_SCALE_VAR`] and
/// `font_scale` to it. Off only for [`rules_to_css_resolved`] (email),
/// where no variable is defined and a client may drop the declaration.
fn rules_to_css_impl(rules: &StyleRules, pin_flex_direction: bool, promote_flex: bool, scale_text: bool) -> String {
    use runtime_shared::{Color, Length, Tokenized};

    /// One property's value slot. Borrowing tags defer formatting to the
    /// emission loop (nothing runs for `None` fields); `Owned` carries the
    /// handful of pre-rendered specials (gradient, transform list, …),
    /// whose `.map(...)` also only runs when the field is set.
    enum V<'a> {
        /// `Option<Tokenized<Length>>` → [`tokenized_length_css`].
        Len(&'a Option<Tokenized<Length>>),
        /// `Option<Tokenized<Color>>` → [`tokenized_color_css`].
        Col(&'a Option<Tokenized<Color>>),
        /// `Option<Tokenized<f32>>` raw number → [`tokenized_f32_css`].
        Num(&'a Option<Tokenized<f32>>),
        /// `font-size`: [`V::Len`], at the OS text size when it is px.
        TextLen(&'a Option<Tokenized<Length>>),
        /// `line-height` / `letter-spacing`: px-suffixed, at the OS text size.
        TextPx(&'a Option<Tokenized<f32>>),
        /// Border width: px-suffixed value plus a paired
        /// `border-<side>-style` (second field is that property name) so
        /// the browser actually paints the line — `solid` unless the rules
        /// carry a `border_style`.
        PxSolid(&'a Option<Tokenized<f32>>, &'static str),
        /// Pre-resolved keyword (fieldless-enum properties).
        Kw(Option<&'static str>),
        /// `user-select`: emitted twice, with and without the `-webkit-`
        /// prefix, so Safari (which still needs the prefix) honors it.
        Sel(Option<&'static str>),
        /// Pre-rendered value string (specials).
        Owned(Option<String>),
    }

    let mut out = String::new();

    let uses_flex = rules.flex_direction.is_some()
        || rules.flex_wrap.is_some()
        || rules.justify_content.is_some()
        || rules.align_items.is_some()
        || rules.align_content.is_some()
        || rules.gap.is_some()
        || rules.row_gap.is_some()
        || rules.column_gap.is_some();
    // Display. An explicit `display` always wins; only when it's unset does a
    // node that uses a flex-container property (gap, justify, …) get
    // auto-promoted to `display: flex`. Without this precedence, a `display:
    // grid` container that also sets `gap` (every `Grid`) would be forced to
    // `flex` and collapse to one column — the exact bug this guards against.
    match rules.display {
        Some(runtime_shared::DisplayKind::Grid) => {
            push_decl(&mut out, "display", "grid");
        }
        Some(runtime_shared::DisplayKind::None) => {
            push_decl(&mut out, "display", "none");
        }
        Some(runtime_shared::DisplayKind::Flex) => {
            push_decl(&mut out, "display", "flex");
            if pin_flex_direction && rules.flex_direction.is_none() {
                push_decl(&mut out, "flex-direction", "column");
            }
        }
        None if uses_flex && promote_flex => {
            push_decl(&mut out, "display", "flex");
            if pin_flex_direction && rules.flex_direction.is_none() {
                push_decl(&mut out, "flex-direction", "column");
            }
        }
        None => {}
    }

    // Underline + strikethrough are independent booleans; combine into
    // one `text-decoration-line` shorthand (emitted at its slot below).
    let underline = rules.underline.unwrap_or(false);
    let strikethrough = rules.strikethrough.unwrap_or(false);
    let deco: Option<String> = if underline || strikethrough {
        let mut deco = String::new();
        if underline { deco.push_str("underline"); }
        if strikethrough {
            if !deco.is_empty() { deco.push(' '); }
            deco.push_str("line-through");
        }
        Some(deco)
    } else if rules.underline == Some(false) || rules.strikethrough == Some(false) {
        Some("none".to_string())
    } else {
        None
    };

    // Each side that sets a width also sets its `border-<side>-style`,
    // so this keyword rides along with it. A rule that sets ONLY the
    // pattern (a state overlay switching an existing border to dashed)
    // has no width to ride on and emits the `border-style` shorthand.
    let border_style_kw = border_style_css(rules.border_style.unwrap_or_default());
    let sets_border_width = rules.border_top_width.is_some()
        || rules.border_right_width.is_some()
        || rules.border_bottom_width.is_some()
        || rules.border_left_width.is_some();
    let lone_border_style = rules
        .border_style
        .filter(|_| !sets_border_width)
        .map(border_style_css);

    // Every remaining property in emission order. `Typeface`
    // family-names are quoted so the CSS engine never confuses them with
    // generic keywords; `System` strings pass through verbatim (they
    // often carry a comma-separated stack).
    let decls = [
        ("grid-template-columns", V::Owned(rules.grid_template_columns.as_deref().map(track_list_css))),
        ("grid-row", V::Owned(rules.grid_row.map(grid_placement_css))),
        ("grid-column", V::Owned(rules.grid_column.map(grid_placement_css))),
        ("background", V::Col(&rules.background)),
        ("background-image", V::Owned(rules.background_gradient.as_ref().map(gradient_css))),
        ("color", V::Col(&rules.color)),
        ("caret-color", V::Col(&rules.caret_color)),
        ("font-size", V::TextLen(&rules.font_size)),
        (TEXT_SCALE_VAR, V::Owned(rules.font_scale.filter(|_| scale_text).map(font_scale_css))),
        ("flex-direction", V::Kw(rules.flex_direction.map(flex_direction_css))),
        ("flex-wrap", V::Kw(rules.flex_wrap.map(flex_wrap_css))),
        ("justify-content", V::Kw(rules.justify_content.map(justify_content_css))),
        ("align-items", V::Kw(rules.align_items.map(align_items_css))),
        ("align-content", V::Kw(rules.align_content.map(align_content_css))),
        ("gap", V::Len(&rules.gap)),
        ("row-gap", V::Len(&rules.row_gap)),
        ("column-gap", V::Len(&rules.column_gap)),
        ("flex-grow", V::Num(&rules.flex_grow)),
        ("flex-shrink", V::Num(&rules.flex_shrink)),
        ("flex-basis", V::Len(&rules.flex_basis)),
        ("align-self", V::Kw(rules.align_self.map(align_self_css))),
        ("width", V::Len(&rules.width)),
        ("height", V::Len(&rules.height)),
        ("min-width", V::Len(&rules.min_width)),
        ("min-height", V::Len(&rules.min_height)),
        ("max-width", V::Len(&rules.max_width)),
        ("max-height", V::Len(&rules.max_height)),
        ("aspect-ratio", V::Owned(rules.aspect_ratio.map(|ar| css_num(ar).to_string()))),
        ("padding-top", V::Len(&rules.padding_top)),
        ("padding-right", V::Len(&rules.padding_right)),
        ("padding-bottom", V::Len(&rules.padding_bottom)),
        ("padding-left", V::Len(&rules.padding_left)),
        ("margin-top", V::Len(&rules.margin_top)),
        ("margin-right", V::Len(&rules.margin_right)),
        ("margin-bottom", V::Len(&rules.margin_bottom)),
        ("margin-left", V::Len(&rules.margin_left)),
        ("border-top-left-radius", V::Len(&rules.border_top_left_radius)),
        ("border-top-right-radius", V::Len(&rules.border_top_right_radius)),
        ("border-bottom-left-radius", V::Len(&rules.border_bottom_left_radius)),
        ("border-bottom-right-radius", V::Len(&rules.border_bottom_right_radius)),
        ("border-top-width", V::PxSolid(&rules.border_top_width, "border-top-style")),
        ("border-right-width", V::PxSolid(&rules.border_right_width, "border-right-style")),
        ("border-bottom-width", V::PxSolid(&rules.border_bottom_width, "border-bottom-style")),
        ("border-left-width", V::PxSolid(&rules.border_left_width, "border-left-style")),
        ("border-top-color", V::Col(&rules.border_top_color)),
        ("border-right-color", V::Col(&rules.border_right_color)),
        ("border-bottom-color", V::Col(&rules.border_bottom_color)),
        ("border-left-color", V::Col(&rules.border_left_color)),
        ("border-style", V::Kw(lone_border_style)),
        ("position", V::Kw(rules.position.map(position_css))),
        ("top", V::Len(&rules.top)),
        ("right", V::Len(&rules.right)),
        ("bottom", V::Len(&rules.bottom)),
        ("left", V::Len(&rules.left)),
        // `StyleRules::stacking_z` — the one value every backend writes —
        // emitted whenever the style sets a `z_index` or is sticky, and
        // left at `auto` otherwise so ordinary stacking is untouched.
        // CSS honours `z-index` on every flex/grid item, which every
        // framework node is, so no `position` is forced alongside it.
        // Sticky's implicit `1` is the framework's sticky contract (a
        // pinned element paints above the siblings scrolling beneath
        // it): at `z-index: auto` a sticky box beats static siblings but
        // ties with any POSITIONED one (a `Relative` cell anchoring a
        // resize handle, a translated drag row) and loses to it on DOM
        // order. An inline animated `ZIndex` still overrides this
        // class-level value.
        (
            "z-index",
            V::Owned(
                (rules.z_index.is_some()
                    || rules.position == Some(runtime_shared::Position::Sticky))
                .then(|| rules.stacking_z().to_string()),
            ),
        ),
        ("font-family", V::Owned(rules.font_family.as_ref().map(font_family_css_value))),
        ("font-weight", V::Kw(rules.font_weight.map(font_weight_css))),
        ("font-style", V::Kw(rules.font_style.map(font_style_css))),
        ("line-height", V::TextPx(&rules.line_height)),
        ("letter-spacing", V::TextPx(&rules.letter_spacing)),
        ("text-align", V::Kw(rules.text_align.map(text_align_css))),
        ("text-decoration-line", V::Owned(deco)),
        ("text-transform", V::Kw(rules.text_transform.map(text_transform_css))),
        ("opacity", V::Num(&rules.opacity)),
        ("overflow", V::Kw(rules.overflow.map(overflow_css))),
        // Emitted right after `overflow` because they describe the
        // same surface: `overflow` decides whether the box scrolls,
        // `overscroll-behavior` what happens at its ends.
        (
            "overscroll-behavior",
            V::Kw(rules.overscroll_behavior.map(overscroll_behavior_css)),
        ),
        ("scrollbar-width", V::Kw(rules.scrollbar.map(scrollbar_css))),
        ("object-fit", V::Kw(rules.object_fit.map(object_fit_css))),
        ("object-position", V::Kw(rules.object_position.map(object_position_css))),
        ("box-shadow", V::Owned(rules.shadow.as_ref().map(|sh| {
            format!("{}px {}px {}px {}", css_num(sh.x), css_num(sh.y), css_num(sh.blur), tokenized_color_css(&sh.color))
        }))),
        // `text-shadow` shares the `<x> <y> <blur> <color>` grammar
        // (neither carries spread); one field per property, no node-kind
        // dispatch.
        ("text-shadow", V::Owned(rules.text_shadow.as_ref().map(|sh| {
            format!("{}px {}px {}px {}", css_num(sh.x), css_num(sh.y), css_num(sh.blur), tokenized_color_css(&sh.color))
        }))),
        ("transform", V::Owned(rules.transform.as_deref().filter(|xs| !xs.is_empty()).map(|xs| {
            xs.iter().map(transform_css).collect::<Vec<_>>().join(" ")
        }))),
        ("transform-origin", V::Owned(rules.transform_origin.map(|(ox, oy)| {
            format!("{} {}", length_css(ox), length_css(oy))
        }))),
        ("cursor", V::Kw(rules.cursor.map(cursor_css))),
        ("user-select", V::Sel(rules.user_select.map(user_select_css))),
        ("pointer-events", V::Kw(rules.pointer_events.map(pointer_events_css))),
        // Hit slop rides in custom properties (`HIT_SLOP_PROPERTIES`): no CSS
        // property means it, the browser would not lay anything out
        // differently for it, and the backend reads them back when a press
        // begins. A value that is not a length computes to 0 (`@property`).
        (HIT_SLOP_PROPERTIES[0], V::Len(&rules.hit_slop_top)),
        (HIT_SLOP_PROPERTIES[1], V::Len(&rules.hit_slop_right)),
        (HIT_SLOP_PROPERTIES[2], V::Len(&rules.hit_slop_bottom)),
        (HIT_SLOP_PROPERTIES[3], V::Len(&rules.hit_slop_left)),
        (HIT_SLOP_PROPERTIES[4], V::Len(&rules.min_hit_size)),
    ];

    for (name, value) in decls {
        match value {
            V::Len(t) => {
                if let Some(t) = t { push_decl(&mut out, name, &tokenized_length_css(t)); }
            }
            V::Col(t) => {
                if let Some(t) = t { push_decl(&mut out, name, &tokenized_color_css(t)); }
            }
            V::Num(t) => {
                if let Some(t) = t { push_decl(&mut out, name, &tokenized_f32_css(t)); }
            }
            V::TextLen(t) => {
                if let Some(t) = t {
                    let css = tokenized_length_css(t);
                    let css = if scale_text && font_size_scales(t) { text_scaled_css(&css) } else { css };
                    push_decl(&mut out, name, &css);
                }
            }
            V::TextPx(t) => {
                if let Some(t) = t {
                    let css = tokenized_px_f32_css(t);
                    let css = if scale_text { text_scaled_css(&css) } else { css };
                    push_decl(&mut out, name, &css);
                }
            }
            V::PxSolid(t, style_prop) => {
                if let Some(t) = t {
                    push_decl(&mut out, name, &tokenized_border_width_css(t));
                    push_decl(&mut out, style_prop, border_style_kw);
                }
            }
            V::Kw(v) => {
                if let Some(v) = v { push_decl(&mut out, name, v); }
            }
            V::Sel(v) => {
                if let Some(v) = v {
                    push_decl(&mut out, "-webkit-user-select", v);
                    push_decl(&mut out, name, v);
                }
            }
            V::Owned(v) => {
                if let Some(v) = v { push_decl(&mut out, name, &v); }
            }
        }
    }

    // A line limit: after the table, so it wins over an author `overflow`
    // or `display` on the same text (the later declaration does).
    for (name, value) in max_lines_decls(rules.max_lines) {
        push_decl(&mut out, name, &value);
    }

    // Transitions: a single CSS `transition` listing every active
    // per-property transition. The browser interpolates on value change.
    let transitions = collect_transitions(rules);
    if !transitions.is_empty() {
        push_decl(&mut out, "transition", &transitions.join(", "));
    }

    out
}

// ---------------------------------------------------------------------------
// Token-resolved inline CSS — for backends with no CSS-variable / `<head>`
// stylesheet surface (email).
//
// `rules_to_css` emits `var(--name, fallback)` for every tokenized value,
// which relies on the page carrying a `:root { --name: … }` block AND the
// client supporting CSS custom properties. Email has NEITHER: many clients
// (older Outlook) drop a whole declaration that contains an unsupported
// `var()` rather than falling back to its embedded default, and Gmail strips
// `<style>` / `:root` blocks so the variables are never even defined. So the
// email backend needs the token's *resolved* value baked directly into an
// inline `style="…"`.
//
// `rules_to_css_resolved` produces exactly that: it resolves every
// `Tokenized::Token` against the installed theme tokens (falling back to the
// value embedded in the token reference) into a `Literal`, then runs the
// SAME `rules_to_css` — so property formatting is byte-identical to the
// literal path web/SSR already emit, only without the `var()` indirection.
// Isolating the resolve as a pre-pass keeps `rules_to_css` (the shared
// web/SSR hot path) untouched and byte-stable.
// ---------------------------------------------------------------------------

/// Compile a `StyleRules` to a CSS declaration body with every
/// `Tokenized::Token` resolved to a concrete value against `tokens` (the
/// theme installed via `StyleOps::install_tokens`), falling back to the token
/// reference's embedded fallback when a name isn't present. Unlike
/// [`rules_to_css`] this emits NO `var(--…)` — suitable for an inline
/// `style="…"` in email, where CSS variables and `<head>` `:root` blocks are
/// unavailable.
pub fn rules_to_css_resolved(rules: &StyleRules, tokens: &[runtime_shared::TokenEntry]) -> String {
    // No OS text size: an email has no backend to set it, and a client may
    // drop a declaration it can't parse.
    let mut resolved = resolve_style_tokens(rules, tokens);
    // An email takes no presses, so the hit slop custom properties (which
    // only the web backend reads) are left out.
    resolved.hit_slop_top = None;
    resolved.hit_slop_right = None;
    resolved.hit_slop_bottom = None;
    resolved.hit_slop_left = None;
    resolved.min_hit_size = None;
    rules_to_css_impl(&resolved, true, true, false)
}

/// Clone `rules`, replacing every `Tokenized::Token` field with a
/// `Tokenized::Literal` holding the token's resolved value. The field lists
/// enumerate every tokenized field of `StyleRules` by value type, and the
/// colors nested in shadows and gradient stops are resolved after them; a new
/// tokenized field must be added here too (the `rules_to_css_resolved_*`
/// tests pin each kind). See [`rules_to_css_resolved`].
fn resolve_style_tokens(rules: &StyleRules, tokens: &[runtime_shared::TokenEntry]) -> StyleRules {
    let mut r = rules.clone();
    macro_rules! resolve {
        ($resolver:ident; $($field:ident),* $(,)?) => {
            $( r.$field = r.$field.as_ref().map(|t| $resolver(t, tokens)); )*
        };
    }
    resolve!(resolve_color;
        background, color, caret_color,
        border_top_color, border_right_color, border_bottom_color, border_left_color);
    resolve!(resolve_length;
        font_size, gap, row_gap, column_gap, flex_basis,
        width, height, min_width, min_height, max_width, max_height,
        padding_top, padding_right, padding_bottom, padding_left,
        margin_top, margin_right, margin_bottom, margin_left,
        border_top_left_radius, border_top_right_radius,
        border_bottom_left_radius, border_bottom_right_radius,
        top, right, bottom, left);
    resolve!(resolve_f32;
        flex_grow, flex_shrink, opacity,
        border_top_width, border_right_width, border_bottom_width, border_left_width,
        line_height, letter_spacing);
    // Colors nested inside composite values.
    for sh in [r.shadow.as_mut(), r.text_shadow.as_mut()].into_iter().flatten() {
        sh.color = resolve_color(&sh.color, tokens);
    }
    if let Some(g) = r.background_gradient.as_mut() {
        for stop in &mut g.stops {
            stop.color = resolve_color(&stop.color, tokens);
        }
    }
    r
}

/// Look up a token's installed value by name.
fn token_lookup<'a>(
    tokens: &'a [runtime_shared::TokenEntry],
    name: &str,
) -> Option<&'a runtime_shared::TokenValue> {
    tokens.iter().find(|e| e.name == name).map(|e| &e.value)
}

fn resolve_color(
    t: &runtime_shared::Tokenized<runtime_shared::Color>,
    tokens: &[runtime_shared::TokenEntry],
) -> runtime_shared::Tokenized<runtime_shared::Color> {
    use runtime_shared::{TokenValue, Tokenized};
    match t {
        Tokenized::Literal(_) => t.clone(),
        Tokenized::Token { name, fallback } => Tokenized::Literal(
            match token_lookup(tokens, name) {
                Some(TokenValue::Color(c)) => c.clone(),
                _ => fallback.clone(),
            },
        ),
    }
}

fn resolve_length(
    t: &runtime_shared::Tokenized<runtime_shared::Length>,
    tokens: &[runtime_shared::TokenEntry],
) -> runtime_shared::Tokenized<runtime_shared::Length> {
    use runtime_shared::{TokenValue, Tokenized};
    match t {
        Tokenized::Literal(_) => t.clone(),
        Tokenized::Token { name, fallback } => Tokenized::Literal(
            match token_lookup(tokens, name) {
                Some(TokenValue::Length(l)) => *l,
                _ => *fallback,
            },
        ),
    }
}

fn resolve_f32(
    t: &runtime_shared::Tokenized<f32>,
    tokens: &[runtime_shared::TokenEntry],
) -> runtime_shared::Tokenized<f32> {
    use runtime_shared::{Length, TokenValue, Tokenized};
    match t {
        Tokenized::Literal(_) => t.clone(),
        Tokenized::Token { name, fallback } => Tokenized::Literal(match token_lookup(tokens, name) {
            Some(TokenValue::Number(n)) => *n,
            // A Length token consumed where an f32 is expected (border width,
            // line-height, letter-spacing) resolves through its px magnitude.
            Some(TokenValue::Length(Length::Px(px))) => *px,
            _ => *fallback,
        }),
    }
}

/// Walk every per-property transition field and produce CSS transition
/// entries (`"<prop> <duration>ms <easing>"`). Property names use CSS
/// hyphenation, not the Rust field names.
fn collect_transitions(rules: &StyleRules) -> Vec<String> {
    // (name, field) table + one loop, NOT a per-field macro: an inline
    // `format!` per field would stamp out 35 copies of the `Arguments`
    // marshalling (~4 KB of wasm) where this shape emits it once.
    let fields: [(&str, &Option<runtime_shared::Transition>); 36] = [
        ("background", &rules.background_transition),
        ("color", &rules.color_transition),
        ("caret-color", &rules.caret_color_transition),
        ("opacity", &rules.opacity_transition),
        ("transform", &rules.transform_transition),
        ("width", &rules.width_transition),
        ("height", &rules.height_transition),
        ("max-width", &rules.max_width_transition),
        ("max-height", &rules.max_height_transition),
        ("min-width", &rules.min_width_transition),
        ("min-height", &rules.min_height_transition),
        ("top", &rules.top_transition),
        ("right", &rules.right_transition),
        ("bottom", &rules.bottom_transition),
        ("left", &rules.left_transition),
        ("padding-top", &rules.padding_top_transition),
        ("padding-right", &rules.padding_right_transition),
        ("padding-bottom", &rules.padding_bottom_transition),
        ("padding-left", &rules.padding_left_transition),
        ("margin-top", &rules.margin_top_transition),
        ("margin-right", &rules.margin_right_transition),
        ("margin-bottom", &rules.margin_bottom_transition),
        ("margin-left", &rules.margin_left_transition),
        ("border-top-left-radius", &rules.border_top_left_radius_transition),
        ("border-top-right-radius", &rules.border_top_right_radius_transition),
        ("border-bottom-left-radius", &rules.border_bottom_left_radius_transition),
        ("border-bottom-right-radius", &rules.border_bottom_right_radius_transition),
        ("border-top-width", &rules.border_top_width_transition),
        ("border-right-width", &rules.border_right_width_transition),
        ("border-bottom-width", &rules.border_bottom_width_transition),
        ("border-left-width", &rules.border_left_width_transition),
        ("border-top-color", &rules.border_top_color_transition),
        ("border-right-color", &rules.border_right_color_transition),
        ("border-bottom-color", &rules.border_bottom_color_transition),
        ("border-left-color", &rules.border_left_color_transition),
        ("box-shadow", &rules.shadow_transition),
    ];
    let mut out: Vec<String> = Vec::new();
    for (name, t) in fields {
        if let Some(t) = t {
            out.push(format!("{} {}ms {}", name, t.duration_ms, easing_css(t.easing)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn fit_content_prints_the_css_keyword() {
        assert_eq!(super::length_css(runtime_shared::Length::FitContent), "fit-content");
    }

    /// Regression: the FOCUSED overlay lowered to `:focus`, which also
    /// matches a control focused by a mouse click, so every clicked
    /// `Button` / `Switch` / segment kept its themed focus ring as if it
    /// were selected. It must be `:focus-visible` (keyboard focus, and text
    /// fields however focused), still guarded against `[disabled]`.
    #[test]
    fn regression_focused_state_is_focus_visible_not_focus() {
        use runtime_shared::StateBits;
        assert_eq!(state_pseudo(StateBits::FOCUSED), Some(":focus-visible:not([disabled])"));
        // The other states are unchanged.
        assert_eq!(state_pseudo(StateBits::HOVERED), Some(":hover:not([disabled])"));
        assert_eq!(
            state_pseudo(StateBits::PRESSED),
            Some(":is(:active,[data-iy-pressed]):not([disabled])"),
            "pressed matches `:active` and the attribute a hit-slop press sets"
        );
        assert!(state_pseudo(StateBits::PRESSED).unwrap().contains(PRESSED_ATTR));
    }

    use super::*;
    use runtime_shared::{Color, Length, TokenEntry, TokenValue};

    /// The horizontal-scroll content rule names the marker attribute and
    /// the anchor style the backends actually stamp, and ships in the base
    /// reset SSR emits.
    #[test]
    fn hscroll_content_reset_matches_the_markers_the_backends_stamp() {
        assert!(HSCROLL_CONTENT_RESET.contains(&format!("[{HSCROLL_MARKER_ATTR}] > *")));
        assert!(HSCROLL_CONTENT_RESET.contains(&format!("[style=\"{REACTIVE_ANCHOR_STYLE}\"] > *")));
        assert!(HSCROLL_CONTENT_RESET.contains("width: max-content"));
        assert!(base_reset_css().contains(HSCROLL_CONTENT_RESET));
    }

    /// Inline-run underlines: the three longhands, never the shorthand.
    /// `text-decoration: underline dotted` would reset
    /// `text-decoration-color` to `currentColor`, dropping a themed
    /// underline color that the next declaration sets — so a code
    /// editor's red diagnostic mark under blue syntax-colored text would
    /// come out blue.
    #[test]
    fn run_underline_emits_longhands_with_its_own_color() {
        use runtime_shared::{RunUnderline, TextRunStyle, Tokenized, UnderlineStyle};
        let style = TextRunStyle {
            color: Some(Tokenized::Literal(Color("#00f".into()))),
            underline: Some(RunUnderline {
                style: UnderlineStyle::Dotted,
                color: Some(Tokenized::Literal(Color("#c00".into()))),
            }),
            ..Default::default()
        };
        assert_eq!(
            text_run_style_css(&style),
            "color: #00f; text-decoration-line: underline; \
             text-decoration-style: dotted; text-decoration-color: #c00"
        );
    }

    /// No underline color ⇒ no `text-decoration-color` declaration, so
    /// the line follows `currentColor` (the run's own text color).
    #[test]
    fn run_underline_without_a_color_follows_the_text_color() {
        use runtime_shared::{RunUnderline, TextRunStyle, UnderlineStyle};
        let style = TextRunStyle {
            underline: Some(RunUnderline { style: UnderlineStyle::Solid, color: None }),
            ..Default::default()
        };
        assert_eq!(
            text_run_style_css(&style),
            "text-decoration-line: underline; text-decoration-style: solid"
        );
    }

    #[test]
    fn run_font_style_emits_italic() {
        use runtime_shared::{FontStyle, TextRunStyle};
        let style = TextRunStyle {
            font_style: Some(FontStyle::Italic),
            ..Default::default()
        };
        assert_eq!(text_run_style_css(&style), "font-style: italic");
    }

    /// A struck run is a line-through; struck and underlined share one
    /// `text-decoration-line`, since a second declaration would replace
    /// the first.
    #[test]
    fn run_strikethrough_emits_line_through() {
        use runtime_shared::{RunUnderline, TextRunStyle};
        let struck = TextRunStyle { strikethrough: Some(true), ..Default::default() };
        assert_eq!(text_run_style_css(&struck), "text-decoration-line: line-through");
        let both = TextRunStyle {
            strikethrough: Some(true),
            underline: Some(RunUnderline::solid()),
            ..Default::default()
        };
        assert_eq!(
            text_run_style_css(&both),
            "text-decoration-line: underline line-through; text-decoration-style: solid"
        );
    }

    /// A link run is a real anchor that opens in a new tab without an
    /// opener handle, its look reset to the run's own style; a plain run
    /// stays a bare `<span>`.
    #[test]
    fn link_run_renders_as_a_reset_anchor() {
        use runtime_shared::{RunUnderline, TextRun, TextRunStyle};
        let plain = text_run_markup(&TextRun::plain("a"));
        assert_eq!(plain, TextRunMarkup { tag: "span", attrs: vec![], style: None });

        let bare_link = text_run_markup(&TextRun::new("docs").with_link("https://x.dev/a?b=1"));
        assert_eq!(bare_link.tag, "a");
        assert_eq!(
            bare_link.attrs,
            vec![
                ("href", "https://x.dev/a?b=1".to_string()),
                ("target", "_blank".to_string()),
                ("rel", "noopener".to_string()),
            ]
        );
        assert_eq!(bare_link.style.as_deref(), Some(LINK_RUN_RESET_STYLE));

        // #3863: a mail / phone run stays in this tab.
        let mail = text_run_markup(&TextRun::new("write").with_link("mailto:a@b.co"));
        assert_eq!(mail.attrs, vec![("href", "mailto:a@b.co".to_string())]);

        let styled = text_run_markup(
            &TextRun::styled("docs", TextRunStyle { underline: Some(RunUnderline::solid()), ..Default::default() })
                .with_link("u"),
        );
        assert_eq!(
            styled.style.as_deref(),
            Some("color: inherit; text-decoration: inherit; text-decoration-line: underline; text-decoration-style: solid")
        );
    }

    /// #4251: a colour went into CSS text as written, so one from data
    /// (a stored accent colour, a theme-editor token) added declarations
    /// (`red;position:fixed`), rules (`red}…{`), or ended SSR's `<style>`. A
    /// colour that isn't safe CSS goes out as `unset`; every colour CSS
    /// accepts goes out as written.
    #[test]
    fn regression_a_hostile_colour_never_reaches_css_text() {
        use runtime_shared::{Color, TokenValue, Tokenized};
        for ok in [
            "#fff",
            "#11223344",
            "rgba(0, 0, 0, 0.5)",
            "RGB(0 0 0 / 50%)",
            "white",
            "currentColor",
            "transparent",
            "hsl(120deg 50% 50%)",
            "var(--accent, #fff)",
            "color-mix(in srgb, red 50%, blue)",
            "oklch(70% 0.1 200)",
            " #fff\n",
        ] {
            assert!(is_css_safe_color(ok), "{ok:?}");
            assert_eq!(color_value_css(&Color(ok.into())), ok);
        }
        for bad in [
            "red;position:fixed;inset:0",
            "red}</style><script>alert(1)</script>",
            "url(//evil.example/x.png)",
            "red url(x)",
            "image-set(x)",
            "attr(data-x)",
            "red/**/",
            "\"red\"",
            "\\72 ed",
            "rgba(1, 2, 3, 4))",
            "rgba(1, 2, 3",
            "red !important",
            "",
            "  ",
        ] {
            assert!(!is_css_safe_color(bad), "{bad:?}");
            assert_eq!(color_value_css(&Color(bad.into())), UNSAFE_COLOR_CSS, "{bad:?}");
        }
        let bad = Color("red;position:fixed".into());
        assert_eq!(tokenized_color_css(&Tokenized::Literal(bad.clone())), "unset");
        assert_eq!(
            tokenized_color_css(&Tokenized::Token { name: "accent", fallback: bad.clone() }),
            "var(--accent, unset)"
        );
        assert_eq!(token_value_css(&TokenValue::Color(bad.clone())), "unset");
        assert_eq!(color_ref_css(&Tokenized::Literal(bad)), "unset");
        let rules = StyleRules {
            background: Some(Tokenized::Literal(Color("red}body{display:none".into()))),
            ..Default::default()
        };
        let css = rules_to_css(&rules);
        assert!(css.contains("background: unset") && !css.contains("display:none"), "{css}");
    }

    /// #4251: a token name went into `var(--…)` and `:root{--…}` as
    /// written, and a remote bundle's styles carry their token names as
    /// text. A name keeps its letters, digits, `-` and `_`; anything else is
    /// escaped, `<` as a hex escape.
    #[test]
    fn regression_a_token_name_cannot_end_var_or_the_root_rule() {
        use runtime_shared::{Color, TokenEntry, TokenValue, Tokenized};
        assert_eq!(custom_property_name_css("color-accent_2"), "color-accent_2");
        assert_eq!(custom_property_name_css("color.surface"), r"color\.surface");
        let hostile = "x, red);}</style>";
        let escaped = r"x\,\20 red\)\;\}\3c \/style\>";
        assert_eq!(custom_property_name_css(hostile), escaped);
        assert_eq!(
            tokenized_color_css(&Tokenized::Token { name: hostile, fallback: Color("#fff".into()) }),
            format!("var(--{escaped}, #fff)")
        );
        assert_eq!(color_ref_css(&Tokenized::Token { name: hostile, fallback: Color("#fff".into()) }), format!("var(--{escaped})"));
        assert_eq!(
            tokens_to_root_css(&[TokenEntry { name: hostile, value: TokenValue::Color(Color("#fff".into())) }]),
            format!(":root{{--{escaped}:#fff;}}")
        );
    }

    /// #4251: a `System` font stack went out as written and a typeface's
    /// family name and font URL sat in quotes unescaped, so a `"` or `;`
    /// in one ended the string or the declaration. The stacks the
    /// framework ships come out byte for byte.
    #[test]
    fn regression_a_font_name_or_url_cannot_end_its_string() {
        use runtime_shared::assets::{AssetId, AssetSource, SystemFallback, Typeface, TypefaceFace};
        use runtime_shared::{FontFamily, FontStyle, FontWeight};
        let system = |stack: &str| font_family_css_value(&FontFamily::System(stack.into()));
        for stack in [
            "Georgia",
            "Courier New, monospace",
            "system-ui, -apple-system, BlinkMacSystemFont, \"Segoe UI\", Roboto, \"Helvetica Neue\", Arial, sans-serif",
            MONOSPACE_STACK,
        ] {
            assert_eq!(system(stack), stack);
        }
        assert_eq!(system("'Segoe UI',Arial"), "\"Segoe UI\", Arial");
        assert_eq!(system("Inter; color: red"), r#""Inter; color: red""#);
        assert_eq!(system(r#""A\"B", x"#), r#""A\"B", x"#);
        assert_eq!(system("Inter, x;}</style>"), r#"Inter, "x;}\3c /style>""#);
        assert_eq!(system("2x, Arial"), r#""2x", Arial"#, "an identifier can't start with a digit");

        assert_eq!(css_string("a\"b\\c\nd<"), r#""a\"b\\c\a d\3c ""#);
        let tf = Typeface { id: runtime_shared::assets::TypefaceId(1), family_name: "A\";}", faces: &[], fallback: SystemFallback::Serif };
        assert_eq!(font_family_css_value(&FontFamily::Typeface(tf)), r#""A\";}", serif"#);
        let face = TypefaceFace {
            weight: FontWeight::Bold,
            style: FontStyle::Normal,
            asset: AssetId(1),
            source: AssetSource::Bundled { path: "fonts/x.ttf" },
        };
        let rule = font_face_css("A\"}", &face, "/f.ttf\");}x");
        assert!(rule.contains(r#"font-family:"A\"}";"#), "{rule}");
        assert!(rule.contains(r#"src:url("/f.ttf\");}x")"#), "{rule}");
    }

    /// #4251: SSR's `<style>` body is written once more through
    /// `style_element_text`, so even CSS from code can't end the element.
    #[test]
    fn style_element_text_breaks_every_closing_tag() {
        assert_eq!(style_element_text("a{}</style><b>"), r"a{}<\/style><b>");
        assert!(matches!(style_element_text("a{}"), std::borrow::Cow::Borrowed("a{}")));
    }

    /// #4250: a run's target went into `href` whatever it was, so a
    /// `javascript:` link in markdown or a chat message ran in the page on
    /// a click (or before hydration, from SSR). A target a link must not
    /// open has no `href`; the handler reads it from `data-ilink`.
    #[test]
    fn regression_a_script_link_run_has_no_href() {
        use runtime_shared::TextRun;
        for target in ["javascript:alert(1)", " JavaScript:alert(1)", "file:///etc/passwd", "user:42"] {
            let run = text_run_markup(&TextRun::new("x").with_link(target));
            assert_eq!(run.tag, "a");
            assert_eq!(
                run.attrs,
                vec![
                    (LINK_TARGET_ATTR, target.to_string()),
                    ("role", "link".to_string()),
                    ("tabindex", "0".to_string()),
                ],
                "{target:?}"
            );
        }
        let relative = text_run_markup(&TextRun::new("x").with_link("/docs"));
        assert_eq!(relative.attrs[0], ("href", "/docs".to_string()));
        assert!(LINK_RUN_SELECTOR.ends_with(&format!("a[{LINK_TARGET_ATTR}]")), "the web handler finds both");
    }

    #[test]
    fn empty_run_style_emits_nothing() {
        assert_eq!(text_run_style_css(&Default::default()), "");
    }

    /// `css_num` must agree with what `f32: Display` produced for the values
    /// CSS actually uses — it replaced Display everywhere in this crate to
    /// keep core's flt2dec float formatter out of web bundles, so any
    /// divergence here would change minted class content keys between
    /// releases (and SSR/web must stay byte-identical, which they do since
    /// both route through this crate).
    #[test]
    fn css_num_matches_display_for_common_values() {
        for (v, expect) in [
            (0.0_f32, "0"),
            (-0.0, "0"),
            (1.0, "1"),
            (768.0, "768"),
            (-16.0, "-16"),
            (1.5, "1.5"),
            (0.1, "0.1"),
            (0.25, "0.25"),
            (12.75, "12.75"),
            (0.125, "0.125"),
            (-0.5, "-0.5"),
            (100.0, "100"),
        ] {
            assert_eq!(css_num(v).to_string(), expect, "css_num({v})");
        }
    }

    /// Beyond 3 decimals `css_num` rounds (that's the point — CSS never
    /// needs shortest-representation precision), trims trailing zeros, and
    /// degrades non-finite input to `0` instead of emitting invalid CSS.
    #[test]
    fn css_num_rounds_trims_and_handles_edge_cases() {
        assert_eq!(css_num(2.0 / 3.0).to_string(), "0.667");
        assert_eq!(css_num(33.3333_f32).to_string(), "33.333");
        // (0.9995 itself stores as 0.99949997f32 and correctly stays "0.999")
        assert_eq!(css_num(0.99955).to_string(), "1");
        assert_eq!(css_num(1.100_f32).to_string(), "1.1");
        assert_eq!(css_num(1.120_f32).to_string(), "1.12");
        assert_eq!(css_num(-0.0004).to_string(), "0"); // rounds to zero → no "-"
        assert_eq!(css_num(f32::NAN).to_string(), "0");
        assert_eq!(css_num(f32::INFINITY).to_string(), "0");
        assert_eq!(css_num(f32::NEG_INFINITY).to_string(), "0");
    }

    #[test]
    fn tokens_to_root_css_emits_root_block() {
        let tokens = vec![
            TokenEntry { name: "color-text", value: TokenValue::Color(Color("#1a1a1f".into())) },
            TokenEntry { name: "spacing-md", value: TokenValue::Length(Length::Px(16.0)) },
            TokenEntry { name: "opacity-soft", value: TokenValue::Number(0.5) },
        ];
        let css = tokens_to_root_css(&tokens);
        assert_eq!(
            css,
            ":root{--color-text:#1a1a1f;--spacing-md:16px;--opacity-soft:0.5;}"
        );
    }

    #[test]
    fn tokens_to_root_css_empty_is_blank() {
        assert_eq!(tokens_to_root_css(&[]), "");
    }

    // -----------------------------------------------------------------
    // Scheme-aware palette emission — the static-render anti-flash path.
    // -----------------------------------------------------------------

    fn color(name: &'static str, v: &str) -> TokenEntry {
        TokenEntry { name, value: TokenValue::Color(Color(v.into())) }
    }

    fn light_dark_palettes() -> (Vec<TokenEntry>, Vec<runtime_shared::ThemePalette>) {
        use runtime_shared::{ColorScheme, ThemePalette};
        // `spacing-md` is shared; only `color-bg` differs.
        let light = vec![
            color("color-bg", "#ffffff"),
            TokenEntry { name: "spacing-md", value: TokenValue::Length(Length::Px(16.0)) },
        ];
        let dark = vec![
            color("color-bg", "#171512"),
            TokenEntry { name: "spacing-md", value: TokenValue::Length(Length::Px(16.0)) },
        ];
        let palettes = vec![
            ThemePalette {
                name: "light",
                scheme: Some(ColorScheme::Light),
                tokens: light.clone(),
            },
            ThemePalette { name: "dark", scheme: Some(ColorScheme::Dark), tokens: dark },
        ];
        (light, palettes)
    }

    /// The whole point: a dark-preferring reader must get dark colours
    /// from the static document, with no script and no flash. That means
    /// a `prefers-color-scheme: dark` block carrying the dark values, and
    /// a `color-scheme` declaration so the browser's own canvas/controls
    /// match rather than flashing white behind correct tokens.
    #[test]
    fn theme_palettes_css_emits_system_default_without_script() {
        let (base, palettes) = light_dark_palettes();
        let css = theme_palettes_css(&base, &palettes);

        assert!(
            css.contains(":root{color-scheme:light dark;}"),
            "both schemes covered ⇒ browser surfaces follow the system; got {css}"
        );
        assert!(
            css.contains("@media (prefers-color-scheme: dark){:root{--color-bg:#171512;}}"),
            "dark palette must ride a prefers-color-scheme block; got {css}"
        );
    }

    /// Deltas only. Shared scale tokens must not be duplicated into every
    /// block — this CSS is inlined in every statically rendered page.
    #[test]
    fn theme_palettes_css_emits_only_tokens_that_differ_from_base() {
        let (base, palettes) = light_dark_palettes();
        let css = theme_palettes_css(&base, &palettes);

        assert!(
            !css.contains("spacing-md"),
            "a token identical to the base must not be repeated; got {css}"
        );
        // The light palette IS the base here, so it contributes no block
        // at all — only its `color-scheme` participation.
        assert!(
            !css.contains("prefers-color-scheme: light"),
            "a palette equal to the base emits no rules; got {css}"
        );
    }

    /// The override hook the localStorage case needs: every palette is
    /// reachable by attribute, and `:where()` keeps it at `(0,1,0)` so a
    /// running app's own `:root` theme still wins after boot.
    #[test]
    fn theme_palettes_css_attribute_overrides_are_specificity_neutral() {
        let (base, palettes) = light_dark_palettes();
        let css = theme_palettes_css(&base, &palettes);

        assert!(
            css.contains(":root:where([data-theme=\"dark\"]){--color-bg:#171512;}"),
            "attribute override must exist for a stored choice; got {css}"
        );
        assert!(
            !css.contains(":root[data-theme"),
            "the bare attribute form is (0,2,0) and would outrank — and permanently \
             pin — the theme a running app installs; got {css}"
        );
        // Order: the attribute block must come AFTER the media block, or
        // it loses to it at equal specificity.
        let media_at = css.find("@media (prefers-color-scheme: dark)").expect("media block");
        let attr_at = css.find(":root:where([data-theme=\"dark\"])").expect("attr block");
        assert!(attr_at > media_at, "attribute override must follow the media block; got {css}");
    }

    /// A palette with no scheme (a brand or high-contrast variant) is
    /// selectable by attribute but must never hijack a media query.
    #[test]
    fn theme_palettes_css_schemeless_palette_is_attribute_only() {
        use runtime_shared::ThemePalette;
        let base = vec![color("color-bg", "#ffffff")];
        let palettes = vec![ThemePalette {
            name: "high-contrast",
            scheme: None,
            tokens: vec![color("color-bg", "#000000")],
        }];
        let css = theme_palettes_css(&base, &palettes);

        assert!(css.contains(":root:where([data-theme=\"high-contrast\"]){--color-bg:#000000;}"));
        assert!(!css.contains("prefers-color-scheme"), "no scheme ⇒ no media block; got {css}");
        assert!(!css.contains("color-scheme:"), "no scheme ⇒ no color-scheme claim; got {css}");
    }

    /// Single-theme apps must be byte-unaffected: no palettes declared ⇒
    /// nothing appended, so their emitted CSS is exactly what it was.
    #[test]
    fn theme_palettes_css_no_palettes_emits_nothing() {
        assert_eq!(theme_palettes_css(&[color("color-bg", "#fff")], &[]), "");
    }

    // A `shadow` on a box element lowers to `box-shadow`; the SAME shadow on
    // the text primitive lowers to `text-shadow` so it hugs the glyphs. Both

    // `object_fit` emits the matching CSS `object-fit` keyword. Cover is the
    // one that fixes the tile "fill + center-crop" pattern; only an explicit
    // value emits (an unset field defers to the `:where(img)` reset default).
    #[test]
    fn rules_to_css_emits_object_fit() {
        use runtime_shared::ObjectFit;
        let cover = StyleRules { object_fit: Some(ObjectFit::Cover), ..Default::default() };
        assert!(rules_to_css(&cover).contains("object-fit: cover"));
        let fill = StyleRules { object_fit: Some(ObjectFit::Fill), ..Default::default() };
        assert!(rules_to_css(&fill).contains("object-fit: fill"));
        // Unset → nothing emitted (the base `:where(img)` reset supplies contain).
        assert!(!rules_to_css(&StyleRules::default()).contains("object-fit"));
    }

    // `object_position` emits CSS `object-position` keywords; unset emits
    // nothing (the browser default is `center`, the framework's too).
    #[test]
    fn rules_to_css_emits_object_position() {
        use runtime_shared::ObjectPosition as P;
        let want = [
            (P::Center, "object-position: center"),
            (P::Top, "object-position: top"),
            (P::Bottom, "object-position: bottom"),
            (P::Left, "object-position: left"),
            (P::Right, "object-position: right"),
            (P::TopLeft, "object-position: left top"),
            (P::TopRight, "object-position: right top"),
            (P::BottomLeft, "object-position: left bottom"),
            (P::BottomRight, "object-position: right bottom"),
        ];
        for (p, css) in want {
            let r = StyleRules { object_position: Some(p), ..Default::default() };
            assert!(rules_to_css(&r).contains(css), "{p:?}: {}", rules_to_css(&r));
        }
        assert!(!rules_to_css(&StyleRules::default()).contains("object-position"));
    }

    // A `display: grid` container with `grid_template_columns` emits a real CSS
    // grid — `display: grid` + `grid-template-columns: 1fr 1fr 1fr` — and is NOT
    // auto-promoted to `display: flex` even though it also sets `gap`. Regression
    // for `Grid` collapsing to a single vertical column on web because the
    // emitter never read `display`/`grid_template_columns` and the flex heuristic
    // forced `display: flex; flex-direction: column`.
    #[test]
    fn rules_to_css_emits_grid_display_and_tracks_not_flex() {
        use runtime_shared::{DisplayKind, Length, TrackSize, Tokenized};
        let css = rules_to_css(&StyleRules {
            display: Some(DisplayKind::Grid),
            grid_template_columns: Some(vec![TrackSize::Fr(1.0); 3]),
            gap: Some(Tokenized::Literal(Length::Px(24.0))),
            ..Default::default()
        });
        assert!(css.contains("display: grid"), "grid display: {css}");
        assert!(
            css.contains("grid-template-columns: 1fr 1fr 1fr"),
            "three 1fr tracks: {css}"
        );
        assert!(css.contains("gap: 24px"), "gap still emitted on grid: {css}");
        // The gap-driven flex heuristic must NOT fire — an explicit display wins.
        assert!(!css.contains("display: flex"), "no flex promotion: {css}");
        assert!(!css.contains("flex-direction"), "no flex-direction: {css}");
    }

    // #3860: `display: none` lowers to CSS `display: none`, and an explicit
    // display wins over the gap-driven flex promotion, so a hidden row that
    // also sets `gap` doesn't come back as `display: flex`.
    #[test]
    fn regression_display_none_lowers_to_css_3860() {
        use runtime_shared::{DisplayKind, Length, Tokenized};
        let css = rules_to_css(&StyleRules {
            display: Some(DisplayKind::None),
            gap: Some(Tokenized::Literal(Length::Px(8.0))),
            ..Default::default()
        });
        assert!(css.contains("display: none"), "{css}");
        assert!(!css.contains("display: flex"), "{css}");
    }

    /// #3866: every viewport unit lowers to its own CSS unit, so the
    /// browser (live or server-rendered) sizes it against the window.
    #[test]
    fn regression_viewport_units_lower_to_css_units_3866() {
        use runtime_shared::{Length, Tokenized};
        let l = |v| Some(Tokenized::Literal(v));
        let css = rules_to_css(&StyleRules {
            min_height: l(Length::Vh(100.0)),
            width: l(Length::Vw(50.0)),
            max_width: l(Length::Vmin(80.0)),
            max_height: l(Length::Vmax(90.0)),
            height: l(Length::Dvh(100.0)),
            min_width: l(Length::Svh(10.0)),
            padding_top: l(Length::Lvh(5.0)),
            font_size: l(Length::Vw(4.0)),
            ..Default::default()
        });
        for want in [
            "min-height: 100vh",
            "width: 50vw",
            "max-width: 80vmin",
            "max-height: 90vmax",
            "height: 100dvh",
            "min-width: 10svh",
            "padding-top: 5lvh",
            "font-size: 4vw",
        ] {
            assert!(css.contains(want), "missing `{want}` in {css}");
        }
    }

    // A stack screen's flow-fill overlay must make the screen root a flex
    // CONTAINER, not merely a flex item. It carries `flex: 1 1 0` so the
    // screen fills the outlet, and its whole point is that a screen taller
    // than the outlet scrolls through its OWN scroll surfaces rather than
    // blowing the column open — which needs those surfaces to be flex
    // items that can shrink against `min-height: 0`.
    //
    // Without an explicit `display`, none of the properties it sets is a
    // flex-CONTAINER property, so the auto-promotion never fires and the
    // screen root lowers to `display: block` on web. A child sized with
    // `flex_grow: 1` is then inert and collapses to content height, and a
    // child scroll surface contributes zero intrinsic height — so a screen
    // built as "pinned header over a growing scroller" renders as the
    // header alone. That is invisible on native, where every view is a
    // flex column by default; it is web-only, and it is why this assert
    // exists rather than a comment.
    #[test]
    fn screen_flow_fill_makes_the_screen_root_a_flex_container() {
        let rules = runtime_shared::primitives::navigator::screen_flow_fill_rules();
        assert!(
            flex_promoted(&rules),
            "the flow-fill overlay must promote to a flex container"
        );
        let css = rules_to_css(&rules);
        assert!(css.contains("display: flex"), "{css}");
        // Direction is NOT set by the overlay: the pin supplies the
        // framework's column default only when the merged set is silent,
        // so a screen whose own root asks for `row` keeps it.
        assert!(
            rules.flex_direction.is_none(),
            "the overlay must not pin a direction over the screen's own"
        );
        assert!(css.contains("flex-direction: column"), "{css}");
    }

    // An explicit `display: flex` still emits flex + the mobile-first
    // `flex-direction: column` default; and grid track lowering covers the
    // non-`Fr` sizing functions.
    #[test]
    fn rules_to_css_display_flex_and_track_forms() {
        use runtime_shared::{DisplayKind, TrackSize};
        let flex = rules_to_css(&StyleRules {
            display: Some(DisplayKind::Flex),
            ..Default::default()
        });
        assert!(flex.contains("display: flex"), "{flex}");
        assert!(flex.contains("flex-direction: column"), "{flex}");

        assert_eq!(track_size_css(&TrackSize::Auto), "auto");
        assert_eq!(track_size_css(&TrackSize::MinContent), "min-content");
        assert_eq!(track_size_css(&TrackSize::MaxContent), "max-content");
        assert_eq!(track_size_css(&TrackSize::Px(120.0)), "120px");
        assert_eq!(
            track_size_css(&TrackSize::Minmax(
                Box::new(TrackSize::MinContent),
                Box::new(TrackSize::Fr(1.0)),
            )),
            "minmax(min-content, 1fr)"
        );
        assert_eq!(track_size_css(&TrackSize::FitContent(240.0)), "fit-content(240px)");
    }

    // The base reset pins `<img>` to `object-fit: contain` at specificity 0
    // (`:where(img)`), so the framework's cross-backend default matches the
    // native letterbox instead of the UA `fill` stretch. A minted author
    // class wins (0,1,0 > 0). Guards the web-stretch regression.
    /// An untinted icon (`fill`/`stroke: currentColor`) and an unstyled
    /// text node inherit CSS `color`; with none declared they rendered in
    /// the browser's black on a dark theme, where the native backends use
    /// the theme's `color-text`. The reset must name exactly the token and
    /// fallback the native backends resolve.
    #[test]
    fn regression_unstyled_content_inherits_the_theme_text_color() {
        assert_eq!(
            DEFAULT_TEXT_COLOR_RESET,
            format!(
                ":where(html) {{ color: var(--{}, {}); }}",
                runtime_shared::THEME_TEXT_COLOR_TOKEN,
                runtime_shared::THEME_TEXT_COLOR_FALLBACK
            )
        );
        assert!(base_reset_css().contains(DEFAULT_TEXT_COLOR_RESET));
    }

    /// LumiTask #2872: SSR pages get the long-word break too (the live web
    /// backend seeds it into its sheet; `label_value_wrap_tests` measures it).
    #[test]
    fn the_long_word_break_is_in_the_ssr_reset() {
        assert!(base_reset_css().contains(TEXT_WRAP_RESET));
    }

    /// Regression: a `<pre>` (every `code_block`) kept the UA `1em` margin
    /// on the web and sat a font-height lower than on native.
    #[test]
    fn regression_base_reset_zeroes_the_pre_margin() {
        assert!(base_reset_css().contains(":where(pre) { margin: 0; }"));
    }

    #[test]
    fn regression_ios_double_tap_zoom_base_reset_sets_touch_action_manipulation() {
        assert!(base_reset_css().contains(":where(*) { touch-action: manipulation; }"));
    }

    #[test]
    fn regression_ios_toolbar_clip_root_fills_dynamic_viewport_with_fallback() {
        // `100%` must come first: a browser without `dvh` drops the second
        // declaration and keeps the first.
        let pct = ROOT_VIEWPORT_RESET.find("height: 100%").expect("100% fallback");
        let dvh = ROOT_VIEWPORT_RESET.find("height: 100dvh").expect("100dvh");
        assert!(pct < dvh);
        assert!(ROOT_VIEWPORT_RESET.starts_with("html, body {"));
    }

    #[test]
    fn base_reset_includes_img_object_fit_contain() {
        let reset = base_reset_css();
        assert!(reset.contains(":where(img)"));
        assert!(reset.contains("object-fit: contain"));
    }

    // `cursor` emits the CSS keyword; `user-select` emits BOTH the prefixed
    // `-webkit-` form (Safari still needs it) and the unprefixed form, sharing
    // one keyword. This is what makes "buttons use a pointer + their label
    // can't be drag-selected" real on web.
    /// One field per shadow property, on every node kind: `shadow` is
    /// always `box-shadow` and `text_shadow` always `text-shadow`, so
    /// shadowed text never needs a distinct class key.
    #[test]
    fn shadow_and_text_shadow_lower_to_their_own_properties() {
        use runtime_shared::{Shadow, StyleRules};
        let css = rules_to_css(&StyleRules {
            shadow: Some(Shadow { x: 1.0, y: 2.0, blur: 3.0, color: runtime_shared::Color("#000000".into()).into() }),
            text_shadow: Some(Shadow { x: 4.0, y: 5.0, blur: 6.0, color: runtime_shared::Color("#111111".into()).into() }),
            ..Default::default()
        });
        assert!(css.contains("box-shadow: 1px 2px 3px #000000"), "got: {css}");
        assert!(css.contains("text-shadow: 4px 5px 6px #111111"), "got: {css}");
    }

    // The gap this closes: a dashed border was unexpressible — every
    // width emitted a hard-coded `border-<side>-style: solid`. The pattern
    // has to reach each side that sets a width, and an unset
    // `border_style` must still emit `solid` byte for byte.
    #[test]
    fn regression_dashed_border_reaches_every_bordered_side() {
        use runtime_shared::{BorderStyle, StyleRules, Tokenized};
        let css = rules_to_css(&StyleRules {
            border_top_width: Some(Tokenized::Literal(1.0)),
            border_left_width: Some(Tokenized::Literal(1.0)),
            border_style: Some(BorderStyle::Dashed),
            ..Default::default()
        });
        assert!(css.contains("border-top-style: dashed"), "got: {css}");
        assert!(css.contains("border-left-style: dashed"), "got: {css}");
        assert!(!css.contains("solid"), "got: {css}");
        assert!(!css.contains("border-right-style"), "unbordered sides stay unset: {css}");
        assert!(!css.contains("border-style:"), "no shorthand when widths carry it: {css}");

        let solid = rules_to_css(&StyleRules {
            border_top_width: Some(Tokenized::Literal(1.0)),
            ..Default::default()
        });
        assert!(solid.contains("border-top-style: solid"), "got: {solid}");
    }

    // A state overlay that only switches the pattern carries no width,
    // so it must still say something the browser applies.
    #[test]
    fn border_style_without_a_width_emits_the_shorthand() {
        use runtime_shared::{BorderStyle, StyleRules};
        let css = rules_to_css(&StyleRules {
            border_style: Some(BorderStyle::Dotted),
            ..Default::default()
        });
        assert!(css.contains("border-style: dotted"), "got: {css}");
        assert!(!rules_to_css(&StyleRules::default()).contains("border-style"));
    }

    #[test]
    fn rules_to_css_truncates_to_max_lines() {
        use runtime_shared::{Overflow, StyleRules};
        let one = rules_to_css(&StyleRules { max_lines: Some(1), overflow: Some(Overflow::Visible), ..Default::default() });
        assert!(one.contains("white-space: nowrap") && one.contains("text-overflow: ellipsis"), "{one}");
        assert!(
            one.rfind("overflow: hidden") > one.rfind("overflow: visible"),
            "the limit's overflow wins over the author's: {one}"
        );
        let three = rules_to_css(&StyleRules { max_lines: Some(3), ..Default::default() });
        assert!(three.contains("-webkit-line-clamp: 3") && three.contains("display: -webkit-box"), "{three}");
        for none in [None, Some(0)] {
            let css = rules_to_css(&StyleRules { max_lines: none, ..Default::default() });
            assert!(!css.contains("ellipsis") && !css.contains("line-clamp"), "{css}");
        }
    }

    #[test]
    fn rules_to_css_emits_cursor_and_user_select() {
        use runtime_shared::{Cursor, StyleRules, UserSelect};
        let css = rules_to_css(&StyleRules {
            cursor: Some(Cursor::Pointer),
            user_select: Some(UserSelect::None),
            ..Default::default()
        });
        assert!(css.contains("cursor: pointer"), "got: {css}");
        assert!(css.contains("-webkit-user-select: none"), "got: {css}");
        assert!(css.contains("user-select: none"), "got: {css}");
    }

    // Regression (ToastHost click-through): a click-through overlay lowers to
    // `pointer-events: none` on its portal root, and its interactive children
    // opt back in with `Auto`. Both must emit the exact CSS keyword or the
    // empty toast strip keeps swallowing clicks (none) / the cards stay dead
    // (auto). An unset value emits nothing (framework imposes no default).
    #[test]
    fn rules_to_css_emits_pointer_events() {
        use runtime_shared::{PointerEvents, StyleRules};
        let none = rules_to_css(&StyleRules {
            pointer_events: Some(PointerEvents::None),
            ..Default::default()
        });
        assert!(none.contains("pointer-events: none"), "got: {none}");

        let auto = rules_to_css(&StyleRules {
            pointer_events: Some(PointerEvents::Auto),
            ..Default::default()
        });
        assert!(auto.contains("pointer-events: auto"), "got: {auto}");

        let unset = rules_to_css(&StyleRules::default());
        assert!(!unset.contains("pointer-events"), "got: {unset}");
    }

    // Hit slop (T-10): the five fields go out as custom properties the web
    // backend reads when a press begins. Tokens keep their `var()`, a
    // percentage goes out as written (`@property` turns it into 0px in the
    // browser), and an unset field writes nothing, so every existing class
    // body is byte for byte what it was.
    #[test]
    fn rules_to_css_emits_hit_slop_custom_properties() {
        use runtime_shared::{Length, StyleRules, Tokenized};
        let css = rules_to_css(&StyleRules {
            hit_slop_top: Some(Tokenized::Literal(Length::Px(8.0))),
            hit_slop_right: Some(Tokenized::Token { name: "space-sm", fallback: Length::Px(4.0) }),
            hit_slop_bottom: Some(Tokenized::Literal(Length::Percent(50.0))),
            hit_slop_left: Some(Tokenized::Literal(Length::Auto)),
            min_hit_size: Some(Tokenized::Literal(Length::Px(44.0))),
            ..Default::default()
        });
        assert_eq!(
            css,
            "--iy-hit-t: 8px; --iy-hit-r: var(--space-sm, 4px); --iy-hit-b: 50%; --iy-hit-l: auto; --iy-hit-min: 44px"
        );
        assert_eq!(HIT_SLOP_PROPERTIES, ["--iy-hit-t", "--iy-hit-r", "--iy-hit-b", "--iy-hit-l", "--iy-hit-min"]);

        let unset = rules_to_css(&StyleRules::default());
        assert!(!unset.contains("--iy-hit"), "got: {unset}");
    }

    /// Each custom property is registered as a non-inheriting `<length>`
    /// starting at 0px, one rule apiece (the web backend inserts them one by
    /// one). They stay out of the SSR reset, whose bytes every existing
    /// page's frozen golden pins.
    #[test]
    fn the_hit_slop_properties_are_registered_as_lengths_that_start_at_zero() {
        for (name, rule) in HIT_SLOP_PROPERTIES.iter().zip(HIT_SLOP_PROPERTY_RULES) {
            assert_eq!(
                rule,
                format!("@property {name} {{ syntax: \"<length>\"; inherits: false; initial-value: 0px; }}")
            );
            assert!(!base_reset_css().contains("@property"), "SSR's reset is unchanged");
        }
    }

    /// An email has no press and no `<head>` to register the properties in:
    /// none of the five reaches its inline style.
    #[test]
    fn rules_to_css_resolved_leaves_out_hit_slop() {
        use runtime_shared::{Length, StyleRules, Tokenized};
        let css = rules_to_css_resolved(
            &StyleRules {
                hit_slop_top: Some(Tokenized::Literal(Length::Px(8.0))),
                hit_slop_right: Some(Tokenized::Literal(Length::Px(8.0))),
                hit_slop_bottom: Some(Tokenized::Literal(Length::Px(8.0))),
                hit_slop_left: Some(Tokenized::Literal(Length::Px(8.0))),
                min_hit_size: Some(Tokenized::Literal(Length::Px(44.0))),
                opacity: Some(Tokenized::Literal(0.5)),
                ..Default::default()
            },
            &[],
        );
        assert_eq!(css, "opacity: 0.5");
    }

    // Regression (frozen table cells painted under later positioned
    // cells, idea-ui 3.2.0): a sticky box at `z-index: auto` ties with any
    // later positioned sibling and loses on DOM order, so a `Relative`
    // header cell drew over the pinned one while scrolling sideways. The
    // lowering must raise sticky to z 1 — the native sticky raise — and
    // leave every other position at `auto` so ordinary stacking is
    // untouched.
    #[test]
    fn regression_sticky_lowers_with_raise_above_positioned_siblings() {
        use runtime_shared::{Length, Position, StyleRules, Tokenized};
        let pinned = rules_to_css(&StyleRules {
            position: Some(Position::Sticky),
            left: Some(Tokenized::Literal(Length::Px(0.0))),
            ..Default::default()
        });
        assert!(pinned.contains("position: sticky"), "got: {pinned}");
        assert!(pinned.contains("z-index: 1"), "got: {pinned}");
        // The delta path (state/variant overlays) lowers through the same
        // table — a `pinned: left` arm is exactly such an overlay.
        let delta = rules_to_css_delta(&StyleRules {
            position: Some(Position::Sticky),
            ..Default::default()
        });
        assert!(delta.contains("z-index: 1"), "got: {delta}");

        for pos in [Position::Relative, Position::Absolute] {
            let css = rules_to_css(&StyleRules { position: Some(pos), ..Default::default() });
            assert!(!css.contains("z-index"), "{pos:?} must not be raised; got: {css}");
        }
        assert!(!rules_to_css(&StyleRules::default()).contains("z-index"));
    }

    #[test]
    fn z_index_lowers_to_css_z_index() {
        use runtime_shared::{Position, StyleRules};
        let css = rules_to_css(&StyleRules { z_index: Some(3), ..Default::default() });
        assert!(css.contains("z-index: 3"), "got: {css}");
        assert!(!css.contains("position"), "z_index must not force a position; got: {css}");
        // An explicit 0 still emits: it is what makes the node contain its
        // subtree (a stacking context), same as a native view.
        let zero = rules_to_css(&StyleRules { z_index: Some(0), ..Default::default() });
        assert!(zero.contains("z-index: 0"), "got: {zero}");
        // Negative clamps to 0 — CSS would otherwise paint it behind its
        // parent's background, which no native backend can.
        let neg = rules_to_css(&StyleRules { z_index: Some(-2), ..Default::default() });
        assert!(neg.contains("z-index: 0") && !neg.contains("-2"), "got: {neg}");
        // An explicit z_index beats the sticky raise.
        let sticky = rules_to_css(&StyleRules {
            z_index: Some(4),
            position: Some(Position::Sticky),
            ..Default::default()
        });
        assert!(sticky.contains("z-index: 4") && !sticky.contains("z-index: 1"), "got: {sticky}");
        // Overlays (state/variant arms) lower through the same table.
        let delta = rules_to_css_delta(&StyleRules { z_index: Some(2), ..Default::default() });
        assert!(delta.contains("z-index: 2"), "got: {delta}");
    }

    // The hyphenated CSS keywords must match the spec spelling (snake_case
    // enum → kebab-case CSS), or the browser silently ignores the declaration.
    #[test]
    fn cursor_css_uses_spec_keywords() {
        use runtime_shared::Cursor;
        assert_eq!(cursor_css(Cursor::NotAllowed), "not-allowed");
        assert_eq!(cursor_css(Cursor::ColResize), "col-resize");
        assert_eq!(cursor_css(Cursor::Grabbing), "grabbing");
    }

    // An unset cursor/user_select emits nothing — the framework imposes no
    // default, so a bare styled node carries no cursor/selection declaration.
    #[test]
    fn rules_to_css_omits_unset_interaction_props() {
        use runtime_shared::StyleRules;
        let css = rules_to_css(&StyleRules::default());
        assert!(!css.contains("cursor"), "got: {css}");
        assert!(!css.contains("user-select"), "got: {css}");
    }

    // Regression: a framework `<textarea>` rendered in the browser's UA
    // monospace face because nothing reset the form-control font. The base
    // reset (seeded on web at index 2, emitted by SSR in <head>) must carry
    // a specificity-0 `font-family: inherit` for input/textarea so they pick
    // up the host's sans body font instead. A tighter test isn't reachable
    // here — the monospace default lives in the browser UA stylesheet, which
    // no Rust-level test can exercise — so we assert the reset string the
    // backends actually inject.
    #[test]
    fn regression_textarea_does_not_default_to_monospace_font() {
        assert_eq!(
            FORM_FONT_RESET,
            ":where(input, textarea) { font-family: inherit; outline: none; }"
        );
        let reset = base_reset_css();
        assert!(
            reset.contains(FORM_FONT_RESET),
            "base reset must include the form-control font reset so textareas \
             inherit the body font rather than the UA monospace default; got: {reset}"
        );
    }

    #[test]
    fn breakpoint_media_query_uses_installed_thresholds() {
        use runtime_shared::Breakpoint;
        // Xs is the mobile-first base — no media query.
        assert_eq!(breakpoint_media_query(Breakpoint::Xs), None);
        // The default tailwind-scale thresholds, rendered without a
        // redundant `.0` so the px value reads cleanly.
        assert_eq!(
            breakpoint_media_query(Breakpoint::Sm).as_deref(),
            Some("@media (min-width: 640px)")
        );
        assert_eq!(
            breakpoint_media_query(Breakpoint::Md).as_deref(),
            Some("@media (min-width: 768px)")
        );
        assert_eq!(
            breakpoint_media_query(Breakpoint::Lg).as_deref(),
            Some("@media (min-width: 1024px)")
        );
        assert_eq!(
            breakpoint_media_query(Breakpoint::Xl).as_deref(),
            Some("@media (min-width: 1280px)")
        );
    }

    /// REGRESSION: SSR and web must mint the IDENTICAL class for a
    /// stateful/responsive style. The bug was two independent key
    /// builders — web used `;<tag>:` for state overlays, SSR used
    /// `|<bits>:` — so the same hover button got different `ui-<hash>`
    /// classes server vs client and hydration couldn't reuse the
    /// server's styling. Both backends now route through
    /// `variant_class_key`; this pins its canonical shape so neither can
    /// drift back.
    #[test]
    fn variant_class_key_is_canonical_and_deterministic() {
        use runtime_shared::{Breakpoint, StateBits, StyleRules};
        use std::rc::Rc;

        let base_key = "fg=T:color-text;fs=L:1234";
        let overlay = Rc::new(StyleRules::default());

        // State overlays use the shared `;<tag>:` form — NOT SSR's old
        // `|<bits>:` form. `;h:` for HOVERED specifically.
        let with_hover =
            variant_class_key(base_key, &[(StateBits::HOVERED, overlay.clone())], &[], &[]);
        assert!(
            with_hover.starts_with(base_key),
            "key must begin with the base content key, got {with_hover}"
        );
        assert!(
            with_hover.contains(";h:"),
            "HOVERED overlay must use the canonical `;h:` tag, got {with_hover}"
        );
        assert!(
            !with_hover.contains('|'),
            "must NOT use the old SSR `|<bits>:` form (the divergence bug), got {with_hover}"
        );

        // Deterministic: same inputs → same key (so the hash matches
        // across the SSR render and the web rebuild).
        let again =
            variant_class_key(base_key, &[(StateBits::HOVERED, overlay.clone())], &[], &[]);
        assert_eq!(with_hover, again);

        // Distinct state bits → distinct keys (so a base shared across
        // hover vs focus styling still gets distinct classes).
        let with_focus =
            variant_class_key(base_key, &[(StateBits::FOCUSED, overlay.clone())], &[], &[]);
        assert_ne!(with_hover, with_focus);

        // Breakpoint overlays append the `;@<axis>:` form.
        let with_bp = variant_class_key(base_key, &[], &[(Breakpoint::Md, overlay.clone())], &[]);
        assert!(
            with_bp.contains(";@"),
            "breakpoint overlay must use the `;@<axis>:` form, got {with_bp}"
        );
    }

    #[test]
    fn breakpoint_media_rule_wraps_class_in_media_query() {
        use runtime_shared::Breakpoint;
        // The overlay body is whatever `rules_to_css` produced; here we
        // pass a fixed body to pin the exact wrapping the web backend
        // inserts (and SSR emits) — single source of truth.
        let rule = breakpoint_media_rule("ui-abc123", Breakpoint::Md, "width: 500px")
            .expect("md is an overlay bucket");
        assert_eq!(rule, "@media (min-width: 768px) { .ui-abc123 { width: 500px } }");
        // Xs has no media query → no rule.
        assert_eq!(breakpoint_media_rule("ui-abc123", Breakpoint::Xs, "width: 100px"), None);
    }

    /// Minimal CSS cascade oracle for the rule strings this crate emits
    /// (`class_rule` / `breakpoint_media_rule` / `container_query_rule`):
    /// the winning value of `prop` for an element wearing the class at the
    /// given viewport / container width with the given pseudo-classes
    /// active. Winner = highest specificity, then latest in sheet order —
    /// the two cascade inputs that decide between same-origin author
    /// rules. Specificity is one class plus one per pseudo-class /
    /// attribute selector (a `:not(x)` counts as its argument `x`), which
    /// covers every selector the group emits.
    ///
    /// `dom` is the element's live DOM state: `HOVERED`/`FOCUSED`/`PRESSED`
    /// stand for the browser's `:hover`/`:focus`/`:active` matching, and
    /// `DISABLED` for the `disabled` attribute `set_disabled` writes. These
    /// are deliberately the RAW bits — the browser keeps matching `:hover`
    /// on a disabled element, so any suppression has to come from the
    /// emitted selectors themselves.
    fn cascade_value(
        group: &[String],
        prop: &str,
        viewport_w: f32,
        container_w: f32,
        dom: runtime_shared::StateBits,
    ) -> Option<String> {
        let mut best: Option<(u8, String)> = None;
        for rule in group {
            let (inner, applies) = if let Some(rest) = rule.strip_prefix("@media (min-width: ") {
                let (n, rest) = rest.split_once("px) { ").expect("media prelude");
                (rest.strip_suffix(" }").expect("media close"), viewport_w >= n.parse::<f32>().unwrap())
            } else if let Some(rest) = rule.strip_prefix("@container (min-width: ") {
                let (n, rest) = rest.split_once("px) { ").expect("container prelude");
                (rest.strip_suffix(" }").expect("container close"), container_w >= n.parse::<f32>().unwrap())
            } else {
                (rule.as_str(), true)
            };
            if !applies {
                continue;
            }
            let (selector, body) = inner.split_once(" { ").expect("selector");
            let body = body.strip_suffix(" }").expect("rule close");
            let pseudo = selector
                .find(|c| c == ':' || c == '[')
                .map(|i| &selector[i..])
                .unwrap_or("");
            if !suffix_matches(pseudo, dom) {
                continue;
            }
            // `:is(a, b)` weighs as its most specific argument (one simple
            // selector here), so the whole group counts once.
            let pseudo_weighed = pseudo.replace(":is(:active,[data-iy-pressed])", ":active");
            let simple = pseudo_weighed.matches(':').count() + pseudo_weighed.matches('[').count();
            let specificity = 1 + (simple - pseudo_weighed.matches(":not(").count()) as u8;
            if let Some(v) = body_value(body, prop) {
                if best.as_ref().map_or(true, |(s, _)| specificity >= *s) {
                    best = Some((specificity, v));
                }
            }
        }
        best.map(|(_, v)| v)
    }

    /// Whether a class's state suffix (`:hover:not([disabled])`,
    /// `[disabled]`, …) matches an element in DOM state `dom`.
    fn suffix_matches(mut suffix: &str, dom: runtime_shared::StateBits) -> bool {
        use runtime_shared::StateBits;
        let mut ok = true;
        while !suffix.is_empty() {
            // `:focus-visible` before `:focus`: the shorter token is a
            // prefix of the longer and would match first.
            let tokens: [(&str, bool); 7] = [
                (":is(:active,[data-iy-pressed])", dom.contains(StateBits::PRESSED)),
                (":not([disabled])", !dom.contains(StateBits::DISABLED)),
                ("[disabled]", dom.contains(StateBits::DISABLED)),
                (":hover", dom.contains(StateBits::HOVERED)),
                (":focus-visible", dom.contains(StateBits::FOCUSED)),
                (":focus", dom.contains(StateBits::FOCUSED)),
                (":active", dom.contains(StateBits::PRESSED)),
            ];
            let (rest, m) = tokens
                .iter()
                .find_map(|(t, m)| suffix.strip_prefix(t).map(|r| (r, *m)))
                .unwrap_or_else(|| panic!("oracle cannot parse selector suffix {suffix:?}"));
            ok &= m;
            suffix = rest;
        }
        ok
    }

    /// The value of `prop` in one `rules_to_css` body.
    fn body_value(body: &str, prop: &str) -> Option<String> {
        body.split(';')
            .filter_map(|d| d.split_once(':'))
            .find(|(p, _)| p.trim() == prop)
            .map(|(_, v)| v.trim().to_string())
    }

    /// The live engine's rule group must cascade to exactly what
    /// `StyleSheet::resolve` gives a native backend with the same layers
    /// active — the layering contract (base < breakpoints < containers <
    /// author axes < states) for every variant × state × viewport ×
    /// container combination.
    ///
    /// Regression (CrewForge want_c5b3c05a): with `base { min_height: 44 }`,
    /// `breakpoint sm { min_height: 0 }`, a `selected` variant and a
    /// `state hovered`, a hovered chip at 1440px snapped back to 44px. Every
    /// overlay was a FULL resolution, so `.cls:hover` (specificity (0,2,0))
    /// re-declared the base `min-height` over the (0,1,0) `@media` rule, and
    /// an `md` rule re-declared it over `sm`'s. The overlays here are layer
    /// shares, as `runtime-vocabulary` builds them.
    #[test]
    fn regression_state_overlay_erases_breakpoint_arm() {
        use runtime_shared::{
            resolve_style, Breakpoint, StateBits, StyleApplication, StyleSheet, Tokenized,
        };
        use std::rc::Rc;

        let len = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
        let color = |c: &str| Some(Tokenized::Literal(Color(c.into())));
        let cq_px = 400.0_f32;
        let cq_axis = runtime_shared::container_axis_name(cq_px);
        let sheet = Rc::new(
            StyleSheet::new(move |_| StyleRules {
                min_height: len(44.0),
                padding_top: len(4.0),
                padding_bottom: len(4.0),
                background: color("#111111"),
                ..Default::default()
            })
            .variant("selected", "on", move |_| StyleRules {
                background: color("#222222"),
                padding_bottom: len(20.0),
                ..Default::default()
            })
            .variant("__state_hovered", "on", move |_| StyleRules {
                background: color("#333333"),
                ..Default::default()
            })
            .variant("__bp_sm", "on", move |_| StyleRules {
                min_height: len(0.0),
                ..Default::default()
            })
            .variant("__bp_md", "on", move |_| StyleRules {
                padding_top: len(8.0),
                padding_bottom: len(8.0),
                ..Default::default()
            })
            .variant(cq_axis.clone(), "on", move |_| StyleRules {
                padding_top: len(12.0),
                ..Default::default()
            }),
        );
        let threshold = |bp| runtime_shared::breakpoints().min_width(bp).expect("threshold");
        let (sm_px, md_px) = (threshold(Breakpoint::Sm), threshold(Breakpoint::Md));

        for selected in [false, true] {
            let mut app = StyleApplication::new(sheet.clone());
            if selected {
                app = app.with("selected", "on");
            }
            let share = |axis: &str| {
                Rc::new(
                    resolve_style(&app.clone().with(axis.to_string(), "on"))
                        .restrict_to(&app.sheet.layer_mask(&app.variants, axis)),
                )
            };
            let group = class_rule_group(
                "ui-chip",
                &resolve_style(&app),
                &[(StateBits::HOVERED, share("__state_hovered"))],
                &[(Breakpoint::Sm, share("__bp_sm")), (Breakpoint::Md, share("__bp_md"))],
                &[(cq_px, share(&cq_axis))],
            );

            for hovered in [false, true] {
                for width in [320.0_f32, 700.0, 1440.0] {
                    for container_w in [0.0_f32, 1000.0] {
                        // Native: every active layer on, resolved once.
                        let mut on = app.clone();
                        if hovered {
                            on = on.with("__state_hovered", "on");
                        }
                        if width >= sm_px {
                            on = on.with("__bp_sm", "on");
                        }
                        if width >= md_px {
                            on = on.with("__bp_md", "on");
                        }
                        if container_w >= cq_px {
                            on = on.with(cq_axis.clone(), "on");
                        }
                        let native_css = rules_to_css(&resolve_style(&on));
                        let dom = if hovered { StateBits::HOVERED } else { StateBits::NONE };
                        for prop in ["min-height", "background", "padding-top", "padding-bottom"] {
                            assert_eq!(
                                cascade_value(&group, prop, width, container_w, dom),
                                body_value(&native_css, prop),
                                "{prop} diverges from native resolution \
                                 (selected={selected}, hovered={hovered}, width={width}, \
                                 container={container_w}); group: {group:#?}"
                            );
                        }
                    }
                }
            }
        }
    }

    /// Bug: a hovered DISABLED control kept its hover styling (idea-ui
    /// `Select(disabled = true)` showed its hover border). Two defects on
    /// the CSS path: `.cls:hover` keeps matching a `[disabled]` element, and
    /// the state rules stacked in sheet DECLARATION order — so the same
    /// sheet layered differently here than in `StyleSheet::resolve`.
    ///
    /// The live engine's state rules must cascade to exactly what the
    /// native resolver gives for EVERY combination of the four DOM states,
    /// with the sheet declaring its states out of precedence order (and a
    /// `disabled` block that, like SelectTrigger's, never touches the
    /// property hover sets). The overlays are built the way
    /// `runtime-vocabulary`'s `resolve_state_overlays` builds them: one
    /// layer share per `state_axes()` entry, in that slice's order.
    #[test]
    fn regression_disabled_state_overrides_hovered_in_css() {
        use runtime_shared::{resolve_style, StateBits, StyleApplication, StyleSheet, Tokenized};
        use std::rc::Rc;

        let color = |c: &str| Some(Tokenized::Literal(Color(c.into())));
        let sheet = Rc::new(
            StyleSheet::new(move |_| StyleRules {
                border_left_color: color("#000001"),
                background: color("#000002"),
                opacity: Some(Tokenized::Literal(1.0)),
                ..Default::default()
            })
            // Declared disabled-first / pressed-before-focused on purpose.
            .variant("__state_disabled", "on", move |_| StyleRules {
                opacity: Some(Tokenized::Literal(0.5)),
                ..Default::default()
            })
            .variant("__state_pressed", "on", move |_| StyleRules {
                border_left_color: color("#0000aa"),
                background: color("#0000a2"),
                ..Default::default()
            })
            .variant("__state_hovered", "on", move |_| StyleRules {
                border_left_color: color("#0000bb"),
                background: color("#0000b2"),
                opacity: Some(Tokenized::Literal(0.9)),
                ..Default::default()
            })
            .variant("__state_focused", "on", move |_| StyleRules {
                border_left_color: color("#0000cc"),
                ..Default::default()
            }),
        );
        let app = StyleApplication::new(sheet.clone());
        let overlays: Vec<(StateBits, Rc<StyleRules>)> = sheet
            .state_axes()
            .iter()
            .map(|(bit, axis)| {
                let share = resolve_style(&app.clone().with(axis.to_string(), "on"))
                    .restrict_to(&sheet.layer_mask(&app.variants, axis));
                (*bit, Rc::new(share))
            })
            .collect();
        let group = class_rule_group("ui-s", &resolve_style(&app), &overlays, &[], &[]);

        for mask in 0u8..16 {
            let dom = StateBits(mask);
            let mut on = app.clone();
            for axis in dom.active_axes() {
                on = on.with(axis, "on");
            }
            let native_css = rules_to_css(&resolve_style(&on));
            for prop in ["border-left-color", "background", "opacity"] {
                assert_eq!(
                    cascade_value(&group, prop, 1024.0, 0.0, dom),
                    body_value(&native_css, prop),
                    "{prop} diverges from native resolution for {dom:?}; group: {group:#?}"
                );
            }
        }

        // And the native side says what the bug report wants: hovered +
        // disabled shows the disabled dim and NO hover paint.
        let hovered_disabled = rules_to_css(&resolve_style(
            &app.clone().with("__state_hovered", "on").with("__state_disabled", "on"),
        ));
        assert_eq!(body_value(&hovered_disabled, "opacity").as_deref(), Some("0.5"));
        assert_eq!(body_value(&hovered_disabled, "border-left-color").as_deref(), Some("#000001"));
    }

    /// A layer that flex-promotes gets the column default from a `:where()`
    /// companion inside its own condition, never from its own rule (where it
    /// would stomp an explicit `row` from another layer).
    #[test]
    fn flex_promoting_layer_pins_column_through_a_where_companion() {
        use runtime_shared::{Breakpoint, StateBits, Tokenized};
        use std::rc::Rc;
        let gap = Rc::new(StyleRules { gap: Some(Tokenized::Literal(Length::Px(4.0))), ..Default::default() });
        let group = class_rule_group(
            "ui-x",
            &StyleRules::default(),
            &[(StateBits::HOVERED, gap.clone())],
            &[(Breakpoint::Md, gap.clone())],
            &[],
        );
        let md = breakpoint_media_query(Breakpoint::Md).unwrap();
        assert!(
            group.contains(&format!("{md} {{ :where(.ui-x) {{ display: flex; flex-direction: column }} }}")),
            "{group:#?}"
        );
        assert!(
            group.contains(&":where(.ui-x:hover:not([disabled])) { display: flex; flex-direction: column }".to_string()),
            "{group:#?}"
        );
        assert!(group.iter().filter(|r| !r.contains(":where(")).all(|r| !r.contains("flex-direction")), "{group:#?}");
    }

    /// #3860, web half: a node hidden by a lower layer stays hidden when a
    /// higher layer sets only a flex-container property. The higher layer's
    /// inferred `display: flex` sat in its own (0,1,0) rule, later in source
    /// order, and showed a node native keeps hidden (native merges the
    /// layers, and the explicit `display: none` wins). It now rides the
    /// layer's `:where()` companion, which every explicit display beats.
    #[test]
    fn regression_higher_layer_gap_reshows_hidden_node_3860() {
        use runtime_shared::{Breakpoint, DisplayKind, Tokenized};
        use std::rc::Rc;
        let hide = Rc::new(StyleRules { display: Some(DisplayKind::None), ..Default::default() });
        let gap = Rc::new(StyleRules { gap: Some(Tokenized::Literal(Length::Px(8.0))), ..Default::default() });
        let group = class_rule_group("ui-h", &StyleRules::default(), &[], &[(Breakpoint::Sm, hide), (Breakpoint::Md, gap)], &[]);
        let md = breakpoint_media_query(Breakpoint::Md).unwrap();
        let md_rule = group
            .iter()
            .find(|r| r.starts_with(&format!("{md} {{ .ui-h ")))
            .unwrap_or_else(|| panic!("no md rule in {group:#?}"));
        assert!(!md_rule.contains("display"), "the gap layer's own rule must not set display: {md_rule}");
        assert!(md_rule.contains("gap: 8px"), "{md_rule}");
        // The promotion is still there, at zero specificity.
        assert!(group.iter().any(|r| r.contains(":where(.ui-h) { display: flex")), "{group:#?}");
        // And an explicit display in a layer still emits in its own rule.
        let sm = breakpoint_media_query(Breakpoint::Sm).unwrap();
        assert!(group.contains(&format!("{sm} {{ .ui-h {{ display: none }} }}")), "{group:#?}");
    }

    /// A document-relative `assets/x.png` resolved against the page URL, so
    /// on a nested route (`/settings/profile`) the browser fetched
    /// `/settings/assets/x.png` — a 404. Bundled assets are root-absolute.
    #[test]
    fn regression_bundled_asset_url_is_root_absolute() {
        use runtime_shared::assets::{AssetSource, AssetTag};
        let url = asset_url(AssetTag::Image, &AssetSource::Bundled { path: "images/logo.png" });
        assert_eq!(url.as_deref(), Some("/assets/images/logo.png"));
        let url = asset_url(
            AssetTag::Image,
            &AssetSource::BundledEmbedded { path: "a.svg", bytes: b"", extension: "svg" },
        );
        assert_eq!(url.as_deref(), Some("/assets/a.svg"));
    }

    #[test]
    fn data_uri_is_standard_base64_with_padding() {
        assert_eq!(data_uri("image/png", b""), "data:image/png;base64,");
        assert_eq!(data_uri("text/plain", b"f"), "data:text/plain;base64,Zg==");
        assert_eq!(data_uri("text/plain", b"fo"), "data:text/plain;base64,Zm8=");
        assert_eq!(data_uri("text/plain", b"foo"), "data:text/plain;base64,Zm9v");
        assert_eq!(data_uri("text/plain", b"foobar"), "data:text/plain;base64,Zm9vYmFy");
        // Round-trips through the image-src parser every backend decodes with.
        let bytes: Vec<u8> = (0..=255).collect();
        let parsed = runtime_shared::image_src::parse_data_uri(&data_uri("image/png", &bytes)).unwrap();
        assert_eq!(parsed.mime, "image/png");
        assert_eq!(parsed.bytes, bytes);
    }

    #[test]
    fn asset_mime_and_extension() {
        assert_eq!(path_extension("images/logo.PNG"), "PNG");
        assert_eq!(asset_mime(path_extension("images/logo.PNG")), "image/png");
        assert_eq!(path_extension("a.b/noext"), "");
        assert_eq!(path_extension(".hidden"), "");
        assert_eq!(asset_mime("svg"), "image/svg+xml");
        assert_eq!(asset_mime("bin"), "application/octet-stream");
    }

    #[test]
    fn asset_url_routes_by_kind() {
        use runtime_shared::assets::{AssetSource, AssetTag};
        // Fonts link root-absolute; other bundled assets under the route.
        assert_eq!(
            asset_url(AssetTag::Font, &AssetSource::Bundled { path: "fonts/Inter-Regular.ttf" }),
            Some("/fonts/Inter-Regular.ttf".into())
        );
        assert_eq!(
            asset_url(AssetTag::Image, &AssetSource::Bundled { path: "images/logo.png" }),
            Some("/assets/images/logo.png".into())
        );
        assert_eq!(
            asset_url(AssetTag::Image, &AssetSource::Remote { url: "https://cdn/x.png" }),
            Some("https://cdn/x.png".into())
        );
        // Embedded has no served URL on a headless server.
        assert_eq!(
            asset_url(AssetTag::Font, &AssetSource::Embedded { bytes: &[], extension: "ttf" }),
            None
        );
    }

    #[test]
    fn font_face_css_links_served_url() {
        use runtime_shared::assets::{AssetId, AssetSource, TypefaceFace};
        use runtime_shared::{FontStyle, FontWeight};
        let face = TypefaceFace {
            weight: FontWeight::Bold,
            style: FontStyle::Normal,
            asset: AssetId(1),
            source: AssetSource::Bundled { path: "fonts/Inter-Bold.ttf" },
        };
        assert_eq!(
            font_face_css("Inter", &face, "/fonts/Inter-Bold.ttf"),
            "@font-face{font-family:\"Inter\";font-style:normal;font-weight:700;\
             font-display:swap;src:url(\"/fonts/Inter-Bold.ttf\") format(\"truetype\");}"
        );
    }

    /// LumiTask (#37): a typeface's `font-family` named only its family,
    /// and its `@font-face` left `font-display` at the browser's `auto`.
    /// Until a weight's file arrived its text was invisible, then set in
    /// the browser default — a serif — so tabs showed in Times beside
    /// breadcrumbs already in Inter. The family carries its declared
    /// fallback as a generic stack, and the face swaps in over it.
    #[test]
    fn regression_typeface_falls_back_to_its_generic_family_not_the_browser_serif() {
        use runtime_shared::assets::{SystemFallback, Typeface};
        use runtime_shared::FontFamily;
        let family = |fallback| {
            font_family_css_value(&FontFamily::Typeface(Typeface {
                id: runtime_shared::assets::TypefaceId(1),
                family_name: "Inter",
                faces: &[],
                fallback,
            }))
        };
        assert_eq!(family(SystemFallback::SansSerif), "\"Inter\", system-ui, sans-serif");
        assert_eq!(family(SystemFallback::None), "\"Inter\", system-ui, sans-serif");
        assert_eq!(family(SystemFallback::Serif), "\"Inter\", serif");
        assert_eq!(family(SystemFallback::Monospace), "\"Inter\", ui-monospace, monospace");
        // A system family is the author's own stack, untouched.
        assert_eq!(font_family_css_value(&FontFamily::System("Georgia".into())), "Georgia");
    }

    /// `FontFamily::Monospace` emits a stack that ends in the generic and
    /// isn't `monospace` alone (the fixed-pitch size quirk).
    #[test]
    fn monospace_family_emits_a_stack_ending_in_the_generic() {
        let css = font_family_css_value(&runtime_shared::FontFamily::Monospace);
        assert!(css.ends_with(", monospace"), "{css}");
        assert_eq!(
            runtime_shared::font_stack::first_generic(&css),
            Some(runtime_shared::font_stack::StackEntry::Monospace)
        );
    }

    // `rules_to_css` (web/SSR) emits `var(--name, fallback)` for a token,
    // relying on a `:root` block + CSS-variable support the client may not
    // have. `rules_to_css_resolved` must instead bake the INSTALLED token
    // value in as a literal — no `var(…)` anywhere — for email.
    #[test]
    fn text_lengths_lower_at_the_os_text_size() {
        use runtime_shared::text_scale::FontScale;
        use runtime_shared::Tokenized;
        let body = StyleRules {
            font_size: Some(Tokenized::Literal(Length::Px(15.0))),
            line_height: Some(Tokenized::Literal(22.0)),
            letter_spacing: Some(Tokenized::Literal(0.5)),
            ..Default::default()
        };
        assert_eq!(
            rules_to_css(&body),
            "font-size: calc(15px * var(--iy-ts, 1)); line-height: calc(22px * var(--iy-ts, 1)); \
             letter-spacing: calc(0.5px * var(--iy-ts, 1))"
        );
        // A token size scales too: the reason this is a variable, not rem.
        let token = StyleRules { font_size: Some(Tokenized::token("font-size-body", Length::Px(15.0))), ..Default::default() };
        assert_eq!(rules_to_css(&token), "font-size: calc(var(--font-size-body, 15px) * var(--iy-ts, 1))");
        // A % size is relative to the parent's, which already scaled.
        let pct = StyleRules { font_size: Some(Tokenized::Literal(Length::Percent(120.0))), ..Default::default() };
        assert_eq!(rules_to_css(&pct), "font-size: 120%");
        // A node's cap sets its own factor, read by its text and its runs.
        let capped = StyleRules { font_scale: Some(FontScale::Max(1.3)), ..Default::default() };
        assert_eq!(rules_to_css(&capped), "--iy-ts: min(var(--iy-ts-root, 1), 1.3)");
        let fixed = StyleRules { font_scale: Some(FontScale::Fixed), ..Default::default() };
        assert_eq!(rules_to_css(&fixed), "--iy-ts: 1");
        // Email: no variable to read, so the designed px.
        let mail = StyleRules { font_scale: Some(FontScale::Max(1.3)), ..body.clone() };
        assert_eq!(
            rules_to_css_resolved(&mail, &[]),
            "font-size: 15px; line-height: 22px; letter-spacing: 0.5px"
        );
        // A styled run's own size scales like its node's.
        let run = runtime_shared::TextRunStyle { font_size: Some(Tokenized::Literal(Length::Px(20.0))), ..Default::default() };
        assert_eq!(text_run_style_css(&run), "font-size: calc(20px * var(--iy-ts, 1))");
    }

    #[test]
    fn rules_to_css_resolved_bakes_installed_token_values() {
        use runtime_shared::Tokenized;
        let rules = StyleRules {
            background: Some(Tokenized::token("color-surface", Color("#ffffff".into()))),
            padding_top: Some(Tokenized::token("spacing-md", Length::Px(8.0))),
            ..Default::default()
        };
        let tokens = vec![
            TokenEntry { name: "color-surface", value: TokenValue::Color(Color("#101828".into())) },
            TokenEntry { name: "spacing-md", value: TokenValue::Length(Length::Px(16.0)) },
        ];

        // Baseline: the shared path emits var() (unusable in email).
        assert!(rules_to_css(&rules).contains("var(--color-surface"));

        // Resolved: the installed theme value is baked in; no var() at all.
        let out = rules_to_css_resolved(&rules, &tokens);
        assert!(out.contains("background: #101828"), "got: {out}");
        assert!(out.contains("padding-top: 16px"), "got: {out}");
        assert!(!out.contains("var("), "email CSS must carry no var(); got: {out}");
    }

    // When a token name isn't in the installed set, resolution falls back to
    // the value embedded in the token reference — never emits var().
    #[test]
    fn rules_to_css_resolved_falls_back_to_embedded_default() {
        use runtime_shared::Tokenized;
        let rules = StyleRules {
            color: Some(Tokenized::token("color-text", Color("#333333".into()))),
            ..Default::default()
        };
        let out = rules_to_css_resolved(&rules, &[]); // nothing installed
        assert!(out.contains("color: #333333"), "got: {out}");
        assert!(!out.contains("var("), "got: {out}");
    }

    // Shadow and gradient-stop colors are tokenized so a theme-driven glow
    // follows a theme swap through the `var()` cascade — including a class
    // minted at build time (premint), which no re-apply ever touches.
    #[test]
    fn token_shadow_and_gradient_colors_emit_var() {
        use runtime_shared::{Gradient, GradientKind, GradientStop, Shadow, Tokenized};
        let rules = StyleRules {
            shadow: Some(Shadow {
                x: 0.0,
                y: 0.0,
                blur: 12.0,
                color: Tokenized::token("glow-primary", Color("#ff00ff".into())),
            }),
            text_shadow: Some(Shadow {
                x: 0.0,
                y: 0.0,
                blur: 4.0,
                color: Tokenized::token("glow-info", Color("#00ffff".into())),
            }),
            background_gradient: Some(Gradient {
                kind: GradientKind::Linear { angle_deg: 90.0 },
                stops: vec![
                    GradientStop { offset: 0.0, color: Tokenized::token("gradient-start", Color("#ff00ff".into())) },
                    GradientStop { offset: 1.0, color: Color("#00ffff".into()).into() },
                ],
            }),
            ..Default::default()
        };
        let css = rules_to_css(&rules);
        assert!(css.contains("box-shadow: 0px 0px 12px var(--glow-primary, #ff00ff)"), "got: {css}");
        assert!(css.contains("text-shadow: 0px 0px 4px var(--glow-info, #00ffff)"), "got: {css}");
        assert!(
            css.contains("linear-gradient(90deg, var(--gradient-start, #ff00ff) 0%, #00ffff 100%)"),
            "got: {css}"
        );
    }

    // The email path bakes the colors nested inside shadows and gradient
    // stops like every top-level token — no `var()` may survive.
    #[test]
    fn rules_to_css_resolved_bakes_shadow_and_gradient_tokens() {
        use runtime_shared::{Gradient, GradientKind, GradientStop, Shadow, Tokenized};
        let rules = StyleRules {
            shadow: Some(Shadow {
                x: 0.0,
                y: 2.0,
                blur: 8.0,
                color: Tokenized::token("shadow-color", Color("#000000".into())),
            }),
            background_gradient: Some(Gradient {
                kind: GradientKind::Linear { angle_deg: 180.0 },
                stops: vec![
                    GradientStop { offset: 0.0, color: Tokenized::token("gradient-start", Color("#111111".into())) },
                    GradientStop { offset: 1.0, color: Tokenized::token("gradient-end", Color("#222222".into())) },
                ],
            }),
            ..Default::default()
        };
        let tokens = vec![
            TokenEntry { name: "shadow-color", value: TokenValue::Color(Color("#ff2bd6".into())) },
            TokenEntry { name: "gradient-start", value: TokenValue::Color(Color("#00f0ff".into())) },
        ];
        let out = rules_to_css_resolved(&rules, &tokens);
        assert!(out.contains("box-shadow: 0px 2px 8px #ff2bd6"), "got: {out}");
        // Installed token baked; uninstalled one falls back to its default.
        assert!(out.contains("#00f0ff 0%, #222222 100%"), "got: {out}");
        assert!(!out.contains("var("), "email CSS must carry no var(); got: {out}");
    }

    // A literal (non-token) style is unchanged by resolution — the resolved
    // path must equal the shared path when there are no tokens to bake.
    #[test]
    fn rules_to_css_resolved_matches_literal_path() {
        use runtime_shared::Tokenized;
        let rules = StyleRules {
            background: Some(Tokenized::Literal(Color("#abcdef".into()))),
            width: Some(Tokenized::Literal(Length::Px(320.0))),
            ..Default::default()
        };
        assert_eq!(rules_to_css_resolved(&rules, &[]), rules_to_css(&rules));
    }
}
