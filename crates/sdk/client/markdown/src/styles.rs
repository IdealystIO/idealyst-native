//! How each markdown element looks: the [`MarkdownStyles`] slots, and the
//! per-node looks the mount handler resolves from them.
//!
//! A slot is resolved to `StyleRules` and then split by node. A block
//! node (`<h2>`, `<p>`, a list row, a table cell) takes its slot whole: on
//! a native host the box fields are what it draws and the text fields do
//! nothing, on web they cascade and set the line box. The text node inside
//! it takes only the text fields, of the `root` slot and then its own,
//! because only CSS cascades text style: a native text node takes none
//! from its parent. Inline slots (`strong`, `link`, …) become each run's
//! [`TextRunStyle`].
//!
//! Token values stay tokens all the way to the backend. The mount
//! handler applies every look from ONE effect per document, and that
//! effect reads the tokens it applies ([`track_rule_tokens`],
//! [`track_run_tokens`]): a token read inside a world effect subscribes
//! it to the theme's version, so a theme switch re-runs the effect and
//! re-applies the document on every host.

use std::rc::Rc;

use idea_theme::IdeaThemeRef;
use runtime_core::{component_styles, SlotOverride, SlotStyle};
use runtime_shared::{
    Color, FontFamily, FontStyle, FontWeight, Length, RunUnderline, StyleRules, TextRunStyle, Tokenized,
};
use runtime_vocabulary::glue::resolve_style;

/// The monospace face code uses unless a slot names another.
fn mono() -> FontFamily {
    FontFamily::System("ui-monospace, SFMono-Regular, Menlo, monospace".to_string())
}

component_styles! {
    /// The styled sections of [`Markdown`](crate::Markdown).
    ///
    /// Restyle any of them for the whole app at boot with
    /// `MarkdownStyles::restyle(|s| …)`, or for one instance with
    /// `styles = MarkdownSlotStyles::default().heading(…)`. The defaults
    /// are written in the idea theme's tokens, so markdown follows the
    /// app's theme and its light/dark switch.
    ///
    /// Block slots style the block's node; their text fields (color,
    /// font, letter spacing, alignment) also reach the text inside it,
    /// layered over `root`'s. Blocks sit in a column whose `gap` is
    /// `root`'s: a block's `margin_top` / `margin_bottom` adds to it.
    pub Markdown<IdeaThemeRef> {
        /// The document: `gap` is the space between blocks, and its text
        /// fields are every text's starting look.
        slot root {
            base(t) {
                gap: t.spacing.md(),
                color: t.color.text(),
                font_size: t.typography.body_size(),
            }
        }
        /// A paragraph.
        slot paragraph {
            base(_t) {}
        }
        /// A heading; the `level` axis is `h1` … `h6`.
        slot heading {
            base(t) {
                color: t.color.text(),
                font_weight: FontWeight::Bold,
            }
            variant level {
                #[default]
                h1(t) { font_size: t.typography.h1_size() }
                h2(t) { font_size: t.typography.h2_size() }
                h3(t) { font_size: t.typography.h3_size() }
                h4(t) { font_size: t.typography.body_xl_size() }
                h5(t) { font_size: t.typography.body_lg_size() }
                h6(t) { font_size: t.typography.body_size() }
            }
        }
        /// A list: `gap` is the space between its items.
        slot list {
            base(_t) { gap: 2.0 }
        }
        /// One list row: `gap` is the space between marker and text, and
        /// `margin_left` the indent per nesting level.
        slot list_item {
            base(t) {
                gap: t.spacing.sm(),
                margin_left: 20.0,
            }
        }
        /// A list's bullet or number.
        slot list_marker {
            base(t) { color: t.color.text_muted() }
        }
        /// A code block. The panel takes the box fields; `padding` goes
        /// inside the horizontal scroller, so it scrolls with the code.
        slot code_block {
            base(t) {
                background: t.color.surface_alt(),
                border_radius: t.radius.md(),
                padding: t.spacing.md(),
                font_family: mono(),
                font_size: t.typography.body_sm_size(),
            }
        }
        /// A block quote.
        slot quote {
            base(t) {
                color: t.color.text_muted(),
                font_style: FontStyle::Italic,
                border_left_width: 3.0,
                border_left_color: t.color.border_strong(),
                padding_left: t.spacing.md(),
            }
        }
        /// A table: one grid, a cell per column.
        slot table {
            base(_t) {}
        }
        /// A cell of a table's header row.
        slot table_header_cell {
            base(t) {
                font_weight: FontWeight::Bold,
                padding_vertical: 6.0,
                padding_horizontal: 10.0,
                border_bottom_width: 1.0,
                border_bottom_color: t.color.border(),
            }
        }
        /// A body cell of a table.
        slot table_cell {
            base(t) {
                padding_vertical: 6.0,
                padding_horizontal: 10.0,
                border_bottom_width: 1.0,
                border_bottom_color: t.color.border(),
            }
        }
        /// A thematic break (`---`).
        slot rule {
            base(t) {
                border_top_width: 1.0,
                border_top_color: t.color.border(),
            }
        }
        /// `**strong**` text. Inline slots apply their text fields and
        /// `background` to the run.
        slot strong {
            base(_t) { font_weight: FontWeight::Bold }
        }
        /// `*emphasis*` text.
        slot emphasis {
            base(_t) { font_style: FontStyle::Italic }
        }
        /// `~~struck~~` text.
        slot strikethrough {
            base(_t) { strikethrough: true }
        }
        /// `` `inline code` ``.
        slot code_inline {
            base(t) {
                font_family: mono(),
                background: t.color.surface_alt(),
            }
        }
        /// A link.
        slot link {
            base(t) {
                color: t.intent.primary.solid_bg(),
                underline: true,
            }
        }
    }
}

