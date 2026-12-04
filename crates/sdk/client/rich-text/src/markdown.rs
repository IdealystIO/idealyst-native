//! Markdown mode: where the markup of a Markdown source sits, and what
//! the editor shows instead of it.
//!
//! The source stays the value, byte for byte. [`parse`] reads it with
//! `pulldown-cmark` (CommonMark plus GFM strikethrough and task lists) and
//! returns a [`Markup`]: the delimiters to hide (`**`, `_`, `~~`, a code
//! span's backticks, a link's `[` and `](url)`), the block prefixes to show
//! as something else (`- ` as a bullet, `> ` as a bar, `# ` as nothing, a
//! task's `[ ]` as a checkbox), and the styles the rest of the text takes.
//! [`Doc`](crate::doc::Doc) builds the display text from it; the commands
//! in this module edit the source the way a person would type it.
//!
//! Nothing here rewrites the source. An edit changes the bytes it touches
//! and the rest stays as it was written, so Markdown the editor does not
//! style (tables, images, raw HTML, footnotes) passes through untouched
//! and an agent editing the same text over an API never finds it
//! reformatted.

use std::ops::Range;

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

/// How a stretch of text looks. Backends map each field onto their own
/// text attributes; several can hold at once (a bold link in a heading).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TextStyle {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    /// Inline code: monospace on a tinted ground.
    pub code: bool,
    pub link: bool,
    /// Markup the editor leaves visible but quiet (a code fence, a bullet,
    /// a quote bar, a setext underline).
    pub muted: bool,
    pub quote: bool,
    /// A line of a code block: monospace.
    pub code_block: bool,
    /// 1–6 for a heading's text, 0 otherwise.
    pub heading: u8,
}

impl TextStyle {
    pub fn is_plain(&self) -> bool {
        *self == TextStyle::default()
    }

    /// Both styles at once.
    pub fn merge(self, o: TextStyle) -> TextStyle {
        TextStyle {
            bold: self.bold || o.bold,
            italic: self.italic || o.italic,
            strike: self.strike || o.strike,
            code: self.code || o.code,
            link: self.link || o.link,
            muted: self.muted || o.muted,
            quote: self.quote || o.quote,
            code_block: self.code_block || o.code_block,
            heading: self.heading.max(o.heading),
        }
    }
}

/// How every backend draws Markdown mode, so the look is one look: a
/// heading's size over the editor's text, by level (H1 first).
pub const HEADING_SCALE: [f32; 6] = [1.6, 1.35, 1.15, 1.0, 1.0, 1.0];
/// Code (inline and blocks) in the system monospace, this much of the text
/// size: monospace reads larger than proportional type at one size.
pub const CODE_SCALE: f32 = 0.9;
/// The opacity of quiet markup (a bullet, a fence, a quote bar).
pub const MUTED_ALPHA: f32 = 0.5;
/// The opacity of quoted text.
pub const QUOTE_ALPHA: f32 = 0.75;
/// The tint behind inline code and code blocks: mid gray at this opacity,
/// which reads on light and dark grounds alike.
pub const CODE_TINT_ALPHA: f32 = 0.15;
pub const CODE_BLOCK_TINT_ALPHA: f32 = 0.1;
/// The link color where the platform has none of its own (the web).
pub const LINK_COLOR: &str = "#2563eb";

/// An inline mark a selection can carry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mark {
    Bold,
    Italic,
    Strike,
    Code,
}

impl Mark {
    /// The delimiter the editor writes for it.
    pub(crate) fn delimiter(self) -> &'static str {
        match self {
            Mark::Bold => "**",
            Mark::Italic => "_",
            Mark::Strike => "~~",
            Mark::Code => "`",
        }
    }
}

/// A line's block type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Block {
    #[default]
    Paragraph,
    /// 1–6.
    Heading(u8),
    Bullet,
    Numbered,
    Task {
        checked: bool,
    },
    Code,
}

/// What a stretch of markup shows as.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Show {
    /// Nothing: an opening delimiter. A caret at it stays before it, so
    /// text typed at a mark's left edge lands outside the mark.
    Open,
    /// Nothing: a closing delimiter. A caret at it goes after it.
    Close,
    /// A block prefix, shown as `text` (maybe empty) in `style`, and taken
    /// as one unit: a caret at or in it goes to the end of it, where the
    /// line's text starts.
    Prefix(String, TextStyle),
    /// A task's `[ ]` / `[x]`, shown as one checkbox chip.
    Check(bool),
}

/// One stretch of markup.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Span {
    pub src: Range<usize>,
    pub show: Show,
}

/// An inline mark's extent: `full` with its delimiters, `content` without.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MarkSpan {
    pub kind: MarkKind,
    pub full: Range<usize>,
    pub content: Range<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum MarkKind {
    Mark(Mark),
    Link(String),
}

/// What [`parse`] found.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Markup {
    /// Sorted by start, not overlapping.
    pub spans: Vec<Span>,
    /// Source ranges and the style each takes; may overlap and nest.
    pub runs: Vec<(Range<usize>, TextStyle)>,
    pub marks: Vec<MarkSpan>,
    /// Fenced and indented code blocks, whole.
    pub code_blocks: Vec<Range<usize>>,
}

/// One open element while walking the events.
struct Frame {
    tag: FrameTag,
    range: Range<usize>,
    first_child: Option<usize>,
    last_child: usize,
    task: Option<(Range<usize>, bool)>,
}

enum FrameTag {
    Mark(Mark),
    Link(String),
    Heading(u8),
    Quote,
    List(bool),
    Item,
    Code,
    Other,
}

