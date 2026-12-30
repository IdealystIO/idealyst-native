//! Styled text runs — inline-styled ranges inside a single text
//! primitive.
//!
//! A paragraph that mixes prose with inline code (or any other
//! per-range emphasis) is ONE text node whose content is a list of
//! [`TextRun`]s. Inline wrapping is delegated to each backend's own
//! text engine — `NSAttributedString` on Apple, `SpannableString` on
//! Android, nested `<span>`s on web/SSR, rich spans of the GPU text
//! layer on the GPU backend — which is the only place mixed-style text can wrap
//! *through* run boundaries as a single paragraph. The framework's
//! layout tree (Taffy) has no inline formatting context, so modeling
//! runs as sibling text nodes can never converge across backends;
//! modeling them inside one node always can (CLAUDE.md §7).
//!
//! [`TextRunStyle`] is deliberately a narrow subset of `StyleRules`:
//! only properties every backend's attributed-text mechanism supports
//! uniformly (font family/weight/style/size, foreground, background,
//! underline). No padding, no corner radius — a chip with rounded
//! corners can't be expressed by `NSAttributedString`/`Spannable`
//! without custom drawing, and a web-only nicety would violate the
//! convergence rule.
//! Colors and sizes are `Tokenized` so they participate in theming:
//! web emits them as `var(--token)` (theme swaps ride the CSS
//! cascade); native backends resolve them at realize time and get
//! re-realized through the theme cohort (see the vocabulary's
//! `handlers::text`).
//!
//! A run can be a link ([`TextRun::link`]): the host renders the range as
//! a real link (an `<a href>` on web; a pressable range with a pointer
//! cursor and the accessibility link role elsewhere) and, when it is
//! activated, calls the handler the text node was given — by default
//! [`activate_link`], which opens the target unless the app's
//! [`LinkHandler`] handled it.
//!
//! Reactive content is out of scope for styled runs: the run list is
//! static per node. Reactive text rides the `Bound`/`JsBinding`
//! machinery, which is orthogonal to per-range styling — a component
//! that needs live styled text rebuilds the node (e.g. under
//! `switch`), the same recipe every structural change uses.

use crate::style::{Color, FontFamily, FontStyle, FontWeight, Length, Tokenized};

/// One run of a styled text node: a string plus an optional style
/// delta. `style: None` renders with the node's own (paragraph)
/// style, exactly as if the run were part of a plain text node.
///
/// Build one with [`TextRun::new`] / [`plain`](Self::plain) /
/// [`styled`](Self::styled) (and struct update, `TextRun { link: …,
/// ..TextRun::new("docs") }`), so a field added later doesn't break the
/// construction.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TextRun {
    pub text: String,
    pub style: Option<TextRunStyle>,
    /// The run is a link to this target (a URL, or anything the app's
    /// `on_link` handler understands). Each host renders it as a real
    /// link: an `<a href>` on web, a pressable range with a pointer
    /// cursor and the accessibility link role on native and GPU hosts.
    /// Activating it calls the text's link handler, which by default
    /// opens the target with [`open_url`](crate::host::open_url) — see
    /// [`activate_link`]. The look is the run's [`style`](Self::style)
    /// alone: a link with no style looks like the text around it.
    #[cfg_attr(feature = "remote-serde", serde(default))]
    pub link: Option<String>,
}

impl TextRun {
    /// A run of `text` rendered with the paragraph's style. The base for
    /// struct update.
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into(), ..Default::default() }
    }

    /// A run rendered entirely with the paragraph's style.
    pub fn plain(text: impl Into<String>) -> Self {
        Self::new(text)
    }

    /// A run with per-range style deltas layered over the paragraph
    /// style.
    pub fn styled(text: impl Into<String>, style: TextRunStyle) -> Self {
        Self { style: Some(style), ..Self::new(text) }
    }

    /// Builder: make this run a link to `target`. See [`TextRun::link`].
    pub fn with_link(mut self, target: impl Into<String>) -> Self {
        self.link = Some(target.into());
        self
    }
}

/// Whether any run in `runs` is a link — the hosts and the text handler
/// install link handling only for a node that has one.
pub fn has_links(runs: &[TextRun]) -> bool {
    runs.iter().any(|r| r.link.is_some())
}

/// What an app's link handler decided about an activated link.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum LinkAction {
    /// Run the default: open the target with
    /// [`open_url`](crate::host::open_url) (a new browser tab on web, the
    /// platform's URL handler on native), when it is a URL a link opens by
    /// default ([`link_opens_by_default`](crate::primitives::link::link_opens_by_default)).
    Open,
    /// The app handled it; do nothing more.
    Handled,
}

