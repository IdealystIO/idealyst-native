//! Shaped, laid-out text: [`Buffer`].
//!
//! A buffer holds text in styled spans and keeps it shaped and laid out:
//! 1. The text splits into paragraphs at line breaks.
//! 2. Each paragraph is itemized into runs of one span, one bidi level and
//!    one face (a character the span's face lacks takes a fallback face),
//!    and each run is shaped with harfrust.
//! 3. Lines are broken greedily at Unicode line-break opportunities, at
//!    the buffer's width, and each line is reordered for bidi and aligned.
//!
//! Every setter brings the buffer up to date before it returns: shaping
//! only when the text, styles or sizes change, layout alone when only
//! the width, wrap or alignment does.

use std::ops::Range;
use std::sync::Arc;

use fontdb::{Family, Stretch, Style, Weight, ID};
use harfrust::{Direction, ShapePlan, ShapePlanKey, UnicodeBuffer};
use unicode_bidi::BidiInfo;
use unicode_linebreak::{linebreaks, BreakOpportunity};

use crate::font::{Font, FontKey, FontSystem};

/// Font size and line height, in px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub font_size: f32,
    pub line_height: f32,
}

impl Metrics {
    pub const fn new(font_size: f32, line_height: f32) -> Self {
        Self {
            font_size,
            line_height,
        }
    }
}

/// How a line aligns within the buffer's width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Right,
    Center,
    /// Spread the spaces of every line but a paragraph's last so it fills
    /// the width.
    Justified,
    /// The end of the line for its paragraph's direction.
    End,
}

/// Where a line may break when the text is wider than the buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrap {
    /// Never: each paragraph is one line.
    None,
    /// Between any two characters.
    Glyph,
    /// At word boundaries; a word wider than the line overflows it.
    Word,
    /// At word boundaries, and inside a word wider than the line.
    WordOrGlyph,
}

/// A text color, packed `0xAARRGGBB`, straight alpha, sRGB.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Color(pub u32);

impl Color {
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self(((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | b as u32)
    }
    pub const fn r(self) -> u8 {
        (self.0 >> 16) as u8
    }
    pub const fn g(self) -> u8 {
        (self.0 >> 8) as u8
    }
    pub const fn b(self) -> u8 {
        self.0 as u8
    }
    pub const fn a(self) -> u8 {
        (self.0 >> 24) as u8
    }
}

/// The style of one span of text.
#[derive(Clone, Copy, Debug)]
pub struct Attrs<'a> {
    pub family: Family<'a>,
    pub weight: Weight,
    pub style: Style,
    pub stretch: Stretch,
    /// Space added after every glyph, in ems of the span's font size.
    pub letter_spacing: f32,
    /// Carried to each of the span's glyphs, for the caller's own use.
    pub metadata: usize,
    /// The span's color; `None` draws with the caller's default.
    pub color: Option<Color>,
    /// The span's own size and line height; `None` uses the buffer's.
    pub metrics: Option<Metrics>,
}

impl Default for Attrs<'_> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a> Attrs<'a> {
    pub const fn new() -> Self {
        Self {
            family: Family::SansSerif,
            weight: Weight::NORMAL,
            style: Style::Normal,
            stretch: Stretch::Normal,
            letter_spacing: 0.0,
            metadata: 0,
            color: None,
            metrics: None,
        }
    }
    pub fn family(mut self, family: Family<'a>) -> Self {
        self.family = family;
        self
    }
    pub fn weight(mut self, weight: Weight) -> Self {
        self.weight = weight;
        self
    }
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }
    pub fn stretch(mut self, stretch: Stretch) -> Self {
        self.stretch = stretch;
        self
    }
    pub fn letter_spacing(mut self, ems: f32) -> Self {
        self.letter_spacing = ems;
        self
    }
    pub fn metadata(mut self, metadata: usize) -> Self {
        self.metadata = metadata;
        self
    }
    pub fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }
    pub fn metrics(mut self, metrics: Metrics) -> Self {
        self.metrics = Some(metrics);
        self
    }
}

/// [`Family`] with its name owned, for a span kept in a buffer.
#[derive(Clone, Debug, PartialEq)]
enum FamilyOwned {
    Name(String),
    Serif,
    SansSerif,
    Cursive,
    Fantasy,
    Monospace,
}

impl FamilyOwned {
    fn new(f: Family<'_>) -> Self {
        match f {
            Family::Name(n) => Self::Name(n.to_string()),
            Family::Serif => Self::Serif,
            Family::SansSerif => Self::SansSerif,
            Family::Cursive => Self::Cursive,
            Family::Fantasy => Self::Fantasy,
            Family::Monospace => Self::Monospace,
        }
    }
    fn as_family(&self) -> Family<'_> {
        match self {
            Self::Name(n) => Family::Name(n),
            Self::Serif => Family::Serif,
            Self::SansSerif => Family::SansSerif,
            Self::Cursive => Family::Cursive,
            Self::Fantasy => Family::Fantasy,
            Self::Monospace => Family::Monospace,
        }
    }
}

#[derive(Clone, Debug)]
struct Span {
    range: Range<usize>,
    family: FamilyOwned,
    weight: Weight,
    style: Style,
    letter_spacing: f32,
    metadata: usize,
    color: Option<Color>,
    metrics: Option<Metrics>,
}

