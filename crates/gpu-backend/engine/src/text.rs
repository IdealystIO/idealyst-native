//! Text state for the GPU backend: per-node shaped buffers
//! (`render-text`) and the style they shape with. Drawing lives in
//! [`crate::text_draw`].
//!
//! Text state is split across two `Rc<RefCell<>>`s that the backend
//! and renderer share:
//!
//! - [`FontSystem`] (the font database, instances and fallback). Owned via
//!   `Rc<RefCell<FontSystem>>` so the framework-side `create_text`
//!   path (running inside backend methods) and the GPU-side
//!   `render_text` (running inside the wgpu render pass) can both
//!   reach it.
//! - [`TextStore`] — the `HashMap<LayoutNode, BufferEntry>` of
//!   per-node buffers. Owned via `Rc<RefCell<TextStore>>` for the
//!   same reason.
//!
//! Splitting these two stores out of `WgpuBackend` lets the Taffy
//! measure closure capture `Weak` handles and `borrow_mut` them
//! safely.

use std::collections::{HashMap, HashSet};

use render_text::{
    fontdb, Align as GAlign, Attrs, Buffer, Color as GColor, Family, FontSystem, Metrics,
    Stretch as GStretch, Style as GStyle, Weight as GWeight, Wrap,
};
use runtime_layout::LayoutNode;
use runtime_shared::{FontStyle, FontWeight, TextAlign, TextTransform};

/// How text lines break: between words only, and a word wider than its
/// line overflows it, as CSS's default `overflow-wrap: normal` does on
/// web. Not `WordOrGlyph`: that splits a long word across lines
/// ("NOTIFICATIO / NS" in a narrow table header) where every browser
/// keeps it whole. Text areas override this with [`Wrap::None`].
pub const TEXT_WRAP: Wrap = Wrap::Word;

/// Per-text-node state held in [`TextStore`].
///
/// `content` + `attrs` are duplicated alongside the shaped `buffer`
/// so style updates (font_size, font_family, font_weight,
/// font_style) can re-shape against the most recent text without
/// the backend having to hand us the content + attrs every time —
/// `apply_style` doesn't otherwise need the text content, and
/// stylesheets-only changes (theme swap, animated state overlay)
/// would have to re-route the buffer's text through the API
/// otherwise.
pub struct BufferEntry {
    pub buffer: Buffer,
    pub font_size: f32,
    pub content: String,
    pub attrs: TextAttrs,
    /// `Some` for styled-text nodes (`TextOps::create_styled_text`):
    /// the resolved per-run deltas, kept so every re-shape path
    /// (`set_attrs` base change, theme re-realize) rebuilds the buffer
    /// via `set_rich_text` instead of flattening to plain text. The
    /// span index is stamped into each glyph's `metadata`, which is
    /// how the renderer finds run background rects at stage time.
    pub rich: Option<Vec<RichSpan>>,
    /// Whether the text has been shaped into `buffer`. A new buffer is
    /// left empty until it is first measured or laid out
    /// ([`TextStore::shape_pending`]): `apply_style` sets the node's real
    /// size and face right after `create`, and shaping at the
    /// placeholder size first doubled the cost of every text a
    /// virtualized list mounts as it scrolls. Until then `content`,
    /// `attrs`, `font_size` and `rich` hold what will be shaped, and the
    /// buffer's own settings (metrics, wrap, width, alignment) are kept
    /// current, which is cheap on an empty buffer.
    pub(crate) shaped: bool,
    /// Icons a button draws beside this label, each 1em square and one
    /// [`BUTTON_ICON_GAP_EM`] from its neighbour. Every measure of the node
    /// includes the room they take, and the label wraps in what is left.
    pub(crate) icon_slots: u8,
}

/// Space between a button's icons and its label, in ems of the label's font:
/// the `gap` of web's `css::BUTTON_CONTENT_STYLE`.
pub(crate) const BUTTON_ICON_GAP_EM: f32 = 0.4;

impl BufferEntry {
    /// The width the icons and their gaps add to the label.
    pub(crate) fn icons_width(&self) -> f32 {
        f32::from(self.icon_slots) * self.font_size * (1.0 + BUTTON_ICON_GAP_EM)
    }

    /// `(width, height)` of the icons-and-label row around a label of the
    /// given size. An empty label is a zero-sized box that still has its gap,
    /// as web's empty `<span>` does.
    fn row_size(&self, label: (f32, f32)) -> (f32, f32) {
        if self.icon_slots == 0 {
            return (label.0.ceil(), label.1.ceil());
        }
        let (w, h) = if self.content.is_empty() { (0.0, 0.0) } else { label };
        ((w.ceil() + self.icons_width()).ceil(), h.max(self.font_size).ceil())
    }
}

/// One resolved styled-run for the GPU text engine. Colors are
/// resolved sRGB at realize time (theme swaps re-realize through
/// `TextOps::update_styled_text`).
#[derive(Clone, Debug, Default)]
pub struct RichSpan {
    pub text: String,
    pub family: Option<RichFamily>,
    pub weight: Option<FontWeight>,
    pub size: Option<f32>,
    /// Foreground, resolved sRGB 0-255.
    pub color: Option<[u8; 4]>,
    /// Background, resolved sRGB 0.0-1.0 — painted by the renderer as
    /// a rect behind the span's glyphs.
    pub background: Option<[f32; 4]>,
    /// Italic delta for this run.
    pub style: Option<runtime_shared::FontStyle>,
    /// Underline, painted by the renderer as rect(s) below the
    /// baseline off the same glyph geometry the background chips use.
    /// `None` in the
    /// colour means "the run's own foreground".
    pub underline: Option<(runtime_shared::UnderlineStyle, Option<[f32; 4]>)>,
    /// A line through the run in its own foreground, painted like the
    /// underline: a rect per line the run wraps onto.
    pub strike: bool,
    /// The run is a link to this target (`TextRun::link`). The host
    /// hit-tests it through the glyphs' span index ([`TextStore::link_at`]).
    pub link: Option<String>,
}

/// Family choice for one rich span: a generic role, or a font stack
/// resolved against the loaded faces at shape time ([`resolve_stack`]).
#[derive(Clone, Debug)]
pub enum RichFamily {
    Monospace,
    SansSerif,
    Serif,
    /// A CSS font stack (or one typeface's family name).
    Stack(String),
}

impl RichFamily {
    fn to_family<'a>(&'a self, db: &fontdb::Database) -> Family<'a> {
        match self {
            RichFamily::Monospace => Family::Monospace,
            RichFamily::SansSerif => Family::SansSerif,
            RichFamily::Serif => Family::Serif,
            RichFamily::Stack(stack) => resolve_stack(stack, db),
        }
    }
}

/// The family a CSS font stack resolves to: the first entry that is a
/// generic (`monospace`, `system-ui`, …) or names a loaded face. With
/// none, the generic sans-serif.
///
/// Not the raw stack as one name: no face is called
/// "ui-monospace, Menlo, monospace", so the whole stack would miss and
/// fall to the generic.
pub fn resolve_stack<'a>(stack: &'a str, db: &fontdb::Database) -> Family<'a> {
    use runtime_shared::font_stack::{parse, StackEntry};
    for entry in parse(stack) {
        match entry {
            StackEntry::Monospace => return Family::Monospace,
            StackEntry::SansSerif => return Family::SansSerif,
            StackEntry::Serif => return Family::Serif,
            StackEntry::Named(name) if face_loaded(db, name) => return Family::Name(name),
            StackEntry::Named(_) => {}
        }
    }
    Family::SansSerif
}

fn face_loaded(db: &fontdb::Database, name: &str) -> bool {
    db.faces().any(|f| f.families.iter().any(|(n, _)| n.eq_ignore_ascii_case(name)))
}

