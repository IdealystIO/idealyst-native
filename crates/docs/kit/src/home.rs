//! The home page: what the site is, one running example, and every page.

use idea_theme::IdeaThemeRef;
use idea_ui::{variant, Button};
use idea_ui_layout::StateMessage;
use idealyst::accessibility::Role;
use idealyst::{
    component, component_styles, navigate, set_page_metadata, ui, AlignItems, Element, FlexDirection, FontWeight,
    Length, PageMetadata,
};
use icons_lucide::FILE_QUESTION_MARK;

use crate::theme::space;
use crate::context;
use crate::example::{ExampleStyles, SourceBox, Stage};
use crate::index::Entry;
use crate::{Hero, Kind};

const TITLE: &str = "Write one app in Rust and run it on every platform";
const LEAD: &str =
    "How the framework works and what each SDK adds. The examples on these pages are running, so try them.";

#[component]
pub(crate) fn Home(#[prop(static)] hero: Option<Hero>) -> Element {
    set_page_metadata(PageMetadata {
        title: Some("idealyst docs".into()),
        description: Some(LEAD.into()),
        ..Default::default()
    });
    let site = context::site();
    let searching = site.searching;
    let first = site.index.entries.first().copied();
    ui! {
        view(style = HomeStyles::root()) {
            view(style = HomeStyles::top()) {
                view(style = HomeStyles::words()) {
                    text(style = HomeStyles::title(), a11y_role = Role::Header, a11y_heading_level = 1) { TITLE }
                    text(style = HomeStyles::lead()) { LEAD }
                    view(style = HomeStyles::buttons()) {
                        if let Some(entry) = first {
                            Button(label = start_label(&entry), on_click = move || { navigate(entry.page.route.path()); })
                        }
                        Button(label = "Find an SDK", variant = variant::Outlined, on_click = move || searching.set(true))
                    }
                }
                if let Some(hero) = hero {
                    view(style = HomeStyles::hero()) {
                        view(style = ExampleStyles::root()) {
                            Stage { { (hero.body)() } }
                            SourceBox(name = format!("{}.rs", hero.file), code = hero.source.trim_end(), rust = true)
                        }
                    }
                }
            }
            for group in site.index.groups.iter() {
                HomeGroup(name = group.name)
            }
        }
    }
}

fn start_label(first: &Entry) -> String {
    match first.kind {
        Kind::Core => format!("Start with {}", first.page.title.to_lowercase()),
        Kind::Sdk => format!("Start with {}", first.page.title),
    }
}

/// Every core page of a group, and the first page of each SDK in it.
#[component]
fn HomeGroup(#[prop(static)] name: &'static str) -> Element {
    let index = context::site().index;
    ui! {
        view(style = HomeStyles::group()) {
            text(style = HomeStyles::group_name(), a11y_role = Role::Header, a11y_heading_level = 2) { name }
            view(style = HomeStyles::pages()) {
                for entry in index.entries.iter().filter(|e| e.group == name && (e.kind == Kind::Core || e.first)) {
                    view(style = HomeStyles::page()) {
                        link(route = &entry.page.route, params = ()) {
                            view(style = HomeStyles::page_link()) {
                                text(style = HomeStyles::page_title()) { entry.page.title }
                                text(style = HomeStyles::page_summary()) { entry.page.summary }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// An address no page has.
#[component]
pub(crate) fn NotFound() -> Element {
    set_page_metadata(PageMetadata { title: Some("Page not found".into()), ..Default::default() });
    let searching = context::site().searching;
    ui! {
        view(style = HomeStyles::missing()) {
            StateMessage(
                icon = Some(FILE_QUESTION_MARK),
                title = "Page not found",
                body = Some("It may have moved. Try searching for it.".to_string()),
                action = Some(ui! { Button(label = "Search the docs", on_click = move || searching.set(true)) }),
            )
        }
    }
}

component_styles! {
    pub(crate) Home<IdeaThemeRef> {
        slot root {
            base(t) {
                flex_direction: FlexDirection::Column,
                width: Length::pct(100.0),
                max_width: 1160.0,
                gap: space::page(),
                padding_horizontal: t.spacing.lg(),
                padding_vertical: t.spacing.xxl(),
            }
            breakpoint sm(t) { padding_horizontal: t.spacing.xxl(), padding_vertical: space::page() }
        }
        slot top {
            base(t) { flex_direction: FlexDirection::Column, gap: t.spacing.xxl() }
            breakpoint lg(_t) { flex_direction: FlexDirection::Row, align_items: AlignItems::Center, gap: space::section() }
        }
        slot words {
            base(t) { flex_direction: FlexDirection::Column, gap: t.spacing.lg(), min_width: 0.0 }
            breakpoint lg(_t) { flex_grow: 1.0, flex_basis: 0.0 }
        }
        slot hero {
            base(_t) { min_width: 0.0 }
            breakpoint lg(_t) { flex_grow: 1.0, flex_basis: 0.0 }
        }
        slot title {
            base(t) {
                font_size: t.typography.h1_size(),
                line_height: 42.0,
                letter_spacing: -0.7,
                font_weight: FontWeight::SemiBold,
                max_width: 640.0,
                color: t.color.text(),
            }
            breakpoint sm(t) { font_size: t.typography.display_size(), line_height: 52.0, letter_spacing: -1.0 }
        }
        slot lead { base(t) { font_size: t.typography.body_xl_size(), line_height: 28.0, max_width: 560.0, color: t.color.text_muted() } }
        slot buttons { base(t) { flex_direction: FlexDirection::Row, flex_wrap: idealyst::FlexWrap::Wrap, gap: t.spacing.md(), margin_top: t.spacing.sm() } }
        slot group { base(t) { flex_direction: FlexDirection::Column, gap: t.spacing.md() } }
        slot group_name {
            base(t) { font_size: t.typography.h3_size(), line_height: 28.0, font_weight: FontWeight::SemiBold, color: t.color.text() }
        }
        slot pages { base(_t) { flex_direction: FlexDirection::Row, flex_wrap: idealyst::FlexWrap::Wrap } }
        slot page {
            base(_t) { width: Length::pct(100.0) }
            breakpoint sm(_t) { width: Length::pct(50.0) }
        }
        slot page_link {
            base(t) {
                flex_direction: FlexDirection::Column,
                gap: t.spacing.xs(),
                padding: t.spacing.md(),
                // idealyst-lint-disable-next-line theme-only -- cancels the padding, so the words line up with the page
                margin_left: -12.0,
                border_radius: t.radius.md(),
            }
            state hovered(t) { background: t.color.surface_alt() }
        }
        slot page_title { base(t) { font_size: t.typography.body_lg_size(), line_height: 24.0, font_weight: FontWeight::Medium, color: t.color.text() } }
        slot page_summary { base(t) { font_size: t.typography.body_size(), line_height: 22.0, color: t.color.text_muted() } }
        slot missing { base(t) { padding_vertical: space::page(), padding_horizontal: t.spacing.lg(), align_items: AlignItems::Center } }
    }
}