/// Find the markup in `src`.
pub(crate) fn parse(src: &str) -> Markup {
    let mut m = Markup::default();
    let mut stack: Vec<Frame> = Vec::new();
    let opts = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    for (ev, range) in Parser::new_ext(src, opts).into_offset_iter() {
        if let Some(top) = stack.last_mut() {
            if !matches!(ev, Event::End(_)) {
                top.first_child = Some(top.first_child.map_or(range.start, |f| f.min(range.start)));
                top.last_child = top.last_child.max(range.end);
            }
        }
        match ev {
            Event::Start(tag) => {
                let tag = match tag {
                    Tag::Strong => FrameTag::Mark(Mark::Bold),
                    Tag::Emphasis => FrameTag::Mark(Mark::Italic),
                    Tag::Strikethrough => FrameTag::Mark(Mark::Strike),
                    Tag::Link { dest_url, .. } => FrameTag::Link(dest_url.to_string()),
                    Tag::Heading { level, .. } => FrameTag::Heading(heading_level(level)),
                    Tag::BlockQuote(_) => FrameTag::Quote,
                    Tag::List(first) => FrameTag::List(first.is_some()),
                    Tag::Item => FrameTag::Item,
                    Tag::CodeBlock(kind) => {
                        m.code_blocks.push(range.clone());
                        code_block(src, &range, matches!(kind, CodeBlockKind::Fenced(_)), &mut m);
                        FrameTag::Code
                    }
                    _ => FrameTag::Other,
                };
                stack.push(Frame { tag, range: range.clone(), first_child: None, last_child: range.start, task: None });
            }
            Event::End(end) => {
                let Some(f) = stack.pop() else { continue };
                let in_quote = stack.iter().any(|p| matches!(p.tag, FrameTag::Quote));
                let ordered = stack.iter().rev().find_map(|p| match p.tag {
                    FrameTag::List(o) => Some(o),
                    _ => None,
                });
                close(src, f, end, in_quote, ordered.unwrap_or(false), &mut m);
            }
            Event::Code(_) => {
                let n = src[range.clone()].bytes().take_while(|b| *b == b'`').count();
                if n > 0 && range.len() >= 2 * n {
                    let content = range.start + n..range.end - n;
                    m.spans.push(Span { src: range.start..content.start, show: Show::Open });
                    m.spans.push(Span { src: content.end..range.end, show: Show::Close });
                    m.runs.push((content.clone(), TextStyle { code: true, ..Default::default() }));
                    m.marks.push(MarkSpan { kind: MarkKind::Mark(Mark::Code), full: range.clone(), content });
                }
            }
            Event::TaskListMarker(checked) => {
                if let Some(item) = stack.iter_mut().rev().find(|f| matches!(f.tag, FrameTag::Item)) {
                    item.task = Some((range.clone(), checked));
                }
            }
            _ => {}
        }
    }
    m.spans.sort_by_key(|s| (s.src.start, s.src.end));
    // Two constructs claiming the same bytes (a delimiter that is also a
    // prefix in some odd input): the first wins, and the text shows.
    let mut kept: Vec<Span> = Vec::with_capacity(m.spans.len());
    for s in m.spans.drain(..) {
        if s.src.is_empty() && !matches!(s.show, Show::Prefix(..)) {
            continue;
        }
        if kept.last().map_or(true, |k| k.src.end <= s.src.start) {
            kept.push(s);
        }
    }
    m.spans = kept;
    m
}