impl Span {
    fn new(range: Range<usize>, a: &Attrs<'_>) -> Self {
        Self {
            range,
            family: FamilyOwned::new(a.family),
            weight: a.weight,
            style: a.style,
            letter_spacing: a.letter_spacing,
            metadata: a.metadata,
            color: a.color,
            metrics: a.metrics,
        }
    }
}

/// One glyph placed on a line. Positions are px from the line's start
/// (`x`) and its baseline (`y`, down), before alignment offsets the
/// caller adds.
#[derive(Clone, Debug)]
pub struct LayoutGlyph {
    /// The source text the glyph draws, as byte offsets into its
    /// paragraph ([`LayoutRun::text`]).
    pub start: usize,
    pub end: usize,
    pub font_size: f32,
    pub font: FontKey,
    pub glyph_id: u16,
    /// Pen position.
    pub x: f32,
    pub y: f32,
    /// Advance: the horizontal room the glyph takes on its line.
    pub w: f32,
    /// Shaping's offset from the pen position, px, y up.
    pub x_offset: f32,
    pub y_offset: f32,
    pub level: u8,
    pub color_opt: Option<Color>,
    pub metadata: usize,
    /// Slant the glyph: an italic was asked of a face with no italic.
    pub synthetic_italic: bool,
    /// The glyph draws whitespace.
    pub whitespace: bool,
}

/// The rasterizer's key for one glyph image.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GlyphKey {
    pub font: FontKey,
    pub glyph_id: u16,
    /// `f32` bits of the size in physical px.
    pub size_bits: u32,
    /// Horizontal subpixel position, quarters of a pixel (0-3).
    pub x_bin: u8,
    pub synthetic_italic: bool,
    /// The text is light (drawn on a dark background), which macOS font
    /// smoothing thickens more than dark text (the rasterizer's
    /// `stem_darkening`). [`LayoutGlyph::physical`]
    /// leaves it `false`; the drawing code sets it from the glyph's color.
    pub light_text: bool,
}

/// Where a glyph lands on a surface, in physical px.
#[derive(Clone, Copy, Debug)]
pub struct PhysicalGlyph {
    pub key: GlyphKey,
    /// Pen position: the glyph image's placement is relative to it.
    pub x: i32,
    pub y: i32,
}

/// Split `pos` into whole px and a quarter-pixel bin, rounding to the
/// nearest quarter.
pub fn subpixel_bin(pos: f32) -> (i32, u8) {
    let q = (pos * 4.0).round() as i32;
    (q.div_euclid(4), q.rem_euclid(4) as u8)
}

impl LayoutGlyph {
    /// The glyph's pen position on a surface: `offset` is where the text's
    /// left edge and top land, `line_y` the line's baseline, `scale` the
    /// physical px per logical px. The baseline snaps to a whole pixel and
    /// the horizontal position to a quarter.
    pub fn physical(&self, offset: (f32, f32), line_y: f32, scale: f32) -> PhysicalGlyph {
        let (x, x_bin) = subpixel_bin((self.x + self.x_offset).mul_add(scale, offset.0));
        let y = ((self.y - self.y_offset).mul_add(scale, offset.1) as i32)
            + (line_y * scale).round() as i32;
        PhysicalGlyph {
            key: GlyphKey {
                font: self.font,
                glyph_id: self.glyph_id,
                size_bits: (self.font_size * scale).to_bits(),
                x_bin,
                synthetic_italic: self.synthetic_italic,
                light_text: false,
            },
            x,
            y,
        }
    }
}

/// One laid-out line.
#[derive(Clone, Debug, Default)]
struct Line {
    para: usize,
    /// The text the line holds, as byte offsets into the whole buffer.
    /// A paragraph's lines tile it: each starts where the one before
    /// ended, and the last ends before the paragraph's line break.
    start: usize,
    end: usize,
    glyphs: Vec<LayoutGlyph>,
    w: f32,
    top: f32,
    y: f32,
    height: f32,
}

/// One line as callers read it.
pub struct LayoutRun<'a> {
    pub line_i: usize,
    /// The line's whole paragraph; glyph `start`/`end` index into it.
    pub text: &'a str,
    pub rtl: bool,
    pub glyphs: &'a [LayoutGlyph],
    /// Baseline, px from the buffer's top.
    pub line_y: f32,
    pub line_top: f32,
    pub line_height: f32,
    /// Width of the line's content.
    pub line_w: f32,
}

/// A shaped glyph in logical order, before line breaking.
#[derive(Clone)]
struct ShapedGlyph {
    start: usize,
    end: usize,
    advance: f32,
    x_offset: f32,
    y_offset: f32,
    font: FontKey,
    glyph_id: u16,
    font_size: f32,
    span: usize,
    level: u8,
    ascent: f32,
    descent: f32,
    synthetic_italic: bool,
    whitespace: bool,
}

struct Paragraph {
    range: Range<usize>,
    rtl: bool,
    glyphs: Vec<ShapedGlyph>,
    /// Byte offsets (in the paragraph) a line may start at.
    breaks: Vec<usize>,
    /// Ascent and descent of the paragraph's first span's face, for a
    /// line with no glyphs.
    empty_ascent: f32,
    empty_descent: f32,
}

/// Plans reused across shaping calls: building one is the slow part of
/// shaping a short string.
pub(crate) struct PlanCache(Vec<(FontKey, ShapePlan)>);

