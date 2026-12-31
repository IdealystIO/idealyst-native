//! The page itself: `DocPage`, `Section` and `Note`. All three are data, so a
//! tool that reads a page can draw it without this crate.

use idea_theme::IdeaThemeRef;
use idealyst::accessibility::Role;
use idealyst::{component, component_styles, ui, Element, FlexDirection, FontWeight, IconData, Length, Position, Tokenized};

use crate::contents::{FoldedContents, SectionTop};
use crate::sidebar::{Neighbours, PageGroup};

/// A docs page: its title, a one-sentence summary, and its sections. The top
/// node of every page.
///
/// The site adds the group's name above, the contents list, and links to the
/// pages before and after.
#[component(declarative, children)]
pub fn DocPage(title: String, summary: String, children: Vec<Element>) -> Element {
    ui! {
        view(style = DocPageStyles::root()) {
            view(style = DocPageStyles::head()) {
                PageGroup()
                text(style = DocPageStyles::title(), a11y_role = Role::Header, a11y_heading_level = 1) { title }
                text(style = DocPageStyles::summary()) { summary }
            }
            FoldedContents()
            children
            Neighbours()
        }
    }
}

component_styles! {
    pub DocPage<IdeaThemeRef> {
        slot root {
            base(t) {
                flex_direction: FlexDirection::Column,
                width: Length::pct(100.0),
                max_width: 752.0,
                min_width: 0.0,
                gap: t.spacing.xl(),
                padding_horizontal: t.spacing.md(),
                padding_vertical: t.spacing.xl(),
            }
            // 720 of text and boxes, and 32 on each side of it.
            breakpoint sm(t) { max_width: 784.0, padding_horizontal: t.spacing.xxl(), padding_vertical: t.spacing.xxl() }
        }
        slot head { base(t) { flex_direction: FlexDirection::Column, gap: t.spacing.sm() } }
        slot title {
            base(t) {
                font_size: t.typography.h1_size(),
                line_height: 40.0,
                letter_spacing: -0.6,
                font_weight: FontWeight::SemiBold,
                color: t.color.text(),
            }
            breakpoint sm(t) { font_size: t.typography.display_size(), line_height: 48.0 }
        }
        slot summary { base(t) { font_size: t.typography.body_xl_size(), line_height: 28.0, max_width: 640.0, color: t.color.text_muted() } }
    }
}

/// One headed part of a page. `id` is its address (`/sdk/storage#save`) and
/// its line in the contents list.
#[component(declarative, children)]
pub fn Section(#[prop(static)] id: String, title: String, children: Vec<Element>) -> Element {
    ui! {
        view(style = SectionStyles::root(), anchor = id, scroll_margin_top = 24.0) {
            SectionTop()
            text(style = SectionStyles::title(), a11y_role = Role::Header, a11y_heading_level = 2) { title }
            children
        }
    }
}

component_styles! {
    pub Section<IdeaThemeRef> {
        slot root {
            base(t) {
                // What its `SectionTop` is placed in.
                position: Position::Relative,
                flex_direction: FlexDirection::Column,
                gap: t.spacing.xl(),
                // 48 above the heading, of which the page's own gap is half.
                margin_top: t.spacing.xl(),
            }
        }
        slot title {
            base(t) {
                font_size: t.typography.h2_size(),
                line_height: 32.0,
                letter_spacing: -0.2,
                font_weight: FontWeight::SemiBold,
                color: t.color.text(),
            }
        }
    }
}

/// Something to know before going on. `kind` is `info` or `warning`.
///
/// It has `Alert`'s soft look. `Alert` itself takes a line of text, and a note
/// holds prose with links and code in it.
#[component(children)]
pub fn Note(#[prop(static, default = "info".to_string())] kind: String, children: Vec<Element>) -> Element {
    let warning = kind == "warning";
    let (tone, glyph): (_, IconData) = if warning {
        (NoteTone::Warning, icons_lucide::TRIANGLE_ALERT)
    } else {
        (NoteTone::Info, icons_lucide::INFO)
    };
    let intents = idea_ui::tokens().intent;
    let ink = if warning { intents.warning.soft_text() } else { intents.info.soft_text() };
    ui! {
        view(style = NoteStyles::root().tone(tone)) {
            view(style = NoteStyles::glyph(), a11y_hidden = true) {
                icon(data = glyph, size = 20.0, color = move || Tokenized::clone(&ink).resolve())
            }
            view(style = NoteStyles::body()) { children }
        }
    }
}

component_styles! {
    pub Note<IdeaThemeRef> {
        slot root {
            base(t) { flex_direction: FlexDirection::Row, gap: t.spacing.md(), padding: t.spacing.lg(), border_radius: t.radius.md() }
            variant tone {
                #[default]
                info(t) { background: t.intent.info.soft_bg() }
                warning(t) { background: t.intent.warning.soft_bg() }
            }
        }
        // Level with the first line of text.
        slot glyph { base(t) { flex_shrink: 0.0, padding_top: t.spacing.xs() } }
        slot body {
            base(t) { flex_direction: FlexDirection::Column, gap: t.spacing.md(), flex_grow: 1.0, flex_basis: 0.0, min_width: 0.0 }
        }
    }
}
