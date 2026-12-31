//! # Settings: categories beside their detail
//!
//! summary: A settings modal with a category list and a detail beside it, open on the first category. On a phone it is a list that pushes each category.
//! tags: navigation, stack, settings, default-detail, modal, adaptive, responsive
//! render: / @phone => Workspace, Settings
//! render: / @desktop => Workspace, Settings
//! render: /settings @phone => General, Notifications
//! render: /settings @desktop => General, Notifications, !Product name
//! render: /settings/notifications @phone => Notifications, Weekly digest, !Settings
//!
//! Two stacks. The app's stack presents `/settings` as a modal on a wide
//! window. The screen in it holds a stack of its own: the category list, with
//! each category presented in an inline region beside it, and one of them the
//! **default detail**.
//!
//! | Window | Opening Settings | Choosing a category | Back or Escape |
//! | --- | --- | --- | --- |
//! | below `Lg` | a pushed list | pushes it | returns to the list, then leaves |
//! | `Lg` and up | a modal showing the list and General | replaces the detail | returns to General, then closes the modal |
//!
//! A server render shows the bare list at any width. The default is there in
//! the client's first frame.
//!
//! `.default_detail(DefaultDetail::new(GENERAL, ()))` is the whole feature.
//! The default isn't a navigation: it adds nothing to the depth or the
//! browser history, and narrowing the window leaves the bare list.
//!
//! Settings and its categories are presented, so they are written in the
//! address over the page beneath: `/#settings/notifications`, and
//! `/#settings/general` while the default shows. A reload or a shared link
//! brings that back. `/settings` and `/settings/notifications` still open
//! them.
//!
//! Three opt-ins change what the history holds:
//!
//! - `push_when_narrowed(true)`: narrowing keeps the showing category as a
//!   pushed screen.
//! - `back_leaves(true)`: Back from a chosen category leaves Settings in one
//!   step.
//! - `fold_own_link(true)`: on a wide window a link to `/settings/general`
//!   becomes the default rather than an entry. A default the address names,
//!   as here, does that without it.
//!
//! What the app does:
//! - Marks the open row from `front_path`. `active_path` stays `/settings`
//!   while the default shows.
//! - Places `nav.presented` beside the list, as for any inline region.
//! - Shows one bar on a phone. A pushed category brings its own, with the
//!   arrow back to the list, so the app's bar makes way for it
//!   (`on_own_bar`).
//! - Keeps each category free of chrome. The surface draws its title, and no
//!   close button where closing would only bring the default back.
//!
//! Depends on the `page_layout` recipe (`crate::page_layout`).

use crate::page_layout::{Page, PageWidth, Section};
use idea_ui::{Button, List, ListItem, Switch, Typography};
use idea_ui_nav::present::{self, Edge, ModalOptions};
use idea_ui_nav::StackHeader;
use runtime_core::{
    effect, inject, on_scope_drop, provide, rx, signal, stylesheet, ui, Element, FlexDirection,
    Length, Ref, Route, SafeAreaSides, Screen, Signal,
};
use stack_navigator::{
    header_state, DefaultDetail, Presentation, StackBuilder, StackHandle, StackNavigator,
    StackScreenExt,
};
use std::rc::Rc;

const HOME: Route<()> = Route::<()>::new("home", "/");
const SETTINGS: Route<()> = Route::<()>::new("settings", "/settings");

// The settings stack's own routes, below `/settings`.
const CATEGORIES: Route<()> = Route::<()>::new("categories", "/");
const GENERAL: Route<()> = Route::<()>::new("general", "/general");
const NOTIFICATIONS: Route<()> = Route::<()>::new("notifications", "/notifications");

/// The path of the screen in front, handed from the layout to the list so it
/// can mark the open row.
#[derive(Clone, Copy)]
struct FrontPath(Signal<String>);