/// Faces tried, in order, for each generic family. fontdb's own defaults
/// (Arial, Times New Roman, Courier New) are often not loaded, and a
/// generic that names no loaded face matches nothing. Inter is bundled,
/// so sans-serif always resolves.
const SANS_SERIF_FACES: &[&str] = &[
    "System Font", ".SF NS", "Segoe UI", "Roboto", "Noto Sans", "Cantarell", "DejaVu Sans",
    "Helvetica Neue", "Helvetica", "Arial", "Inter",
];
/// The bundled JetBrains Mono subset comes last, so an installed system
/// face wins wherever the scan finds one.
const MONOSPACE_FACES: &[&str] = &[
    "SF Mono", "Menlo", "Monaco", "Cascadia Mono", "Consolas", "DejaVu Sans Mono",
    "Liberation Mono", "Noto Sans Mono", "Courier New", BUNDLED_MONO_FAMILY,
];

/// Family name of the bundled monospace face
/// (`assets/fonts/JetBrainsMonoNL-Regular-subset.ttf`).
pub const BUNDLED_MONO_FAMILY: &str = "JetBrains Mono NL";

/// The bundled JetBrains Mono NL subset (SIL Open Font License 1.1, see
/// `assets/fonts/LICENSE-JetBrainsMono.txt`; how it was cut is in
/// `assets/fonts/JetBrainsMono-subset.md`). Behind the `bundled-mono`
/// feature: the hosts with no system fixed-pitch face to find (the web
/// canvas, the iOS and Android GPU shells) turn it on, and desktop hosts
/// use the face their system scan finds. 37 KB.
#[cfg(feature = "bundled-mono")]
pub const BUNDLED_MONO_BYTES: &[u8] =
    include_bytes!("../assets/fonts/JetBrainsMonoNL-Regular-subset.ttf");

/// Load the engine's bundled faces into `db` (Inter always, the mono
/// subset with `bundled-mono`), then point the generic families at loaded
/// faces. `Host::new` runs it before anything shapes.
pub fn load_bundled_fonts(db: &mut fontdb::Database) {
    db.load_font_data(crate::host::DEFAULT_FONT_BYTES.to_vec());
    #[cfg(feature = "bundled-mono")]
    db.load_font_data(BUNDLED_MONO_BYTES.to_vec());
    install_generic_families(db);
}
const SERIF_FACES: &[&str] = &[
    "New York", "Times New Roman", "Times", "Georgia", "DejaVu Serif", "Noto Serif",
    "Liberation Serif",
];

/// Point fontdb's generic families at faces that are loaded: the first of
/// each candidate list present in `db`. Call once the database holds its
/// fonts (system scan plus the bundled Inter). A generic with no loaded
/// candidate keeps fontdb's default.
pub fn install_generic_families(db: &mut fontdb::Database) {
    let first = |db: &fontdb::Database, list: &[&str]| {
        list.iter().find(|n| face_loaded(db, n)).map(|n| n.to_string())
    };
    if let Some(name) = first(db, SANS_SERIF_FACES) {
        db.set_sans_serif_family(name);
    }
    if let Some(name) = first(db, MONOSPACE_FACES) {
        db.set_monospace_family(name);
    }
    if let Some(name) = first(db, SERIF_FACES) {
        db.set_serif_family(name);
    }
}

/// Render-side projection of font attributes derived from the
/// stylesheet's `font_family` / `font_weight` / `font_style`. Cached
/// per-node so we can re-shape the buffer when font_size changes
/// without losing the family/weight/style picked at the previous
/// `apply_style`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextAttrs {
    /// The author's `font_family`: a CSS stack, or a typeface's family
    /// name (loaded via `register_asset`), resolved at shape time by
    /// [`resolve_stack`]. `None` is the generic sans-serif.
    pub family: Option<String>,
    pub weight: FontWeight,
    pub style: FontStyle,
    /// Text alignment. Stored here (rather than as a per-fragment
    /// x-offset at stage time) because the buffer aligns each line on
    /// its own: multi-line text gets per-line centering within the
    /// buffer's width, which a single offset on the whole buffer
    /// can't reproduce.
    pub align: TextAlign,
    /// CSS `line-height` in px. `None` is `normal`: the primary face's
    /// own line spacing (see [`normal_line_height`]).
    pub line_height: Option<f32>,
    /// CSS `letter-spacing` in px, added after every glyph.
    pub letter_spacing: f32,
    /// CSS `text-transform`. Applied to the shaped string only; the
    /// entry's `content` keeps what the author wrote.
    pub transform: TextTransform,
    /// `max_lines`: the most lines laid out, the last one shown ending in
    /// "…" when text was cut (`Buffer::set_max_lines`). `None` (or `0`):
    /// no limit.
    pub max_lines: Option<usize>,
}

/// `line-height: normal` when the face can't be read: what browsers
/// use for most system fonts.
const FALLBACK_NORMAL_LINE_HEIGHT: f32 = 1.2;

/// CSS `line-height: normal` for `attrs` at `font_size`: the primary
/// face's ascent + descent + line gap at that size's instance, which is
/// what browsers use.
pub fn normal_line_height(font_system: &mut FontSystem, attrs: &Attrs<'_>, font_size: f32) -> f32 {
    font_system
        .query(&attrs.family, attrs.weight, attrs.style)
        .and_then(|id| font_system.font(id, attrs.weight, font_size))
        .map_or(font_size * FALLBACK_NORMAL_LINE_HEIGHT, |font| font.normal_line_height(font_size))
}

/// The buffer metrics for `attrs` at `font_size`: the author's line
/// height, or the face's `normal` one.
fn line_metrics(font_system: &mut FontSystem, attrs: &TextAttrs, font_size: f32) -> Metrics {
    let line_height = match attrs.line_height {
        Some(px) => px,
        None => {
            let shaped = attrs.to_attrs(font_system.db());
            normal_line_height(font_system, &shaped, font_size)
        }
    };
    Metrics::new(font_size, line_height)
}

/// [`runtime_shared::FontMetrics`] for `spec`, through the same family
/// resolution, shaping and `line-height: normal` the text primitive uses
/// (`resolve_stack`, `TextAttrs::shaping`, [`line_metrics`]), so the
/// numbers match a laid-out `text`.
pub fn font_metrics(
    font_system: &mut FontSystem,
    spec: &runtime_shared::FontSpec,
) -> Option<runtime_shared::FontMetrics> {
    let attrs = TextAttrs {
        family: Some(family_stack(&spec.family)),
        weight: spec.weight,
        style: spec.style,
        ..Default::default()
    };
    let size = spec.size;
    let metrics = line_metrics(font_system, &attrs, size);
    let mut buffer = Buffer::new(font_system, metrics);
    let shaped = attrs.shaping(font_system.db(), size);
    buffer.set_text(font_system, "M", &shaped);
    buffer.set_size(font_system, None, None);
    let run = buffer.layout_runs().next()?;
    let advance = run.line_w;
    let font_id = run.glyphs.first()?.font.id;
    let (family, monospace) = {
        let face = font_system.db().face(font_id)?;
        (face.families.first().map(|(n, _)| n.clone()).unwrap_or_default(), face.monospaced)
    };
    let font = font_system.font(font_id, font_weight_to_attrs(spec.weight), size)?;
    let per_px = size / font.units_per_em;
    Some(runtime_shared::FontMetrics::new(
        advance,
        metrics.line_height,
        font.ascent * per_px,
        font.descent * per_px,
        monospace,
        family,
    ))
}

