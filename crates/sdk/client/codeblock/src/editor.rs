//! `code_editor` — an editable code panel with author-supplied
//! decorations.
//!
//! The editable sibling of [`code_block`](crate::code_block). Same
//! contract with the outside world — the caller says which byte ranges
//! look how, the primitive never parses anything — but the text is a
//! live, focusable, IME-capable editor rather than a static panel.
//!
//! ## Shape: an in-flow decorated layer with the real editor on top
//!
//! ```text
//! outer  view          ← the author's box styling (`.with_style`)
//!   stack view         ← position: relative (the absolute layer's containing block)
//!     pre  ────────────┐
//!       styled_text    │ IN FLOW. One attributed node carrying the
//!                      │ decorations. Its measured size IS the
//!                      │ editor's size.
//!     text_area  ──────┘ position: absolute, inset 0. Transparent
//!                        glyphs, visible caret. Stretches to whatever
//!                        the decorated layer measured.
//! ```
//!
//! Every backend runs this same handler — there is no per-platform
//! editor implementation, and that is deliberate. The hard part of
//! per-range styling (an attributed run list realized as ONE native
//! node, wrapping through the platform's own text engine) is already
//! solved by `styled_text`: `NSAttributedString` on Apple,
//! `SpannableString` on Android, nested `<span>`s on web/SSR,
//! rich spans of the GPU text layer on the GPU backend. Reimplementing an
//! editable `NSTextView`/`UITextView`/`EditText` per backend inside
//! this SDK would duplicate the controlled-value binding, key handling,
//! focus and IME plumbing that `text_area` already owns on all of them.
//! The scene `Registry` seam is still right here: a backend that later
//! grows a genuinely single-widget decorated editor can register a
//! concrete handler for this payload the way `code_block` does for
//! macOS/iOS/Android, without any author-visible change.
//!
//! ## Why the decorated layer is the one in flow
//!
//! It removes the two failure modes the hand-rolled version of this
//! (`examples/fiddle`, before it moved onto this primitive) had:
//!
//! - **No scroll desync.** Neither layer scrolls internally: the
//!   decorated layer measures to the full text, the editor is stretched
//!   to that same box, and both layers clip rather than scroll
//!   (`overflow: hidden` on each — see `editor_layer_style`). Scrolling
//!   happens on an ancestor and moves both layers as one — which is why
//!   the ancestor is part of the contract; see "the ancestor a long
//!   line needs" below for what the box does without it. The
//!   alternative — a fixed-height box with an internally scrolling
//!   textarea — needs the highlight layer's scroll offset kept in sync
//!   with the editor's on every wheel tick, keystroke and caret move,
//!   and drifts the moment one of those paths is missed.
//! - **No metric drift.** Font family, size, line height and padding
//!   come from [`EditorMetrics`] and are written to BOTH layers by the
//!   handler. They are not author style, so there is no way to style
//!   one layer and forget the other — the failure that makes glyphs
//!   walk away from the caret one row at a time.
//!
//! ## Code mode by default, and the ancestor a long line needs
//!
//! The editor is code-mode unless told otherwise (`white-space: pre` on
//! web, the same no-wrap shape on native). Soft wrap requires the two
//! layers to choose *identical* break points, and the framework's style
//! substrate has no `white-space` property to put both of them in
//! `pre-wrap` — the decorated layer relies on the `<pre>` element for
//! its whitespace semantics on web. [`CodeEditorBuilder::soft_wrap`]
//! opts in anyway, for short expression-shaped buffers (a formula, a
//! query, a template) where wrapping matters more than columns; see
//! "Soft wrap" below for what it does per platform.
//!
//! In code mode long lines run off the side, and **which ancestor the
//! editor sits in decides what happens then**. The box can only take the width of
//! the longest line where something gives it unbounded space to measure
//! into:
//!
//! ```text
//! scroll_view(horizontal = true)   ← unbounded available width
//!   view(flex_direction = Row)     ← a flex item may not shrink below its content
//!     code_editor(..)              ← box = longest line; both layers scroll as one
//! ```
//!
//! In any other ancestor — a block or flex-COLUMN parent, including a
//! plain vertical `scroll_view` — the box stays the container's width
//! and the text runs past it. Both layers then CLIP at that width
//! (`overflow: Hidden` on each), so nothing the *user* scrolls can
//! separate them: no scrollbars, and a wheel or trackpad gesture pans
//! the ancestor, never one layer.
//!
//! **The remaining hole, and why the scroller above is a requirement
//! rather than a suggestion.** A clipped editable box is still an
//! editable box: every platform's text control scrolls ITSELF to keep
//! the caret visible (a `<textarea>` at `overflow: hidden` does exactly
//! this — measured at `scrollLeft: 2107` with the caret past the edge),
//! and that offset is not mirrored onto the decorated layer. So typing
//! beyond the right edge in a too-narrow ancestor still slides the
//! glyphs out from under the caret.
//!
//! It is not fixable at this layer. The box can only cover its own text
//! by being as wide as the longest line, and the style substrate has no
//! `max-content` width to ask for that (nor does Taffy) — the
//! horizontal scroller is what supplies the unbounded space instead.
//! Mirroring the offset onto the decorated layer is the design this
//! primitive exists to replace: it needs the editing layer's scroll
//! offset piped through a capability the backend seam does not have,
//! and it drifts the moment one path is missed.
//!
//! ## Soft wrap
//!
//! [`CodeEditorBuilder::soft_wrap`]`(true)` wraps long lines at the
//! box's width in BOTH layers, so none of the "ancestor a long line
//! needs" section applies: the box is the container's width, the text
//! wraps inside it, and the height grows with the wrapped rows.
//!
//! Break-point parity is the whole game, and it holds for the same
//! reason the metric parity does — the handler states it on both
//! layers. The editing layer is a wrapping `text_area` (on web a
//! `<textarea>` at `white-space: pre-wrap; overflow-wrap: break-word;
//! word-break: break-word`); the decorated `<pre>` is given the
//! identical three declarations through `attach_html_style`. Same font,
//! same padding, same width, same wrapping rules: same breaks. On hosts
//! without CSS the declarations are no-ops and both layers wrap through
//! the platform's own text engine at the same width, as they do for
//! every other wrapping text node.
//!
//! ## Height comes from the text — a minimum is `min_rows`
//!
//! The box is measured by the decorated layer, so the way to make the
//! editor open taller than its buffer is
//! [`CodeEditorBuilder::min_rows`], which raises that measurement.
//!
//! A `min_height` in [`CodeEditorBuilder::with_style`] sizes the
//! author's own box instead — border, background, padding — and CSS
//! gives a plain block box no way to pass that height to a descendant,
//! so the editable area stays the text's height and the rest of the
//! rectangle is inert: it looks like a text field and no click focuses
//! it. Use `min_rows` for the editor and author style for the chrome.
//! (Where the author's box IS a flex container, `stack_style`'s
//! `flex_grow` does carry the extra height through.)
//!
//! What author style must never do is change the METRICS — font, size,
//! line box and padding belong to [`EditorMetrics`] and are written to
//! both layers together, because a mismatch between them is exactly
//! what walks glyphs away from the caret.