/// One slot of [`MarkdownStyles`], as data the handler's looks can hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slot {
    Root,
    Paragraph,
    Heading(u8),
    List,
    ListItem,
    ListMarker,
    CodeBlock,
    Quote,
    Table,
    TableHeaderCell,
    TableCell,
    Rule,
    Strong,
    Emphasis,
    Strikethrough,
    CodeInline,
    Link,
}

impl Slot {
    /// The slot's rules: its composed sheet (declaration plus app
    /// restyles) and this instance's override, resolved. Tokens stay
    /// tokens.
    pub(crate) fn rules(self, styles: &MarkdownSlotStyles) -> StyleRules {
        fn of(slot: SlotStyle<MarkdownStyles>, o: &Option<SlotOverride>) -> StyleRules {
            (*resolve_style(&slot.overridden(o.as_ref()).into_style_application())).clone()
        }
        match self {
            Slot::Root => of(MarkdownStyles::root(), &styles.root),
            Slot::Paragraph => of(MarkdownStyles::paragraph(), &styles.paragraph),
            Slot::Heading(level) => {
                let level = match level {
                    0 | 1 => MarkdownLevel::H1,
                    2 => MarkdownLevel::H2,
                    3 => MarkdownLevel::H3,
                    4 => MarkdownLevel::H4,
                    5 => MarkdownLevel::H5,
                    _ => MarkdownLevel::H6,
                };
                of(MarkdownStyles::heading().set(level), &styles.heading)
            }
            Slot::List => of(MarkdownStyles::list(), &styles.list),
            Slot::ListItem => of(MarkdownStyles::list_item(), &styles.list_item),
            Slot::ListMarker => of(MarkdownStyles::list_marker(), &styles.list_marker),
            Slot::CodeBlock => of(MarkdownStyles::code_block(), &styles.code_block),
            Slot::Quote => of(MarkdownStyles::quote(), &styles.quote),
            Slot::Table => of(MarkdownStyles::table(), &styles.table),
            Slot::TableHeaderCell => of(MarkdownStyles::table_header_cell(), &styles.table_header_cell),
            Slot::TableCell => of(MarkdownStyles::table_cell(), &styles.table_cell),
            Slot::Rule => of(MarkdownStyles::rule(), &styles.rule),
            Slot::Strong => of(MarkdownStyles::strong(), &styles.strong),
            Slot::Emphasis => of(MarkdownStyles::emphasis(), &styles.emphasis),
            Slot::Strikethrough => of(MarkdownStyles::strikethrough(), &styles.strikethrough),
            Slot::CodeInline => of(MarkdownStyles::code_inline(), &styles.code_inline),
            Slot::Link => of(MarkdownStyles::link(), &styles.link),
        }
    }
}

/// Which of a slot's fields a node takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    /// Every field: a block node.
    Whole,
    /// The text fields: a text node.
    Text,
    /// Everything but the padding: a code block's scrolling panel.
    NoPadding,
    /// The padding and the text fields: the `<pre>` inside that panel.
    PaddingAndText,
}

/// How one node looks: structural rules the handler needs (`under`, so a
/// slot can change them; `over`, so it can't), and the slots layered
/// between them.
pub(crate) struct Look {
    pub under: StyleRules,
    pub slots: Vec<(Slot, Part)>,
    pub over: StyleRules,
    /// A list row's nesting depth: its `margin_left` is multiplied by it.
    pub indent_depth: Option<u8>,
    /// Whether the node draws text, so it also takes a `text` element's
    /// theme defaults (`style_attach::themed_text_rules`).
    pub draws_text: bool,
}

impl Look {
    pub(crate) fn new(under: StyleRules, slots: Vec<(Slot, Part)>) -> Self {
        Self { under, slots, over: StyleRules::default(), indent_depth: None, draws_text: false }
    }

    /// The look of a text node: the text fields of `slots`, in order.
    pub(crate) fn text(slots: impl IntoIterator<Item = Slot>) -> Self {
        let slots = slots.into_iter().map(|slot| (slot, Part::Text)).collect();
        Self { draws_text: true, ..Self::new(StyleRules::default(), slots) }
    }