fn heading_level(l: HeadingLevel) -> u8 {
    match l {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

/// The bar a quote's `>` shows as, one per level.
pub(crate) const QUOTE_BAR: &str = "\u{258D}";
/// What a bullet item's marker shows as.
pub(crate) const BULLET: &str = "\u{2022} ";

fn muted() -> TextStyle {
    TextStyle { muted: true, ..Default::default() }
}

fn close(src: &str, f: Frame, end: TagEnd, in_quote: bool, ordered: bool, m: &mut Markup) {
    let r = f.range.clone();
    match (f.tag, end) {
        (FrameTag::Mark(mark), _) => {
            let n = match mark {
                Mark::Bold => 2,
                Mark::Italic => 1,
                _ => src[r.clone()].bytes().take_while(|b| *b == b'~').count().max(1),
            };
            if r.len() < 2 * n {
                return;
            }
            let content = r.start + n..r.end - n;
            m.spans.push(Span { src: r.start..content.start, show: Show::Open });
            m.spans.push(Span { src: content.end..r.end, show: Show::Close });
            let style = match mark {
                Mark::Bold => TextStyle { bold: true, ..Default::default() },
                Mark::Italic => TextStyle { italic: true, ..Default::default() },
                _ => TextStyle { strike: true, ..Default::default() },
            };
            m.runs.push((content.clone(), style));
            m.marks.push(MarkSpan { kind: MarkKind::Mark(mark), full: r, content });
        }
        (FrameTag::Link(url), _) => {
            // `[text](url)`, `[text][ref]`, `<url>`: everything round the
            // text is markup. A link with no text shows as written.
            let Some(first) = f.first_child else { return };
            let content = first..f.last_child.min(r.end);
            if content.start <= r.start || content.end >= r.end {
                return;
            }
            m.spans.push(Span { src: r.start..content.start, show: Show::Open });
            m.spans.push(Span { src: content.end..r.end, show: Show::Close });
            m.runs.push((content.clone(), TextStyle { link: true, ..Default::default() }));
            m.marks.push(MarkSpan { kind: MarkKind::Link(url), full: r, content });
        }
        (FrameTag::Heading(level), _) => {
            let line_end = line_end(src, r.start).min(r.end.max(r.start));
            if src.as_bytes().get(r.start) == Some(&b'#') {
                let hashes = src[r.start..].bytes().take_while(|b| *b == b'#').count();
                let mut content_start = r.start + hashes;
                content_start += src[content_start..line_end].bytes().take_while(|b| *b == b' ' || *b == b'\t').count();
                m.spans.push(Span { src: r.start..content_start, show: Show::Prefix(String::new(), TextStyle::default()) });
                // An optional closing sequence: ` ##` at the line's end.
                let line = &src[content_start..line_end];
                let trimmed = line.trim_end();
                let closing = trimmed.len() - trimmed.trim_end_matches('#').len();
                let mut content_end = content_start + trimmed.len();
                if closing > 0 && closing < trimmed.len() && trimmed[..trimmed.len() - closing].ends_with([' ', '\t']) {
                    let before = trimmed[..trimmed.len() - closing].trim_end().len();
                    m.spans.push(Span { src: content_start + before..content_start + trimmed.len(), show: Show::Close });
                    content_end = content_start + before;
                }
                m.runs.push((content_start..content_end, TextStyle { heading: level, ..Default::default() }));
            } else {
                // Setext: the text line, then its `===` / `---` underline,
                // which stays visible (hiding it would join two lines).
                let first_end = line_end;
                m.runs.push((r.start..first_end, TextStyle { heading: level, ..Default::default() }));
                if first_end < r.end {
                    m.runs.push((first_end..r.end, muted()));
                }
            }
        }
        (FrameTag::Quote, _) if !in_quote => {
            // Each line of the outermost quote: its `>` markers, however
            // deep, show as one bar per level.
            let mut at = r.start;
            while at < r.end {
                let le = line_end(src, at);
                let line = &src[at..le];
                let indent = line.bytes().take_while(|b| *b == b' ').count();
                let mut p = indent;
                let mut depth = 0;
                while line.as_bytes().get(p) == Some(&b'>') {
                    depth += 1;
                    p += 1;
                    if line.as_bytes().get(p) == Some(&b' ') {
                        p += 1;
                    }
                    p += line[p..].bytes().take_while(|b| *b == b' ').count().min(3);
                }
                if depth > 0 {
                    let text = format!("{} ", QUOTE_BAR.repeat(depth));
                    m.spans.push(Span { src: at + indent..at + p, show: Show::Prefix(text, muted()) });
                }
                m.runs.push((at..le, TextStyle { quote: true, ..Default::default() }));
                at = le + 1;
            }
        }
        (FrameTag::Item, _) => {
            // The marker: `-`, `*`, `+`, or digits and `.` / `)`, then its
            // spaces. Indentation before it stays as written.
            let line = &src[r.start..line_end(src, r.start)];
            let indent = line.bytes().take_while(|b| *b == b' ' || *b == b'\t').count();
            let rest = &line[indent..];
            let marker = if rest.starts_with(['-', '*', '+']) {
                1
            } else {
                let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
                if digits > 0 && rest[digits..].starts_with(['.', ')']) {
                    digits + 1
                } else {
                    return;
                }
            };
            let spaces = rest[marker..].bytes().take_while(|b| *b == b' ').count();
            let spaces = if spaces > 4 { 1 } else { spaces };
            let start = r.start + indent;
            let content = start + marker + spaces;
            match f.task {
                Some((t, checked)) if t.start >= content => {
                    // `- [ ] ` : the marker shows as nothing, the box as a
                    // checkbox (taking its one following space with it).
                    m.spans.push(Span { src: start..t.start, show: Show::Prefix(String::new(), TextStyle::default()) });
                    let end = if src.as_bytes().get(t.end) == Some(&b' ') { t.end + 1 } else { t.end };
                    m.spans.push(Span { src: t.start..end, show: Show::Check(checked) });
                }
                _ => {
                    let text = if ordered { format!("{} ", &rest[..marker]) } else { BULLET.to_owned() };
                    m.spans.push(Span { src: start..content, show: Show::Prefix(text, muted()) });
                }
            }
        }
        _ => {}
    }
}

/// A code block: monospace, its fence lines quiet.
fn code_block(src: &str, r: &Range<usize>, fenced: bool, m: &mut Markup) {
    m.runs.push((r.clone(), TextStyle { code_block: true, ..Default::default() }));
    if fenced {
        let first = r.start..line_end(src, r.start);
        m.runs.push((first.clone(), muted()));
        let body = src[r.clone()].trim_end_matches('\n');
        if let Some(nl) = body.rfind('\n') {
            let last = r.start + nl + 1..r.start + body.len();
            let t = src[last.clone()].trim_start();
            if t.starts_with("```") || t.starts_with("~~~") {
                m.runs.push((last, muted()));
            }
        }
    }
}

/// The end of the line `at` is on (its `\n`, or the end of the text).
pub(crate) fn line_end(src: &str, at: usize) -> usize {
    src[at.min(src.len())..].find('\n').map_or(src.len(), |n| at + n)
}

/// The start of the line `at` is on.
pub(crate) fn line_start(src: &str, at: usize) -> usize {
    src[..at.min(src.len())].rfind('\n').map_or(0, |n| n + 1)
}

// ── Line prefixes, read textually for the commands ─────────────────────

/// The block markup at the start of one line, as typed.
#[derive(Clone, Debug, PartialEq, Default)]
pub(crate) struct LinePrefix {
    /// The line's first byte.
    pub start: usize,
    /// Spaces before anything else.
    pub indent: usize,
    /// The `>` markers and their spaces.
    pub quote: Range<usize>,
    pub quote_depth: usize,
    /// A list marker and its spaces (`- `, `12. `), with its kind.
    pub list: Option<(Range<usize>, bool)>,
    /// A task box and its space, and whether it is ticked.
    pub task: Option<(Range<usize>, bool)>,
    /// `#`s and their spaces, with the level.
    pub heading: Option<(Range<usize>, u8)>,
    /// Where the line's text starts.
    pub content: usize,
}

impl LinePrefix {
    pub fn block(&self) -> Block {
        if let Some((_, l)) = self.heading {
            return Block::Heading(l);
        }
        match (self.list.as_ref(), self.task.as_ref()) {
            (Some(_), Some((_, c))) => Block::Task { checked: *c },
            (Some((_, true)), None) => Block::Numbered,
            (Some((_, false)), None) => Block::Bullet,
            _ => Block::Paragraph,
        }
    }
}

/// Read the block markup at the start of the line `at` is on.
pub(crate) fn line_prefix(src: &str, at: usize) -> LinePrefix {
    let start = line_start(src, at);
    let line = &src[start..line_end(src, start)];
    let b = line.as_bytes();
    let mut p = b.iter().take_while(|c| **c == b' ').count();
    let indent = p;
    let q0 = p;
    let mut quote_depth = 0;
    while b.get(p) == Some(&b'>') {
        quote_depth += 1;
        p += 1;
        if b.get(p) == Some(&b' ') {
            p += 1;
        }
    }
    let quote = start + q0..start + p;
    p += b[p..].iter().take_while(|c| **c == b' ').count();
    let mut out = LinePrefix { start, indent, quote, quote_depth, content: start + p, ..Default::default() };
    let rest = &line[p..];
    if rest.starts_with('#') {
        let hashes = rest.bytes().take_while(|c| *c == b'#').count();
        let after = &rest[hashes..];
        if hashes <= 6 && (after.is_empty() || after.starts_with(' ')) {
            let spaces = after.bytes().take_while(|c| *c == b' ').count();
            out.heading = Some((start + p..start + p + hashes + spaces, hashes as u8));
            out.content = start + p + hashes + spaces;
            return out;
        }
    }
    let marker = if rest.starts_with(['-', '*', '+']) && (rest.len() == 1 || rest[1..].starts_with(' ')) {
        Some((1, false))
    } else {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        (digits > 0 && digits < 10 && rest[digits..].starts_with(['.', ')']) && (rest.len() == digits + 1 || rest[digits + 1..].starts_with(' ')))
            .then_some((digits + 1, true))
    };
    if let Some((len, ordered)) = marker {
        let spaces = rest[len..].bytes().take_while(|c| *c == b' ').count().min(4);
        let lr = start + p..start + p + len + spaces;
        out.content = lr.end;
        out.list = Some((lr.clone(), ordered));
        let after = &src[lr.end..line_end(src, lr.end)];
        for (box_, checked) in [("[ ]", false), ("[x]", true), ("[X]", true)] {
            if after.starts_with(box_) && (after.len() == 3 || after[3..].starts_with(' ')) {
                let end = lr.end + 3 + usize::from(after.len() > 3);
                out.task = Some((lr.end..end, checked));
                out.content = end;
            }
        }
    }
    out
}

// ── Commands ────────────────────────────────────────────────────────────

/// What a command does to the source: edits to apply (ranges into the
/// source BEFORE any of them, not overlapping), and the selection after.
#[derive(Clone, Debug, PartialEq, Default)]
pub(crate) struct Change {
    pub edits: Vec<(Range<usize>, String)>,
    pub selection: Range<usize>,
}

impl Change {
    /// The source with the edits applied.
    pub fn apply(&self, src: &str) -> String {
        let mut edits = self.edits.clone();
        edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
        let mut out = src.to_owned();
        for (r, t) in edits {
            out.replace_range(r, &t);
        }
        out
    }
}

/// Where a source offset ends up after `edits` (each `(range, text)` of
/// the old source). An offset inside a replaced range goes to the end of
/// its replacement.
pub(crate) fn shift(at: usize, edits: &[(Range<usize>, String)]) -> usize {
    let mut delta: isize = 0;
    for (r, t) in edits {
        if r.end <= at {
            delta += t.len() as isize - r.len() as isize;
        } else if r.start < at {
            return (r.start as isize + delta) as usize + t.len();
        }
    }
    (at as isize + delta) as usize
}

/// The selection's formatting, for a toolbar.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Format {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    /// The link the caret is in, with its destination.
    pub link: Option<String>,
    /// The block type of the line the caret is on.
    pub block: Block,
    /// The line is in a quote.
    pub quoted: bool,
}

impl Format {
    pub fn has(&self, mark: Mark) -> bool {
        match mark {
            Mark::Bold => self.bold,
            Mark::Italic => self.italic,
            Mark::Strike => self.strike,
            Mark::Code => self.code,
        }
    }
}

/// The formatting at `sel`: a mark is on when it covers the whole
/// selection (or the caret).
pub(crate) fn format_at(src: &str, m: &Markup, sel: Range<usize>) -> Format {
    let covers = |ms: &MarkSpan| {
        if sel.is_empty() {
            ms.content.start <= sel.start && sel.start <= ms.content.end
        } else {
            ms.full.start <= sel.start && sel.end <= ms.full.end
        }
    };
    let mut f = Format::default();
    for ms in m.marks.iter().filter(|ms| covers(ms)) {
        match &ms.kind {
            MarkKind::Mark(Mark::Bold) => f.bold = true,
            MarkKind::Mark(Mark::Italic) => f.italic = true,
            MarkKind::Mark(Mark::Strike) => f.strike = true,
            MarkKind::Mark(Mark::Code) => f.code = true,
            MarkKind::Link(url) => f.link = Some(url.clone()),
        }
    }
    let lp = line_prefix(src, sel.start);
    f.quoted = lp.quote_depth > 0;
    f.block = if m.code_blocks.iter().any(|c| c.start <= sel.start && sel.start < c.end.max(c.start + 1)) {
        Block::Code
    } else {
        lp.block()
    };
    f
}

/// The innermost mark span of `kind` that `sel` sits in.
fn enclosing<'a>(m: &'a Markup, kind: &MarkKind, sel: &Range<usize>) -> Option<&'a MarkSpan> {
    m.marks
        .iter()
        .filter(|ms| {
            let same = match (&ms.kind, kind) {
                (MarkKind::Mark(a), MarkKind::Mark(b)) => a == b,
                (MarkKind::Link(_), MarkKind::Link(_)) => true,
                _ => false,
            };
            same && if sel.is_empty() {
                ms.content.start <= sel.start && sel.start <= ms.content.end
            } else {
                ms.full.start <= sel.start && sel.end <= ms.full.end
            }
        })
        .min_by_key(|ms| ms.full.len())
}