const PLAN_CACHE_LEN: usize = 64;

impl PlanCache {
    pub(crate) fn new() -> Self {
        Self(Vec::new())
    }

    /// Drop the plans for a removed face.
    pub(crate) fn forget(&mut self, id: fontdb::ID) {
        self.0.retain(|(key, _)| key.id != id);
    }
}

/// Shaped and laid-out text.
pub struct Buffer {
    metrics: Metrics,
    width: Option<f32>,
    height: Option<f32>,
    wrap: Wrap,
    align: Option<Align>,
    text: String,
    spans: Vec<Span>,
    paragraphs: Vec<Paragraph>,
    lines: Vec<Line>,
    /// Lay out at most this many lines (`None`: no limit).
    max_lines: Option<usize>,
    /// "…" shaped in each span's style, for a line the limit cut. Empty
    /// while there is no limit.
    ellipses: Vec<Vec<ShapedGlyph>>,
}

/// The mark that ends a line the line limit cut.
const ELLIPSIS: &str = "\u{2026}";

impl Buffer {
    /// An empty buffer.
    pub fn new(_font_system: &mut FontSystem, metrics: Metrics) -> Self {
        Self::new_empty(metrics)
    }

    /// An empty buffer, without a font system.
    pub fn new_empty(metrics: Metrics) -> Self {
        Self {
            metrics,
            width: None,
            height: None,
            wrap: Wrap::WordOrGlyph,
            align: None,
            text: String::new(),
            spans: Vec::new(),
            paragraphs: Vec::new(),
            lines: Vec::new(),
            max_lines: None,
            ellipses: Vec::new(),
        }
    }

    pub fn metrics(&self) -> Metrics {
        self.metrics
    }

    /// Change the font size and line height. Reshapes: the size picks
    /// each face's optical-size instance.
    pub fn set_metrics(&mut self, fs: &mut FontSystem, metrics: Metrics) {
        if metrics != self.metrics {
            self.metrics = metrics;
            self.shape(fs);
        }
    }

    /// The width lines wrap and align within, and the height (kept for
    /// the caller; lines are never dropped for it).
    pub fn size(&self) -> (Option<f32>, Option<f32>) {
        (self.width, self.height)
    }

    pub fn set_size(&mut self, _fs: &mut FontSystem, width: Option<f32>, height: Option<f32>) {
        self.height = height;
        if width != self.width {
            self.width = width;
            self.layout();
        }
    }

    pub fn wrap(&self) -> Wrap {
        self.wrap
    }

    pub fn set_wrap(&mut self, _fs: &mut FontSystem, wrap: Wrap) {
        if wrap != self.wrap {
            self.wrap = wrap;
            self.layout();
        }
    }

    /// The most lines laid out; `None` lays out every line.
    pub fn max_lines(&self) -> Option<usize> {
        self.max_lines
    }

    /// Lay out at most `max` lines, as CSS `line-clamp` and the native
    /// line limits do: lines past it are dropped, and the last one shown
    /// is cut to end in "…" where it fits, taking text from the lines
    /// after it. Text that fits shows whole. `Some(0)` means no limit.
    pub fn set_max_lines(&mut self, fs: &mut FontSystem, max: Option<usize>) {
        let max = max.filter(|&n| n > 0);
        if max != self.max_lines {
            self.max_lines = max;
            // Reshapes for the ellipsis in each span's style.
            self.shape(fs);
        }
    }

    /// Alignment; `None` is the start of each paragraph's direction.
    pub fn align(&self) -> Option<Align> {
        self.align
    }

    pub fn set_align(&mut self, _fs: &mut FontSystem, align: Option<Align>) {
        if align != self.align {
            self.align = align;
            self.layout();
        }
    }

    /// The buffer's text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Replace the text with `text` in one style.
    pub fn set_text(&mut self, fs: &mut FontSystem, text: &str, attrs: &Attrs<'_>) {
        self.text = text.to_string();
        self.spans = vec![Span::new(0..text.len(), attrs)];
        self.shape(fs);
    }

