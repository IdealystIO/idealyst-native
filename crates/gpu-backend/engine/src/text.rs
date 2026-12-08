//! Text rendering via glyphon (cosmic-text + wgpu glyph atlas).
//!
//! Text state is split across two `Rc<RefCell<>>`s that the backend
//! and renderer share:
//!
//! - [`FontSystem`] (cosmic-text's font DB + shaper). Owned via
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

use glyphon::{
    cosmic_text::Align as GAlign, Attrs, Buffer, Cache, Color as GColor, Family, FontSystem,
    Metrics, Resolution, Shaping, Stretch as GStretch, Style as GStyle, SwashCache, TextArea,
    TextAtlas, TextBounds, TextRenderer as GRenderer, Viewport, Weight as GWeight, Wrap,
};
use runtime_layout::LayoutNode;
use runtime_shared::{FontStyle, FontWeight, TextAlign, TextTransform};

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
    /// a rect behind the span's glyphs (cosmic-text has no background
    /// attribute).
    pub background: Option<[f32; 4]>,
    /// Italic delta for this run.
    pub style: Option<runtime_shared::FontStyle>,
    /// Underline, painted by the renderer as rect(s) below the
    /// baseline off the same glyph geometry the background chips use
    /// — cosmic-text has no underline attribute either. `None` in the
    /// colour means "the run's own foreground".
    pub underline: Option<(runtime_shared::UnderlineStyle, Option<[f32; 4]>)>,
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
    fn to_glyphon<'a>(&'a self, db: &glyphon::fontdb::Database) -> Family<'a> {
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
/// Not the raw stack as one name: cosmic-text has no face called
/// "ui-monospace, Menlo, monospace", so its fallback picks whatever face
/// sorts first at the requested weight, which on a Mac with TeamViewer
/// installed is the TeamViewer icon font for Medium (letters drawn as
/// icons).
pub fn resolve_stack<'a>(stack: &'a str, db: &glyphon::fontdb::Database) -> Family<'a> {
    for entry in stack.split(',') {
        let entry = entry.trim().trim_matches('"').trim_matches('\'');
        if entry.is_empty() {
            continue;
        }
        match entry.to_ascii_lowercase().as_str() {
            "monospace" | "ui-monospace" => return Family::Monospace,
            "sans-serif" | "system-ui" | "ui-sans-serif" | "-apple-system" | "blinkmacsystemfont" => {
                return Family::SansSerif
            }
            "serif" | "ui-serif" => return Family::Serif,
            _ if face_loaded(db, entry) => return Family::Name(entry),
            _ => {}
        }
    }
    Family::SansSerif
}

fn face_loaded(db: &glyphon::fontdb::Database, name: &str) -> bool {
    db.faces().any(|f| f.families.iter().any(|(n, _)| n.eq_ignore_ascii_case(name)))
}

/// Faces tried, in order, for each generic family. fontdb's own defaults
/// (Arial, Times New Roman, Courier New) are often not loaded, and a
/// generic that names no loaded face makes cosmic-text fall back to an
/// arbitrary face at the requested weight. Inter is bundled, so sans-serif
/// always resolves.
const SANS_SERIF_FACES: &[&str] = &[
    "System Font", ".SF NS", "Segoe UI", "Roboto", "Noto Sans", "Cantarell", "DejaVu Sans",
    "Helvetica Neue", "Helvetica", "Arial", "Inter",
];
const MONOSPACE_FACES: &[&str] = &[
    "SF Mono", "Menlo", "Monaco", "Cascadia Mono", "Consolas", "DejaVu Sans Mono",
    "Liberation Mono", "Noto Sans Mono", "Courier New",
];
const SERIF_FACES: &[&str] = &[
    "New York", "Times New Roman", "Times", "Georgia", "DejaVu Serif", "Noto Serif",
    "Liberation Serif",
];

/// The weights CSS names, 100 to 900.
const STANDARD_WEIGHTS: [u16; 9] = [100, 200, 300, 400, 500, 600, 700, 800, 900];

