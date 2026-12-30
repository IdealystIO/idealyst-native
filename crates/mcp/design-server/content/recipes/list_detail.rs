//! # List → detail: adaptive presentation
//!
//! summary: One stack route for the detail, presented beside the list on a wide window and pushed on a phone. Same URL, same Back, same screen at every width.
//! tags: navigation, stack, list-detail, adaptive, responsive
//! render: / @phone => Projects, Atlas, Beacon, New project
//! render: / @desktop => Projects, Atlas, Beacon, New project
//! render: /projects/atlas @phone => Atlas, Launch checklist
//! render: /projects/nope @phone => Project not found, It may have been deleted, or the link is wrong.
//!
//! The main list-detail pattern. The detail is a route with a
//! [`Presentation`]: the window's width decides whether it is pushed or drawn
//! by a presenter over the list. There is no `is_wide()` in this file, and
//! no second copy of the detail.
//!
//! | Window | `/projects/atlas` | Choosing another row | Back |
//! | --- | --- | --- | --- |
//! | below `Lg` | a pushed screen | (the list isn't on screen) | the bar's ‹ or the native gesture pops |
//! | `Lg` and up | an inline region beside the list | replaces the open detail | closes the region |
//!
//! What the framework does, so the app doesn't:
//! - A deep link or a reload puts the list beneath the detail at any width.
//! - Crossing the width with a detail open moves the live screen: typed text
//!   and nested navigators survive.
//! - `show` replaces what is presented over the list, so clicking through ten
//!   projects leaves one entry to go Back from.
//!
//! What the app does:
//! - Places `nav.presented` in the layout beside `nav.outlet`. An inline
//!   region needs it; `present::modal` and `present::drawer` don't, and are
//!   one line to swap in.
//! - Draws the list's selected row. The list stays live beside a region.
//! - Keeps the detail free of chrome: the surface draws its title and close
//!   button, and the pushed form gets them from the stack bar.
//!
//! A server render and the first client frame show the pushed form.
//!
//! A pane that is always there, with an empty state, is a split pane: see
//! the `list_detail_adaptive` recipe.
//!
//! Depends on the `page_layout` recipe (`crate::page_layout`).

use crate::page_layout::{Page, PageWidth, Section};
use idea_ui::{
    tone, typography_kind, variant, Button, Card, CardPadding, Center, IdeaThemeRef, List,
    ListItem, Stack, StackGap, Tag, ToneRef, Typography,
};
use idea_ui_nav::present::{self, Edge};
use idea_ui_nav::StackHeader;
use runtime_core::{
    inject, provide, rx, stylesheet, ui, Element, FlexDirection, Length, Ref, Route, RouteParams,
    SafeAreaSides, Screen, Signal,
};
use stack_navigator::{
    header_state, Presentation, StackBuilder, StackHandle, StackNavigator, StackScreenExt,
};
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Clone)]
struct ProjectId {
    id: String,
}

impl RouteParams for ProjectId {
    fn to_path(&self, pattern: &str) -> String {
        pattern.replace(":id", &self.id)
    }
    fn from_segments(segs: &HashMap<String, String>) -> Option<Self> {
        segs.get("id").map(|id| ProjectId { id: id.clone() })
    }
}

const LIST: Route<()> = Route::<()>::new("projects", "/");
const DETAIL: Route<ProjectId> = Route::<ProjectId>::new("project", "/projects/:id");

/// Demo data. A real app reads this from a `resource` (see the
/// `collection_states` recipe for loading/empty/error).
struct Project {
    id: &'static str,
    name: &'static str,
    status: &'static str,
    summary: &'static str,
}

const PROJECTS: &[Project] = &[
    Project { id: "atlas", name: "Atlas", status: "Active", summary: "Launch checklist and rollout plan." },
    Project { id: "beacon", name: "Beacon", status: "At risk", summary: "Alerting overhaul." },
    Project { id: "cairn", name: "Cairn", status: "Done", summary: "Archive migration." },
];

fn find(id: &str) -> Option<&'static Project> {
    PROJECTS.iter().find(|p| p.id == id)
}

/// Status is a *meaning*, so it maps to a semantic tone — never a palette hue.
fn status_tone(status: &str) -> ToneRef {
    match status {
        "Active" => tone::Success.into(),
        "At risk" => tone::Warning.into(),
        _ => tone::Neutral.into(),
    }
}

/// The path of the front screen, handed from the layout to the list so it
/// can mark the open row.
#[derive(Clone, Copy)]
struct OpenPath(Signal<String>);