    /// Replace the text with styled spans. `default` styles an empty
    /// text (its line's height and baseline).
    pub fn set_rich_text<'r, 's, I>(&mut self, fs: &mut FontSystem, spans: I, default: &Attrs<'_>)
    where
        I: IntoIterator<Item = (&'s str, Attrs<'r>)>,
    {
        self.text.clear();
        self.spans.clear();
        for (text, attrs) in spans {
            let start = self.text.len();
            self.text.push_str(text);
            if !text.is_empty() {
                self.spans.push(Span::new(start..self.text.len(), &attrs));
            }
        }
        if self.spans.is_empty() {
            self.spans.push(Span::new(0..0, default));
        }
        self.shape(fs);
    }

    /// The laid-out lines, top to bottom.
    pub fn layout_runs(&self) -> impl Iterator<Item = LayoutRun<'_>> + '_ {
        self.lines.iter().enumerate().map(|(i, l)| {
            let para = &self.paragraphs[l.para];
            LayoutRun {
                line_i: i,
                text: &self.text[para.range.clone()],
                rtl: para.rtl,
                glyphs: &l.glyphs,
                line_y: l.y,
                line_top: l.top,
                line_height: l.height,
                line_w: l.w,
            }
        })
    }

    fn shape(&mut self, fs: &mut FontSystem) {
        self.paragraphs.clear();
        let mut start = 0;
        let text = &self.text;
        loop {
            let end = text[start..].find('\n').map_or(text.len(), |i| start + i);
            // A CRLF break leaves its CR out of the paragraph.
            let content_end = if end > start && text.as_bytes()[end - 1] == b'\r' {
                end - 1
            } else {
                end
            };
            let para = shape_paragraph(fs, text, start..content_end, &self.spans, self.metrics);
            self.paragraphs.push(para);
            if end >= text.len() {
                break;
            }
            start = end + 1;
        }
        self.ellipses.clear();
        if self.max_lines.is_some() {
            for (i, span) in self.spans.iter().enumerate() {
                let own = [Span { range: 0..ELLIPSIS.len(), ..span.clone() }];
                let mut glyphs = shape_paragraph(fs, ELLIPSIS, 0..ELLIPSIS.len(), &own, self.metrics).glyphs;
                for g in &mut glyphs {
                    g.span = i;
                }
                self.ellipses.push(glyphs);
            }
        }
        self.layout();
    }

    fn layout(&mut self) {
        self.lines.clear();
        let mut top = 0.0;
        let paragraphs = self.paragraphs.len();
        'paragraphs: for (pi, para) in self.paragraphs.iter().enumerate() {
            let ranges = break_lines(para, self.width, self.wrap);
            let count = ranges.len();
            let mut line_start = para.range.start;
            for (li, range) in ranges.into_iter().enumerate() {
                let more_after = li + 1 < count || pi + 1 < paragraphs;
                if more_after && self.max_lines.is_some_and(|max| self.lines.len() + 1 == max) {
                    let mut line = self.cut_line(para, range.start);
                    line.para = pi;
                    line.start = line_start;
                    line.top = top;
                    line.y += line.top;
                    self.lines.push(line);
                    break 'paragraphs;
                }
                let line_end = if li + 1 == count {
                    para.range.end
                } else {
                    // The next line starts at its first cluster.
                    para.glyphs
                        .get(range.end)
                        .map_or(para.range.end, |g| para.range.start + g.start)
                };
                let mut line = place_line(para, range.clone(), &self.spans, self.metrics);
                line.para = pi;
                line.start = line_start;
                line.end = line_end;
                line_start = line_end;
                line.top = top;
                top += line.height;
                line.y += line.top;
                self.lines.push(line);
            }
        }
        self.apply_align();
    }

    fn apply_align(&mut self) {
        let max_w = self.lines.iter().fold(0.0f32, |m, l| m.max(l.w));
        let room = self.width.unwrap_or(max_w);
        let count = self.lines.len();
        for i in 0..count {
            let para = &self.paragraphs[self.lines[i].para];
            let last_of_para = i + 1 == count || self.lines[i + 1].para != self.lines[i].para;
            let (start, end) = if para.rtl {
                (Align::Right, Align::Left)
            } else {
                (Align::Left, Align::Right)
            };
            let align = match self.align {
                None => start,
                Some(Align::End) => end,
                Some(a) => a,
            };
            let line = &mut self.lines[i];
            let slack = room - line.w;
            // A line wider than the room stays at its paragraph's start
            // and overflows the far side, as CSS lays it out.
            let align = if slack < 0.0 { start } else { align };
            let shift = match align {
                Align::Left => 0.0,
                Align::Right => slack,
                Align::Center => slack / 2.0,
                Align::Justified => {
                    if !last_of_para && slack > 0.0 {
                        justify(line, slack);
                    }
                    if para.rtl && last_of_para {
                        slack
                    } else {
                        0.0
                    }
                }
                Align::End => unreachable!("resolved to Left or Right above"),
            };
            if shift != 0.0 {
                for g in &mut line.glyphs {
                    g.x += shift;
                }
            }
        }
    }
}

impl Buffer {
    /// The last line the line limit shows: `para`'s glyphs from `from` on
    /// (the rest of the paragraph, unwrapped), as many whole clusters as
    /// fit the width with "…" after them, trailing spaces dropped. Its
    /// `end` is where the shown text stops; `para`, `start` and `top` are
    /// the caller's to set.
    fn cut_line(&self, para: &Paragraph, from: usize) -> Line {
        const FIT_SLACK: f32 = 0.001;
        let room = self.width.unwrap_or(f32::INFINITY);
        let rest = &para.glyphs[from..];
        // The ellipsis takes the style of the text it follows.
        let span_of = |i: usize| rest.get(i).or(rest.last()).map_or(0, |g| g.span);
        let ellipsis_w = |span: usize| self.ellipses.get(span).map_or(0.0, |e| e.iter().map(|g| g.advance).sum::<f32>());
        let mut kept = 0;
        let mut w = 0.0;
        let mut i = 0;
        while i < rest.len() {
            let mut j = i + 1;
            while j < rest.len() && rest[j].start == rest[i].start {
                j += 1;
            }
            let cluster_w: f32 = rest[i..j].iter().map(|g| g.advance).sum();
            if w + cluster_w + ellipsis_w(span_of(i)) > room + FIT_SLACK {
                break;
            }
            w += cluster_w;
            i = j;
            kept = j;
        }
        while kept > 0 && rest[kept - 1].whitespace {
            kept -= 1;
        }
        // Where the shown text stops, relative to the paragraph.
        let cut = if kept > 0 {
            rest[kept - 1].end
        } else {
            rest.first().map_or(0, |g| g.start)
        };
        let span = span_of(kept.saturating_sub(1));
        let level = u8::from(para.rtl);
        let mut glyphs: Vec<ShapedGlyph> = rest[..kept].to_vec();
        glyphs.extend(self.ellipses.get(span).into_iter().flatten().cloned().map(|mut g| {
            g.start = cut;
            g.end = cut;
            g.level = level;
            g
        }));
        let shown = Paragraph {
            range: para.range.clone(),
            rtl: para.rtl,
            breaks: Vec::new(),
            empty_ascent: para.empty_ascent,
            empty_descent: para.empty_descent,
            glyphs,
        };
        let count = shown.glyphs.len();
        let mut line = place_line(&shown, 0..count, &self.spans, self.metrics);
        line.end = para.range.start + cut;
        line
    }
}

