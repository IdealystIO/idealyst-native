//! Node representation for the terminal backend.

use std::rc::Rc;

use runtime_shared::color::Rgba;
use runtime_shared::primitives::key::KeyDownHandler;
use runtime_shared::{Length, StyleRules};
use runtime_layout::LayoutNode;

/// Public handle the framework holds in its `Self::Node` slot. Just
/// an id — actual node data lives keyed by this id in
/// [`crate::TerminalBackend::nodes`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct TermNode {
    pub id: u32,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum NodeKind {
    View,
    Text,
    Button,
    Pressable,
    /// Boolean switch. The backend tracks the value in
    /// `NodeData.toggle_value` and renders `[ ]` / `[●]`. Clicks
    /// toggle and fire the on_change.
    Toggle,
    /// Loading spinner. Renders a single braille cell that cycles
    /// through `⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏` via a `raf_loop`.
    ActivityIndicator,
    /// Single-line text input. Clicks focus it; keystrokes route
    /// through the backend's [`crate::TerminalBackend::dispatch_key`]
    /// while focused. State lives in [`InputState`] on the
    /// `NodeData.input` field.
    TextInput,
    /// A scrolling container. Children lay out at their natural
    /// sizes; the renderer paints them with a `(scroll_x, scroll_y)`
    /// offset and clips to the scroll view's frame.
    /// `NodeData.scroll_axis` selects which offsets move (`Both`
    /// moves each independently) and which scrollbars paint.
    /// `NodeData.scroll_x` / `scroll_y` carry the current offset in
    /// cells, mutated by [`crate::TerminalBackend::dispatch_scroll`]
    /// when the user wheels.
    ScrollView,
}

/// Per-node data the backend stores in its `HashMap<u32, NodeData>`.
pub(crate) struct NodeData {
    pub kind: NodeKind,
    /// Visible text content. Used by `Text` and `Button` only.
    pub content: String,
    /// Optional press handler. Set by `create_button` (from
    /// `Action.fire`) and `create_pressable`.
    pub on_click: Option<Rc<dyn Fn()>>,
    /// The most recently applied resolved style. Cached for the
    /// renderer to read borders / opacity / etc.
    pub style: Option<Rc<StyleRules>>,
    pub layout: LayoutNode,
    pub children: Vec<u32>,
    /// Foreground color (text) parsed from `style.color`. None
    /// means "inherit / default".
    pub fg: Option<Rgba>,
    /// Background color parsed from `style.background`. None means
    /// "transparent" — children's bg shows through.
    pub bg: Option<Rgba>,
    /// Cached gradient pulled from `style.background_gradient`.
    /// When present, the renderer samples per-cell instead of
    /// painting a solid fill. The framework gives us `Color` strings
    /// for stops; we parse them up-front so the per-cell hot path
    /// only does arithmetic.
    pub gradient: Option<ResolvedGradient>,
    // -----------------------------------------------------------------
    // Per-frame animation overrides. Driven by `set_animated_f32` /
    // `set_animated_color`; consulted by the renderer on every paint.
    // -----------------------------------------------------------------
    /// Static opacity from the stylesheet (`opacity: …`). Seeded by
    /// `apply_style`; left at 1.0 when the stylesheet doesn't set
    /// one. Composed multiplicatively with `animated_opacity` (when
    /// set) and the parent's effective opacity.
    pub opacity: f32,
    /// Animation-driven opacity override from
    /// `set_animated_f32(Opacity, …)`. When `Some`, wins over the
    /// static `opacity` field in the paint pass — mirrors the way
    /// `animated_bg` / `animated_fg` win over `bg` / `fg`.
    ///
    /// The split exists because, on hot-patch, the dev-server
    /// replays every `ApplyStyle` and would otherwise clobber the
    /// in-flight opacity with the stylesheet's starting value (the
    /// welcome example sets `opacity: 0.0` on the wrapper and
    /// animates up to 1.0; pre-split, every hot-patch landed back
    /// at 0.0 before the next animation tick could rewrite it).
    /// iOS/macOS already keep animated opacity in a separate map
    /// (`AnimatedTransformState.opacity`); this is the analogous
    /// per-node slot for terminal.
    pub animated_opacity: Option<f32>,
    /// Pixel-space translate applied on top of the laid-out frame.
    /// The renderer adds these to the resolved (x, y) before
    /// composing.
    pub translate_x: f32,
    pub translate_y: f32,
    /// Animated background override. When `Some`, wins over `bg`.
    pub animated_bg: Option<Rgba>,
    /// Animated foreground override. When `Some`, wins over `fg`.
    pub animated_fg: Option<Rgba>,
    /// A glyph primitive's `color` prop (the spinner's). Wins over the
    /// style's `color` when `apply_style` writes `fg`
    /// (`runtime_shared::glyph_tint`: prop, then the node's own style,
    /// then the default), so a restyle can't erase it.
    pub prop_fg: Option<Rgba>,
    /// Static translate from `style.transform: [translate(...)]`.
    /// Resolved at paint time because `Length::Percent` is relative
    /// to the node's own laid-out size (which we only know post-
    /// compute). The animation-driven translate (`translate_x` /
    /// `translate_y`) composes additively on top.
    pub static_translate_x: Option<Length>,
    pub static_translate_y: Option<Length>,
    /// Toggle value (only meaningful when kind == Toggle).
    pub toggle_value: bool,
    /// Native-inert flag written by `StyleOps::set_disabled` (the
    /// framework's `disabled` prop). A disabled node is never a click
    /// target — no `on_click`, no input focus — and a focused input that
    /// goes disabled loses focus (see `TerminalBackend::set_disabled`).
    pub disabled: bool,
    /// Backend-allocated id used by ActivityIndicator's animation
    /// loop to look itself up. The trait's required `Self::Node` is
    /// `Copy`, so we route per-instance state through this id.
    pub anim_phase: f32,
    /// Static sibling stacking value: `StyleRules::stacking_z()` of the
    /// last applied style (`z_index`, else `1` for sticky, else `0`).
    /// Rewritten on every `apply_style`, so dropping `z_index` from the
    /// style restores `0`. Read through [`Self::effective_z`].
    pub static_z: f32,
    /// Animation-driven stacking value from
    /// `set_animated_f32(AnimProp::ZIndex, …)`. When `Some`, wins over
    /// `static_z` — same separation as `animated_opacity`, so a style
    /// re-apply can't clobber an in-flight z animation. May be
    /// negative: welcome's planets sweep through positive and negative
    /// values per orbit to pass in front of and behind the headline.
    pub animated_z: Option<f32>,
    /// Per-instance state for `NodeKind::TextInput`. None for other
    /// kinds. Held boxed so `NodeData` stays slim for the common
    /// (non-input) case.
    pub input: Option<Box<InputState>>,
    /// Which axes this `NodeKind::ScrollView` scrolls (default
    /// `Vertical`). A non-scrolling axis's offset stays 0. Ignored for
    /// non-ScrollView kinds.
    pub scroll_axis: runtime_shared::ScrollAxis,
    /// Current horizontal scroll offset in cells. Subtracted from
    /// child paint coordinates and clamped to
    /// `[0, content_width - viewport_width]`. Only meaningful for
    /// `NodeKind::ScrollView` (always 0 elsewhere).
    pub scroll_x: f32,
    /// Current vertical scroll offset in cells. See `scroll_x`.
    pub scroll_y: f32,
    /// User-supplied `Element::ScrollView::on_scroll` callback.
    /// Fired by `apply_scroll_delta` after every offset change with
    /// `(scroll_x, scroll_y)` in cell units \u{2014} mirrors the
    /// other backends' "current offset in the native coordinate
    /// space" semantic (web pixels, iOS points, Android dp). Only
    /// meaningful on `NodeKind::ScrollView`.
    pub on_scroll: Option<std::rc::Rc<dyn Fn(f32, f32)>>,
    /// `view(focusable = …)` (`InputOps::set_focusable`): a click on the
    /// view, or on anything inside it that is not a text input, focuses
    /// it, and `ViewHandle::focus` can. Only a focusable, enabled view
    /// runs `view_input`'s handlers.
    pub focusable: bool,
    /// A focusable view's key, text and own-focus handlers.
    pub view_input: ViewInput,
}