    /// The rules to apply now. Run inside the document's style effect:
    /// the line height and the list indent read their tokens tracked.
    pub(crate) fn rules(&self, styles: &MarkdownSlotStyles, line_height: Option<f32>) -> StyleRules {
        let mut rules = self.under.clone();
        for (slot, part) in &self.slots {
            rules = rules.merge(&part.of(&slot.rules(styles)));
        }
        rules = rules.merge(&self.over);
        if let Some(depth) = self.indent_depth {
            let step = rules.margin_left.as_ref().map(px).unwrap_or(0.0);
            rules.margin_left = Some(Tokenized::Literal(Length::Px(step * f32::from(depth))));
        }
        if let (Some(multiple), None, Some(size)) = (line_height, &rules.line_height, &rules.font_size) {
            rules.line_height = Some(Tokenized::Literal(multiple * px(size)));
        }
        rules
    }
}

/// A length token's value in px (0 for a length that has none).
fn px(length: &Tokenized<Length>) -> f32 {
    match length.resolve() {
        Length::Px(v) => v,
        _ => 0.0,
    }
}

impl Part {
    fn of(self, rules: &StyleRules) -> StyleRules {
        match self {
            Part::Whole => rules.clone(),
            Part::Text => text_part(rules),
            Part::NoPadding => {
                let mut r = rules.clone();
                r.padding_top = None;
                r.padding_right = None;
                r.padding_bottom = None;
                r.padding_left = None;
                r
            }
            Part::PaddingAndText => {
                let mut r = text_part(rules);
                r.padding_top = rules.padding_top.clone();
                r.padding_right = rules.padding_right.clone();
                r.padding_bottom = rules.padding_bottom.clone();
                r.padding_left = rules.padding_left.clone();
                r
            }
        }
    }
}

/// The fields a text node draws with.
fn text_part(rules: &StyleRules) -> StyleRules {
    StyleRules {
        color: rules.color.clone(),
        font_size: rules.font_size.clone(),
        font_family: rules.font_family.clone(),
        font_weight: rules.font_weight,
        font_style: rules.font_style,
        line_height: rules.line_height.clone(),
        letter_spacing: rules.letter_spacing.clone(),
        text_align: rules.text_align,
        underline: rules.underline,
        strikethrough: rules.strikethrough,
        text_transform: rules.text_transform,
        ..StyleRules::default()
    }
}

/// The inline slots as run styles, resolved once per mount (a run's
/// tokens stay tokens; the style effect re-realizes runs on a theme
/// switch).
pub(crate) struct InlineLooks {
    pub strong: TextRunStyle,
    pub emphasis: TextRunStyle,
    pub strikethrough: TextRunStyle,
    pub code: TextRunStyle,
    pub link: TextRunStyle,
}

impl InlineLooks {
    pub(crate) fn resolve(styles: &MarkdownSlotStyles) -> Self {
        let run = |slot: Slot| run_style(&slot.rules(styles));
        Self {
            strong: run(Slot::Strong),
            emphasis: run(Slot::Emphasis),
            strikethrough: run(Slot::Strikethrough),
            code: run(Slot::CodeInline),
            link: run(Slot::Link),
        }
    }
}

/// A slot's rules as a run style: the fields a run can carry.
fn run_style(rules: &StyleRules) -> TextRunStyle {
    TextRunStyle {
        font_family: rules.font_family.clone(),
        font_weight: rules.font_weight,
        font_style: rules.font_style,
        font_size: rules.font_size.clone(),
        color: rules.color.clone(),
        background: rules.background.clone(),
        underline: rules.underline.and_then(|on| on.then(RunUnderline::solid)),
        strikethrough: rules.strikethrough,
    }
}

/// `over`'s set fields over `base`'s.
pub(crate) fn overlay(base: &mut TextRunStyle, over: &TextRunStyle) {
    macro_rules! take {
        ($($f:ident),*) => { $( if over.$f.is_some() { base.$f = over.$f.clone(); } )* };
    }
    take!(font_family, font_weight, font_style, font_size, color, background, underline, strikethrough);
}

/// Read a look's text tokens, so the running effect re-runs on a theme
/// switch (any token read subscribes it to the theme's version).
pub(crate) fn track_rule_tokens(rules: &StyleRules) {
    if let Some(c) = &rules.color {
        let _: Color = c.resolve();
    }
    if let Some(c) = &rules.background {
        let _: Color = c.resolve();
    }
    if let Some(s) = &rules.font_size {
        let _: Length = s.resolve();
    }
}

/// Read every token a run style names, so the running effect re-runs on
/// a theme switch.
pub(crate) fn track_run_tokens(style: &TextRunStyle) {
    if let Some(c) = &style.color {
        let _: Color = c.resolve();
    }
    if let Some(c) = &style.background {
        let _: Color = c.resolve();
    }
    if let Some(s) = &style.font_size {
        let _: Length = s.resolve();
    }
}

/// An instance's slot overrides, shared by the document's style effect.
pub(crate) type SharedStyles = Rc<MarkdownSlotStyles>;