/// Spread `slack` over the line's inner spaces.
fn justify(line: &mut Line, slack: f32) {
    let spaces = line
        .glyphs
        .iter()
        .filter(|g| g.w > 0.0 && g.whitespace)
        .count();
    if spaces == 0 {
        return;
    }
    let extra = slack / spaces as f32;
    let mut shift = 0.0;
    for g in &mut line.glyphs {
        g.x += shift;
        if g.w > 0.0 && g.whitespace {
            shift += extra;
            g.w += extra;
        }
    }
    line.w += slack;
}

/// The face a span asks for: CSS matching within its family, the
/// generic sans-serif if the family isn't loaded.
fn span_face(fs: &FontSystem, span: &Span) -> Option<ID> {
    fs.query(&span.family.as_family(), span.weight, span.style)
        .or_else(|| fs.query(&Family::SansSerif, span.weight, span.style))
}

/// A character that belongs with the one before it: joiners, variation
/// selectors, combining marks, emoji modifiers and tags. It takes the
/// previous character's face so a sequence shapes as one cluster.
fn joins_previous(c: char) -> bool {
    matches!(c as u32,
        0x200C | 0x200D | 0xFE00..=0xFE0F | 0xE0100..=0xE01EF | 0x0300..=0x036F | 0x1AB0..=0x1AFF
        | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F | 0x1F3FB..=0x1F3FF | 0xE0020..=0xE007F)
}

fn shape_paragraph(
    fs: &mut FontSystem,
    text: &str,
    range: Range<usize>,
    spans: &[Span],
    metrics: Metrics,
) -> Paragraph {
    let para = &text[range.clone()];
    let bidi = BidiInfo::new(para, None);
    let rtl = bidi.paragraphs.first().is_some_and(|p| p.level.is_rtl());

    // The paragraph's first span, for an empty line's metrics.
    let first_span = spans
        .iter()
        .position(|s| s.range.end > range.start)
        .unwrap_or(0);
    let (empty_ascent, empty_descent) = spans
        .get(first_span)
        .and_then(|s| {
            let size = s.metrics.map_or(metrics.font_size, |m| m.font_size);
            let id = span_face(fs, s)?;
            let font = fs.font(id, s.weight, size)?;
            Some((
                font.ascent / font.units_per_em * size,
                font.descent / font.units_per_em * size,
            ))
        })
        .unwrap_or((metrics.font_size * 0.8, metrics.font_size * 0.2));

    // Itemize: runs of one span, one bidi level, one face.
    struct Item {
        range: Range<usize>,
        span: usize,
        level: u8,
        face: ID,
        synthetic_italic: bool,
    }
    let mut items: Vec<Item> = Vec::new();
    let mut span_i = first_span;
    let mut primary: Option<(usize, Option<ID>)> = None;
    for (i, c) in para.char_indices() {
        let abs = range.start + i;
        while span_i + 1 < spans.len() && spans[span_i].range.end <= abs {
            span_i += 1;
        }
        let span = &spans[span_i];
        let primary_face = match primary {
            Some((s, f)) if s == span_i => f,
            _ => {
                let f = span_face(fs, span);
                primary = Some((span_i, f));
                f
            }
        };
        let Some(primary_face) = primary_face else {
            continue;
        };
        let level = bidi.levels[i].number();
        let prev = items
            .last()
            .filter(|it| it.span == span_i && it.level == level);
        let face = if let Some(prev) = prev.filter(|_| joins_previous(c)) {
            prev.face
        } else if fs.covers(primary_face, c) || c.is_whitespace() || c.is_control() {
            primary_face
        } else {
            fs.fallback_face(c, span.weight, span.style)
                .unwrap_or(primary_face)
        };
        match items.last_mut() {
            Some(it)
                if it.span == span_i
                    && it.level == level
                    && it.face == face
                    && it.range.end == i =>
            {
                it.range.end = i + c.len_utf8();
            }
            _ => {
                let synthetic_italic = span.style != Style::Normal
                    && !fs.db().face(face).is_some_and(|f| f.style != Style::Normal);
                items.push(Item {
                    range: i..i + c.len_utf8(),
                    span: span_i,
                    level,
                    face,
                    synthetic_italic,
                });
            }
        }
    }

    let mut glyphs = Vec::new();
    for item in &items {
        let span = &spans[item.span];
        let size = span.metrics.map_or(metrics.font_size, |m| m.font_size);
        let Some(font) = fs.font(item.face, span.weight, size) else {
            continue;
        };
        shape_item(
            fs,
            &font,
            para,
            item.range.clone(),
            item.level,
            size,
            item.span,
            span.letter_spacing,
            item.synthetic_italic,
            &mut glyphs,
        );
    }

    let breaks = linebreaks(para)
        .filter(|&(i, op)| i < para.len() || op == BreakOpportunity::Mandatory)
        .map(|(i, _)| i)
        .collect();

    Paragraph {
        range,
        rtl,
        glyphs,
        breaks,
        empty_ascent,
        empty_descent,
    }
}