use std::cell::RefCell;
use std::rc::Rc;

use runtime_scene::{item, Element, MountCx};
use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::{
    Color, FontFamily, Length, Position, RunUnderline, StyleRules, TextRun, TextRunStyle, Tokenized,
};
use runtime_vocabulary::builders;
use runtime_vocabulary::caps::TextOps;
use runtime_vocabulary::glue::IntoElement;
use runtime_vocabulary::style_attach::{attach_style, IntoStyleProp, StyleProp, StyleServices};
use runtime_world::{effect, ReadSignal, Signal};

use crate::decoration::{flatten, Decoration, DecorationStyle};

/// Default monospace stack. The same CSS-ish stack the rest of the
/// framework uses for code, resolved per platform by each backend's
/// font-stack classifier (SF Mono on Apple, the platform monospace
/// alias on Android, the browser's `ui-monospace` on web).
pub const DEFAULT_FONT_FAMILY: &str = "ui-monospace, SFMono-Regular, Menlo, monospace";
/// Default glyph size, in px. 13 is the conventional editor body size
/// and matches what the framework's code panels already render at.
pub const DEFAULT_FONT_SIZE: f32 = 13.0;
/// Default line box, in px — ~1.54× the default font size, the ratio
/// code reads comfortably at. Emitted as a pixel value because the web
/// style layer lowers `line_height` to `px`, and because BOTH layers
/// must land on the same integral row height: a fractional line box
/// accumulates rounding drift between the two text engines row by row.
pub const DEFAULT_LINE_HEIGHT: f32 = 20.0;
/// Default inset, in px, applied identically to both layers.
pub const DEFAULT_PADDING: f32 = 12.0;
/// Default glyph color for undecorated text. Near-black rather than
/// pure black: pure black on a light panel is the one value that reads
/// as harsh at code density. Authors override via
/// [`CodeEditorBuilder::text_color`].
pub const DEFAULT_TEXT_COLOR: &str = "#24292f";
/// Tab width, in characters, for BOTH layers. Mirrors the `tab-size: 4`
/// the web backend bakes into every editable text node
/// (`backend-web/src/primitives/text_area.rs`) — the decorated layer has
/// to be told, because `<pre>` otherwise keeps the UA's 8 and a tabbed
/// file's highlight slides right of its glyphs.
const TAB_SIZE: &str = "4";

/// The metrics both layers share. Owned by the primitive, never by
/// author style, because the decorated layer and the editor layer have
/// to agree on all of them exactly — see the module docs.
#[derive(Clone, Debug)]
pub struct EditorMetrics {
    /// Font stack for both layers.
    pub font_family: String,
    /// Glyph size in px.
    pub font_size: f32,
    /// Line box in px.
    pub line_height: f32,
    /// Inset in px, applied to both layers.
    pub padding: f32,
    /// Glyph color for text no decoration covers.
    pub text_color: Color,
    /// Caret color. `None` follows [`Self::text_color`] — the editor's
    /// own glyphs are transparent, so a caret that inherited from them
    /// would be invisible.
    pub caret_color: Option<Color>,
}

impl Default for EditorMetrics {
    fn default() -> Self {
        Self {
            font_family: DEFAULT_FONT_FAMILY.to_string(),
            font_size: DEFAULT_FONT_SIZE,
            line_height: DEFAULT_LINE_HEIGHT,
            padding: DEFAULT_PADDING,
            text_color: Color(DEFAULT_TEXT_COLOR.to_string()),
            caret_color: None,
        }
    }
}

/// Where decorations come from. Both shapes exist because they fail
/// differently, not because one is a convenience wrapper for the other.
pub(crate) enum DecorationSource {
    /// No decorations — a plain monospace editor.
    None,
    /// Pull: the primitive calls this with the text it is about to
    /// display, so the ranges can never describe a different buffer
    /// than the one on screen. The right shape for a synchronous
    /// tokenizer.
    Pull(Rc<dyn Fn(&str) -> Vec<Decoration>>),
    /// Push: decorations arrive out of band (an async diagnostics pass,
    /// a worker-side parser) and may describe an older buffer. Ranges
    /// are clamped against the current text rather than trusted — see
    /// [`crate::decoration::flatten`].
    Push(ReadSignal<Vec<Decoration>>),
}

impl DecorationSource {
    fn compute(&self, text: &str) -> Vec<Decoration> {
        match self {
            DecorationSource::None => Vec::new(),
            DecorationSource::Pull(f) => f(text),
            DecorationSource::Push(s) => s.get(),
        }
    }
}

/// Payload for a code editor. `style` and `editor` are single-take
/// slots (the `PrimCell` discipline): the scene hands the handler a
/// shared `&Rc<Self>`, but a `StyleProp` and an `Element` must MOVE at
/// mount.
pub(crate) struct CodeEditorPrim {
    pub(crate) value: Signal<String>,
    pub(crate) decorations: DecorationSource,
    pub(crate) metrics: EditorMetrics,
    /// The editing layer's placeholder, kept HERE as well as on that
    /// layer: the box both layers live in is measured by the DECORATED
    /// layer, so an empty buffer with a two-line placeholder measured
    /// one row and clipped the second. The decorated layer lays the
    /// placeholder out in transparent glyphs while the buffer is empty
    /// — it reserves the box, the editing layer's own native
    /// placeholder paints it. See `layer_runs`.
    pub(crate) placeholder: Option<String>,
    /// Floor on the decorated layer's measured row count — see
    /// [`CodeEditorBuilder::min_rows`].
    pub(crate) min_rows: u32,
    /// Wrap long lines in both layers — see [`CodeEditorBuilder::soft_wrap`].
    pub(crate) soft_wrap: bool,
    pub(crate) style: RefCell<Option<StyleProp>>,
    pub(crate) editor: RefCell<Option<Element>>,
}

