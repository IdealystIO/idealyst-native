# Proposal: markdown styles from `component_styles!` and theme tokens

Status: accepted and built (#2875, folds in #2935). Nicho chose to remove `MdTheme` and the markdown-level line-height multiple. The crate README describes the API as built; this file keeps the reasoning.

## Problem

`Markdown` takes `source`, `theme` and `on_link`. `MdTheme` is a struct of
literal hex strings and sizes, so an app restates its theme by hand, and a
theme switch doesn't reach markdown unless the app rebuilds the struct.
Spacing and type are fixed in the handler: 12 px between blocks, 2 px
between list items, a 20 px list indent, code at 0.9×, headings and
`**strong**` always `Bold`, and no line height (CSS `normal` on web, each
toolkit's default elsewhere). ade's chat reads as dense paragraphs with
wide gaps, and nothing can change it.

## Proposed API

Markdown is styled the way idea-ui's `Button` is: its sections are
declared once with `component_styles!`, written in theme tokens. An app
restyles them for the whole app at boot, or for one instance with a
`styles` prop.

```rust
// in the markdown crate (new dependency: idea-theme, for the typed tokens)
component_styles! {
    /// The styled sections of [`Markdown`].
    pub Markdown<IdeaThemeRef> {
        slot root      { base(t) { gap: t.spacing.md(), color: t.color.text(), font_size: t.typography.body_size() } }
        slot paragraph { }
        slot heading {
            base(t) { color: t.color.text(), font_weight: FontWeight::Bold }
            variant level {
                h1(t) { font_size: t.typography.h1_size() }  h2(t) { … }  h3(t) { … }
                h4(t) { … }  h5(t) { … }  h6(t) { … }
            }
        }
        slot list        { base(t) { gap: 2.0 } }
        slot list_item   { base(t) { padding_left: 20.0 } }     // per nesting level
        slot list_marker { base(t) { color: t.color.text_muted() } }
        slot code_block  { base(t) { background: t.color.surface_alt(), border_radius: t.radius.sm(), padding: 12.0 } }
        slot quote       { base(t) { color: t.color.text_muted(), border_left_width: 3.0, padding_left: 12.0 } }
        slot table       { }
        slot table_header_cell { base(t) { font_weight: FontWeight::Bold, padding: … } }
        slot table_cell  { base(t) { border_bottom_color: t.color.border(), … } }
        slot rule        { base(t) { border_top_color: t.color.border() } }
        // inline runs: only text fields apply (color, background, font
        // family/size/weight/style, underline, strikethrough)
        slot strong      { base(_t) { font_weight: FontWeight::Bold } }   // #2935
        slot emphasis    { base(_t) { font_style: FontStyle::Italic } }
        slot code_inline { base(t) { background: t.color.surface_alt() } }
        slot link        { base(t) { color: t.intent.primary.solid_bg() } }
    }
}

pub struct MarkdownProps {
    pub source: Reactive<String>,
    /// Per-instance overrides (`MarkdownSlotStyles`), layered last.
    pub styles: MarkdownSlotStyles,
    /// Line height as a multiple of each element's font size (1.55).
    /// `StyleRules::line_height` is absolute px, so markdown multiplies
    /// per element; a slot's own px `line_height` wins. `None`: normal.
    pub line_height: Option<f32>,
    pub on_link: Option<LinkHandler>,
}
```

What ade would write, once at boot:

```rust
MarkdownStyles::restyle(|s| {
    s.root().base(|t| rules! { gap: 10.0, font_size: t.typography.body_size() });
    s.heading().base(|_t| rules! { margin_top: 4.0, margin_bottom: 4.0, font_weight: FontWeight::SemiBold });
    s.list().base(|_t| rules! { gap: 4.0 });
});
// and per instance: Markdown(source = text, line_height = Some(1.55))
```

(The exact `restyle` closure syntax is whatever `component_styles!`
generates today; this shows intent.)

### Spacing

Blocks sit in a flex column, so the root's `gap` is the space between
blocks and a list's `gap` the space between its items. A block's own
`margin_top` / `margin_bottom` adds to the gap around it: that is how a
heading gets more room above than below, or a list hugs the paragraph
before it. The browser's own `h1`/`p`/`hr` margins are zeroed first, so
the slots start from nothing on every host.

### Defaults follow the theme

The defaults are written with idea-theme's typed tokens and today's light
values as each token's fallback. An app with the idea theme gets matching
markdown that follows its light/dark switch with no code; an app with no
theme installed looks as markdown does today. `idea-theme` is a small crate
(runtime-core, runtime-vocabulary), not idea-ui.

### How it renders the same everywhere

- Each slot is resolved and split: box fields (margin, padding, gap,
  background, border, radius) on the block node, text fields (color,
  font, line height, letter spacing, alignment) on its text node, because
  only CSS cascades text style and a native text node takes none from its
  parent. Inline slots map onto `TextRunStyle`.
- Tokens stay tokens on every node and run, and they join the theme
  cohort, as the `text` primitive's styled runs do, so a theme swap
  re-applies them on native and GPU hosts; web uses CSS variables.
- The parsed document carries blocks only, no colors, so a restyle or a
  theme swap doesn't re-parse.

## Choices for Nicho

1. **`MdTheme`.** (a, recommended) Remove it with the `theme` prop:
   `markdown` takes a major and the CHANGELOG maps each `MdTheme` field to
   its slot. (b) Keep `theme` as a deprecated layer that lowers to literal
   overrides.
2. **Line height.** (a, recommended) The markdown-level multiplier above.
   (b) Add a proportional line height to `StyleRules` itself (framework
   core: every backend and the style engine), and markdown uses it.

Not covered: hover on a link. Styled-text runs have no hover state on any
host today; that is a text-run capability of its own. Images aren't
rendered yet, so there is no image slot.