/// Give `family` a face at every standard weight it lacks, per style: an
/// entry that points at the family's nearest face (same file, same
/// index), stamped with the missing weight.
///
/// cosmic-text uses a family only when it has a face at exactly the
/// requested weight; otherwise it shapes with whatever face of ANY family
/// has that weight (an icon font, a Korean face). CSS picks the nearest
/// weight in the family instead, and this gives cosmic-text that. The
/// requested weight still reaches the font: cosmic-text sets a variable
/// face's `wght` axis from it, so the system font (one variable face) and
/// any other variable family render the true weight, and a static family
/// renders its nearest design.
pub fn fill_family_weights(font_system: &mut FontSystem, family: &str) {
    let faces: Vec<glyphon::fontdb::FaceInfo> = font_system
        .db()
        .faces()
        .filter(|f| f.families.iter().any(|(n, _)| n == family))
        .cloned()
        .collect();
    let mut added = Vec::new();
    for style in [GStyle::Normal, GStyle::Italic, GStyle::Oblique] {
        let same_style: Vec<&glyphon::fontdb::FaceInfo> = faces.iter().filter(|f| f.style == style).collect();
        if same_style.is_empty() {
            continue;
        }
        for w in STANDARD_WEIGHTS {
            if same_style.iter().any(|f| f.weight.0 == w) {
                continue;
            }
            // Nearest weight; a tie goes heavier from 500 up, lighter below.
            let nearest = same_style
                .iter()
                .min_by_key(|f| (f.weight.0.abs_diff(w), if w >= 500 { u16::MAX - f.weight.0 } else { f.weight.0 }))
                .expect("non-empty");
            let mut instance = (*nearest).clone();
            instance.id = glyphon::fontdb::ID::dummy();
            instance.weight = glyphon::fontdb::Weight(w);
            added.push(instance);
        }
    }
    if !added.is_empty() {
        let db = font_system.db_mut();
        for instance in added {
            db.push_face_info(instance);
        }
    }
}

/// Point fontdb's generic families at faces that are loaded: the first of
/// each candidate list present in `db`. Call once the database holds its
/// fonts (system scan plus the bundled Inter). A generic with no loaded
/// candidate keeps fontdb's default.
pub fn install_generic_families(db: &mut glyphon::fontdb::Database) {
    let first = |db: &glyphon::fontdb::Database, list: &[&str]| {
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
    /// Per-line text alignment. Stored here (rather than as a
    /// per-fragment x-offset at stage time) because cosmic-text
    /// aligns each `BufferLine` independently — multi-line text
    /// gets per-line centering within the buffer's width, which
    /// can't be reproduced by a single staging-side offset on
    /// the buffer as a whole.
    pub align: TextAlign,
    /// CSS `line-height` in px. `None` is `normal`: the primary face's
    /// own line spacing (see [`normal_line_height`]).
    pub line_height: Option<f32>,
    /// CSS `letter-spacing` in px, added after every glyph.
    pub letter_spacing: f32,
    /// CSS `text-transform`. Applied to the shaped string only; the
    /// entry's `content` keeps what the author wrote.
    pub transform: TextTransform,
}

/// `line-height: normal` when the face can't be read: what browsers
/// use for most system fonts.
const FALLBACK_NORMAL_LINE_HEIGHT: f32 = 1.2;

/// CSS `line-height: normal` for `attrs` at `font_size`: the primary
/// face's ascent + descent + line gap, which is what browsers use.
/// skrifa reads them from OS/2 when the face sets `USE_TYPO_METRICS`
/// and from `hhea` otherwise, the same choice browsers make.
pub fn normal_line_height(font_system: &mut FontSystem, attrs: &Attrs<'_>, font_size: f32) -> f32 {
    let id = font_system.db().query(&glyphon::fontdb::Query {
        families: &[attrs.family],
        weight: attrs.weight,
        stretch: attrs.stretch,
        style: attrs.style,
    });
    let Some(font) = id.and_then(|id| font_system.get_font(id, attrs.weight)) else {
        return font_size * FALLBACK_NORMAL_LINE_HEIGHT;
    };
    let m = font.metrics();
    if m.units_per_em == 0 {
        return font_size * FALLBACK_NORMAL_LINE_HEIGHT;
    }
    (m.ascent - m.descent + m.leading) / m.units_per_em as f32 * font_size
}

/// The buffer metrics for `attrs` at `font_size`: the author's line
/// height, or the face's `normal` one.
fn line_metrics(font_system: &mut FontSystem, attrs: &TextAttrs, font_size: f32) -> Metrics {
    let line_height = match attrs.line_height {
        Some(px) => px,
        None => {
            let shaped = attrs.to_glyphon(font_system.db());
            normal_line_height(font_system, &shaped, font_size)
        }
    };
    Metrics::new(font_size, line_height)
}

impl TextAttrs {
    /// [`Self::to_glyphon`] plus the letter spacing, which cosmic-text
    /// takes in ems of `font_size`.
    pub fn shaping<'a>(&'a self, db: &glyphon::fontdb::Database, font_size: f32) -> Attrs<'a> {
        let attrs = self.to_glyphon(db);
        if self.letter_spacing != 0.0 && font_size > 0.0 {
            attrs.letter_spacing(self.letter_spacing / font_size)
        } else {
            attrs
        }
    }

    /// Construct a glyphon `Attrs` for shaping, the family resolved
    /// against the faces loaded in `db`.
    pub fn to_glyphon<'a>(&'a self, db: &glyphon::fontdb::Database) -> Attrs<'a> {
        let family = match &self.family {
            Some(stack) => resolve_stack(stack, db),
            None => Family::SansSerif,
        };
        Attrs::new()
            .family(family)
            .weight(font_weight_to_glyphon(self.weight))
            .style(font_style_to_glyphon(self.style))
            .stretch(GStretch::Normal)
    }
}

