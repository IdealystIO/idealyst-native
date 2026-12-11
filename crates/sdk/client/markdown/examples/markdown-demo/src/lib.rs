//! `markdown-demo` — exercises the `markdown` SDK end to end.
//!
//! Renders one rich CommonMark/GFM document through the [`Markdown`]
//! component. The SDK resolves the document author-side and hands ONE
//! payload to the scene registry; a single caps-generic mount handler
//! lowers it into semantic host DOM, so every backend (web, SSR, native)
//! mounts the identical tree.
//!
//! Markdown's slots (`MarkdownStyles`) are written in the idea theme's
//! tokens, so the light/dark toggle — which swaps the idea theme — re-tints
//! the document in place with no prop and no rebuild. The demo also
//! restyles a few slots at boot (more room around headings, a lighter
//! heading weight, a looser list) and sets a 1.5× line height, the way an
//! app tunes markdown to its own type.

use std::rc::Rc;

use idea_ui::{dark_theme, install_idea_theme_reactive, light_theme, tokens, Stack, StackGap, StackPadding};
use markdown::{Markdown, MarkdownStyles};
use runtime_core::{
    handle, signal, styled_text, ui, Element, FontWeight, Length, LinkAction, StyleRules, StyleSheet, TextRun,
    TextRunStyle, Tokenized,
};

/// SDK-handler registration seam, invoked by the CLI-generated wrappers
/// after `runtime_vocabulary::register_builtins`. There is no inventory
/// self-registration on the scene registry — an UNREGISTERED payload
/// panics at realize — so the `Markdown` handler MUST be composed in
/// here.
///
/// The bound is `markdown::register`'s own (the caps its one generic
/// mount handler drives) rather than the bare `runtime_scene::Host` the
/// no-SDK scaffold uses: every caps-complete backend satisfies it, so
/// this is still ONE seam for web / iOS / Android.
pub fn register_scene_extensions<H>(registry: &mut runtime_scene::Registry<H>)
where
    H: runtime_vocabulary::style_attach::StyleServices
        + runtime_vocabulary::caps::TextOps
        + runtime_vocabulary::caps::ScrollOps
        + runtime_vocabulary::caps::IntrospectionOps
        + 'static,
{
    markdown::register(registry);
}

/// Android entry: the generated wrapper's `attach` mounts `scene_app()`
/// through `backend_android::newcore::start`.
pub fn scene_app() -> Element {
    app()
}

/// The document we render — covers every block + inline feature the SDK
/// supports.
const SAMPLE: &str = r#"# Markdown SDK

A whole document rendered through **one scene payload**: a semantic
element per block and one styled-text node per block's text, on every
backend. Inline styles are *attribute ranges*, not per-token widgets.

## Inline formatting

Text can be **bold**, *italic*, ***both***, `inline code`, ~~struck
through~~, and [a styled link](https://example.com). These all live in a
single attributed string.

## Lists

- First bullet
- Second bullet with **bold** inside
  - A nested item
  - Another nested item
- Back to the top level

1. Ordered one
2. Ordered two
3. Ordered three

## Code

A fenced block keeps its monospace font and a tinted background:

```
fn main() {
    println!("hello, markdown");
}
```

## Quote

> The best way to predict the future is to invent it.
> — paraphrasing Alan Kay

## Table

### 1. Where a question comes from (five kinds)

| Kind | Opened by | Example |
|---|---|---|
| `ask` | The agent calls ade's `ask` tool, with optional preset answers | "Restart now?" with **Yes** / **Not yet** |
| `said` | ade reads it itself when a turn ends | "Shall I commit?" |

| Left | Centre | Right |
|:--|:-:|--:|
| a | b | 1.00 |
| longer cell | mid | 120.50 |

---

Toggle the theme above to watch every color update in place.
"#;

pub fn app() -> Element {
    // Single source of truth for the demo's light/dark state. The idea
    // theme follows it, and markdown follows the idea theme.
    let dark = signal(false);
    install_idea_theme_reactive(move || if dark.get() { dark_theme() } else { light_theme() });

    // App-wide markdown tuning, once at boot: headings get more room above
    // than below and a lighter weight, list items breathe.
    MarkdownStyles::restyle(|s| {
        s.heading().base(|_| StyleRules {
            margin_top: Some(Tokenized::Literal(Length::Px(8.0))),
            margin_bottom: Some(Tokenized::Literal(Length::Px(2.0))),
            font_weight: Some(FontWeight::SemiBold),
            ..Default::default()
        });
        s.list().base(|_| StyleRules { gap: Some(Tokenized::Literal(Length::Px(4.0))), ..Default::default() });
    });

    // A selectable styled text with a link: a tap opens the link (here
    // the app takes it and shows its target), a long press selects.
    let last_link = signal(String::from("none"));
    let link_style = TextRunStyle { color: Some(tokens().intent.primary.solid_bg()), ..Default::default() };
    let selectable_with_link = styled_text(vec![
        TextRun::plain("Selectable text: long-press to select, or tap "),
        TextRun::styled("this link", link_style).with_link("demo://selectable-link"),
        TextRun::plain("."),
    ])
    .selectable(true)
    .on_link(handle(move |target: String| {
        last_link.set(target);
        LinkAction::Handled
    }));

    // Full-size container painting the page background from the theme.
    let bg_style = Rc::new(StyleSheet::r#static(StyleRules {
        background: Some(tokens().color.background()),
        width: Some(Length::pct(100.0).into()),
        height: Some(Length::pct(100.0).into()),
        ..Default::default()
    }));
    let label = runtime_core::memo(move || if dark.get() { "Switch to light" } else { "Switch to dark" }.to_string());

    ui! {
        view(style = bg_style) {
            scroll_view {
                Stack(gap = StackGap::Lg, padding = StackPadding::Lg) {
                    button(label = label, on_click = move || dark.set(!dark.get()))
                    Markdown(source = SAMPLE.to_string(), line_height = Some(1.5))
                    selectable_with_link
                    text { "Last link: {last_link}" }
                }
            }
        }
    }
}