/// An app's link handler: given the activated run's target, handle it or
/// hand it back to the default ([`LinkAction::Open`]).
pub type LinkHandler = std::rc::Rc<dyn Fn(String) -> LinkAction>;

/// Activate a link run's `target`: ask `on_link` first, then open it unless
/// the handler returned [`LinkAction::Handled`]. With no handler the link
/// just opens. This is the one place the "open by default" rule lives;
/// every host calls it (through the handler the text node was given), never
/// `open_url` directly.
///
/// Opening is [`open_link_by_default`]: only an `http(s)`, `mailto:`,
/// `tel:`, `sms:` or relative target opens, whatever the handler returned,
/// since a run's target is often text from people or a model. A handler
/// that means to open another scheme calls
/// [`open_url`](crate::host::open_url) itself and returns
/// [`LinkAction::Handled`].
///
/// [`open_link_by_default`]: crate::primitives::link::open_link_by_default
pub fn activate_link(target: &str, on_link: Option<&LinkHandler>) {
    let action = match on_link {
        Some(handler) => handler(target.to_string()),
        None => LinkAction::Open,
    };
    if action == LinkAction::Open {
        crate::primitives::link::open_link_by_default(target);
    }
}

/// The link target under a character offset: `offset` counts UTF-16 code
/// units from the start of the concatenated run text (what AppKit, UIKit
/// and Android's text engines hit-test in). `None` when the offset falls
/// in a run that isn't a link, or past the end.
pub fn link_at_utf16(runs: &[TextRun], offset: usize) -> Option<&str> {
    let mut start = 0usize;
    for run in runs {
        let end = start + run.text.encode_utf16().count();
        if offset >= start && offset < end {
            return run.link.as_deref();
        }
        start = end;
    }
    None
}

/// The link target under a byte offset into the concatenated run text
/// (what the GPU host's text layout hit-tests in). `None` as for
/// [`link_at_utf16`].
pub fn link_at_byte(runs: &[TextRun], offset: usize) -> Option<&str> {
    let mut start = 0usize;
    for run in runs {
        let end = start + run.text.len();
        if offset >= start && offset < end {
            return run.link.as_deref();
        }
        start = end;
    }
    None
}

/// Each link run's `(start, end, target)` in UTF-16 code units of the
/// concatenated text — the ranges a native host marks as links (cursor
/// rects, accessibility elements, spans).
pub fn link_ranges_utf16(runs: &[TextRun]) -> Vec<(usize, usize, &str)> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for run in runs {
        let end = start + run.text.encode_utf16().count();
        if let Some(target) = run.link.as_deref() {
            out.push((start, end, target));
        }
        start = end;
    }
    out
}

/// Per-run style deltas. Every field is optional; `None` inherits the
/// text node's own resolved style. This is the *entire* per-run
/// vocabulary — see the module docs for why it stays narrow.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TextRunStyle {
    pub font_family: Option<FontFamily>,
    pub font_weight: Option<FontWeight>,
    pub font_style: Option<FontStyle>,
    pub font_size: Option<Tokenized<Length>>,
    pub color: Option<Tokenized<Color>>,
    pub background: Option<Tokenized<Color>>,
    pub underline: Option<RunUnderline>,
    /// A line through the run, in its own text color (markdown's
    /// `~~strike~~`). `Some(false)` is the same as `None`.
    #[cfg_attr(feature = "remote-serde", serde(default))]
    pub strikethrough: Option<bool>,
}

impl TextRunStyle {
    /// Does this style change anything? Backends may skip attribute
    /// work for a run whose style is present but empty.
    pub fn is_empty(&self) -> bool {
        self.font_family.is_none()
            && self.font_weight.is_none()
            && self.font_style.is_none()
            && self.font_size.is_none()
            && self.color.is_none()
            && self.background.is_none()
            && self.underline.is_none()
            && !self.strikes()
    }

    /// Whether the run is struck through.
    pub fn strikes(&self) -> bool {
        self.strikethrough == Some(true)
    }
}

/// A per-run underline: line style plus an optional dedicated color.
///
/// `color: None` draws the line in the run's own text color, which is
/// what a "this is a link" underline wants; an explicit color is what
/// diagnostics want (a red mark under otherwise normally-colored text).
/// Tokenized like the other colors, so a themed underline swaps with
/// the palette (web emits `var(--token)`; native re-realizes through
/// the theme cohort).
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RunUnderline {
    pub style: UnderlineStyle,
    pub color: Option<Tokenized<Color>>,
}

impl RunUnderline {
    /// A solid underline in the run's own text color.
    pub fn solid() -> Self {
        Self { style: UnderlineStyle::Solid, color: None }
    }