/// A focusable view's handlers (`InputOps::install_key_handlers`,
/// `install_text_handler`, `install_own_focus_handler`). Each is already
/// wrapped to queue a world flush after it runs.
#[derive(Clone, Default)]
pub(crate) struct ViewInput {
    pub down: Option<KeyDownHandler>,
    pub up: Option<runtime_shared::KeyUpHandler>,
    pub text: Option<runtime_shared::TextHandler>,
    pub own_focus: Option<runtime_shared::FocusWithinHandler>,
}

impl NodeData {
    /// The z this node sorts by among its siblings: the animated value
    /// while one has been written, else the static style value.
    pub fn effective_z(&self) -> f32 {
        self.animated_z.unwrap_or(self.static_z)
    }
}

/// Backend-flavoured gradient: stops resolved to `Rgba` so the
/// per-cell sampler in the renderer doesn't reparse strings on
/// every paint.
#[derive(Clone)]
pub(crate) struct ResolvedGradient {
    pub kind: runtime_shared::GradientKind,
    pub stops: Vec<(f32, Rgba)>,
    /// Per-stop animated color overrides written by
    /// `set_animated_color(GradientStopColor(idx))`. `None` means
    /// "use the stop's base color". The vector is initialised to
    /// `stops.len()` entries when the gradient is first cached.
    /// Welcome's vignette + sun-glare raf-driver writes through
    /// this — without it, stops stay at their static (often
    /// transparent) starting color.
    pub animated_stops: Vec<Option<Rgba>>,
}

/// Mutable runtime state for a `TextInput` node.
pub(crate) struct InputState {
    /// Current text. The framework's controlled-value pattern
    /// re-writes this via `update_text_input_value` after each
    /// `on_change` round-trip; the backend also mutates it locally
    /// on each keystroke before firing `on_change` so the cursor
    /// can sit in the right place between renders.
    pub value: String,
    /// Cursor position as a **char index** (not byte). 0..=value.chars().count().
    pub cursor: usize,
    pub placeholder: Option<String>,
    /// When true, typed characters render as `•` (password masking).
    /// The stored `value`/`cursor` are unchanged; only the drawn
    /// glyphs are substituted in the render path.
    pub secure: bool,
    pub on_change: std::rc::Rc<dyn Fn(String)>,
    pub on_key_down: Option<KeyDownHandler>,
}