/// Turn `mark` on or off over `sel`. With a caret and no mark there, the
/// delimiters go in with the caret between them; typing then lands inside
/// (see the engine's pending caret).
pub(crate) fn toggle_mark(src: &str, m: &Markup, sel: Range<usize>, mark: Mark) -> Change {
    if let Some(ms) = enclosing(m, &MarkKind::Mark(mark), &sel) {
        // Off: the delimiters go, the text stays where it was.
        let open = ms.full.start..ms.content.start;
        let close = ms.content.end..ms.full.end;
        let edits = vec![(open.clone(), String::new()), (close.clone(), String::new())];
        let a = shift(sel.start.max(ms.content.start), &edits);
        let b = shift(sel.end.min(ms.content.end).max(sel.start.max(ms.content.start)), &edits);
        return Change { edits, selection: a..b };
    }
    let d = mark.delimiter();
    if sel.is_empty() {
        let at = sel.start;
        return Change { edits: vec![(at..at, format!("{d}{d}"))], selection: at + d.len()..at + d.len() };
    }
    // Markdown cannot open a mark on a space or close one after it: the
    // delimiters hug the selected words.
    let text = &src[sel.clone()];
    let lead = text.len() - text.trim_start().len();
    let trail = text.len() - text.trim_end().len();
    if lead + trail >= text.len() {
        return Change { edits: Vec::new(), selection: sel };
    }
    let a = sel.start + lead;
    let b = sel.end - trail;
    let edits = vec![(a..a, d.to_owned()), (b..b, d.to_owned())];
    Change { edits, selection: a + d.len()..b + d.len() }
}