/// The wrapping declarations the web `<textarea>` carries in its
/// soft-wrap shape (`backend-web/src/primitives/text_area.rs`), stated
/// on the decorated `<pre>` too so both layers break at the same
/// places. Each pair is `(property, value)`.
const SOFT_WRAP_CSS: [(&str, &str); 3] = [
    ("white-space", "pre-wrap"),
    ("overflow-wrap", "break-word"),
    ("word-break", "break-word"),
];

/// Author-side builder returned by [`code_editor`].
pub struct CodeEditorBuilder {
    value: Signal<String>,
    on_change: Rc<dyn Fn(String)>,
    on_key_down: Option<runtime_shared::primitives::key::KeyDownHandler>,
    on_selection_change: Option<runtime_shared::SelectionChangeHandler>,
    decorations: DecorationSource,
    metrics: EditorMetrics,
    style: Option<StyleProp>,
    placeholder: Option<String>,
    min_rows: u32,
    soft_wrap: bool,
    test_id: Option<&'static str>,
    ref_fill: Option<Box<dyn FnOnce(runtime_shared::primitives::text_area::TextAreaHandle)>>,
}

/// Construct a code editor over a `Signal<String>`.
///
/// `value` is the source of truth (the controlled pattern every editable
/// primitive in the framework uses) and `on_change` reports each edit
/// back — the caller decides whether to accept it, exactly as with
/// `text_area`. The signal is read by BOTH layers, which is why it is a
/// `Signal` rather than an `impl IntoValue<String>`: the decorated layer
/// has to re-read the same text the editor is holding.
///
/// ```ignore
/// use codeblock::{code_editor, Decoration};
///
/// // At app bootstrap — `register` is the boot registration seam.
/// backend_web::newcore::start_in("#app", codeblock::register, app);
///
/// let src = signal(String::from("fn main() {}"));
/// code_editor(src, move |next| src.set(next))
///     .decorate(|text| my_tokenizer(text))   // -> Vec<Decoration>
///     .with_style(editor_panel_style())
/// ```
pub fn code_editor(value: Signal<String>, on_change: impl Fn(String) + 'static) -> CodeEditorBuilder {
    CodeEditorBuilder {
        value,
        on_change: Rc::new(on_change),
        on_key_down: None,
        on_selection_change: None,
        decorations: DecorationSource::None,
        metrics: EditorMetrics::default(),
        style: None,
        placeholder: None,
        min_rows: 0,
        soft_wrap: false,
        test_id: None,
        ref_fill: None,
    }
}

impl CodeEditorBuilder {
    /// Decorate by function: called with the text the editor is about
    /// to display, and re-called on every change. Ranges are therefore
    /// always describing the buffer on screen.
    ///
    /// This is the shape a synchronous tokenizer wants. The function
    /// runs on every keystroke, so it should be cheap — tokenizing tens
    /// of kilobytes is sub-millisecond, but a full parse is not, and
    /// belongs behind [`decorations`](Self::decorations) instead.
    pub fn decorate(mut self, f: impl Fn(&str) -> Vec<Decoration> + 'static) -> Self {
        self.decorations = DecorationSource::Pull(Rc::new(f));
        self
    }

    /// Decorate by signal: for producers that can't answer
    /// synchronously (a language server, a worker-side parser, a
    /// compile that just finished). The primitive re-reads the signal
    /// whenever it changes, and clamps stale ranges against the current
    /// text rather than panicking on them.
    ///
    /// Composes with [`decorate`](Self::decorate) only in the sense that
    /// the later call wins — to layer syntax colors under async
    /// diagnostics, concatenate both lists in one source (decorations
    /// layer in list order; see [`crate::decoration`]).
    pub fn decorations(mut self, source: impl Into<ReadSignal<Vec<Decoration>>>) -> Self {
        self.decorations = DecorationSource::Push(source.into());
        self
    }

    /// Replace the whole metric set at once.
    pub fn metrics(mut self, metrics: EditorMetrics) -> Self {
        self.metrics = metrics;
        self
    }

    /// Font stack and size for both layers.
    pub fn font(mut self, family: impl Into<String>, size_px: f32) -> Self {
        self.metrics.font_family = family.into();
        self.metrics.font_size = size_px;
        self
    }

    /// Line box in px. Keep it integral — see [`DEFAULT_LINE_HEIGHT`].
    pub fn line_height(mut self, px: f32) -> Self {
        self.metrics.line_height = px;
        self
    }

    /// Inset in px, applied to both layers.
    pub fn padding(mut self, px: f32) -> Self {
        self.metrics.padding = px;
        self
    }

    /// Glyph color for text no decoration covers.
    pub fn text_color(mut self, color: impl Into<String>) -> Self {
        self.metrics.text_color = Color(color.into());
        self
    }

    /// Caret color; defaults to the text color.
    pub fn caret_color(mut self, color: impl Into<String>) -> Self {
        self.metrics.caret_color = Some(Color(color.into()));
        self
    }

    /// Author box styling — lands on the OUTER node only. Fonts and
    /// padding are deliberately not part of this; they are metrics.
    pub fn with_style(mut self, style: impl IntoStyleProp) -> Self {
        self.style = Some(style.into_style_prop());
        self
    }

    /// Key handler on the editing layer. The canonical use is Tab:
    /// return `KeyOutcome::PreventDefault` and call `insert_text("    ")`
    /// on the bound handle.
    pub fn on_key_down(
        mut self,
        f: impl Fn(&runtime_shared::primitives::key::KeyEvent)
                -> runtime_shared::primitives::key::KeyOutcome
            + 'static,
    ) -> Self {
        self.on_key_down = Some(Rc::new(f));
        self
    }