    /// Builder: give the underline its own color.
    pub fn colored(mut self, color: Tokenized<Color>) -> Self {
        self.color = Some(color);
        self
    }
}

/// Underline line styles.
///
/// Three patterns, chosen because every backend's text engine draws all
/// three natively: CSS `text-decoration-style` on web/SSR, the
/// `NSUnderlineStylePattern*` bits on Apple, the framework's own span on
/// Android, and tiled rects off the existing run geometry on the GPU
/// backend.
///
/// Wavy is deliberately absent. Apple's public `NSUnderlineStyle` has no
/// wavy pattern (the spell-check squiggle comes from a private
/// spelling-state attribute, not a line style), so shipping it would
/// mean either custom glyph-run drawing on two toolkits or a squiggle on
/// web that silently flattens to a straight line on native — a style
/// that means something different per platform is exactly what
/// CLAUDE.md §7 forbids.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub enum UnderlineStyle {
    #[default]
    Solid,
    Dotted,
    Dashed,
}

/// Underline geometry, as ratios of the run's font size.
///
/// Web and Apple get their underline drawn by the toolkit and use its
/// own metrics. The two backends that must DRAW the line themselves —
/// the GPU renderer (its text layout has no underline) and Android (see
/// `RustUnderlineSpan.kt`, whose Kotlin `companion object` mirrors these
/// values) — share these so the mark comes out the same thickness and
/// pattern on both instead of each picking its own pixel constants.
/// Ratios rather than pixels so the line tracks the text: a fixed 1px
/// dash is a hairline at 24px text and a solid smear at 8px.
pub mod underline_geometry {
    /// Line thickness as a fraction of font size (floored at 1px by the
    /// caller). ~1px at a 14px body size, which is what the platform
    /// underlines draw.
    pub const THICKNESS_RATIO: f32 = 0.07;
    /// Distance from the baseline down to the line's top edge.
    pub const BASELINE_GAP_RATIO: f32 = 0.12;
    /// Dot: on-length and off-length, in multiples of the thickness.
    pub const DOT_ON: f32 = 1.0;
    pub const DOT_OFF: f32 = 1.5;
    /// Dash: on-length and off-length, in multiples of the thickness.
    pub const DASH_ON: f32 = 3.0;
    pub const DASH_OFF: f32 = 2.5;
    /// A strikethrough's center above the baseline, as a fraction of font
    /// size: about half the x-height, where the platform text engines
    /// draw it. Same thickness as the underline.
    pub const STRIKE_RAISE_RATIO: f32 = 0.3;

    /// The `(on, off)` dash lengths in px for a style at a given
    /// thickness. `Solid` reports `None` — one unbroken run.
    pub fn dash_lengths(style: super::UnderlineStyle, thickness: f32) -> Option<(f32, f32)> {
        match style {
            super::UnderlineStyle::Solid => None,
            super::UnderlineStyle::Dotted => Some((DOT_ON * thickness, DOT_OFF * thickness)),
            super::UnderlineStyle::Dashed => Some((DASH_ON * thickness, DASH_OFF * thickness)),
        }
    }
}