/// Make `url` the link over `sel`, or change the link the caret is in.
/// `None` takes the link away and keeps its text.
pub(crate) fn set_link(src: &str, m: &Markup, sel: Range<usize>, url: Option<&str>) -> Change {
    if let Some(ms) = enclosing(m, &MarkKind::Link(String::new()), &sel) {
        let open = ms.full.start..ms.content.start;
        let close = ms.content.end..ms.full.end;
        let edits = match url {
            None => vec![(open, String::new()), (close, String::new())],
            Some(u) => vec![(close, format!("]({})", link_dest(u)))],
        };
        let a = shift(ms.content.start, &edits);
        let b = shift(ms.content.end, &edits);
        return Change { selection: a..b, edits };
    }
    let Some(url) = url else { return Change { edits: Vec::new(), selection: sel } };
    let text = &src[sel.clone()];
    if sel.is_empty() || text.contains('\n') {
        let label = if sel.is_empty() { url.to_owned() } else { text.replace('\n', " ") };
        let ins = format!("[{label}]({})", link_dest(url));
        let start = sel.start + 1;
        return Change { edits: vec![(sel.clone(), ins)], selection: start..start + label.len() };
    }
    let edits = vec![(sel.start..sel.start, "[".to_owned()), (sel.end..sel.end, format!("]({})", link_dest(url)))];
    Change { edits, selection: sel.start + 1..sel.end + 1 }
}

/// A destination as Markdown writes it: angle brackets when it holds a
/// space or a parenthesis, which would end it otherwise.
fn link_dest(url: &str) -> String {
    if url.contains([' ', '(', ')']) {
        format!("<{}>", url.replace('>', "%3E"))
    } else {
        url.to_owned()
    }
}

/// The lines `sel` touches, by their first byte.
fn lines_of(src: &str, sel: &Range<usize>) -> Vec<usize> {
    let mut out = vec![line_start(src, sel.start)];
    let mut at = out[0];
    loop {
        let le = line_end(src, at);
        if le >= sel.end.max(sel.start + 1).min(src.len()) || le >= src.len() {
            break;
        }
        // A selection that ends at the very start of a line does not take it.
        if le + 1 >= sel.end && sel.end > sel.start {
            break;
        }
        at = le + 1;
        out.push(at);
    }
    out
}

/// Give every line `sel` touches block type `block`: its old list or
/// heading markup goes, quotes and indentation stay. Setting the type a
/// line already has turns it back into a paragraph, so a toolbar button
/// toggles. A code block wraps the lines in a fence (or unwraps the block
/// the caret is in).
pub(crate) fn set_block(src: &str, m: &Markup, sel: Range<usize>, block: Block) -> Change {
    if block == Block::Code {
        return toggle_code_block(src, m, sel);
    }
    let lines = lines_of(src, &sel);
    let current = line_prefix(src, sel.start).block();
    let same = std::mem::discriminant(&current) == std::mem::discriminant(&block)
        && !matches!(block, Block::Heading(l) if Block::Heading(l) != current);
    let target = if same { Block::Paragraph } else { block };
    let mut edits = Vec::new();
    let mut number = 1;
    for ls in lines {
        let lp = line_prefix(src, ls);
        let from = lp.heading.as_ref().map(|h| h.0.start).or(lp.list.as_ref().map(|l| l.0.start)).unwrap_or(lp.content);
        let new = match target {
            Block::Paragraph | Block::Code => String::new(),
            Block::Heading(l) => format!("{} ", "#".repeat(l.clamp(1, 6) as usize)),
            Block::Bullet => "- ".to_owned(),
            Block::Numbered => {
                let s = format!("{number}. ");
                number += 1;
                s
            }
            Block::Task { checked } => format!("- [{}] ", if checked { 'x' } else { ' ' }),
        };
        if src[from..lp.content] != new {
            edits.push((from..lp.content, new));
        }
    }
    let a = shift(sel.start, &edits);
    let b = shift(sel.end, &edits);
    Change { edits, selection: a..b }
}