impl TextAttrs {
    /// [`Self::to_attrs`] plus the letter spacing, which the buffer
    /// takes in ems of `font_size`.
    pub fn shaping<'a>(&'a self, db: &fontdb::Database, font_size: f32) -> Attrs<'a> {
        let attrs = self.to_attrs(db);
        if self.letter_spacing != 0.0 && font_size > 0.0 {
            attrs.letter_spacing(self.letter_spacing / font_size)
        } else {
            attrs
        }
    }

    /// The shaping `Attrs`, the family resolved against the faces
    /// loaded in `db`.
    pub fn to_attrs<'a>(&'a self, db: &fontdb::Database) -> Attrs<'a> {
        let family = match &self.family {
            Some(stack) => resolve_stack(stack, db),
            None => Family::SansSerif,
        };
        Attrs::new()
            .family(family)
            .weight(font_weight_to_attrs(self.weight))
            .style(font_style_to_attrs(self.style))
            .stretch(GStretch::Normal)
    }
}

pub(crate) fn font_weight_to_attrs(w: FontWeight) -> GWeight {
    match w {
        FontWeight::Thin => GWeight::THIN,
        FontWeight::ExtraLight => GWeight::EXTRA_LIGHT,
        FontWeight::Light => GWeight::LIGHT,
        FontWeight::Normal => GWeight::NORMAL,
        FontWeight::Medium => GWeight::MEDIUM,
        FontWeight::SemiBold => GWeight::SEMIBOLD,
        FontWeight::Bold => GWeight::BOLD,
        FontWeight::ExtraBold => GWeight::EXTRA_BOLD,
        FontWeight::Black => GWeight::BLACK,
    }
}

pub(crate) fn font_style_to_attrs(s: FontStyle) -> GStyle {
    match s {
        FontStyle::Normal => GStyle::Normal,
        FontStyle::Italic => GStyle::Italic,
    }
}

/// The font stack `family` resolves through ([`resolve_stack`]): a
/// typeface's declared name then its fallback generic
/// (`crate::typefaces::stack`), any other family's stack as written.
pub(crate) fn family_stack(family: &runtime_shared::FontFamily) -> String {
    match family {
        runtime_shared::FontFamily::Typeface(tf) => crate::typefaces::stack(tf),
        other => other.as_stack().to_string(),
    }
}

/// Translate the framework's `TextAlign` into the buffer's `Align`.
/// `Left` returns `None` so each paragraph starts at its direction's
/// start (left for LTR, right for RTL); the other variants pin to a
/// specific side.
pub fn text_align_to_buffer(a: TextAlign) -> Option<GAlign> {
    match a {
        TextAlign::Left => None,
        TextAlign::Right => Some(GAlign::Right),
        TextAlign::Center => Some(GAlign::Center),
        TextAlign::Justify => Some(GAlign::Justified),
    }
}


/// Shared text-buffer store. Both the backend (writer) and
/// the renderer + measure-fn closures (readers) hold an
/// `Rc<RefCell<TextStore>>` to this.
pub struct TextStore {
    pub buffers: HashMap<LayoutNode, BufferEntry>,
    /// Nodes whose buffer is a text area's: as wide as the field, which is what
    /// each line wraps (or not) and aligns within. See
    /// [`TextStore::sync_text_area_widths`].
    text_areas: HashSet<LayoutNode>,
    /// Nodes whose size comes from a text measure (text, button labels).
    /// See [`TextStore::shape_to_laid_out_widths`].
    flowed: HashSet<LayoutNode>,
    /// Buffers created and not shaped yet ([`BufferEntry::shaped`]).
    unshaped: HashSet<LayoutNode>,
}

impl TextStore {
    pub fn new() -> Self {
        Self {
            buffers: HashMap::new(),
            text_areas: HashSet::new(),
            flowed: HashSet::new(),
            unshaped: HashSet::new(),
        }
    }

    /// Make `id`'s buffer a text area's. With `wrap` its lines wrap at the
    /// width [`Self::sync_text_area_widths`] (and the area's measure) gives it,
    /// at word boundaries and inside a word too long for a line, as a browser's
    /// `<textarea>` does; without, each hard line runs on past the field (code).
    /// Either way each line aligns inside that width.
    pub fn mark_text_area(&mut self, font_system: &mut FontSystem, id: LayoutNode, wrap: bool) {
        if let Some(entry) = self.buffers.get_mut(&id) {
            entry.buffer.set_wrap(font_system, if wrap { Wrap::WordOrGlyph } else { Wrap::None });
            self.text_areas.insert(id);
        }
    }

    /// Give each text area's buffer the width `inner_width` reports. A buffer with
    /// no width has nothing to align a line in. Laid-out widths only exist once the
    /// frame's layout has run, so the renderer calls this ahead of its walk.
    pub fn sync_text_area_widths(
        &mut self,
        font_system: &mut FontSystem,
        inner_width: impl Fn(LayoutNode) -> f32,
    ) {
        for id in &self.text_areas {
            let Some(entry) = self.buffers.get_mut(id) else { continue };
            let width = inner_width(*id);
            if entry.buffer.size().0 != Some(width) {
                entry.buffer.set_size(font_system, Some(width), None);
            }
        }
    }

    /// Build a new buffer for `id` with `content` at `font_size`,
    /// shaped against `font_system`. Replaces any existing entry.
    /// Initial attrs are the default fallback (SansSerif, Normal,
    /// Normal); `apply_style` calls `set_attrs` immediately after
    /// to swap in the resolved family/weight/style.
    pub fn create(
        &mut self,
        font_system: &mut FontSystem,
        id: LayoutNode,
        content: &str,
        font_size: f32,
    ) {
        let _t = crate::phase_timer::PhaseTimer::start("text_create");
        let attrs = TextAttrs::default();
        let metrics = line_metrics(font_system, &attrs, font_size);
        let mut buffer = Buffer::new(font_system, metrics);
        buffer.set_wrap(font_system, TEXT_WRAP);
        buffer.set_align(font_system, text_align_to_buffer(attrs.align));
        self.buffers.insert(
            id,
            BufferEntry {
                buffer,
                font_size,
                content: content.to_string(),
                attrs,
                rich: None,
                shaped: false,
                icon_slots: 0,
            },
        );
        self.unshaped.insert(id);
    }

    /// Build a new RICH buffer for `id`: one shaped paragraph whose
    /// spans carry per-run family/weight/size/color deltas over the
    /// node's base attrs. Replaces any existing entry. Mirrors
    /// [`TextStore::create`]; `apply_style` swaps the base attrs in
    /// right after via `set_attrs`, which re-shapes rich-aware.
    pub fn create_rich(
        &mut self,
        font_system: &mut FontSystem,
        id: LayoutNode,
        spans: Vec<RichSpan>,
        font_size: f32,
    ) {
        let _t = crate::phase_timer::PhaseTimer::start("text_create_rich");
        let attrs = TextAttrs::default();
        let metrics = line_metrics(font_system, &attrs, font_size);
        let mut buffer = Buffer::new(font_system, metrics);
        buffer.set_wrap(font_system, TEXT_WRAP);
        buffer.set_align(font_system, text_align_to_buffer(attrs.align));
        let content: String = spans.iter().map(|sp| sp.text.as_str()).collect();
        self.buffers.insert(
            id,
            BufferEntry {
                buffer,
                font_size,
                content,
                attrs,
                rich: Some(spans),
                shaped: false,
                icon_slots: 0,
            },
        );
        self.unshaped.insert(id);
    }