stylesheet! {
    /// A bar over the body.
    Frame<idea_ui::IdeaThemeRef> {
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
    /// An outlet and, on a wide window, the region beside it.
    Body<idea_ui::IdeaThemeRef> {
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
    Main<idea_ui::IdeaThemeRef> {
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
    // Wide enough for the list and a category side by side.
    let dialog = present::modal(ModalOptions { width: 960.0, ..ModalOptions::default() });

    // Settings shows a bar of its own: a pushed category, on a phone.
    let own_bar = signal(false);
    let on_own_bar: Rc<dyn Fn(bool)> = Rc::new(move |shows| own_bar.set(shows));

    let open_settings: Rc<dyn Fn()> = Rc::new(move || {
        nav.get().map(|h| h.show(&SETTINGS, ())).unwrap_or_default();
    });

    let builder = StackNavigator::new(&HOME)
        .screen(HOME, move |_| {
            let open_settings = open_settings.clone();
            Screen::new(ui! { Home(on_settings = open_settings) }).title("Workspace")
        })
        .screen(SETTINGS, move |_| {
            let on_own_bar = on_own_bar.clone();
            Screen::new(ui! { Settings(on_own_bar = on_own_bar) }).title("Settings")
        })
        .present(SETTINGS, Presentation::adaptive(dialog))
        .layout(move |ctx| {
            let chrome = ctx.screen_chrome;
            let can_go_back = ctx.can_go_back;
            let pop = ctx.pop.clone();
            let outlet = ctx.outlet;
            let presented = ctx.presented;
            ui! {
                view(style = Frame()) {
                    view(safe_area = SafeAreaSides::TOP) {
                        if !own_bar.get() {
                            StackHeader(
                                state = rx!(header_state(&chrome)),
                                show_back = can_go_back,
                                on_back = Some(pop.clone()),
                            )
                        }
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
fn Home(#[prop(default = Rc::new(|| {}) as Rc<dyn Fn()>)] on_settings: Rc<dyn Fn()>) -> Element {
    ui! {
        Page(title = "Workspace", header = false) {
            Button(label = "Settings", on_click = on_settings.clone())
        }
    }
}

/// The settings screen: a stack of its own, so the same categories work in
/// the modal and as pushed screens. `on_own_bar` hears whether it shows a bar.
#[runtime_core::component]
fn Settings(
    #[prop(default = Rc::new(|_| {}) as Rc<dyn Fn(bool)>)] on_own_bar: Rc<dyn Fn(bool)>,
) -> Element {
    let nav: Ref<StackHandle> = Ref::new();
    let open: Rc<dyn Fn(&'static Route<()>)> = Rc::new(move |route| {
        nav.get().map(|h| h.show(route, ())).unwrap_or_default();
    });
    let region = present::inline(Edge::Trailing);

    let builder = StackNavigator::new(&CATEGORIES)
        .screen(CATEGORIES, move |_| {
            let open = open.clone();
            Screen::new(ui! { Categories(on_open = open) }).title("Settings").hide_header(true)
        })
        .screen(GENERAL, |_| Screen::new(ui! { General() }).title("General"))
        .screen(NOTIFICATIONS, |_| Screen::new(ui! { Notifications() }).title("Notifications"))
        .present(GENERAL, Presentation::adaptive(region.clone()))
        .present(NOTIFICATIONS, Presentation::adaptive(region))
        .default_detail(DefaultDetail::new(GENERAL, ()))
        .layout(move |ctx| {
            provide(FrontPath(ctx.front_path));
            let chrome = ctx.screen_chrome;
            let can_go_back = ctx.can_go_back;
            let (bar, no_bar) = (on_own_bar.clone(), on_own_bar.clone());
            effect!({
                bar(can_go_back.get());
            });
            on_scope_drop(move || no_bar(false));
            let pop = ctx.pop.clone();
            let outlet = ctx.outlet;
            let presented = ctx.presented;
            ui! {
                view(style = Frame()) {
                    // Only a pushed category needs a bar here: the list's
                    // title is already the outer one.
                    if can_go_back.get() {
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
fn Categories(
    #[prop(default = Rc::new(|_: &'static Route<()>| {}) as Rc<dyn Fn(&'static Route<()>)>)] on_open: Rc<dyn Fn(&'static Route<()>)>,
) -> Element {
    let front = inject::<FrontPath>();
    let categories = [("General", "/general", &GENERAL), ("Notifications", "/notifications", &NOTIFICATIONS)];
    ui! {
        Page(title = "Settings", header = false, width = PageWidth::Narrow) {
            List {
                for (label, suffix, route) in categories {
                    ListItem(
                        label = label.to_string(),
                        active = rx!(front.is_some_and(|f| f.0.get().ends_with(suffix))),
                        on_press = Some({
                            let on_open = on_open.clone();
                            Rc::new(move || on_open(route)) as Rc<dyn Fn()>
                        }),
                    )
                }
            }
        }
    }
}

#[runtime_core::component]
fn General() -> Element {
    ui! {
        Page(title = "General", header = false) {
            Section(title = "Workspace") {
                Typography(content = "Product name")
                Typography(content = "Shown in the title bar and in invites.", muted = true)
            }
        }
    }
}

#[runtime_core::component]
fn Notifications() -> Element {
    let digest = signal(true);
    let set_digest: Rc<dyn Fn(bool)> = Rc::new(move |on| digest.set(on));
    ui! {
        Page(title = "Notifications", header = false) {
            Section(title = "Email") {
                Switch(label = Some("Weekly digest".to_string()), value = digest, on_change = set_digest)
            }
        }
    }
}