fn font_weight_to_glyphon(w: FontWeight) -> GWeight {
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

fn font_style_to_glyphon(s: FontStyle) -> GStyle {
    match s {
        FontStyle::Normal => GStyle::Normal,
        FontStyle::Italic => GStyle::Italic,
    }
}

/// Translate the framework's `TextAlign` into cosmic-text's
/// per-line `Align`. `Left` returns `None` so cosmic-text picks
/// LTR-aware defaults (left for LTR, right for RTL); the other
/// variants pin to a specific direction.
fn text_align_to_glyphon(a: TextAlign) -> Option<GAlign> {
    match a {
        TextAlign::Left => None,
        TextAlign::Right => Some(GAlign::Right),
        TextAlign::Center => Some(GAlign::Center),
        TextAlign::Justify => Some(GAlign::Justified),
    }
}

/// Push the current `attrs.align` to every `BufferLine` so each
/// line aligns within the buffer's width. Cosmic-text aligns per
/// line, so multi-line text gets the right look without a
/// staging-side fudge. Called from every TextStore path that
/// changes either the text or the alignment.
fn apply_buffer_align(buffer: &mut Buffer, align: TextAlign) {
    let g = text_align_to_glyphon(align);
    for line in buffer.lines.iter_mut() {
        line.set_align(g);
    }
}

/// Shared text-buffer store. Both the backend (writer) and
/// the renderer + measure-fn closures (readers) hold an
/// `Rc<RefCell<TextStore>>` to this.
pub struct TextStore {
    pub buffers: HashMap<LayoutNode, BufferEntry>,
    /// Nodes whose buffer is a text area's: unwrapped, but as wide as the field,
    /// which is what cosmic-text aligns each line within. See
    /// [`TextStore::sync_text_area_widths`].
    text_areas: HashSet<LayoutNode>,
    /// Nodes whose size comes from a text measure (text, button labels).
    /// See [`TextStore::shape_to_laid_out_widths`].
    flowed: HashSet<LayoutNode>,
    /// Families [`fill_family_weights`] has already run for.
    weight_filled: HashSet<String>,
}

impl TextStore {
    pub fn new() -> Self {
        Self {
            buffers: HashMap::new(),
            text_areas: HashSet::new(),
            flowed: HashSet::new(),
            weight_filled: HashSet::new(),
        }
    }

    /// Fill in the standard weights of every family `attrs` and `spans`
    /// resolve to (once per family), before they shape.
    fn fill_weights(&mut self, font_system: &mut FontSystem, attrs: &TextAttrs, spans: &[RichSpan]) {
        let mut names = vec![font_system.db().family_name(&attrs.to_glyphon(font_system.db()).family).to_string()];
        for f in spans.iter().filter_map(|sp| sp.family.as_ref()) {
            names.push(font_system.db().family_name(&f.to_glyphon(font_system.db())).to_string());
        }
        for name in names {
            if self.weight_filled.insert(name.clone()) {
                fill_family_weights(font_system, &name);
            }
        }
    }

    /// Make `id`'s buffer a text area's. A line runs on past the field rather than
    /// wrapping (soft wrap and its caret aren't part of the GPU text area) and each
    /// line aligns inside the width [`Self::sync_text_area_widths`] gives it.
    pub fn mark_text_area(&mut self, font_system: &mut FontSystem, id: LayoutNode) {
        if let Some(entry) = self.buffers.get_mut(&id) {
            entry.buffer.set_wrap(font_system, Wrap::None);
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
                entry.buffer.shape_until_scroll(font_system, false);
            }
        }
    }

    /// Set `id`'s alignment alone, for a node whose font doesn't come from its
    /// style. The text stays as it's shaped.
    pub fn set_align(&mut self, font_system: &mut FontSystem, id: LayoutNode, align: TextAlign) {
        if let Some(entry) = self.buffers.get_mut(&id) {
            if entry.attrs.align != align {
                entry.attrs.align = align;
                apply_buffer_align(&mut entry.buffer, align);
                entry.buffer.shape_until_scroll(font_system, false);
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
        let attrs = TextAttrs::default();
        self.fill_weights(font_system, &attrs, &[]);
        let metrics = line_metrics(font_system, &attrs, font_size);
        let mut buffer = Buffer::new(font_system, metrics);
        buffer.set_size(font_system, None, None);
        let shaped = attrs.shaping(font_system.db(), font_size);
        buffer.set_text(
            font_system,
            &attrs.transform.apply(content),
            &shaped,
            Shaping::Advanced,
            None,
        );
        apply_buffer_align(&mut buffer, attrs.align);
        buffer.shape_until_scroll(font_system, false);
        self.buffers.insert(
            id,
            BufferEntry {
                buffer,
                font_size,
                content: content.to_string(),
                attrs,
                rich: None,
            },
        );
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
        let attrs = TextAttrs::default();
        self.fill_weights(font_system, &attrs, &spans);
        let metrics = line_metrics(font_system, &attrs, font_size);
        let mut buffer = Buffer::new(font_system, metrics);
        buffer.set_size(font_system, None, None);
        shape_rich(&mut buffer, font_system, &spans, &attrs, font_size);
        apply_buffer_align(&mut buffer, attrs.align);
        buffer.shape_until_scroll(font_system, false);
        let content: String = spans.iter().map(|sp| sp.text.as_str()).collect();
        self.buffers.insert(
            id,
            BufferEntry {
                buffer,
                font_size,
                content,
                attrs,
                rich: Some(spans),
            },
        );
    }

    /// Replace a rich buffer's spans (theme re-realize / direct
    /// update). No-op for ids that were never rich-created — a plain
    /// text node's content updates route through `set_text`.
    pub fn set_rich(&mut self, font_system: &mut FontSystem, id: LayoutNode, spans: Vec<RichSpan>) {
        if let Some(entry) = self.buffers.get_mut(&id) {
            entry.content = spans.iter().map(|sp| sp.text.as_str()).collect();
            shape_rich(
                &mut entry.buffer,
                font_system,
                &spans,
                &entry.attrs,
                entry.font_size,
            );
            entry.rich = Some(spans);
            apply_buffer_align(&mut entry.buffer, entry.attrs.align);
            entry.buffer.shape_until_scroll(font_system, false);
        }
    }

    /// Replace the text of `id`'s buffer. No-op if `id` isn't in
    /// the store (the node was dropped before this update fired).
    pub fn set_text(&mut self, font_system: &mut FontSystem, id: LayoutNode, content: &str) {
        if let Some(entry) = self.buffers.get_mut(&id) {
            // A plain-text write onto a rich node replaces the runs
            // wholesale (robot `set_text`, etc.) — matching the DOM
            // backend, where `set_text_content` drops the run spans.
            entry.rich = None;
            entry.content = content.to_string();
            let shaped = entry.attrs.shaping(font_system.db(), entry.font_size);
            entry.buffer.set_text(
                font_system,
                &entry.attrs.transform.apply(content),
                &shaped,
                Shaping::Advanced,
                None,
            );
            // set_text resets the lines' alignment to None, so
            // re-stamp it here. Otherwise a text update would
            // silently revert centered headlines to left-aligned.
            apply_buffer_align(&mut entry.buffer, entry.attrs.align);
            entry.buffer.shape_until_scroll(font_system, false);
        }
    }

    /// Reset the metrics on `id`'s buffer. Called when the framework
    /// re-applies a style that changed `font_size`.
    pub fn set_font_size(&mut self, font_system: &mut FontSystem, id: LayoutNode, font_size: f32) {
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
        if self.buffers.contains_key(&id) {
            self.fill_weights(font_system, &attrs, &[]);
        }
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
            if remetric {
                let metrics = line_metrics(font_system, &entry.attrs, entry.font_size);
                entry.buffer.set_metrics(font_system, metrics);
            }
            if reshape {
                // Font family / weight / style affect glyph
                // selection — re-shape the text against the new
                // attrs. Re-stamp alignment afterwards (set_text
                // resets it). Rich buffers re-shape through their
                // spans so run deltas survive a base-style change.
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
                    entry.buffer.set_text(
                        font_system,
                        &entry.attrs.transform.apply(&entry.content),
                        &shaped,
                        Shaping::Advanced,
                        None,
                    );
                }
            }
            // Alignment is a per-line property — re-stamp it
            // whether or not the text was re-shaped above.
            apply_buffer_align(&mut entry.buffer, entry.attrs.align);
            entry.buffer.shape_until_scroll(font_system, false);
        }
    }

    /// Drop a buffer (called from `clear_children` /
    /// `on_node_unstyled` so the store doesn't leak entries past
    /// the node's lifetime).
    pub fn remove(&mut self, id: LayoutNode) {
        self.buffers.remove(&id);
        self.text_areas.remove(&id);
        self.flowed.remove(&id);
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
        for id in &self.flowed {
            let Some(entry) = self.buffers.get_mut(id) else { continue };
            let Some(width) = width_of(*id).filter(|w| *w > 0.0) else { continue };
            if entry.buffer.size().0 != Some(width) {
                entry.buffer.set_size(font_system, Some(width), None);
                entry.buffer.shape_until_scroll(font_system, false);
            }
        }
    }

    /// Re-shape `id`'s buffer against a width constraint and return
    /// the wrapped extent. Used by the Taffy measure closure.
    /// Measure the text wrapped to `max_width` (`None` = unbounded, a
    /// single line). This is the **max-content** / definite-width path:
    /// Taffy's resolved or unconstrained width. Wrap stays `WordOrGlyph`
    /// (long words break rather than overflow), matching the render pass.
    pub fn measure(
        &mut self,
        font_system: &mut FontSystem,
        id: LayoutNode,
        max_width: Option<f32>,
    ) -> (f32, f32) {
        let Some(entry) = self.buffers.get_mut(&id) else {
            return (0.0, 0.0);
        };
        entry.buffer.set_size(font_system, max_width, None);
        entry.buffer.shape_until_scroll(font_system, false);
        let mut w: f32 = 0.0;
        let mut h: f32 = 0.0;
        for run in entry.buffer.layout_runs() {
            w = w.max(run.line_w);
            h = h.max(run.line_top + run.line_height);
        }
        (w.ceil(), h.ceil())
    }

    /// **Min-content** width: the widest the text could need if it
    /// wrapped at every legal break — i.e. the longest single word (the
    /// longest unbreakable run). This is the value CSS uses as a flex/grid
    /// item's automatic minimum, so Taffy knows the text can't shrink past
    /// it. Returning max-content here instead would hide the real floor:
    /// with `min-width:0` items the layout would shrink the text to width
    /// 0, forcing per-glyph wrapping (tall 1-char columns).
    ///
    /// Probe with `Wrap::Word` at width 0 so a word that can't fit *stays*
    /// on its line (overflows) rather than breaking to glyphs — the
    /// default `WordOrGlyph` would report ~1 glyph, defeating the floor.
    /// Wrap is restored to `WordOrGlyph` afterward; the next measure call
    /// (Taffy's final resolved-width pass) re-shapes the buffer for the
    /// render, so this leaves no lasting state.
    pub fn measure_min_content(
        &mut self,
        font_system: &mut FontSystem,
        id: LayoutNode,
    ) -> (f32, f32) {
        let Some(entry) = self.buffers.get_mut(&id) else {
            return (0.0, 0.0);
        };
        entry.buffer.set_wrap(font_system, Wrap::Word);
        entry.buffer.set_size(font_system, Some(0.0), None);
        entry.buffer.shape_until_scroll(font_system, false);
        let mut w: f32 = 0.0;
        let mut line_h: f32 = entry.buffer.metrics().line_height;
        for run in entry.buffer.layout_runs() {
            w = w.max(run.line_w);
            line_h = run.line_height;
        }
        // Restore the buffer to the render-time wrap mode AND re-shape it
        // unbounded, so a min-content probe never leaves the buffer shaped
        // at width 0 (one glyph per line). Taffy is free to call this as a
        // node's LAST measure; the renderer draws whatever the buffer was
        // last shaped to, so a collapsed leftover would render as a single
        // glyph. Re-shaping here makes the probe state-neutral.
        entry.buffer.set_wrap(font_system, Wrap::WordOrGlyph);
        entry.buffer.set_size(font_system, None, None);
        entry.buffer.shape_until_scroll(font_system, false);
        // Min-content height is one line tall (the cross-axis size is
        // recomputed once the real width is known).
        (w.ceil(), line_h.ceil())
    }
}