#[allow(clippy::too_many_arguments)]
fn shape_item(
    fs: &mut FontSystem,
    font: &Arc<Font>,
    para: &str,
    range: Range<usize>,
    level: u8,
    size: f32,
    span: usize,
    letter_spacing: f32,
    synthetic_italic: bool,
    out: &mut Vec<ShapedGlyph>,
) {
    let run = &para[range.clone()];
    let rtl = level % 2 == 1;
    let mut buffer = UnicodeBuffer::new();
    // A tab has no glyph in most faces: it draws as a space.
    if run.contains('\t') {
        buffer.push_str(&run.replace('\t', " "));
    } else {
        buffer.push_str(run);
    }
    buffer.set_pre_context(&para[..range.start]);
    buffer.set_post_context(&para[range.end..]);
    buffer.set_direction(if rtl {
        Direction::RightToLeft
    } else {
        Direction::LeftToRight
    });
    buffer.guess_segment_properties();

    let font_ref = font.font_ref();
    // The point size turns on size-specific tracking (`trak`), which the
    // macOS system font carries; browsers pass the CSS px size here too.
    let shaper = font
        .shaper_data()
        .shaper(&font_ref)
        .instance(Some(font.shaper_instance()))
        .point_size(Some(size))
        .build();
    let language = buffer.language();
    let key = ShapePlanKey::new(Some(buffer.script()), buffer.direction())
        .instance(Some(font.shaper_instance()))
        .language(language.as_ref());
    let plans = &mut fs.plans.0;
    let plan_i = match plans
        .iter()
        .position(|(k, p)| *k == font.key && key.matches(p))
    {
        Some(i) => i,
        None => {
            let plan = ShapePlan::new(
                &shaper,
                buffer.direction(),
                Some(buffer.script()),
                language.as_ref(),
                &[],
            );
            if plans.len() >= PLAN_CACHE_LEN {
                plans.remove(0);
            }
            plans.push((font.key, plan));
            plans.len() - 1
        }
    };
    let shaped = shaper.shape_with_plan(&plans[plan_i].1, buffer, &[]);

    let scale = size / font.units_per_em;
    let ascent = font.ascent * scale;
    let descent = font.descent * scale;
    let first = out.len();
    for (info, pos) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()) {
        let start = range.start + info.cluster as usize;
        out.push(ShapedGlyph {
            start,
            end: range.end,
            advance: pos.x_advance as f32 * scale + letter_spacing * size,
            x_offset: pos.x_offset as f32 * scale,
            y_offset: pos.y_offset as f32 * scale,
            font: font.key,
            glyph_id: info.glyph_id as u16,
            font_size: size,
            span,
            level,
            ascent,
            descent,
            synthetic_italic,
            whitespace: false,
        });
    }
    // Logical order: harfrust returns a right-to-left run in visual order.
    if rtl {
        out[first..].reverse();
    }
    // Each glyph's text ends where the next cluster starts; glyphs of one
    // cluster share its whole text.
    for i in (first..out.len().saturating_sub(1)).rev() {
        let (next_start, next_end) = (out[i + 1].start, out[i + 1].end);
        out[i].end = if out[i].start == next_start {
            next_end
        } else {
            next_start
        };
    }
    for g in &mut out[first..] {
        g.whitespace = para[g.start..g.end].chars().all(char::is_whitespace);
    }
}

/// The glyph ranges of each line of `para` at `width`.
fn break_lines(para: &Paragraph, width: Option<f32>, wrap: Wrap) -> Vec<Range<usize>> {
    let glyphs = &para.glyphs;
    let n = glyphs.len();
    if n == 0 {
        return std::iter::once(0..0).collect();
    }
    let limit = match (width, wrap) {
        (Some(w), w2) if w2 != Wrap::None => w,
        _ => return std::iter::once(0..n).collect(),
    };
    // Glyph indices where a word starts: break opportunities, or every
    // cluster for glyph wrapping.
    let mut word_starts = vec![0];
    let mut bi = 0;
    for i in 1..n {
        let at = glyphs[i].start;
        if glyphs[i - 1].start == at {
            continue;
        }
        let boundary = if wrap == Wrap::Glyph {
            true
        } else {
            while bi < para.breaks.len() && para.breaks[bi] < at {
                bi += 1;
            }
            bi < para.breaks.len() && para.breaks[bi] == at
        };
        if boundary {
            word_starts.push(i);
        }
    }
    word_starts.push(n);

    // Allowance for float error: a width measured from this text fits it.
    const FIT_SLACK: f32 = 0.001;
    let width_of = |r: Range<usize>| glyphs[r].iter().map(|g| g.advance).sum::<f32>();
    let trailing_space = |r: Range<usize>| {
        glyphs[r]
            .iter()
            .rev()
            .take_while(|g| g.whitespace)
            .map(|g| g.advance)
            .sum::<f32>()
    };

    let mut lines = Vec::new();
    let mut line_start = 0;
    let mut line_w = 0.0;
    for wi in 0..word_starts.len() - 1 {
        let word = word_starts[wi]..word_starts[wi + 1];
        let word_w = width_of(word.clone());
        let ink_w = word_w - trailing_space(word.clone());
        if word.start > line_start && line_w + ink_w > limit + FIT_SLACK {
            lines.push(line_start..word.start);
            line_start = word.start;
            line_w = 0.0;
        }
        if word.start == line_start && ink_w > limit + FIT_SLACK && wrap == Wrap::WordOrGlyph {
            // Break inside the word, a cluster at a time; each line keeps
            // at least one.
            let mut i = word.start;
            while i < word.end {
                let mut j = i + 1;
                while j < word.end && glyphs[j].start == glyphs[i].start {
                    j += 1;
                }
                let cluster_w = width_of(i..j);
                if i > line_start && line_w + cluster_w > limit + FIT_SLACK && !glyphs[i].whitespace
                {
                    lines.push(line_start..i);
                    line_start = i;
                    line_w = 0.0;
                }
                line_w += cluster_w;
                i = j;
            }
            continue;
        }
        line_w += word_w;
    }
    lines.push(line_start..n);
    lines
}