    /// Replace a rich buffer's spans (theme re-realize / direct
    /// update). No-op for ids that were never rich-created — a plain
    /// text node's content updates route through `set_text`.
    pub fn set_rich(&mut self, font_system: &mut FontSystem, id: LayoutNode, spans: Vec<RichSpan>) {
        let _t = crate::phase_timer::PhaseTimer::start("text_set_rich");
        if let Some(entry) = self.buffers.get_mut(&id) {
            entry.content = spans.iter().map(|sp| sp.text.as_str()).collect();
            if !entry.shaped {
                entry.rich = Some(spans);
                return;
            }
            shape_rich(
                &mut entry.buffer,
                font_system,
                &spans,
                &entry.attrs,
                entry.font_size,
            );
            entry.rich = Some(spans);
        }
    }

    /// The link target of the glyph under `(x, y)`, in the coordinates of
    /// `id`'s text layout (its content box's top-left is the origin). Only
    /// a glyph counts: the space past a line's end or between lines is not
    /// the link. Reads the shaped layout, so `None` before the text has
    /// been laid out once — nothing can be pointed at before it is drawn.
    pub fn link_at(&self, id: LayoutNode, x: f32, y: f32) -> Option<&str> {
        let entry = self.buffers.get(&id)?;
        let rich = entry.rich.as_ref()?;
        if !rich.iter().any(|sp| sp.link.is_some()) {
            return None;
        }
        for run in entry.buffer.layout_runs() {
            if y < run.line_top || y >= run.line_top + run.line_height {
                continue;
            }
            let glyph = run.glyphs.iter().find(|g| x >= g.x && x < g.x + g.w)?;
            return rich.get(glyph.metadata)?.link.as_deref();
        }
        None
    }

    /// Each link run's target, text and the rects its glyphs cover (one
    /// per line it wraps onto), in `id`'s text-layout coordinates — what
    /// the accessibility tree exposes as link elements.
    pub fn link_rects(&self, id: LayoutNode) -> Vec<(usize, [f32; 4])> {
        let Some(entry) = self.buffers.get(&id) else { return Vec::new() };
        let Some(rich) = entry.rich.as_ref() else { return Vec::new() };
        let mut out: Vec<(usize, [f32; 4])> = Vec::new();
        for run in entry.buffer.layout_runs() {
            for g in run.glyphs.iter() {
                if rich.get(g.metadata).is_none_or(|sp| sp.link.is_none()) {
                    continue;
                }
                match out.last_mut() {
                    // The same span continuing on the same line widens
                    // its rect.
                    Some((span, r)) if *span == g.metadata && r[1] == run.line_top => {
                        r[2] = (g.x + g.w) - r[0];
                    }
                    _ => out.push((g.metadata, [g.x, run.line_top, g.w, run.line_height])),
                }
            }
        }
        out
    }

    /// The text of rich span `span` of `id`'s buffer.
    pub fn span_text(&self, id: LayoutNode, span: usize) -> Option<&str> {
        Some(self.buffers.get(&id)?.rich.as_ref()?.get(span)?.text.as_str())
    }

    /// Replace the text of `id`'s buffer. No-op if `id` isn't in
    /// the store (the node was dropped before this update fired).
    pub fn set_text(&mut self, font_system: &mut FontSystem, id: LayoutNode, content: &str) {
        let _t = crate::phase_timer::PhaseTimer::start("text_set_text");
        if let Some(entry) = self.buffers.get_mut(&id) {
            // A plain-text write onto a rich node replaces the runs
            // wholesale (robot `set_text`, etc.) — matching the DOM
            // backend, where `set_text_content` drops the run spans.
            entry.rich = None;
            entry.content = content.to_string();
            if !entry.shaped {
                return;
            }
            let shaped = entry.attrs.shaping(font_system.db(), entry.font_size);
            entry.buffer.set_text(font_system, &entry.attrs.transform.apply(content), &shaped);
        }
    }

    /// Set how many icons sit beside `id`'s label (see
    /// [`BufferEntry::icon_slots`]). The caller dirties the layout node.
    pub(crate) fn set_icon_slots(&mut self, id: LayoutNode, slots: u8) {
        if let Some(entry) = self.buffers.get_mut(&id) {
            entry.icon_slots = slots;
        }
    }

    /// Reset the metrics on `id`'s buffer. Called when the framework
    /// re-applies a style that changed `font_size`.
    pub fn set_font_size(&mut self, font_system: &mut FontSystem, id: LayoutNode, font_size: f32) {
        let _t = crate::phase_timer::PhaseTimer::start("text_set_font_size");
        if let Some(entry) = self.buffers.get_mut(&id) {
            let metrics = line_metrics(font_system, &entry.attrs, font_size);
            entry.buffer.set_metrics(font_system, metrics);
            entry.font_size = font_size;
        }
    }

    /// Re-shape `id`'s buffer with new font attributes (family /
    /// weight / style). The text content + size are preserved.
    /// Called from `apply_style` after the stylesheet resolves —
    /// stylesheet-only changes (theme swap, state overlay flip)
    /// re-shape through this without needing to re-issue the
    /// `create_text` content payload.
    pub fn set_attrs(&mut self, font_system: &mut FontSystem, id: LayoutNode, attrs: TextAttrs) {
        let _t = crate::phase_timer::PhaseTimer::start("text_set_attrs");
        if let Some(entry) = self.buffers.get_mut(&id) {
            if entry.attrs == attrs {
                return;
            }
            let reshape = entry.attrs.family != attrs.family
                || entry.attrs.weight != attrs.weight
                || entry.attrs.style != attrs.style
                || entry.attrs.letter_spacing != attrs.letter_spacing
                || entry.attrs.transform != attrs.transform;
            let remetric = entry.attrs.line_height != attrs.line_height
                || entry.attrs.family != attrs.family
                || entry.attrs.weight != attrs.weight
                || entry.attrs.style != attrs.style;
            entry.attrs = attrs;
            entry.buffer.set_align(font_system, text_align_to_buffer(entry.attrs.align));
            entry.buffer.set_max_lines(font_system, entry.attrs.max_lines);
            if remetric {
                let metrics = line_metrics(font_system, &entry.attrs, entry.font_size);
                entry.buffer.set_metrics(font_system, metrics);
            }
            if reshape && entry.shaped {
                // Font family / weight / style affect glyph
                // selection — re-shape the text against the new
                // attrs. Rich buffers re-shape through their spans
                // so run deltas survive a base-style change.
                if let Some(spans) = entry.rich.take() {
                    shape_rich(
                        &mut entry.buffer,
                        font_system,
                        &spans,
                        &entry.attrs,
                        entry.font_size,
                    );
                    entry.rich = Some(spans);
                } else {
                    let shaped = entry.attrs.shaping(font_system.db(), entry.font_size);
                    entry.buffer.set_text(font_system, &entry.attrs.transform.apply(&entry.content), &shaped);
                }
            }
        }
    }

    /// Shape every buffer not shaped yet (see [`BufferEntry::shaped`]).
    /// The layout pass calls this before it measures anything.
    pub fn shape_pending(&mut self, font_system: &mut FontSystem) {
        let _t = crate::phase_timer::PhaseTimer::start("text_shape_pending");
        for id in std::mem::take(&mut self.unshaped) {
            if let Some(entry) = self.buffers.get_mut(&id) {
                shape_entry(font_system, entry);
            }
        }
    }

    /// Shape `id`'s buffer now if it has not been shaped yet.
    pub fn ensure_shaped(&mut self, font_system: &mut FontSystem, id: LayoutNode) {
        if let Some(entry) = self.buffers.get_mut(&id) {
            shape_entry(font_system, entry);
        }
    }

    /// Drop a buffer (called from `clear_children` /
    /// `on_node_unstyled` so the store doesn't leak entries past
    /// the node's lifetime).
    pub fn remove(&mut self, id: LayoutNode) {
        self.buffers.remove(&id);
        self.text_areas.remove(&id);
        self.flowed.remove(&id);
        self.unshaped.remove(&id);
    }