    /// Called with the caret or selection as a byte range into the buffer
    /// (the index space of [`Decoration`](crate::Decoration) ranges)
    /// whenever it moves, including moves that change no text — the arrow
    /// keys, a click. With the bound handle's
    /// [`selection`](runtime_shared::TextAreaHandle::selection),
    /// [`replace_range`](runtime_shared::TextAreaHandle::replace_range) and
    /// [`caret_anchor`](runtime_shared::TextAreaHandle::caret_anchor) it is
    /// what a typeahead needs: find the partial word before the caret,
    /// open a menu at the caret, replace the word with the pick.
    pub fn on_selection_change(mut self, f: impl Fn(std::ops::Range<usize>) + 'static) -> Self {
        self.on_selection_change = Some(Rc::new(f));
        self
    }

    /// Placeholder shown while the buffer is empty.
    ///
    /// May be more than one line: while the buffer is empty the
    /// decorated layer lays the placeholder out in transparent glyphs,
    /// so the box measures the placeholder's own width and height
    /// rather than one empty row (which clipped every line but the
    /// first). The visible placeholder is still the editing layer's
    /// native one, in the platform's placeholder color.
    pub fn placeholder(mut self, text: impl Into<String>) -> Self {
        self.placeholder = Some(text.into());
        self
    }

    /// Keep the editable area at least `rows` lines tall, whatever the
    /// buffer holds.
    ///
    /// This is the height knob for a code editor, and it is not the same
    /// thing as a `min_height` in [`with_style`](Self::with_style).
    /// Author style sizes the author's own BOX — border, background,
    /// padding. The editable area is sized by the decorated layer's
    /// measurement of the text, which is where a minimum has to be
    /// applied for both layers to agree on it. A `min_height` that
    /// exceeds the text therefore grows the box but leaves the lower
    /// part of it inert: it looks like a text field and no click can
    /// focus it. `min_rows` grows the measurement itself, so the whole
    /// rectangle is the editor.
    ///
    /// Rows, not pixels, because the row height is
    /// [`EditorMetrics::line_height`] — a px minimum would have to be
    /// kept in step with it by hand.
    pub fn min_rows(mut self, rows: u32) -> Self {
        self.min_rows = rows;
        self
    }

    /// Wrap long lines at the box's width instead of running them off
    /// the side. Off by default: code wants its columns, and in code mode
    /// the editor takes the longest line's width inside a horizontal
    /// `scroll_view` (see the module docs). Turn it on for short,
    /// expression-shaped buffers — a formula, a filter, a template —
    /// that live in a fixed-width column (a form, a modal) where a
    /// horizontal scroller would be absurd.
    ///
    /// Both layers wrap under the same rules (module docs, "Soft
    /// wrap"), so decorations stay on their glyphs across wrapped rows.
    pub fn soft_wrap(mut self, wrap: bool) -> Self {
        self.soft_wrap = wrap;
        self
    }

    /// Robot/automation anchor, forwarded to the editing layer (the
    /// node a driver types into).
    pub fn test_id(mut self, id: &'static str) -> Self {
        self.test_id = Some(id);
        self
    }

    /// Bind the editing layer's imperative handle into a `Ref` —
    /// `focus()`, `select_all()`, `insert_text()`, and the caret and
    /// selection calls (`selection()`, `set_selection()`,
    /// `replace_range()`, `caret_anchor()`). The editing layer draws the
    /// same glyphs as the decorated one, so the caret rect is where the
    /// visible caret is. The mirror of
    /// `text_area(..).bind(..)`, and the way a Tab handler reaches the
    /// editor to substitute spaces for the suppressed default.
    pub fn bind(
        self,
        r: runtime_shared::reactive::Ref<runtime_shared::primitives::text_area::TextAreaHandle>,
    ) -> Self {
        self.on_handle(move |h| runtime_vocabulary::glue::fill_ref_while_mounted(r, h))
    }

    /// Bind the editing layer's imperative handle — see
    /// [`bind`](Self::bind) for what it offers.
    pub fn on_handle(
        mut self,
        fill: impl FnOnce(runtime_shared::primitives::text_area::TextAreaHandle) + 'static,
    ) -> Self {
        self.ref_fill = Some(Box::new(fill));
        self
    }
}

/// Mirrors `CodeBlockBuilder`: `.into()` reaches `Element` directly, so
/// the builder drops into a `ui!` child slot without the call site
/// importing `IntoElement`.
impl From<CodeEditorBuilder> for Element {
    fn from(b: CodeEditorBuilder) -> Element {
        b.into_element()
    }
}

impl IntoElement for CodeEditorBuilder {
    fn into_element(self) -> Element {
        // The editing layer is an ordinary `text_area` element: it keeps
        // the controlled-value binding, key handling, focus/blur, IME and
        // robot registration that the vocabulary already implements on
        // every backend. The handler only positions it and locks its
        // metrics.
        let mut editor = builders::text_area()
            .value(self.value)
            .on_change({
                let f = self.on_change.clone();
                move |v| f(v)
            })
            // Code mode unless opted in: the two layers must break lines
            // identically, and the decorated `<pre>` is told the same
            // wrapping rules at mount when `soft_wrap` is on (module
            // docs, "Soft wrap").
            .wrap(self.soft_wrap)
            .style(StyleProp::Static(Rc::new(editor_layer_style(&self.metrics))));
        if let Some(k) = self.on_key_down {
            editor = editor.on_key_down(move |ev| k(ev));
        }
        if let Some(f) = self.on_selection_change {
            editor = editor.on_selection_change(move |r| f(r));
        }
        let placeholder = self.placeholder.clone();
        if let Some(p) = self.placeholder {
            editor = editor.placeholder(p);
        }
        if let Some(id) = self.test_id {
            editor = editor.test_id(id);
        }
        if let Some(fill) = self.ref_fill {
            editor = editor.on_handle(fill);
        }

        item(
            CodeEditorPrim {
                value: self.value,
                decorations: self.decorations,
                metrics: self.metrics,
                placeholder,
                min_rows: self.min_rows,
                soft_wrap: self.soft_wrap,
                style: RefCell::new(self.style),
                editor: RefCell::new(Some(editor.build())),
            },
            Vec::new(),
        )
    }
}