/// Lay out glyphs `range` of `para` as one line: bidi order, pen
/// positions, width, height and baseline (relative to the line's top).
fn place_line(para: &Paragraph, range: Range<usize>, spans: &[Span], metrics: Metrics) -> Line {
    let glyphs = &para.glyphs[range.clone()];
    let last_line = range.end == para.glyphs.len();

    // Visual order: reverse every maximal sequence at or above each odd
    // level, highest first (UAX #9 rule L2).
    let mut order: Vec<usize> = (0..glyphs.len()).collect();
    let max_level = glyphs.iter().map(|g| g.level).max().unwrap_or(0);
    let min_odd = glyphs.iter().map(|g| g.level).filter(|l| l % 2 == 1).min();
    if let Some(min_odd) = min_odd {
        let mut level = max_level;
        while level >= min_odd {
            let mut i = 0;
            while i < order.len() {
                if glyphs[order[i]].level >= level {
                    let mut j = i;
                    while j < order.len() && glyphs[order[j]].level >= level {
                        j += 1;
                    }
                    order[i..j].reverse();
                    i = j;
                } else {
                    i += 1;
                }
            }
            if level == 0 {
                break;
            }
            level -= 1;
        }
    }

    // A wrapped line's trailing spaces hang past its end.
    let hanging: f32 = if last_line {
        0.0
    } else {
        glyphs
            .iter()
            .rev()
            .take_while(|g| g.whitespace)
            .map(|g| g.advance)
            .sum()
    };

    let mut x = 0.0;
    let mut placed = Vec::with_capacity(glyphs.len());
    let (mut ascent, mut descent) = (0.0f32, 0.0f32);
    let mut span_line_height: Option<f32> = None;
    for &i in &order {
        let g = &glyphs[i];
        let span = &spans[g.span];
        ascent = ascent.max(g.ascent);
        descent = descent.max(g.descent);
        if let Some(m) = span.metrics {
            span_line_height =
                Some(span_line_height.map_or(m.line_height, |h: f32| h.max(m.line_height)));
        }
        placed.push(LayoutGlyph {
            start: g.start,
            end: g.end,
            font_size: g.font_size,
            font: g.font,
            glyph_id: g.glyph_id,
            x,
            y: 0.0,
            w: g.advance,
            x_offset: g.x_offset,
            y_offset: g.y_offset,
            level: g.level,
            color_opt: span.color,
            metadata: span.metadata,
            synthetic_italic: g.synthetic_italic,
            whitespace: g.whitespace,
        });
        x += g.advance;
    }
    if glyphs.is_empty() {
        ascent = para.empty_ascent;
        descent = para.empty_descent;
    }
    let height = span_line_height.unwrap_or(metrics.line_height);
    Line {
        para: 0,
        start: 0,
        end: 0,
        glyphs: placed,
        w: x - hanging,
        top: 0.0,
        y: (height - (ascent + descent)) / 2.0 + ascent,
        height,
    }
}

/// Where a caret stands in a [`Buffer`]: its x on its line, and the
/// line's top and height, px from the buffer's top-left before any
/// offset the caller draws the buffer at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CaretPos {
    pub x: f32,
    pub top: f32,
    pub height: f32,
    /// The line, as [`LayoutRun::line_i`] numbers them.
    pub line: usize,
}

/// How wide a selected line break draws, in ems: about a space, as a
/// browser shows the break inside a selection.
const LINE_BREAK_SELECTION_EM: f32 = 0.3;

/// Caret and selection geometry, for text editing. Indices are byte
/// offsets into [`Buffer::text`] at character boundaries.
impl Buffer {
    /// How many lines the text is laid out on.
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// The text line `line` holds, as byte offsets into the buffer. A
    /// paragraph's last line ends before its line break.
    pub fn line_range(&self, line: usize) -> Range<usize> {
        self.lines.get(line).map_or(0..0, |l| l.start..l.end)
    }

    /// The line a caret at `index` stands on. At a soft wrap, where one
    /// line ends and the next starts at the same index, it is the next
    /// line, as browsers place it.
    pub fn line_at(&self, index: usize) -> usize {
        self.lines
            .iter()
            .rposition(|l| l.start <= index)
            .unwrap_or(0)
    }