/// Resolve a framework `TextRun` list into engine [`RichSpan`]s:
/// tokenized colors resolve against the CURRENT theme (which is why
/// theme swaps re-enter here via `TextOps::update_styled_text`),
/// families classify to cosmic-text roles, sizes flatten to px.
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
        match f {
            runtime_shared::FontFamily::Typeface(tf) => {
                Some(RichFamily::Stack(tf.family_name.to_string()))
            }
            runtime_shared::FontFamily::System(stack) => {
                let first = stack
                    .split(',')
                    .map(|e| e.trim().trim_matches('"').trim_matches('\''))
                    .find(|e| !e.is_empty())?;
                Some(match first.to_ascii_lowercase().as_str() {
                    "monospace" | "ui-monospace" => RichFamily::Monospace,
                    "sans-serif" | "system-ui" | "ui-sans-serif" => RichFamily::SansSerif,
                    "serif" | "ui-serif" => RichFamily::Serif,
                    _ => RichFamily::Stack(stack.clone()),
                })
            }
        }
    }
}

/// Shape a rich buffer: base attrs for plain spans, deltas layered
/// for styled ones. The span INDEX rides each glyph's `metadata` so
/// the renderer can find run boundaries (background rects) in the
/// laid-out glyphs.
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
                    let mut a = base.to_glyphon(font_system.db());
                    if let Some(f) = &sp.family {
                        a = a.family(f.to_glyphon(font_system.db()));
                    }
                    if let Some(w) = sp.weight {
                        a = a.weight(font_weight_to_glyphon(w));
                    }
                    if let Some(s) = sp.style {
                        a = a.style(font_style_to_glyphon(s));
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
    let glyphon_spans: Vec<(&str, Attrs<'_>)> = spans
        .iter()
        .enumerate()
        .map(|(i, sp)| {
            let size = sp.size.unwrap_or(base_size);
            let mut a = base.shaping(font_system.db(), size).metadata(i);
            if let Some(f) = &sp.family {
                a = a.family(f.to_glyphon(font_system.db()));
            }
            if let Some(w) = sp.weight {
                a = a.weight(font_weight_to_glyphon(w));
            }
            if let Some(s) = sp.style {
                a = a.style(font_style_to_glyphon(s));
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
    buffer.set_rich_text(
        font_system,
        glyphon_spans,
        &base_attrs,
        Shaping::Advanced,
        None,
    );
}

/// GPU-side text infrastructure: the atlas, the wgpu pipeline, and
/// the per-draw swash cache. Separate from [`TextStore`] because
/// it's GPU-bound and only exists once the surface is up.
pub struct TextCtx {
    pub swash_cache: SwashCache,
    // Held for the same reason the wgpu Gpu retains its instance:
    // glyphon's Atlas + Viewport borrow internally from `cache`.
    #[allow(dead_code)]
    pub cache: Cache,
    pub atlas: TextAtlas,
    pub viewport: Viewport,
    pub renderer: GRenderer,
}

impl TextCtx {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let swash_cache = SwashCache::new();
        let cache = Cache::new(device);
        // `Web`, not glyphon's default `Accurate`: the target stores sRGB
        // numbers as-is (see `style_convert::srgb_rgba_to_linear`), and
        // `Accurate` converts glyph colors to linear first, which draws
        // every non-black text far darker than the same color on a rect.
        let mut atlas =
            TextAtlas::with_color_mode(device, queue, &cache, format, glyphon::ColorMode::Web);
        let viewport = Viewport::new(device, &cache);
        let renderer = GRenderer::new(&mut atlas, device, wgpu::MultisampleState::default(), None);

        Self {
            swash_cache,
            cache,
            atlas,
            viewport,
            renderer,
        }
    }
}

/// One staged text draw — built per-frame by the renderer walker.
pub struct StagedText<'a> {
    pub buffer: &'a Buffer,
    pub x: f32,
    pub y: f32,
    pub color: [f32; 4],
    pub clip: TextBounds,
}

/// Errors from a single text-render pass. We unify glyphon's
/// distinct `PrepareError` / `RenderError` into one type so callers
/// can use a single `?` path.
#[derive(Debug)]
pub enum TextRenderError {
    Prepare(#[allow(dead_code)] glyphon::PrepareError),
    Render(#[allow(dead_code)] glyphon::RenderError),
}

impl From<glyphon::PrepareError> for TextRenderError {
    fn from(e: glyphon::PrepareError) -> Self {
        TextRenderError::Prepare(e)
    }
}

impl From<glyphon::RenderError> for TextRenderError {
    fn from(e: glyphon::RenderError) -> Self {
        TextRenderError::Render(e)
    }
}

/// The surface a text pass draws into: its size in physical px and the
/// physical px per logical px on each axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextTarget {
    pub size: [u32; 2],
    pub scale: (f32, f32),
}

/// Where a staged text lands on `target`, in physical px: `(left, top,
/// glyph scale, clip)`. Glyphs rasterize at the glyph scale, so on a 2x
/// surface they are drawn at twice the size rather than stretched. A
/// non-uniform scale (a simulator canvas stretched to a window) places
/// on both axes and sizes glyphs by the smaller.
pub fn physical_area(item: &StagedText<'_>, target: &TextTarget) -> (f32, f32, f32, TextBounds) {
    let (sx, sy) = target.scale;
    let c = item.clip;
    let bounds = TextBounds {
        left: (c.left as f32 * sx).floor() as i32,
        top: (c.top as f32 * sy).floor() as i32,
        right: (c.right as f32 * sx).ceil() as i32,
        bottom: (c.bottom as f32 * sy).ceil() as i32,
    };
    (item.x * sx, item.y * sy, sx.min(sy), bounds)
}

pub fn render_text<'a>(
    ctx: &'a mut TextCtx,
    font_system: &mut FontSystem,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pass: &mut wgpu::RenderPass<'a>,
    target: TextTarget,
    items: &[StagedText<'a>],
) -> Result<(), TextRenderError> {
    ctx.viewport.update(
        queue,
        Resolution {
            width: target.size[0],
            height: target.size[1],
        },
    );

    let areas: Vec<TextArea<'_>> = items
        .iter()
        .map(|item| {
            let (left, top, scale, bounds) = physical_area(item, &target);
            TextArea {
                buffer: item.buffer,
                left,
                top,
                scale,
                bounds,
                default_color: GColor::rgba(
                    (item.color[0] * 255.0) as u8,
                    (item.color[1] * 255.0) as u8,
                    (item.color[2] * 255.0) as u8,
                    (item.color[3] * 255.0) as u8,
                ),
                custom_glyphs: &[],
            }
        })
        .collect();

    ctx.renderer.prepare(
        device,
        queue,
        font_system,
        &mut ctx.atlas,
        &ctx.viewport,
        areas,
        &mut ctx.swash_cache,
    )?;
    ctx.renderer.render(&ctx.atlas, &ctx.viewport, pass)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout_node() -> LayoutNode {
        runtime_layout::LayoutTree::new().new_node()
    }

    /// Rich creation shapes the full concatenated paragraph and stamps
    /// each glyph's `metadata` with its span index — the invariant the
    /// renderer's background-rect pass depends on. Headless: cosmic's
    /// FontSystem shapes without a GPU.
    #[test]
    fn create_rich_stamps_span_metadata_on_glyphs() {
        let mut fs = FontSystem::new();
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
        let mut fs = FontSystem::new();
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
        let entry = store.buffers.get(&id).expect("entry");
        let font = entry.buffer.layout_runs().next().expect("a run").glyphs[0].font_id;
        fs.db().face(font).expect("face").families.iter().map(|(n, _)| n.clone()).collect()
    }

    /// The system database plus the bundled Inter, set up as `Host::new`
    /// does.
    fn host_font_system() -> FontSystem {
        let mut fs = FontSystem::new();
        fs.db_mut().load_font_data(crate::host::DEFAULT_FONT_BYTES.to_vec());
        install_generic_families(fs.db_mut());
        fs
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
            let shaped = attrs.to_glyphon(fs.db());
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
}