/// The concatenated plain text of a run list — the graceful default
/// for backends without a styled-text realization (`Backend`'s
/// default `create_styled_text` lowers to `create_text` with this),
/// and the value robot/introspection surfaces report for the node.
/// Same words on every platform; styling is the only thing that
/// degrades.
pub fn plain_text_of(runs: &[TextRun]) -> String {
    let mut out = String::with_capacity(runs.iter().map(|r| r.text.len()).sum());
    for r in runs {
        out.push_str(&r.text);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_concatenates_all_runs() {
        let runs = vec![
            TextRun::plain("the "),
            TextRun::styled("ui!", TextRunStyle { font_weight: Some(FontWeight::Bold), ..Default::default() }),
            TextRun::plain(" macro"),
        ];
        assert_eq!(plain_text_of(&runs), "the ui! macro");
    }

    #[test]
    fn empty_style_reports_empty() {
        assert!(TextRunStyle::default().is_empty());
        assert!(!TextRunStyle { font_weight: Some(FontWeight::Bold), ..Default::default() }.is_empty());
    }

    /// Every field must count towards `is_empty`, or a backend skips the
    /// attribute work for a run that genuinely carries style — the bug
    /// shape that hid `underline`/`font_style` when they were added.
    #[test]
    fn regression_every_field_defeats_is_empty() {
        let cases: Vec<TextRunStyle> = vec![
            TextRunStyle { font_family: Some(FontFamily::System("Menlo".into())), ..Default::default() },
            TextRunStyle { font_weight: Some(FontWeight::Bold), ..Default::default() },
            TextRunStyle { font_style: Some(FontStyle::Italic), ..Default::default() },
            TextRunStyle { font_size: Some(Tokenized::Literal(Length::Px(11.0))), ..Default::default() },
            TextRunStyle { color: Some(Tokenized::Literal(Color("#f00".into()))), ..Default::default() },
            TextRunStyle { background: Some(Tokenized::Literal(Color("#eee".into()))), ..Default::default() },
            TextRunStyle { underline: Some(RunUnderline::solid()), ..Default::default() },
        ];
        for (i, style) in cases.iter().enumerate() {
            assert!(!style.is_empty(), "field {i} does not defeat is_empty: {style:?}");
        }
    }

    #[test]
    fn link_run_constructors() {
        let run = TextRun::new("docs").with_link("https://example.com");
        assert_eq!(run.text, "docs");
        assert!(run.style.is_none());
        assert_eq!(run.link.as_deref(), Some("https://example.com"));
        assert!(TextRun::plain("x").link.is_none());
        assert!(has_links(&[TextRun::plain("a "), run]));
        assert!(!has_links(&[TextRun::plain("a")]));
    }

    /// #4250: a link run opened whatever its target named, so a markdown
    /// or chat link to a `file:` program or a `javascript:` URL ran on a
    /// click. With no handler, or one that returns `Open`, only a URL a
    /// link opens by default is opened.
    #[test]
    fn regression_activate_link_never_opens_a_file_or_script_target() {
        crate::host::capture_url_opens(true);
        activate_link("file:///x", None);
        activate_link("javascript:alert(1)", None);
        let open: LinkHandler = std::rc::Rc::new(|_| LinkAction::Open);
        activate_link("ms-msdt:/id PCWDiagnostic", Some(&open));
        activate_link("https://example.com", Some(&open));
        activate_link("/docs", None);
        assert_eq!(crate::host::captured_url_opens(), vec!["https://example.com".to_string(), "/docs".to_string()]);
        crate::host::capture_url_opens(false);
    }

    #[test]
    fn link_hit_tests_count_utf16_and_bytes() {
        // "é" is 1 UTF-16 unit and 2 bytes; "😀" is 2 units and 4 bytes.
        let runs = vec![
            TextRun::plain("é😀 "),
            TextRun::new("link").with_link("u"),
            TextRun::plain(" tail"),
        ];
        // UTF-16: "é😀 " = 4 units → link covers [4, 8).
        assert_eq!(link_at_utf16(&runs, 3), None);
        assert_eq!(link_at_utf16(&runs, 4), Some("u"));
        assert_eq!(link_at_utf16(&runs, 7), Some("u"));
        assert_eq!(link_at_utf16(&runs, 8), None);
        assert_eq!(link_at_utf16(&runs, 99), None);
        // Bytes: "é😀 " = 7 bytes → link covers [7, 11).
        assert_eq!(link_at_byte(&runs, 6), None);
        assert_eq!(link_at_byte(&runs, 7), Some("u"));
        assert_eq!(link_at_byte(&runs, 10), Some("u"));
        assert_eq!(link_at_byte(&runs, 11), None);
        assert_eq!(link_ranges_utf16(&runs), vec![(4, 8, "u")]);
    }

    #[test]
    fn activate_link_opens_by_default_and_respects_handled() {
        use std::cell::RefCell;
        use std::rc::Rc;
        crate::host::capture_url_opens(true);

        activate_link("https://a.example", None);
        assert_eq!(crate::host::captured_url_opens(), vec!["https://a.example"]);
        crate::host::clear_captured_url_opens();

        let seen = Rc::new(RefCell::new(Vec::new()));
        let s = seen.clone();
        let handled: LinkHandler = Rc::new(move |t| {
            s.borrow_mut().push(t);
            LinkAction::Handled
        });
        activate_link("app://session/1", Some(&handled));
        assert_eq!(*seen.borrow(), vec!["app://session/1".to_string()]);
        assert!(crate::host::captured_url_opens().is_empty(), "Handled must not open");

        let open: LinkHandler = Rc::new(|_| LinkAction::Open);
        activate_link("https://b.example", Some(&open));
        assert_eq!(crate::host::captured_url_opens(), vec!["https://b.example"]);

        crate::host::capture_url_opens(false);
    }

    #[test]
    fn underline_defaults_to_solid_and_inherits_the_text_color() {
        let u = RunUnderline::solid();
        assert_eq!(u.style, UnderlineStyle::Solid);
        assert!(u.color.is_none(), "no color means the run's own text color");
        let colored = RunUnderline::solid().colored(Tokenized::Literal(Color("#c00".into())));
        assert_eq!(colored.color, Some(Tokenized::Literal(Color("#c00".into()))));
    }
}