/// Style for the stack: the containing block the editing layer's
/// `position: absolute` resolves against, stretched across the author's
/// box.
///
/// `align_self: Stretch` stretches the CROSS axis (width) only, so on its
/// own the stack stays the text's height inside a taller author box —
/// and with it the `inset: 0` editing layer, leaving a tall bordered
/// rectangle whose lower half no click could focus. `flex_grow` closes
/// that where the author's box is a flex container (any flex property
/// in their style promotes it), and costs nothing when it has no spare
/// height of its own — free space is zero, so the content-sized default
/// is unchanged.
///
/// It cannot close it in general: a `min_height` on a plain block box
/// reaches no descendant in CSS (a percentage height resolves against
/// `height`, not `min-height`, and there is no free space to
/// distribute). A minimum on the EDITABLE area is therefore
/// [`CodeEditorBuilder::min_rows`], which raises the decorated layer's
/// measurement — the one thing both layers are sized from.
///
/// `overflow: Hidden` keeps the two layers clipping IDENTICALLY. The
/// decorated `<pre>` is in flow and overflows the box on a long line;
/// the editing layer is `inset: 0` against that same box and does not
/// scroll itself (see `editor_layer_style`). Without this the visible
/// glyphs would spill past the author's border while the caret stopped
/// at it. In the ancestor the contract asks for (a horizontal
/// `scroll_view` → flex row) the box takes the longest line, so nothing
/// overflows and this clip never bites.
fn stack_style() -> StyleRules {
    StyleRules {
        position: Some(Position::Relative),
        align_self: Some(runtime_shared::AlignSelf::Stretch),
        flex_grow: Some(Tokenized::Literal(1.0)),
        overflow: Some(runtime_shared::Overflow::Hidden),
        ..Default::default()
    }
}

/// Style for the decorated layer's `<pre>` wrapper. This node is IN
/// FLOW — its measured size is the editor's size.
fn decorated_layer_style(m: &EditorMetrics) -> StyleRules {
    let pad = Some(Tokenized::Literal(Length::Px(m.padding)));
    let zero = Some(Tokenized::Literal(Length::Px(0.0)));
    StyleRules {
        // `<pre>` carries a UA margin on web; zero it so the two layers
        // start at the same origin.
        margin_top: zero.clone(),
        margin_right: zero.clone(),
        margin_bottom: zero.clone(),
        margin_left: zero,
        padding_top: pad.clone(),
        padding_right: pad.clone(),
        padding_bottom: pad.clone(),
        padding_left: pad,
        font_family: Some(FontFamily::System(m.font_family.clone())),
        font_size: Some(Tokenized::Literal(Length::Px(m.font_size))),
        line_height: Some(Tokenized::Literal(m.line_height)),
        color: Some(Tokenized::Literal(m.text_color.clone())),
        ..Default::default()
    }
}

/// Style for the decorated layer's text node itself: the font metrics and
/// ink, stated on the text rather than left to inherit from the `<pre>`.
/// CSS inherits them on web; a native label inherits nothing, so without
/// this the drawn text sat in the platform's default font and size (system
/// 17 pt on iOS) while the editing layer used the editor's own, and the
/// caret drifted off the glyphs further along each line.
fn decorated_text_style(m: &EditorMetrics) -> StyleRules {
    StyleRules {
        font_family: Some(FontFamily::System(m.font_family.clone())),
        font_size: Some(Tokenized::Literal(Length::Px(m.font_size))),
        line_height: Some(Tokenized::Literal(m.line_height)),
        color: Some(Tokenized::Literal(m.text_color.clone())),
        ..Default::default()
    }
}

/// Style for the editing layer: same metrics, stretched over the
/// decorated layer, with invisible glyphs and a visible caret.
fn editor_layer_style(m: &EditorMetrics) -> StyleRules {
    let pad = Some(Tokenized::Literal(Length::Px(m.padding)));
    let zero = Some(Tokenized::Literal(Length::Px(0.0)));
    StyleRules {
        position: Some(Position::Absolute),
        top: zero.clone(),
        right: zero.clone(),
        bottom: zero.clone(),
        left: zero,
        padding_top: pad.clone(),
        padding_right: pad.clone(),
        padding_bottom: pad.clone(),
        padding_left: pad,
        font_family: Some(FontFamily::System(m.font_family.clone())),
        font_size: Some(Tokenized::Literal(Length::Px(m.font_size))),
        line_height: Some(Tokenized::Literal(m.line_height)),
        // The editor's own glyphs are invisible — the decorated layer
        // carries every visible pixel of text. The caret would vanish
        // with them (it follows `color` by default), so it is pinned
        // explicitly.
        color: Some(Tokenized::Literal(Color("transparent".into()))),
        caret_color: Some(Tokenized::Literal(
            m.caret_color.clone().unwrap_or_else(|| m.text_color.clone()),
        )),
        background: Some(Tokenized::Literal(Color("transparent".into()))),
        // No border, stated rather than assumed. The web backend strips
        // the `<textarea>` UA border inline only in its CODE shape; the
        // soft-wrap shape is its prose textarea, which keeps the UA's
        // 1px frame so a field stylesheet can own it. Left there, that
        // frame insets the editing layer's text by its width while the
        // decorated `<pre>` has none — every glyph a pixel off its
        // highlight, and a narrower wrap width that breaks lines
        // earlier than the layer underneath.
        border_top_width: Some(Tokenized::Literal(0.0)),
        border_right_width: Some(Tokenized::Literal(0.0)),
        border_bottom_width: Some(Tokenized::Literal(0.0)),
        border_left_width: Some(Tokenized::Literal(0.0)),
        // The editing layer must NEVER be the thing that scrolls. It is
        // stretched to the box the decorated layer measured, so by
        // design it always fits — but when an ancestor refuses to let
        // that box take the content's width (a block or flex-COLUMN
        // parent, including a plain vertical `scroll_view`), the box
        // stays the container's width while the text does not, and a
        // `<textarea>` at the browser default `overflow: auto` then
        // scrolls ITSELF. That is the layer desync the module docs
        // promise cannot happen: two horizontal scrollbars, the
        // highlight drifting off the glyphs, the caret walking away
        // from the text. Hiding the overflow turns a silent desync into
        // a plain clip, and the documented remedy (a horizontal
        // `scroll_view` → flex row) removes the clip too.
        overflow: Some(runtime_shared::Overflow::Hidden),
        ..Default::default()
    }
}