fn toggle_code_block(src: &str, m: &Markup, sel: Range<usize>) -> Change {
    if let Some(cb) = m.code_blocks.iter().find(|c| c.start <= sel.start && sel.start <= c.end) {
        let body = &src[cb.clone()];
        let fenced = body.starts_with("```") || body.starts_with("~~~");
        if fenced {
            let first = cb.start..(line_end(src, cb.start) + 1).min(src.len());
            let trimmed_end = cb.start + body.trim_end_matches('\n').len();
            let last_start = line_start(src, trimmed_end.saturating_sub(1).max(cb.start));
            let mut edits = vec![(first.clone(), String::new())];
            if last_start > first.start {
                let last_end = (trimmed_end + 1).min(src.len()).max(trimmed_end);
                let t = src[last_start..trimmed_end].trim_start();
                if t.starts_with("```") || t.starts_with("~~~") {
                    // The closing fence and the line break before it.
                    edits.push((last_start.saturating_sub(1).max(first.end.min(last_start))..last_end.min(src.len()), String::new()));
                    if edits[1].0.start < first.end {
                        edits[1].0.start = first.end;
                    }
                }
            }
            let a = shift(sel.start, &edits);
            let b = shift(sel.end, &edits);
            return Change { edits, selection: a..b };
        }
    }
    let lines = lines_of(src, &sel);
    let first = lines[0];
    let last_end = line_end(src, *lines.last().unwrap_or(&first));
    let edits = vec![(first..first, "```\n".to_owned()), (last_end..last_end, "\n```".to_owned())];
    Change { selection: shift(sel.start, &edits)..shift(sel.end, &edits).max(shift(sel.start, &edits)), edits }
}

/// Quote the lines `sel` touches, or (when every one is quoted) take one
/// level of quote away.
pub(crate) fn toggle_quote(src: &str, sel: Range<usize>) -> Change {
    let lines = lines_of(src, &sel);
    let all_quoted = lines.iter().all(|ls| line_prefix(src, *ls).quote_depth > 0);
    let mut edits = Vec::new();
    for ls in lines {
        let lp = line_prefix(src, ls);
        if all_quoted {
            let q = &src[lp.quote.clone()];
            let end = if q.as_bytes().get(1) == Some(&b' ') { 2 } else { 1 };
            edits.push((lp.quote.start..lp.quote.start + end, String::new()));
        } else if lp.quote_depth == 0 {
            let at = ls + lp.indent;
            edits.push((at..at, "> ".to_owned()));
        }
    }
    Change { selection: shift(sel.start, &edits)..shift(sel.end, &edits), edits }
}

/// Tick or untick the task box on `line`.
pub(crate) fn toggle_task_at(src: &str, at: usize) -> Option<Change> {
    let lp = line_prefix(src, at);
    let (r, checked) = lp.task?;
    let box_ = r.start..r.start + 3;
    let edits = vec![(box_, if checked { "[ ]" } else { "[x]" }.to_owned())];
    Some(Change { edits, selection: at..at })
}

/// The list indentation of the item `at` belongs under: the content column
/// of the nearest list line above with less indentation. Indenting a line
/// moves it to that column; outdenting moves it back to the parent's.
pub(crate) fn indent(src: &str, sel: Range<usize>, deeper: bool) -> Option<Change> {
    let lines = lines_of(src, &sel);
    if line_prefix(src, sel.start).list.is_none() {
        return None;
    }
    let mut edits = Vec::new();
    for ls in lines {
        let lp = line_prefix(src, ls);
        let Some((list, _)) = lp.list.as_ref() else { continue };
        let indent = list.start - ls;
        if deeper {
            // Under the previous item's text.
            let Some(prev) = previous_item(src, ls, |i| i <= indent) else { continue };
            let width = prev.content - prev.list.as_ref().map_or(prev.content, |l| l.0.start);
            let target = (prev.list.as_ref().unwrap().0.start - prev.start) + width;
            if target > indent {
                edits.push((ls..ls, " ".repeat(target - indent)));
            }
        } else if indent > 0 {
            let parent = previous_item(src, ls, |i| i < indent);
            let target = parent.map_or(0, |p| p.list.as_ref().unwrap().0.start - p.start);
            edits.push((ls..ls + (indent - target).min(indent), String::new()));
        }
    }
    if edits.is_empty() {
        return None;
    }
    Some(Change { selection: shift(sel.start, &edits)..shift(sel.end, &edits), edits })
}

fn previous_item(src: &str, line: usize, fits: impl Fn(usize) -> bool) -> Option<LinePrefix> {
    let mut at = line;
    while at > 0 {
        at = line_start(src, at - 1);
        let lp = line_prefix(src, at);
        match lp.list.as_ref() {
            Some(l) if fits(l.0.start - at) => return Some(lp),
            Some(_) => continue,
            None if src[at..line_end(src, at)].trim().is_empty() => continue,
            None => return None,
        }
    }
    None
}

/// What Enter does at a caret in Markdown: continue the list or quote the
/// line is in, or end it when the item is empty. `None` for a plain line
/// break (a paragraph, a heading, inside a code block).
pub(crate) fn enter(src: &str, m: &Markup, at: usize) -> Option<Change> {
    if m.code_blocks.iter().any(|c| c.start < at && at < c.end) {
        return None;
    }
    let lp = line_prefix(src, at);
    if at < lp.content {
        return None;
    }
    let le = line_end(src, at);
    let empty = src[lp.content..le].trim().is_empty();
    if lp.list.is_none() && lp.quote_depth == 0 {
        return None;
    }
    if empty {
        // An empty item or quote line: Enter ends the list or quote. The
        // line becomes blank and the caret goes to a new line under it: a
        // line written straight after an item would be read as more of
        // that item (a lazy continuation), not a paragraph of its own.
        let edits = vec![(lp.start..le, "\n".to_owned())];
        let caret = lp.start + 1;
        return Some(Change { selection: caret..caret, edits });
    }
    let mut prefix = " ".repeat(lp.indent);
    prefix.push_str(&src[lp.quote.clone()]);
    if let Some((l, ordered)) = &lp.list {
        prefix.push_str(&" ".repeat(l.start - lp.quote.end));
        if *ordered {
            let marker = src[l.clone()].trim_end();
            let n: u64 = marker[..marker.len() - 1].parse().unwrap_or(1);
            let delim = &marker[marker.len() - 1..];
            prefix.push_str(&format!("{}{delim} ", n + 1));
        } else {
            prefix.push_str(&src[l.start..l.start + 1]);
            prefix.push(' ');
        }
        if lp.task.is_some() {
            prefix.push_str("[ ] ");
        }
    }
    let ins = format!("\n{prefix}");
    let caret = at + ins.len();
    Some(Change { edits: vec![(at..at, ins)], selection: caret..caret })
}