    /// Mark `id`'s buffer as one a text measure sizes, so
    /// [`Self::shape_to_laid_out_widths`] wraps it at its laid-out width.
    pub fn mark_flowed(&mut self, id: LayoutNode) {
        self.flowed.insert(id);
    }

    /// Shape each measured buffer at the width its node was laid out to.
    ///
    /// The measure closure shapes the buffer at whatever width it is
    /// asked about, but the layout tree caches each answer per width, so
    /// a width it has seen before is answered without reshaping. The
    /// buffer is then left at the last width the tree *missed* on (a
    /// narrower probe, or the width before a resize), not the one the
    /// node settled on: "Browse components" laid out 146px wide but
    /// drawn wrapped at a narrower probe, its second word cut off below
    /// the box. Laid-out widths exist only once layout has run, so the
    /// renderer calls this after its layout pass and before it draws.
    /// `width_of` gives a node's content width; `None` or a width of 0
    /// (a node not laid out, or collapsed) leaves the buffer as it is.
    pub fn shape_to_laid_out_widths(
        &mut self,
        font_system: &mut FontSystem,
        width_of: impl Fn(LayoutNode) -> Option<f32>,
    ) {
        let _t = crate::phase_timer::PhaseTimer::start("text_shape_to_laid_out_widths");
        for id in &self.flowed {
            let Some(entry) = self.buffers.get_mut(id) else { continue };
            let Some(width) = width_of(*id).filter(|w| *w > 0.0) else { continue };
            let width = (width - entry.icons_width()).max(0.0);
            if entry.buffer.size().0 != Some(width) {
                entry.buffer.set_size(font_system, Some(width), None);
            }
        }
    }

    /// Re-shape `id`'s buffer against a width constraint and return
    /// the wrapped extent. Used by the Taffy measure closure.
    /// Measure the text wrapped to `max_width` (`None` = unbounded, a
    /// single line). This is the **max-content** / definite-width path:
    /// Taffy's resolved or unconstrained width, wrapped by [`TEXT_WRAP`]
    /// as the render pass draws it.
    pub fn measure(
        &mut self,
        font_system: &mut FontSystem,
        id: LayoutNode,
        max_width: Option<f32>,
    ) -> (f32, f32) {
        let _t = crate::phase_timer::PhaseTimer::start("text_measure");
        let Some(entry) = self.buffers.get_mut(&id) else {
            return (0.0, 0.0);
        };
        shape_entry(font_system, entry);
        let max_width = max_width.map(|w| (w - entry.icons_width()).max(0.0));
        entry.buffer.set_size(font_system, max_width, None);
        let mut w: f32 = 0.0;
        let mut h: f32 = 0.0;
        for run in entry.buffer.layout_runs() {
            w = w.max(run.line_w);
            h = h.max(run.line_top + run.line_height);
        }
        entry.row_size((w, h))
    }

    /// **Min-content** width: the widest the text could need if it
    /// wrapped at every legal break — i.e. the longest single word (the
    /// longest unbreakable run). This is the value CSS uses as a flex/grid
    /// item's automatic minimum, so Taffy knows the text can't shrink past
    /// it. Returning max-content here instead would hide the real floor:
    /// with `min-width:0` items the layout would shrink the text to width
    /// 0, forcing per-glyph wrapping (tall 1-char columns).
    ///
    /// Probe at width 0: under [`TEXT_WRAP`] every word lands on its own
    /// line and none breaks, so the widest line is the longest word.
    pub fn measure_min_content(
        &mut self,
        font_system: &mut FontSystem,
        id: LayoutNode,
    ) -> (f32, f32) {
        let _t = crate::phase_timer::PhaseTimer::start("text_measure_min_content");
        let Some(entry) = self.buffers.get_mut(&id) else {
            return (0.0, 0.0);
        };
        shape_entry(font_system, entry);
        entry.buffer.set_size(font_system, Some(0.0), None);
        let mut w: f32 = 0.0;
        let mut line_h: f32 = entry.buffer.metrics().line_height;
        for run in entry.buffer.layout_runs() {
            w = w.max(run.line_w);
            line_h = run.line_height;
        }
        // Re-shape unbounded, so a min-content probe never leaves the
        // buffer shaped at width 0 (one word per line). Taffy is free to
        // call this as a node's LAST measure; the renderer draws whatever
        // the buffer was last shaped to, so a collapsed leftover would
        // render one word per line. Re-shaping here makes the probe
        // state-neutral.
        entry.buffer.set_size(font_system, None, None);
        // Min-content height is one line tall (the cross-axis size is
        // recomputed once the real width is known).
        entry.row_size((w, line_h))
    }
}

/// Resolve a framework `TextRun` list into engine [`RichSpan`]s:
/// tokenized colors resolve against the CURRENT theme (which is why
/// theme swaps re-enter here via `TextOps::update_styled_text`),
/// families classify to generic roles, sizes flatten to px.
pub fn resolve_rich_spans(runs: &[runtime_shared::TextRun]) -> Vec<RichSpan> {
    runs.iter()
        .map(|run| {
            let style = run.style.as_ref();
            let family = style
                .and_then(|s| s.font_family.as_ref())
                .and_then(RichFamily::classify);
            let color = style.and_then(|s| s.color.as_ref()).map(|t| {
                let [r, g, b, a] = crate::style_convert::parse_color(&t.resolve());
                [
                    (r * 255.0) as u8,
                    (g * 255.0) as u8,
                    (b * 255.0) as u8,
                    (a * 255.0) as u8,
                ]
            });
            let background = style
                .and_then(|s| s.background.as_ref())
                .map(|t| crate::style_convert::parse_color(&t.resolve()));
            let size = style
                .and_then(|s| s.font_size.as_ref())
                .and_then(|t| match t.resolve() {
                    runtime_shared::Length::Px(px) if px > 0.0 => Some(px),
                    _ => None,
                });
            let underline = style.and_then(|s| s.underline.as_ref()).map(|u| {
                (
                    u.style,
                    u.color
                        .as_ref()
                        .map(|t| crate::style_convert::parse_color(&t.resolve())),
                )
            });
            RichSpan {
                text: run.text.clone(),
                family,
                weight: style.and_then(|s| s.font_weight),
                size,
                color,
                background,
                style: style.and_then(|s| s.font_style),
                underline,
                strike: style.is_some_and(|s| s.strikes()),
                link: run.link.clone(),
            }
        })
        .collect()
}

impl RichFamily {
    /// A stack that opens with a generic is that generic; any other
    /// stack (and a `Typeface`'s family name) is kept whole and resolved
    /// against the loaded faces at shape time ([`resolve_stack`]), so a
    /// named face that isn't installed gives way to the next entry.
    pub fn classify(f: &runtime_shared::FontFamily) -> Option<RichFamily> {
        use runtime_shared::font_stack::{parse, StackEntry};
        match f {
            runtime_shared::FontFamily::Typeface(tf) => Some(RichFamily::Stack(crate::typefaces::stack(tf))),
            runtime_shared::FontFamily::Monospace => Some(RichFamily::Monospace),
            runtime_shared::FontFamily::System(stack) => Some(match parse(stack).first()? {
                StackEntry::Monospace => RichFamily::Monospace,
                StackEntry::SansSerif => RichFamily::SansSerif,
                StackEntry::Serif => RichFamily::Serif,
                StackEntry::Named(_) => RichFamily::Stack(stack.clone()),
            }),
        }
    }
}