    /// Where a caret at `index` is drawn.
    pub fn caret_at(&self, index: usize) -> CaretPos {
        if self.lines.is_empty() {
            return CaretPos { x: 0.0, top: 0.0, height: self.metrics.line_height, line: 0 };
        }
        let line = self.line_at(index);
        let l = &self.lines[line];
        CaretPos { x: self.caret_x(l, index.clamp(l.start, l.end)), top: l.top, height: l.height, line }
    }

    /// The caret index nearest `(x, y)`: the line under `y` (the first or
    /// last line beyond the text), then the nearest cluster edge on it.
    pub fn hit(&self, x: f32, y: f32) -> usize {
        if self.lines.is_empty() {
            return 0;
        }
        let line = self
            .lines
            .iter()
            .position(|l| y < l.top + l.height)
            .unwrap_or(self.lines.len() - 1);
        self.hit_line(line, x)
    }

    /// The caret index on `line` nearest `x`: what moving the caret up or
    /// down a line lands on.
    pub fn hit_line(&self, line: usize, x: f32) -> usize {
        let Some(l) = self.lines.get(line) else {
            return self.text.len();
        };
        let base = self.paragraphs[l.para].range.start;
        let mut best = (f32::INFINITY, l.start);
        for g in &l.glyphs {
            let (left, right) = if g.level % 2 == 1 {
                (base + g.end, base + g.start)
            } else {
                (base + g.start, base + g.end)
            };
            for (edge, index) in [(g.x, left), (g.x + g.w, right)] {
                let d = (x - edge).abs();
                if d < best.0 {
                    best = (d, index);
                }
            }
        }
        // A soft-wrapped line's end is the next line's start, where the
        // caret would draw on the next line: stop before the trailing
        // cluster (the space the line broke after) instead.
        let soft_wrapped = self.lines.get(line + 1).is_some_and(|n| n.para == l.para);
        if soft_wrapped && best.1 >= l.end {
            let last = l.glyphs.iter().map(|g| base + g.start).max().unwrap_or(l.start);
            return last.max(l.start);
        }
        best.1.clamp(l.start, l.end)
    }

    /// The rectangles `range` covers, one per contiguous run on each
    /// line, as `[x, top, width, height]`. A selected line break draws
    /// as a narrow box at the end of its line, so a selection across
    /// an empty line still shows.
    pub fn selection_rects(&self, range: Range<usize>) -> Vec<[f32; 4]> {
        let mut out = Vec::new();
        if range.start >= range.end {
            return out;
        }
        for (i, l) in self.lines.iter().enumerate() {
            if l.start > range.end || l.end < range.start {
                continue;
            }
            let base = self.paragraphs[l.para].range.start;
            let mut spans: Vec<(f32, f32)> = l
                .glyphs
                .iter()
                .filter(|g| base + g.start < range.end && base + g.end > range.start)
                .map(|g| (g.x, g.x + g.w))
                .collect();
            spans.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut merged: Vec<(f32, f32)> = Vec::new();
            for (a, b) in spans {
                match merged.last_mut() {
                    Some(m) if a <= m.1 + 0.5 => m.1 = m.1.max(b),
                    _ => merged.push((a, b)),
                }
            }
            // The line break after a paragraph's last line is selected
            // when the range runs past it into the next paragraph.
            let ends_para = self.lines.get(i + 1).is_none_or(|n| n.para != l.para);
            let has_break = i + 1 < self.lines.len();
            if ends_para && has_break && range.start <= l.end && range.end > l.end {
                let x = self.caret_x(l, l.end);
                merged.push((x, x + self.metrics.font_size * LINE_BREAK_SELECTION_EM));
            }
            out.extend(merged.into_iter().map(|(a, b)| [a, l.top, b - a, l.height]));
        }
        out
    }

    /// `index`'s x on line `l` (`index` within the line).
    fn caret_x(&self, l: &Line, index: usize) -> f32 {
        let base = self.paragraphs[l.para].range.start;
        let Some(last) = l.glyphs.iter().max_by_key(|g| g.start) else {
            return self.empty_line_x(l);
        };
        let local = index.saturating_sub(base);
        // The cluster holding `index`: its leading edge, or a share of the
        // way across for an index inside a ligature.
        if let Some(g) = l.glyphs.iter().find(|g| g.start <= local && local < g.end) {
            let frac = (local - g.start) as f32 / (g.end - g.start) as f32;
            return if g.level % 2 == 1 { g.x + g.w * (1.0 - frac) } else { g.x + g.w * frac };
        }
        // Past the line's last cluster: its trailing edge.
        if last.level % 2 == 1 {
            last.x
        } else {
            last.x + last.w
        }
    }

    /// Where a caret on a line with no glyphs stands: at the line's start
    /// edge for its alignment.
    fn empty_line_x(&self, l: &Line) -> f32 {
        let max_w = self.lines.iter().fold(0.0f32, |m, l| m.max(l.w));
        let room = self.width.unwrap_or(max_w);
        let rtl = self.paragraphs[l.para].rtl;
        match (self.align, rtl) {
            (Some(Align::Center), _) => room / 2.0,
            (Some(Align::Right), _) | (Some(Align::End), false) | (None | Some(Align::Justified), true) => room,
            _ => 0.0,
        }
    }
}