/// What Backspace does at a caret at the very start of a line's text: take
/// the line's block markup away (a list item, a task, a heading, one level
/// of quote), as an editor that shows no markup must. `None` anywhere else.
///
/// A list item turned back into text right under another item is, to
/// CommonMark, a lazy continuation of that item: this editor shows it as
/// its own line, and another renderer joins it to the item above. Adding
/// the blank line Markdown needs there would move the text as it is
/// edited, so the line is left as typed.
pub(crate) fn backspace_at_block_start(src: &str, at: usize) -> Option<Change> {
    let lp = line_prefix(src, at);
    if at != lp.content || at == lp.start {
        return None;
    }
    let range = if let Some((h, _)) = lp.heading {
        h
    } else if let Some((l, _)) = lp.list {
        // The marker and its box go; the indentation stays, so a nested
        // item becomes a paragraph under its parent.
        l.start..lp.task.map_or(l.end, |t| t.0.end)
    } else if lp.quote_depth > 0 {
        let q = &src[lp.quote.clone()];
        let last = q.rfind('>').unwrap_or(0);
        lp.quote.start + last..lp.quote.end
    } else {
        return None;
    };
    let edits = vec![(range.clone(), String::new())];
    Some(Change { selection: range.start..range.start, edits })
}

/// Typing at the start of a line that turns it into a block. Markdown
/// itself does most of these (`# `, `- `, `1. `, `> ` start blocks as they
/// are typed); this adds the one it does not: `[] ` or `[ ] ` on a plain
/// line starts a task.
pub(crate) fn typed_shortcut(src: &str, at: usize) -> Option<Change> {
    let lp = line_prefix(src, at);
    if lp.list.is_some() || lp.heading.is_some() {
        return None;
    }
    let text = &src[lp.content..at];
    let (box_, checked) = match text {
        "[] " | "[ ] " => (text.len(), false),
        "[x] " | "[X] " => (text.len(), true),
        _ => return None,
    };
    let _ = box_;
    let ins = format!("- [{}] ", if checked { 'x' } else { ' ' });
    let edits = vec![(lp.content..at, ins.clone())];
    let caret = lp.content + ins.len();
    Some(Change { edits, selection: caret..caret })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spans(src: &str) -> Vec<(String, Show)> {
        parse(src).spans.into_iter().map(|s| (src[s.src].to_owned(), s.show)).collect()
    }

    #[test]
    fn inline_delimiters_are_hidden_around_their_text() {
        let s = spans("a **b** _c_ ~~d~~ `e`");
        assert_eq!(
            s,
            [
                ("**".into(), Show::Open),
                ("**".into(), Show::Close),
                ("_".into(), Show::Open),
                ("_".into(), Show::Close),
                ("~~".into(), Show::Open),
                ("~~".into(), Show::Close),
                ("`".into(), Show::Open),
                ("`".into(), Show::Close),
            ]
        );
    }

    #[test]
    fn a_link_hides_its_brackets_and_destination() {
        let src = "see [the docs](https://x.y/a) now";
        assert_eq!(spans(src), [("[".into(), Show::Open), ("](https://x.y/a)".into(), Show::Close)]);
        let m = parse(src);
        assert_eq!(m.marks[0].kind, MarkKind::Link("https://x.y/a".into()));
        assert_eq!(&src[m.marks[0].content.clone()], "the docs");
    }

    #[test]
    fn block_prefixes_show_as_bullets_bars_and_nothing() {
        let s = spans("# Title\n- one\n1. two\n> quoted\n- [ ] task\n");
        assert_eq!(
            s,
            [
                ("# ".into(), Show::Prefix(String::new(), TextStyle::default())),
                ("- ".into(), Show::Prefix(BULLET.into(), muted())),
                ("1. ".into(), Show::Prefix("1. ".into(), muted())),
                ("> ".into(), Show::Prefix(format!("{QUOTE_BAR} "), muted())),
                ("- ".into(), Show::Prefix(String::new(), TextStyle::default())),
                ("[ ] ".into(), Show::Check(false)),
            ]
        );
    }

    #[test]
    fn nested_quotes_show_a_bar_per_level() {
        let s = spans("> > deep\n");
        assert_eq!(s, [("> > ".into(), Show::Prefix(format!("{QUOTE_BAR}{QUOTE_BAR} "), muted()))]);
    }

    #[test]
    fn what_the_editor_does_not_style_stays_as_written() {
        for src in ["| a | b |\n|---|---|\n| 1 | 2 |\n", "![alt](i.png)", "<b>x</b>", "a[^1]\n\n[^1]: note\n"] {
            assert!(parse(src).spans.iter().all(|s| !matches!(s.show, Show::Prefix(..) | Show::Check(_))), "{src}");
        }
        assert!(parse("![alt](i.png)").spans.is_empty(), "an image shows its source");
    }

    #[test]
    fn heading_closing_hashes_hide_and_setext_underlines_show() {
        let s = spans("## Title ##\n");
        assert_eq!(s[1], (" ##".into(), Show::Close));
        let m = parse("Title\n=====\n");
        assert!(m.spans.is_empty());
        assert!(m.runs.iter().any(|(_, st)| st.heading == 1));
    }

    #[test]
    fn toggling_bold_wraps_the_selected_words_and_unwraps_them() {
        let src = "say hello there";
        let c = toggle_mark(src, &parse(src), 3..10, Mark::Bold);
        let out = c.apply(src);
        assert_eq!(out, "say **hello** there", "the delimiters hug the words, not the spaces");
        assert_eq!(&out[c.selection.clone()], "hello");
        let off = toggle_mark(&out, &parse(&out), c.selection.clone(), Mark::Bold);
        assert_eq!(off.apply(&out), src);
    }

    #[test]
    fn toggling_a_mark_at_a_caret_inserts_an_empty_pair() {
        let c = toggle_mark("ab", &parse("ab"), 1..1, Mark::Italic);
        assert_eq!(c.apply("ab"), "a__b");
        assert_eq!(c.selection, 2..2);
    }

    #[test]
    fn a_link_wraps_a_selection_and_unlinks_back_to_its_text() {
        let src = "read this";
        let c = set_link(src, &parse(src), 5..9, Some("https://e.com"));
        let out = c.apply(src);
        assert_eq!(out, "read [this](https://e.com)");
        let changed = set_link(&out, &parse(&out), 7..7, Some("https://f.com/a b"));
        assert_eq!(changed.apply(&out), "read [this](<https://f.com/a b>)");
        let gone = set_link(&out, &parse(&out), 7..7, None);
        assert_eq!(gone.apply(&out), "read this");
    }

    #[test]
    fn set_block_rewrites_line_prefixes_and_toggles_back() {
        let src = "one\ntwo";
        let c = set_block(src, &parse(src), 0..7, Block::Numbered);
        let out = c.apply(src);
        assert_eq!(out, "1. one\n2. two");
        let b = set_block(&out, &parse(&out), 3..3, Block::Bullet);
        assert_eq!(b.apply(&out), "- one\n2. two", "only the caret's line");
        let p = set_block(&out, &parse(&out), 3..12, Block::Numbered);
        assert_eq!(p.apply(&out), "one\ntwo", "the type it has: back to paragraphs");
        let q = "> - a";
        let h = set_block(q, &parse(q), 4..4, Block::Heading(2));
        assert_eq!(h.apply(q), "> ## a", "a quote keeps its marker");
    }

    #[test]
    fn code_block_wraps_lines_in_a_fence_and_unwraps() {
        let src = "a\nb";
        let c = set_block(src, &parse(src), 0..3, Block::Code);
        let out = c.apply(src);
        assert_eq!(out, "```\na\nb\n```");
        let back = set_block(&out, &parse(&out), 5..5, Block::Code);
        assert_eq!(back.apply(&out), "a\nb");
    }

    #[test]
    fn enter_continues_a_list_and_ends_it_on_an_empty_item() {
        let src = "- a";
        let c = enter(src, &parse(src), 3).unwrap();
        let out = c.apply(src);
        assert_eq!(out, "- a\n- ");
        let end = enter(&out, &parse(&out), out.len()).unwrap();
        let ended = end.apply(&out);
        assert_eq!(ended, "- a\n\n", "an empty item ends the list, a blank line after it");
        assert_eq!(end.selection, 5..5);
        assert_eq!(parse(&format!("{ended}after")).spans.len(), 1, "what follows is its own paragraph, not the item's");
        let n = "9. x";
        assert_eq!(enter(n, &parse(n), 4).unwrap().apply(n), "9. x\n10. ");
        let t = "  - [x] done";
        assert_eq!(enter(t, &parse(t), t.len()).unwrap().apply(t), "  - [x] done\n  - [ ] ");
        let q = "> said";
        assert_eq!(enter(q, &parse(q), q.len()).unwrap().apply(q), "> said\n> ");
        assert!(enter("plain", &parse("plain"), 5).is_none());
        let code = "```\nx\n```";
        assert!(enter(code, &parse(code), 5).is_none(), "a code block takes a plain line break");
    }

    #[test]
    fn backspace_at_a_blocks_start_removes_its_markup() {
        for (src, at, out) in [("# T", 2, "T"), ("- a", 2, "a"), ("  - [ ] t", 8, "  t"), ("> > q", 4, "> q")] {
            let c = backspace_at_block_start(src, at).unwrap_or_else(|| panic!("{src}"));
            assert_eq!(c.apply(src), out, "{src}");
        }
        assert!(backspace_at_block_start("- ab", 3).is_none(), "inside the text: an ordinary Backspace");
        assert!(backspace_at_block_start("ab", 0).is_none());
    }

    #[test]
    fn tab_indents_an_item_under_the_one_above_and_back() {
        let src = "- a\n- b";
        let c = indent(src, 6..6, true).unwrap();
        let out = c.apply(src);
        assert_eq!(out, "- a\n  - b");
        let o = indent(&out, 8..8, false).unwrap();
        assert_eq!(o.apply(&out), src);
        let n = "1. a\n1. b";
        assert_eq!(indent(n, 8..8, true).unwrap().apply(n), "1. a\n   1. b", "under an ordered item's text");
        assert!(indent("plain", 2..2, true).is_none());
    }

    #[test]
    fn a_typed_box_starts_a_task() {
        let src = "[] ";
        let c = typed_shortcut(src, 3).unwrap();
        assert_eq!(c.apply(src), "- [ ] ");
        assert!(typed_shortcut("x[] ", 4).is_none());
    }

    #[test]
    fn quote_wraps_lines_and_unwraps_one_level() {
        let src = "a\nb";
        let c = toggle_quote(src, 0..3);
        let out = c.apply(src);
        assert_eq!(out, "> a\n> b");
        assert_eq!(toggle_quote(&out, 0..out.len()).apply(&out), src);
        let mixed = "> a\nb";
        assert_eq!(toggle_quote(mixed, 0..mixed.len()).apply(mixed), "> a\n> b", "some quoted: all of them become quoted");
        let deep = "> > x";
        assert_eq!(toggle_quote(deep, 4..4).apply(deep), "> x");
    }

    #[test]
    fn a_task_ticks_and_unticks() {
        let src = "- [ ] a";
        let c = toggle_task_at(src, 2).unwrap();
        assert_eq!(c.apply(src), "- [x] a");
    }

    #[test]
    fn format_reports_the_marks_and_block_at_the_caret() {
        let src = "## **b** [l](u)";
        let m = parse(src);
        let f = format_at(src, &m, 5..5);
        assert!(f.bold);
        assert_eq!(f.block, Block::Heading(2));
        assert_eq!(format_at(src, &m, 11..11).link.as_deref(), Some("u"));
        let q = "> - [x] t";
        assert_eq!(format_at(q, &parse(q), 9..9), Format { block: Block::Task { checked: true }, quoted: true, ..Default::default() });
    }
}