/// Shape a rich buffer: base attrs for plain spans, deltas layered
/// for styled ones. The span INDEX rides each glyph's `metadata` so
/// the renderer can find run boundaries (background rects) in the
/// laid-out glyphs.
/// Shape an entry's text into its buffer if it has not been yet, with the
/// attrs and size it holds now.
fn shape_entry(font_system: &mut FontSystem, entry: &mut BufferEntry) {
    if entry.shaped {
        return;
    }
    entry.shaped = true;
    if let Some(spans) = entry.rich.take() {
        shape_rich(&mut entry.buffer, font_system, &spans, &entry.attrs, entry.font_size);
        entry.rich = Some(spans);
    } else {
        let shaped = entry.attrs.shaping(font_system.db(), entry.font_size);
        entry.buffer.set_text(font_system, &entry.attrs.transform.apply(&entry.content), &shaped);
    }
}

fn shape_rich(
    buffer: &mut Buffer,
    font_system: &mut FontSystem,
    spans: &[RichSpan],
    base: &TextAttrs,
    base_size: f32,
) {
    // A span at its own size gets its own `normal` line height unless
    // the node set one; worked out first, since it needs the font
    // system mutably and the shaping attrs below borrow it.
    let span_lines: Vec<Option<f32>> = spans
        .iter()
        .map(|sp| {
            let px = sp.size?;
            Some(match base.line_height {
                Some(lh) => lh,
                None => {
                    let mut a = base.to_attrs(font_system.db());
                    if let Some(f) = &sp.family {
                        a = a.family(f.to_family(font_system.db()));
                    }
                    if let Some(w) = sp.weight {
                        a = a.weight(font_weight_to_attrs(w));
                    }
                    if let Some(s) = sp.style {
                        a = a.style(font_style_to_attrs(s));
                    }
                    normal_line_height(font_system, &a, px)
                }
            })
        })
        .collect();
    let base_line = line_metrics(font_system, base, base_size).line_height;
    let texts: Vec<std::borrow::Cow<'_, str>> =
        spans.iter().map(|sp| base.transform.apply(&sp.text)).collect();
    let base_attrs = base.shaping(font_system.db(), base_size);
    let shaped_spans: Vec<(&str, Attrs<'_>)> = spans
        .iter()
        .enumerate()
        .map(|(i, sp)| {
            let size = sp.size.unwrap_or(base_size);
            let mut a = base.shaping(font_system.db(), size).metadata(i);
            if let Some(f) = &sp.family {
                a = a.family(f.to_family(font_system.db()));
            }
            if let Some(w) = sp.weight {
                a = a.weight(font_weight_to_attrs(w));
            }
            if let Some(s) = sp.style {
                a = a.style(font_style_to_attrs(s));
            }
            if let (Some(px), Some(line)) = (sp.size, span_lines[i]) {
                a = a.metrics(Metrics::new(px, line));
            } else if sp.family.is_some() || sp.weight.is_some() {
                // A font-delta span keeps the node's size explicitly —
                // per-span metrics also pin the line height so a mono
                // chip doesn't stretch its line.
                a = a.metrics(Metrics::new(base_size, base_line));
            }
            if let Some([r, g, b, alpha]) = sp.color {
                a = a.color(GColor::rgba(r, g, b, alpha));
            }
            (texts[i].as_ref(), a)
        })
        .collect();
    buffer.set_rich_text(font_system, shaped_spans, &base_attrs);
}

/// A clip rectangle for a staged text, in logical px.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextBounds {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// One staged text draw — built per-frame by the renderer walker.
pub struct StagedText<'a> {
    pub buffer: &'a Buffer,
    pub x: f32,
    pub y: f32,
    /// The paragraph's ink, with `opacity` already in its alpha.
    pub color: [f32; 4],
    pub clip: TextBounds,
    /// The alpha the text is composited at: the node's opacity, with its
    /// ancestors' and any press dimming. Glyphs that draw in a colour of
    /// their own (a span's colour, a colour glyph such as an emoji) are
    /// multiplied by it; the paragraph's ink already carries it in
    /// `color`. 1 for text that does not fade.
    pub opacity: f32,
}

impl StagedText<'_> {
    /// Draw this text `opacity` times as opaque: its ink and the glyphs
    /// that draw in a colour of their own alike.
    pub fn fade(&mut self, opacity: f32) {
        self.color[3] *= opacity;
        self.opacity *= opacity;
    }
}

