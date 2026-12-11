//! `markdown-demo` — exercises the `markdown` SDK end to end.
//!
//! Renders one rich CommonMark/GFM document through the [`Markdown`]
//! component. The SDK resolves the document author-side and hands ONE
//! payload to the scene registry; a single caps-generic mount handler
//! lowers it into semantic host DOM, so every backend (web, SSR, native)
//! mounts the identical tree. A light/dark toggle swaps the `MdTheme` —
//! proving the styles re-apply on theme change.
//!
//! The page is wrapped in a top-level reactive `switch` keyed on the
//! `dark` signal: toggling rebuilds the themed container (so the page
//! background follows the theme too) and the `Markdown` inside it with
//! the matching `MdTheme`. This is the same reactive-rebuild mechanism
//! the `Markdown` component uses internally for a live `theme` prop —
//! here it also paints the surrounding background, which `MdTheme`
//! (a per-element text style) intentionally does not own.

use std::rc::Rc;

use idea_ui::{install_idea_theme, light_theme, Stack, StackGap, StackPadding};
use markdown::{Markdown, MdTheme};
use runtime_core::{
    component, handle, signal, styled_text, switch, ui, Color, Element, Length, LinkAction,
    StyleRules, StyleSheet, TextRun, TextRunStyle, Tokenized,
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

A whole document rendered as **one native styled-text node** per backend
— `NSAttributedString` on iOS, `SpannableString` on Android, semantic DOM
on web. Inline styles are *attribute ranges*, not per-token widgets.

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

Toggle the theme above to watch every color update live.
"#;

pub fn app() -> Element {
    install_idea_theme(light_theme());

    // Single source of truth for the demo's light/dark state.
    let dark = signal(false);

    // Reactive region: re-evaluated whenever `dark` flips. Rebuilds the
    // themed page container + the Markdown with the matching MdTheme.
    // idealyst-lint-disable-next-line prefer-ui-control-flow -- keyed rebuild of one shape: the themed page per light/dark
    switch(move || dark.get(), move |&is_dark| ui! { Page(is_dark = is_dark, dark = dark) })
}

/// The themed page for a given light/dark state; `dark` is what the
/// toggle flips.
#[component]
fn Page(#[prop(static)] is_dark: bool, dark: runtime_core::Signal<bool>) -> Element {
    let theme = if is_dark { MdTheme::dark() } else { MdTheme::light() };
    let page_bg = if is_dark { "#0d1117" } else { "#ffffff" };

    let label = if is_dark { "Switch to light" } else { "Switch to dark" };

    // A selectable styled text with a link: a tap opens the link (here
    // the app takes it and shows its target), a long press selects.
    let last_link = signal(String::from("none"));
    let link_style = TextRunStyle {
        color: Some(Tokenized::Literal(Color(theme.link.clone()))),
        ..Default::default()
    };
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

    // Full-size container painting the page background — `MdTheme` styles
    // text, not the surrounding surface, so the demo owns the backdrop.
    let bg_style = Rc::new(StyleSheet::r#static(StyleRules {
        background: Some(Tokenized::Literal(Color(page_bg.to_string()))),
        width: Some(Length::pct(100.0).into()),
        height: Some(Length::pct(100.0).into()),
        ..Default::default()
    }));

    ui! {
        view(style = bg_style) {
            scroll_view {
                Stack(gap = StackGap::Lg, padding = StackPadding::Lg) {
                    button(label = label.to_string(), on_click = move || dark.set(!dark.get()))
                    Markdown(source = SAMPLE.to_string(), theme = theme)
                    selectable_with_link
                    text { "Last link: {last_link}" }
                }
            }
        }
    }
}