/// Build the attributed run list for `text` under `decorations`.
///
/// Undecorated stretches become plain runs (they inherit the decorated
/// layer's own paragraph style), so the common case of a mostly-plain
/// buffer costs one run, not one run per character.
pub(crate) fn runs_for(text: &str, decorations: &[Decoration]) -> Vec<TextRun> {
    let mut runs: Vec<TextRun> = flatten(text, decorations)
        .into_iter()
        .map(|run| {
            let slice = run.slice(text).to_string();
            if run.style.is_empty() {
                TextRun::plain(slice)
            } else {
                TextRun::styled(slice, run_style(&run.style))
            }
        })
        .collect();
    // A buffer ending in a newline has a real, empty last row that the
    // caret can sit on. The editing layer renders it (a `<textarea>`'s
    // value is not HTML); a text node does not — web collapses a
    // trailing newline, and the platform labels have nothing to lay out
    // on that row either. Without this the decorated layer measures one
    // row short and the editor's last line is clipped.
    if text.is_empty() || text.ends_with('\n') {
        runs.push(TextRun::plain(" "));
    }
    runs
}

/// The runs the DECORATED layer shows for one state of the editor:
/// the buffer's decorated runs, or — while the buffer is empty and a
/// placeholder is set — the placeholder itself in transparent glyphs.
///
/// The transparent pass exists purely to MEASURE. Everything about the
/// editor's box comes from this layer, so an empty buffer measured one
/// row and a two-line placeholder was guaranteed to clip (46px of box,
/// 68px of content). Laying the placeholder out here reserves its real
/// width and height; the visible placeholder is still the editing
/// layer's own native one, which each backend paints in its platform's
/// placeholder color.
pub(crate) fn layer_runs(
    text: &str,
    decorations: &[Decoration],
    placeholder: Option<&str>,
    min_rows: u32,
) -> Vec<TextRun> {
    let (mut runs, shown) = match placeholder {
        Some(p) if text.is_empty() && !p.is_empty() => (placeholder_runs(p), p),
        _ => (runs_for(text, decorations), text),
    };
    pad_to_min_rows(&mut runs, shown, min_rows);
    runs
}

/// Append blank rows until the layer measures `min_rows` of them.
///
/// The floor belongs HERE, on the layer that measures, and not on the
/// author's box: the editing layer is stretched to whatever this layer
/// measured, so a minimum applied anywhere else grows a rectangle whose
/// lower half is not the editor. Whitespace rows are invisible in a
/// layer whose glyphs are the only visible ones.
fn pad_to_min_rows(runs: &mut Vec<TextRun>, shown: &str, min_rows: u32) {
    let have = row_count(shown);
    let want = min_rows as usize;
    if want <= have {
        return;
    }
    // A trailing " " for the same reason `runs_for` appends one: a row
    // with nothing on it has nothing to lay out.
    let mut pad = "\n".repeat(want - have);
    pad.push(' ');
    runs.push(TextRun::plain(pad));
}

/// Rows a buffer occupies. `""` is one row (the caret sits on it) and a
/// trailing newline opens a real, empty last row.
fn row_count(text: &str) -> usize {
    text.split('\n').count()
}

/// The placeholder as one transparent run — plus the trailing-row
/// treatment `runs_for` applies, for a placeholder that ends in a
/// newline.
fn placeholder_runs(placeholder: &str) -> Vec<TextRun> {
    let mut runs = vec![TextRun::styled(
        placeholder.to_string(),
        TextRunStyle {
            color: Some(Tokenized::Literal(Color("transparent".into()))),
            ..Default::default()
        },
    )];
    if placeholder.ends_with('\n') {
        runs.push(TextRun::plain(" "));
    }
    runs
}

/// Map a decoration delta onto a text-run delta. Colors become
/// `Tokenized::Literal` — a decoration producer emits concrete colors
/// (that is what a tokenizer has), while the theme-aware layers of the
/// framework work in tokens.
fn run_style(style: &DecorationStyle) -> TextRunStyle {
    TextRunStyle {
        font_family: None,
        font_weight: style.font_weight,
        font_style: style.font_style,
        // Never per-run: a code editor's rows must stay on one baseline
        // grid or the caret drifts off the glyphs (see DecorationStyle).
        font_size: None,
        color: style.color.clone().map(Tokenized::Literal),
        background: style.background.clone().map(Tokenized::Literal),
        underline: style.underline.as_ref().map(|u| RunUnderline {
            style: u.style,
            color: u.color.clone().map(Tokenized::Literal),
        }),
        // A decoration has no strikethrough to carry.
        strikethrough: None,
    }
}