/// The surface a text pass draws into: its size in physical px and the
/// physical px per logical px on each axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextTarget {
    pub size: [u32; 2],
    pub scale: (f32, f32),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout_node() -> LayoutNode {
        runtime_layout::LayoutTree::new().new_node()
    }

    /// Rich creation shapes the full concatenated paragraph and stamps
    /// each glyph's `metadata` with its span index — the invariant the
    /// renderer's background-rect pass depends on. Shapes without a GPU.
    #[test]
    fn create_rich_stamps_span_metadata_on_glyphs() {
        let mut fs = host_font_system();
        let mut store = TextStore::new();
        let id = layout_node();
        store.create_rich(
            &mut fs,
            id,
            vec![
                RichSpan {
                    text: "the ".into(),
                    ..Default::default()
                },
                RichSpan {
                    text: "ui!".into(),
                    family: Some(RichFamily::Monospace),
                    background: Some([0.9, 0.9, 0.9, 1.0]),
                    ..Default::default()
                },
                RichSpan {
                    text: " macro".into(),
                    ..Default::default()
                },
            ],
            14.0,
        );
        store.shape_pending(&mut fs);
        let entry = store.buffers.get(&id).expect("entry created");
        assert_eq!(entry.content, "the ui! macro");
        assert!(entry.rich.is_some());
        let metas: Vec<usize> = entry
            .buffer
            .layout_runs()
            .flat_map(|r| r.glyphs.iter().map(|g| g.metadata).collect::<Vec<_>>())
            .collect();
        // 13 glyphs, spans 0 (4 glyphs), 1 (3 glyphs), 2 (6 glyphs).
        assert_eq!(metas.len(), 13, "one glyph per char: {metas:?}");
        assert_eq!(&metas[0..4], &[0, 0, 0, 0]);
        assert_eq!(&metas[4..7], &[1, 1, 1]);
        assert_eq!(&metas[7..13], &[2, 2, 2, 2, 2, 2]);
    }

    /// A plain `set_text` onto a rich node drops the runs (robot
    /// set_text parity with the DOM backend), and a base-attrs change
    /// re-shapes THROUGH the stored spans so run deltas survive.
    #[test]
    fn set_text_drops_rich_and_set_attrs_preserves_it() {
        let mut fs = host_font_system();
        let mut store = TextStore::new();
        let id = layout_node();
        store.create_rich(
            &mut fs,
            id,
            vec![RichSpan {
                text: "chip".into(),
                family: Some(RichFamily::Monospace),
                ..Default::default()
            }],
            14.0,
        );
        // Base-attrs change keeps the rich spans.
        store.set_attrs(
            &mut fs,
            id,
            TextAttrs {
                weight: FontWeight::Bold,
                ..Default::default()
            },
        );
        assert!(store.buffers.get(&id).unwrap().rich.is_some());
        // Plain-text write drops them.
        store.set_text(&mut fs, id, "plain");
        let entry = store.buffers.get(&id).unwrap();
        assert!(entry.rich.is_none());
        assert_eq!(entry.content, "plain");
    }

    /// The family names of the face the store shapes `text` with under
    /// `attrs` (create, then the style's `set_attrs`, as `apply_style`
    /// does).
    fn shaped_face(fs: &mut FontSystem, attrs: &TextAttrs, text: &str) -> Vec<String> {
        let mut store = TextStore::new();
        let id = layout_node();
        store.create(fs, id, text, 12.0);
        store.set_attrs(fs, id, attrs.clone());
        store.shape_pending(fs);
        let entry = store.buffers.get(&id).expect("entry");
        let font = entry.buffer.layout_runs().next().expect("a run").glyphs[0].font.id;
        fs.db().face(font).expect("face").families.iter().map(|(n, _)| n.clone()).collect()
    }

    /// GPU text takes its widths from the face instance at the text's
    /// own size (`opsz` = CSS px, as browsers set it), through the store.
    /// San Francisco's small instances are wider per em than its display
    /// ones; text laid out at one instance for every size came out about
    /// 6% narrower than web's at body sizes. Skips where San Francisco
    /// isn't installed.
    #[test]
    fn regression_gpu_text_width_follows_optical_size() {
        let mut fs = host_font_system();
        if fs.query(&Family::Name("System Font"), GWeight(600), GStyle::Normal).is_none() {
            return;
        }
        let mut store = TextStore::new();
        let id = layout_node();
        store.create(&mut fs, id, "Light", 13.0);
        store.set_attrs(
            &mut fs,
            id,
            TextAttrs { family: Some("system-ui, -apple-system, sans-serif".into()), weight: FontWeight::SemiBold, ..Default::default() },
        );
        store.shape_pending(&mut fs);
        let per_em = |store: &TextStore| store.buffers[&id].buffer.layout_runs().next().expect("a run").line_w;
        let small = per_em(&store) / 13.0;
        store.set_font_size(&mut fs, id, 40.0);
        let large = per_em(&store) / 40.0;
        assert!(small > large * 1.02, "13px is {small}/em, 40px is {large}/em: one instance for both");
    }

    /// Regression for #2830: a new text was shaped at the placeholder size
    /// in `create`, then again when its style set the real size and face,
    /// so every text a virtualized list mounted while scrolling was shaped
    /// twice. It is shaped once, at its first measure or layout, with
    /// the style it has by then.
    #[test]
    fn regression_new_text_shaped_twice_on_mount() {
        let mut fs = host_font_system();
        let mut store = TextStore::new();
        let id = layout_node();
        store.create(&mut fs, id, "Shaped once", 17.0);
        store.set_font_size(&mut fs, id, 13.0);
        store.set_attrs(&mut fs, id, TextAttrs { weight: FontWeight::Bold, ..Default::default() });
        assert!(!store.buffers[&id].shaped, "nothing is shaped before the text is measured");
        let glyphs: usize = store.buffers[&id].buffer.layout_runs().map(|r| r.glyphs.len()).sum();
        assert_eq!(glyphs, 0, "no glyphs shaped at the placeholder size");
        let (w, _) = store.measure(&mut fs, id, None);
        assert!(w > 0.0);
        let entry = &store.buffers[&id];
        assert!(entry.shaped);
        assert_eq!(entry.buffer.metrics().font_size, 13.0, "shaped at the styled size");
        // Set-up afterwards reshapes at once, as before.
        store.set_text(&mut fs, id, "Changed");
        assert_eq!(store.buffers[&id].buffer.layout_runs().next().unwrap().text, "Changed");
    }

    /// The system database plus the bundled Inter, set up as `Host::new`
    /// does.
    fn host_font_system() -> FontSystem {
        let mut fs = FontSystem::new();
        load_bundled_fonts(fs.db_mut());
        fs
    }

    /// A database with no system scan: only the bundled faces, as on the
    /// web canvas host (wasm has no system fonts).
    #[cfg(feature = "bundled-mono")]
    fn bundled_only_font_system() -> FontSystem {
        let mut db = fontdb::Database::new();
        load_bundled_fonts(&mut db);
        FontSystem::new_with_db(db)
    }

    /// With no system faces, `monospace` (the stack and
    /// `FontFamily::Monospace`) lands on the bundled JetBrains Mono, and
    /// its columns line up: `i` and `M` advance the same. Without it the
    /// generic fell to fontdb's default, the proportional Inter, and a
    /// terminal on the web canvas drew ragged columns.
    #[cfg(feature = "bundled-mono")]
    #[test]
    fn regression_wgpu_monospace_without_system_fonts_was_proportional() {
        let mut fs = bundled_only_font_system();
        assert_eq!(fs.db().family_name(&Family::Monospace), BUNDLED_MONO_FAMILY);
        let attrs = TextAttrs {
            family: Some(runtime_shared::FontFamily::Monospace.as_stack().to_string()),
            ..Default::default()
        };
        assert_eq!(shaped_face(&mut fs, &attrs, "iM"), vec![BUNDLED_MONO_FAMILY.to_string()]);
        let advance = |fs: &mut FontSystem, text: &str| {
            let mut store = TextStore::new();
            let id = layout_node();
            store.create(fs, id, text, 20.0);
            store.set_attrs(
                fs,
                id,
                TextAttrs {
                    family: Some("ui-monospace, SFMono-Regular, Menlo, monospace".into()),
                    ..Default::default()
                },
            );
            store.measure(fs, id, None).0
        };
        let i = advance(&mut fs, "iiiiiiiiii");
        let m = advance(&mut fs, "MMMMMMMMMM");
        assert!(i > 0.0 && (i - m).abs() < 0.01, "i×10 = {i}, M×10 = {m}");
    }

    /// Regression: unstyled and stack-styled text at Medium / SemiBold
    /// shaped with whatever face sorted first at that weight, because the
    /// generic sans-serif named a face that isn't loaded (fontdb's Arial)
    /// and the plain-text path passed the whole CSS stack as one family
    /// name. On a Mac with TeamViewer installed, Medium text drew every
    /// letter from the TeamViewer icon font (the docs header's "component
    /// reference", the stat captions) and SemiBold drew from a Korean
    /// face. Every weight must land on the face the generic names.
    #[test]
    fn regression_wgpu_medium_weight_text_used_an_arbitrary_face() {
        let mut fs = host_font_system();
        let sans = fs.db().family_name(&Family::SansSerif).to_string();
        let mono = fs.db().family_name(&Family::Monospace).to_string();
        assert!(face_loaded(fs.db(), &sans), "sans-serif names a loaded face: {sans}");
        for weight in [FontWeight::Normal, FontWeight::Medium, FontWeight::SemiBold, FontWeight::Bold] {
            let plain = TextAttrs { weight, ..Default::default() };
            let families = shaped_face(&mut fs, &plain, "Components");
            assert!(families.contains(&sans), "{weight:?} sans text shaped with {families:?}, not {sans}");
            if face_loaded(fs.db(), &mono) {
                let stacked = TextAttrs {
                    family: Some("ui-monospace, SFMono-Regular, Menlo, monospace".into()),
                    weight,
                    ..Default::default()
                };
                let families = shaped_face(&mut fs, &stacked, "component reference");
                assert!(families.contains(&mono), "{weight:?} mono stack shaped with {families:?}, not {mono}");
            }
        }
    }

    /// Metrics/text parity: for each spec, 100 × `advance` is within 1 px
    /// of a laid-out text of 100 `M`s in the same style, and `line_height`
    /// is one laid-out line's height. This is what keeps a terminal's grid
    /// in step with the rows it draws.
    #[test]
    fn font_metrics_match_laid_out_text() {
        use runtime_shared::{FontFamily, FontSpec};
        let mut fs = host_font_system();
        let specs = [
            FontSpec { family: FontFamily::Monospace, size: 12.5, ..FontSpec::default() },
            FontSpec { family: FontFamily::System("Inter".into()), size: 16.0, ..FontSpec::default() },
            FontSpec {
                family: FontFamily::System("system-ui".into()),
                size: 20.0,
                weight: FontWeight::Bold,
                ..FontSpec::default()
            },
        ];
        for spec in specs {
            let m = font_metrics(&mut fs, &spec).expect("an answer");
            let mut store = TextStore::new();
            let id = layout_node();
            store.create(&mut fs, id, &"M".repeat(100), spec.size);
            store.set_attrs(
                &mut fs,
                id,
                TextAttrs {
                    family: Some(spec.family.as_stack().to_string()),
                    weight: spec.weight,
                    style: spec.style,
                    ..Default::default()
                },
            );
            let (w, h) = store.measure(&mut fs, id, None);
            assert!((w - 100.0 * m.advance).abs() <= 1.0, "{spec:?}: 100 M = {w}, advance {}", m.advance);
            assert!((h - m.line_height).abs() <= 1.0, "{spec:?}: line {h}, metrics {}", m.line_height);
            assert!(m.ascent > 0.0 && m.descent > 0.0, "{m:?}");
        }
    }

    /// `FontFamily::Monospace` reports a fixed-pitch face, the bundled one
    /// where it is the only mono face loaded.
    #[cfg(feature = "bundled-mono")]
    #[test]
    fn font_metrics_monospace_is_fixed_pitch_on_the_bundled_face() {
        let mut fs = bundled_only_font_system();
        let spec = runtime_shared::FontSpec {
            family: runtime_shared::FontFamily::Monospace,
            size: 14.0,
            ..Default::default()
        };
        let m = font_metrics(&mut fs, &spec).expect("an answer");
        assert!(m.monospace, "{m:?}");
        assert_eq!(m.resolved_family, BUNDLED_MONO_FAMILY);
        // JetBrains Mono's advance is 600 units of 1000.
        assert!((m.advance - 14.0 * 0.6).abs() < 0.05, "{m:?}");
    }

    /// A stack skips named faces that aren't loaded and stops at the
    /// first that is, or at a generic.
    #[test]
    fn resolve_stack_takes_the_first_loaded_entry() {
        let fs = host_font_system();
        let db = fs.db();
        assert_eq!(resolve_stack("NoSuchFace, Inter, serif", db), Family::Name("Inter"));
        assert_eq!(resolve_stack("NoSuchFace, monospace, Inter", db), Family::Monospace);
        assert_eq!(resolve_stack("'NoSuchFace', system-ui", db), Family::SansSerif);
        assert_eq!(resolve_stack("NoSuchFace", db), Family::SansSerif);
    }

    /// `resolve_rich_spans` maps framework runs into engine spans:
    /// tokenized colors resolve to sRGB, the family stack classifies
    /// via its first entry, sizes flatten to px.
    #[test]
    fn resolve_rich_spans_resolves_colors_and_families() {
        use runtime_shared::{Color, TextRun, TextRunStyle, Tokenized};
        let spans = resolve_rich_spans(&[
            TextRun::plain("a "),
            TextRun::styled(
                "b",
                TextRunStyle {
                    font_family: Some(runtime_shared::FontFamily::System(
                        "ui-monospace, Menlo, monospace".into(),
                    )),
                    background: Some(Tokenized::Literal(Color("#ff0000".into()))),
                    ..Default::default()
                },
            ),
        ]);
        assert_eq!(spans.len(), 2);
        assert!(spans[0].family.is_none() && spans[0].background.is_none());
        assert!(matches!(spans[1].family, Some(RichFamily::Monospace)));
        let bg = spans[1].background.unwrap();
        assert!(
            bg[0] > 0.99 && bg[1] < 0.01 && bg[2] < 0.01,
            "red bg, got {bg:?}"
        );
    }

    /// A plain text buffer for `content` at `size`, styled with `attrs`.
    fn styled(fs: &mut FontSystem, content: &str, size: f32, attrs: TextAttrs) -> (TextStore, LayoutNode) {
        let mut store = TextStore::new();
        let id = layout_node();
        store.create(fs, id, content, size);
        store.set_attrs(fs, id, attrs);
        store.shape_pending(fs);
        (store, id)
    }

    /// Bug: every text buffer used a line height of 1.3× its font size,
    /// whatever `line_height` the style set, so every text box had a
    /// different height from web and everything below it drifted.
    #[test]
    fn regression_gpu_ignored_line_height() {
        let mut fs = host_font_system();
        let attrs = TextAttrs { line_height: Some(44.0), ..Default::default() };
        let (mut store, id) = styled(&mut fs, "Title", 40.0, attrs);
        assert_eq!(store.measure(&mut fs, id, None).1, 44.0);
    }

    /// Bug: with no `line_height`, the GPU used 1.3× the font size
    /// where web uses `normal`, the face's own ascent + descent + gap.
    #[test]
    fn regression_gpu_unset_line_height_is_not_normal() {
        let mut fs = host_font_system();
        let (mut store, id) = styled(&mut fs, "Body", 20.0, TextAttrs::default());
        let normal = {
            let attrs = TextAttrs::default();
            let shaped = attrs.to_attrs(fs.db());
            normal_line_height(&mut fs, &shaped, 20.0)
        };
        assert!(
            (normal - 20.0 * 1.3).abs() > 1.0,
            "the test face's normal line ({normal}) must differ from 1.3x to tell them apart"
        );
        assert_eq!(store.measure(&mut fs, id, None).1, normal.ceil());
    }

    /// Bug: `letter_spacing` was dropped, so tracked titles and labels
    /// were off their web width by the spacing times the glyph count.
    #[test]
    fn regression_gpu_ignored_letter_spacing() {
        let mut fs = host_font_system();
        let line_w = |store: &TextStore, id| store.buffers[&id].buffer.layout_runs().next().unwrap().line_w;
        let (plain, a) = styled(&mut fs, "LABELS", 12.0, TextAttrs::default());
        let spaced = TextAttrs { letter_spacing: 1.5, ..Default::default() };
        let (tracked, b) = styled(&mut fs, "LABELS", 12.0, spaced);
        let (w0, w1) = (line_w(&plain, a), line_w(&tracked, b));
        assert!(
            (w1 - w0 - 6.0 * 1.5).abs() < 0.01,
            "six glyphs at 1.5px spacing must add 9px: {w0} -> {w1}"
        );
    }

    /// Bug: `text_transform` was dropped, so uppercase section labels
    /// drew as the author typed them. The transform reaches the shaped
    /// glyphs and the entry keeps the original string.
    #[test]
    fn regression_gpu_ignored_text_transform() {
        let mut fs = host_font_system();
        let upper = TextAttrs { transform: TextTransform::Uppercase, ..Default::default() };
        let (store, id) = styled(&mut fs, "Get started", 12.0, upper);
        let entry = &store.buffers[&id];
        assert_eq!(entry.buffer.layout_runs().next().unwrap().text, "GET STARTED");
        assert_eq!(entry.content, "Get started");
    }

    /// Bug (#931): a word wider than its line broke across lines, so a
    /// narrow upper-case table header drew "NOTIFICATIO / NS" where web
    /// keeps the word whole and lets it overflow. Measured or drawn at a
    /// width narrower than the word, a single word stays one line, while
    /// two words still wrap between them.
    #[test]
    fn regression_gpu_broke_a_long_word_mid_word() {
        let mut fs = host_font_system();
        let upper = TextAttrs { transform: TextTransform::Uppercase, ..Default::default() };
        let (mut store, id) = styled(&mut fs, "Notifications", 12.0, upper.clone());
        let (one_line_w, one_line_h) = store.measure(&mut fs, id, None);
        let (w, h) = store.measure(&mut fs, id, Some(one_line_w / 2.0));
        assert_eq!(store.buffers[&id].buffer.layout_runs().count(), 1, "the word stays whole");
        assert_eq!((w, h), (one_line_w, one_line_h), "and overflows its width");

        let (mut store, id) = styled(&mut fs, "Notifications here", 12.0, upper);
        let (full, _) = store.measure(&mut fs, id, None);
        store.measure(&mut fs, id, Some(full * 0.8));
        assert_eq!(store.buffers[&id].buffer.layout_runs().count(), 2, "words still wrap between them");
    }
}