stylesheet! {
    /// The bar over the body.
    Screens<IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            width: Length::pct(100.0),
            height: Length::pct(100.0),
            min_height: Length::Px(0.0),
            background: t.color.background(),
        }
    }
}

stylesheet! {
    /// The list and, on a wide window, the region beside it.
    Body<IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Row,
            flex_grow: 1.0,
            flex_basis: Length::Px(0.0),
            min_height: Length::Px(0.0),
        }
    }
}

stylesheet! {
    /// The column the outlet sits in: what the region leaves.
    Main<IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            flex_basis: Length::Px(0.0),
            min_width: Length::Px(0.0),
            min_height: Length::Px(0.0),
        }
    }
}

pub fn app() -> Element {
    idea_ui::install_idea_theme(idea_ui::light_theme());
    let nav: Ref<StackHandle> = Ref::new();
    // Built once: routes that share a presenter share its surface.
    let detail = present::inline(Edge::Trailing);

    // `show` is what a route link does: it replaces what is presented over
    // the list, and pushes on a phone.
    let open: Rc<dyn Fn(&'static str)> = Rc::new(move |id| {
        nav.get().map(|h| h.show(&DETAIL, ProjectId { id: id.to_string() })).unwrap_or_default();
    });

    let builder = StackNavigator::new(&LIST)
        .screen(LIST, move |_| {
            let open = open.clone();
            Screen::new(ui! { ProjectList(on_open = open) }).title("Projects").hide_header(true)
        })
        .screen(DETAIL, |p: ProjectId| match find(&p.id) {
            Some(p) => Screen::new(ui! { ProjectDetail(status = p.status, summary = p.summary) }).title(p.name),
            None => Screen::new(not_found()).title("Not found"),
        })
        .present(DETAIL, Presentation::adaptive(detail))
        .layout(move |ctx| {
            provide(OpenPath(ctx.active_path));
            let chrome = ctx.screen_chrome;
            let can_go_back = ctx.can_go_back;
            let pop = ctx.pop.clone();
            let outlet = ctx.outlet;
            let presented = ctx.presented;
            ui! {
                view(style = Screens()) {
                    view(safe_area = SafeAreaSides::TOP) {
                        // The bar describes the screen in the outlet, so it
                        // keeps the list's while a detail is beside it.
                        StackHeader(
                            state = rx!(header_state(&chrome)),
                            show_back = can_go_back,
                            on_back = Some(pop.clone()),
                        )
                    }
                    view(style = Body()) {
                        view(style = Main()) {
                            outlet
                        }
                        presented
                    }
                }
            }
        });

    ui! { builder.bind(nav) }
}

#[runtime_core::component]
fn ProjectList(
    #[prop(default = Rc::new(|_: &'static str| {}) as Rc<dyn Fn(&'static str)>)] on_open: Rc<dyn Fn(&'static str)>,
) -> Element {
    let open_path = inject::<OpenPath>();
    let new_project: Rc<dyn Fn()> = Rc::new(|| {});
    ui! {
        Page(
            title = "Projects",
            subtitle = Some("3 projects".to_string()),
            width = PageWidth::Narrow,
            actions = Some(ui! { Button(label = "New project", on_click = new_project) }),
        ) {
            List {
                for project in PROJECTS.iter() {
                    ListItem(
                        label = project.name.to_string(),
                        trailing = Some(ui! {
                            Tag(label = project.status, tone = status_tone(project.status), variant = variant::Soft)
                        }),
                        active = rx!(open_path.is_some_and(|p| p.0.get() == format!("/projects/{}", project.id))),
                        on_press = Some({
                            let on_open = on_open.clone();
                            let id = project.id;
                            Rc::new(move || on_open(id)) as Rc<dyn Fn()>
                        }),
                    )
                }
            }
        }
    }
}

/// The detail, the same whether pushed or presented. Its title is drawn by
/// whatever holds it.
#[runtime_core::component]
fn ProjectDetail(#[prop(static, default = "")] status: &'static str, summary: String) -> Element {
    ui! {
        Page(title = "Overview", header = false) {
            Section(title = "Overview") {
                Card(padding = CardPadding::Md) {
                    Stack(gap = StackGap::Sm) {
                        Tag(label = status, tone = status_tone(status), variant = variant::Soft)
                        Typography(content = summary)
                    }
                }
            }
        }
    }
}

/// File-local, no props, one call site — the one shape that stays a plain fn.
fn not_found() -> Element {
    ui! {
        Center {
            Stack(gap = StackGap::Sm) {
                Typography(content = "Project not found", kind = typography_kind::H2)
                Typography(content = "It may have been deleted, or the link is wrong.", muted = true)
            }
        }
    }
}