/// Mount handler — one implementation, every caps-complete host.
pub(crate) fn mount_code_editor<H>(
    cx: &mut MountCx<'_, H>,
    prim: &Rc<CodeEditorPrim>,
    _children: Vec<Element>,
) -> H::Node
where
    // `StyleServices` already implies `DocumentOps` (→ `ViewOps`), which
    // is where `create_element` / `create_view` / `insert` come from.
    H: StyleServices + TextOps,
{
    let backend = cx.backend().clone();
    let a11y = AccessibilityProps::default();

    let mut outer = backend.borrow_mut().create_view(&a11y);
    let mut stack = backend.borrow_mut().create_view(&a11y);
    backend
        .borrow_mut()
        .apply_style(&stack, &Rc::new(stack_style()));

    // `<pre>`, not a plain view: it is what gives the decorated layer
    // `white-space: pre` on web, so runs of spaces and newlines survive
    // instead of collapsing. Hosts with no tag concept fall back to a
    // plain view (the `create_element` cap default) and already
    // preserve whitespace in their text engines.
    let mut pre = backend.borrow_mut().create_element("pre");
    backend
        .borrow_mut()
        .apply_style(&pre, &Rc::new(decorated_layer_style(&prim.metrics)));
    // Tab stops must be the SAME width in both layers or a file with
    // literal tabs shows its highlight sliding right of the glyphs, one
    // stop per tab. On web the two elements disagree by default: the
    // framework's editable text declares `tab-size: 4`, while `<pre>`
    // keeps the UA's 8. This is a no-op on every host without a CSS
    // notion of tab stops (the cap's default), which is correct — there
    // the two layers share the platform's own tab metrics already.
    backend
        .borrow()
        .attach_html_style(&pre, "tab-size", TAB_SIZE);
    // Soft wrap: the editing layer is a wrapping `text_area`, whose web
    // realization carries exactly these declarations. Without them the
    // `<pre>` keeps `white-space: pre`, the textarea wraps a long line
    // and the pre does not — every glyph after the first break paints
    // one row above its caret position.
    if prim.soft_wrap {
        let b = backend.borrow();
        for (prop, value) in SOFT_WRAP_CSS {
            b.attach_html_style(&pre, prop, value);
        }
    }

    let initial_text = prim.value.get();
    let initial_runs = layer_runs(
        &initial_text,
        &prim.decorations.compute(&initial_text),
        prim.placeholder.as_deref(),
        prim.min_rows,
    );
    let decorated = backend
        .borrow_mut()
        .create_styled_text(&initial_runs, &a11y);
    backend
        .borrow_mut()
        .apply_style(&decorated, &Rc::new(decorated_text_style(&prim.metrics)));
    backend.borrow_mut().insert(&mut pre, decorated.clone());
    backend.borrow_mut().insert(&mut stack, pre);

    // Re-decorate on every change. Reading `value` inside the effect
    // tracks it; for a `Push` source, `compute` reads that signal too,
    // so late-arriving diagnostics re-fire the same effect. One node
    // update per change — `update_styled_text` replaces the attributed
    // string in place rather than rebuilding a node per token, which is
    // what keeps a per-keystroke re-tokenize affordable.
    {
        let b = backend.clone();
        let node = decorated.clone();
        let prim = prim.clone();
        let _ = effect(move || {
            let text = prim.value.get();
            let runs = layer_runs(
                &text,
                &prim.decorations.compute(&text),
                prim.placeholder.as_deref(),
                prim.min_rows,
            );
            b.borrow_mut().update_styled_text(&node, &runs);
        });
    }

    // The editing layer, realized through the normal element path so it
    // keeps every `text_area` behaviour. Inserted AFTER the decorated
    // layer so it sits on top and takes the pointer/keyboard.
    if let Some(editor) = prim.editor.borrow_mut().take() {
        cx.realize_children_into(&mut stack, vec![editor]);
    }

    backend.borrow_mut().insert(&mut outer, stack);
    if let Some(style) = prim.style.borrow_mut().take() {
        attach_style(&backend, &outer, style);
    }
    outer
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decoration::Underline;
    use runtime_shared::FontWeight;

    #[test]
    fn plain_text_is_a_single_plain_run() {
        let runs = runs_for("fn main() {}", &[]);
        assert_eq!(runs.len(), 1);
        assert!(runs[0].style.is_none());
        assert_eq!(runs[0].text, "fn main() {}");
    }

    #[test]
    fn decorated_ranges_become_styled_runs_with_literal_colors() {
        let runs = runs_for(
            "let x",
            &[Decoration::new(
                0..3,
                DecorationStyle::default().with_color("#f00").with_weight(FontWeight::Bold),
            )],
        );
        assert_eq!(runs.len(), 2);
        let style = runs[0].style.as_ref().expect("decorated run carries a style");
        assert_eq!(style.color, Some(Tokenized::Literal(Color("#f00".into()))));
        assert_eq!(style.font_weight, Some(FontWeight::Bold));
        assert!(runs[1].style.is_none(), "the gap inherits the paragraph style");
    }

    #[test]
    fn underline_decorations_carry_their_own_color_into_the_run() {
        let runs = runs_for(
            "err",
            &[Decoration::underline(0..3, Underline::dotted().colored("#c00"))],
        );
        let u = runs[0]
            .style
            .as_ref()
            .and_then(|s| s.underline.as_ref())
            .expect("underline survives the mapping");
        assert_eq!(u.style, runtime_shared::UnderlineStyle::Dotted);
        assert_eq!(u.color, Some(Tokenized::Literal(Color("#c00".into()))));
    }

    /// A decoration must never set a per-run font size: two rows at
    /// different sizes break the baseline grid the caret is positioned
    /// against, so the caret and the glyphs drift apart down the file.
    #[test]
    fn run_style_never_sets_a_font_size() {
        let style = run_style(&DecorationStyle::default().with_color("#f00"));
        assert!(style.font_size.is_none());
        assert!(style.font_family.is_none());
    }

    /// The buffer's trailing empty row is real — the caret can sit on
    /// it — but a text node does not render a trailing newline, so the
    /// decorated layer would measure one row short and clip the
    /// editor's last line.
    #[test]
    fn regression_trailing_newline_keeps_the_last_row_measurable() {
        let runs = runs_for("a\n", &[]);
        let plain = runtime_shared::styled_text::plain_text_of(&runs);
        assert_eq!(plain, "a\n ", "a trailing row must carry something to lay out");
    }

    #[test]
    fn regression_empty_buffer_still_measures_one_row() {
        let runs = runs_for("", &[]);
        assert_eq!(runtime_shared::styled_text::plain_text_of(&runs), " ");
    }

    /// Both layers must receive the same font, size, line box and
    /// padding — the metric drift that walks glyphs away from the caret
    /// is exactly a mismatch between these two style builders.
    #[test]
    fn both_layers_share_identical_metrics() {
        let m = EditorMetrics::default();
        let decorated = decorated_layer_style(&m);
        let editor = editor_layer_style(&m);
        assert_eq!(decorated.font_family, editor.font_family);
        assert_eq!(decorated.font_size, editor.font_size);
        assert_eq!(decorated.line_height, editor.line_height);
        assert_eq!(decorated.padding_top, editor.padding_top);
        assert_eq!(decorated.padding_left, editor.padding_left);
    }

    /// The editing layer's glyphs are transparent, so its caret cannot
    /// inherit its color — it would be invisible.
    #[test]
    fn editor_layer_hides_glyphs_but_keeps_a_visible_caret() {
        let m = EditorMetrics::default();
        let editor = editor_layer_style(&m);
        assert_eq!(
            editor.color,
            Some(Tokenized::Literal(Color("transparent".into())))
        );
        assert_eq!(
            editor.caret_color,
            Some(Tokenized::Literal(Color(DEFAULT_TEXT_COLOR.into()))),
            "caret defaults to the text color, never to the transparent glyph color"
        );
    }

    /// Regression: the editing layer is stretched to the box the
    /// decorated layer measured, so it must never scroll itself. Where
    /// the ancestor refuses to let that box take the content's width, a
    /// `<textarea>` at the browser default `overflow: auto` scrolled
    /// while the decorated layer under it did not — two scrollbars, the
    /// highlight sliding off the glyphs, the caret walking away from
    /// the text. The module docs promise this cannot happen.
    #[test]
    fn regression_editing_layer_never_scrolls_itself() {
        let m = EditorMetrics::default();
        assert_eq!(
            editor_layer_style(&m).overflow,
            Some(runtime_shared::Overflow::Hidden),
            "the editing layer must clip, never scroll"
        );
    }

    /// Both layers must clip at the same box, or the decorated glyphs
    /// spill past the author's border while the caret stops at it.
    #[test]
    fn regression_both_layers_clip_at_the_same_box() {
        let m = EditorMetrics::default();
        assert_eq!(stack_style().overflow, Some(runtime_shared::Overflow::Hidden));
        assert_eq!(editor_layer_style(&m).overflow, stack_style().overflow);
    }

    /// The stack must take BOTH axes of the box it is given: the cross
    /// axis by stretching, the main axis by growing. Without the grow,
    /// a flex-container author box taller than the text left the
    /// `inset: 0` editing layer short, and the lower half of the
    /// rectangle could not be clicked into focus. (A plain block author
    /// box distributes no height at all in CSS — that case is
    /// `min_rows`, pinned below.)
    #[test]
    fn stack_takes_both_axes_of_the_authors_box() {
        assert_eq!(
            stack_style().flex_grow,
            Some(Tokenized::Literal(1.0)),
            "the stack must grow into the author's box on the MAIN axis"
        );
        assert_eq!(
            stack_style().align_self,
            Some(runtime_shared::AlignSelf::Stretch),
            "…while still stretching across it on the cross axis"
        );
    }

    /// Regression: the editing layer is sized by the DECORATED layer,
    /// which measured the (empty) buffer as one row — so a two-line
    /// placeholder was guaranteed to clip: 46px of box against 68px of
    /// content. The decorated layer now lays the placeholder out while
    /// the buffer is empty.
    #[test]
    fn regression_multiline_placeholder_is_measured_by_the_decorated_layer() {
        let runs = layer_runs("", &[], Some("first line\nsecond line"), 0);
        let plain = runtime_shared::styled_text::plain_text_of(&runs);
        assert_eq!(
            plain, "first line\nsecond line",
            "an empty buffer must measure the placeholder, not one blank row"
        );
        assert_eq!(
            runs[0].style.as_ref().and_then(|s| s.color.clone()),
            Some(Tokenized::Literal(Color("transparent".into()))),
            "the measuring pass must paint nothing — the editing layer's own \
             native placeholder is what the user sees"
        );
    }

    /// The placeholder must vanish from the measuring layer the instant
    /// there is a buffer to show, or it would double the box's width.
    #[test]
    fn a_non_empty_buffer_ignores_the_placeholder() {
        let runs = layer_runs("x", &[], Some("a much longer placeholder"), 0);
        assert_eq!(runtime_shared::styled_text::plain_text_of(&runs), "x");
    }

    /// With no placeholder the empty buffer keeps its one measurable
    /// row (the caret has to have somewhere to sit).
    #[test]
    fn an_empty_buffer_without_a_placeholder_still_measures_one_row() {
        let runs = layer_runs("", &[], None, 0);
        assert_eq!(runtime_shared::styled_text::plain_text_of(&runs), " ");
        let runs = layer_runs("", &[], Some(""), 0);
        assert_eq!(runtime_shared::styled_text::plain_text_of(&runs), " ");
    }

    /// Regression: a `min_height` in author style grew the author's box
    /// while the editable area — sized by the decorated layer's
    /// measurement — kept the text's height, so the lower half of a
    /// tall rectangle could not be clicked into focus. `min_rows`
    /// applies the floor where the box is actually decided.
    #[test]
    fn min_rows_pads_the_measuring_layer_to_the_floor() {
        let runs = layer_runs("one line", &[], None, 5);
        let plain = runtime_shared::styled_text::plain_text_of(&runs);
        assert_eq!(
            plain.split('\n').count(),
            5,
            "the measuring layer must lay out 5 rows, got {plain:?}"
        );
        assert!(plain.starts_with("one line"), "the buffer still comes first: {plain:?}");
    }

    /// A buffer past the floor is untouched — the floor is a minimum,
    /// not a height.
    #[test]
    fn min_rows_never_shrinks_or_pads_a_longer_buffer() {
        let runs = layer_runs("a\nb\nc\nd", &[], None, 2);
        assert_eq!(runtime_shared::styled_text::plain_text_of(&runs), "a\nb\nc\nd");
    }

    /// The floor also applies while the placeholder is what is being
    /// measured, so an empty editor opens at its resting size.
    #[test]
    fn min_rows_applies_over_the_placeholder_measurement() {
        let runs = layer_runs("", &[], Some("type here"), 4);
        let plain = runtime_shared::styled_text::plain_text_of(&runs);
        assert_eq!(plain.split('\n').count(), 4, "got {plain:?}");
        assert!(plain.starts_with("type here"));
    }

    /// The default (`0`) must not add a single row.
    #[test]
    fn min_rows_default_is_inert() {
        assert_eq!(
            runtime_shared::styled_text::plain_text_of(&layer_runs("a", &[], None, 0)),
            "a"
        );
    }

    #[test]
    fn explicit_caret_color_overrides_the_text_color_default() {
        let m = EditorMetrics { caret_color: Some(Color("#0af".into())), ..Default::default() };
        assert_eq!(
            editor_layer_style(&m).caret_color,
            Some(Tokenized::Literal(Color("#0af".into())))
        );
    }
}
