//! The whole site: the frame, and one screen per page.

use std::cell::Cell;
use std::rc::Rc;

use idea_theme::IdeaThemeRef;
use idea_ui_layout::{AppFrame, SidebarCollapse, SidebarState};
use idealyst::builders::{navigator_outlet, swap_navigator};
use idealyst::prims::{MountPolicy, SwapNav};
use idealyst::runtime_vocabulary::backend::runtime_shared::primitives::navigator::peek_initial_path;
use idealyst::{
    component, effect, inject, on_key, provide, set_page_metadata, signal, stylesheet,
    text_entry_focused, ui, AlignItems, Element, FlexDirection, KeyOutcome, KeyPhase, Length,
    PageMetadata, Registry, Route,
};

use crate::contents::Contents;
use crate::context::{self, PageCx, ScrollCx, SiteCx};
use crate::home::{Home, NotFound};
use crate::index::{Entry, Index};
use crate::search::Search;
use crate::sidebar::{Header, Sidebar};
use crate::{theme, DocsCrate, Hero};

const SIDEBAR_WIDTH: f32 = 264.0;
static HOME: Route<()> = Route::<()>::new("home", "/");

/// Installs what the kit draws with. Every docs site's
/// `register_scene_extensions` calls it, then each docs crate's.
pub fn register<H>(registry: &mut Registry<H>)
where
    H: idealyst::AllCaps + 'static,
{
    markdown::register(registry);
    codeblock::register(registry);
}

/// A docs site with every page of `crates`. With a `hero`, or more than one
/// crate, `/` is a home page. One crate alone opens on its first page.
pub fn site(crates: Vec<DocsCrate>, hero: Option<Hero>) -> Element {
    theme::install();
    let has_home = hero.is_some() || crates.len() != 1;
    let index = Rc::new(Index::new(crates));
    let site = SiteCx { index: index.clone(), searching: signal(false), scroll: ScrollCx::new() };
    provide(site.clone());

    let home = match index.entries.first() {
        Some(first) if !has_home => first.page.route.clone(),
        _ => HOME.clone(),
    };
    // The navigator opens its first screen for an address it doesn't know.
    // Only for the address the app was opened at: a link to an unknown one is
    // never followed.
    let lost = Rc::new(Cell::new(peek_initial_path().is_some_and(|asked| {
        let path = asked.split(['?', '#']).next().unwrap_or("").trim_end_matches('/');
        !path.is_empty() && !index.has_page(path)
    })));

    let mut screens = swap_navigator(&home);
    if has_home {
        let lost = lost.clone();
        screens = screens.screen(HOME.clone(), move |()| {
            let lost = lost.take();
            ui! { if lost { NotFound() } else { Home(hero = hero) } }
        });
    }
    for entry in index.entries.iter().copied() {
        let first = !has_home && entry.page.route.path() == home.path();
        let lost = lost.clone();
        screens = screens.screen(entry.page.route.clone(), move |()| {
            let lost = first && lost.take();
            ui! { if lost { NotFound() } else { Screen(entry = entry) } }
        });
    }
    screens
        .mount_policy(MountPolicy::LazyDisposing)
        .layout(move || {
            let home = home.clone();
            ui! { Frame(home = home) }
        })
        .build()
}

/// The sidebar beside the open page. Built once, around every screen.
#[component]
fn Frame(#[prop(static, required)] home: Route<()>) -> Element {
    let nav = inject::<SwapNav>().expect("the navigator provides itself to its layout");
    let open = nav.active_route.read_only();
    let sidebar = SidebarState::new(SidebarCollapse::Off);
    effect!({
        open.get();
        sidebar.drawer.set(false);
    });
    let SiteCx { searching, scroll, .. } = context::site();
    on_key(move |e| {
        if e.phase != KeyPhase::Down || e.repeat {
            return KeyOutcome::Default;
        }
        let command = (e.meta || e.ctrl) && !e.alt && !e.shift && e.key.eq_ignore_ascii_case("k");
        let slash = e.key == "/" && !e.meta && !e.ctrl && !e.alt && !text_entry_focused();
        if command || slash {
            searching.set(true);
            return KeyOutcome::PreventDefault;
        }
        KeyOutcome::Default
    });
    let y = scroll.y;
    ui! {
        AppFrame(
            state = sidebar,
            sidebar = vec![ui! { Sidebar(sidebar = sidebar, home = home.clone(), open = open) }],
            sidebar_width = SIDEBAR_WIDTH,
        ) {
            view(style = Main()) {
                Header(sidebar = sidebar, home = home.clone())
                view(style = Window(), bind = scroll.window) {
                    scroll_view(
                        style = Scroller(),
                        bind = scroll.scroller,
                        scroll_padding_top = 24.0,
                        on_scroll = move |_x, now| y.set(now),
                    ) {
                        view(style = Content(), bind = scroll.content, test_id = "page-content") {
                            { navigator_outlet().style(Outlet()).build() }
                        }
                    }
                }
            }
        }
        Search()
    }
}

/// One page, and its contents list beside it.
#[component]
fn Screen(#[prop(static, required)] entry: Entry) -> Element {
    set_page_metadata(PageMetadata {
        title: Some(format!("{}, idealyst docs", entry.page.title)),
        description: Some(entry.page.summary.into()),
        ..Default::default()
    });
    provide(PageCx::new(entry));
    // The page first: the contents list reads the sections it adds.
    let page = (entry.page.body)();
    ui! {
        view(style = PageRow()) {
            page
            Contents()
        }
    }
}

stylesheet! {
    Main<IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            flex_basis: 0.0,
            min_width: 0.0,
            min_height: 0.0,
            background: t.color.surface(),
        }
    }
}
stylesheet! {
    Window<IdeaThemeRef> {
        base(_t) { flex_direction: FlexDirection::Column, flex_grow: 1.0, flex_basis: 0.0, min_height: 0.0 }
    }
}
stylesheet! { Scroller<IdeaThemeRef> { base(_t) { flex_grow: 1.0, flex_basis: 0.0, min_height: 0.0 } } }
stylesheet! {
    Content<IdeaThemeRef> {
        // Never shrunk to the window: its height is how far there is to scroll.
        base(_t) { flex_direction: FlexDirection::Column, flex_shrink: 0.0, width: Length::pct(100.0) }
    }
}
stylesheet! {
    Outlet<IdeaThemeRef> {
        base(_t) { flex_direction: FlexDirection::Column, align_items: AlignItems::Center, width: Length::pct(100.0) }
    }
}
stylesheet! {
    PageRow<IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Row,
            justify_content: idealyst::JustifyContent::Center,
            gap: t.spacing.xl(),
            width: Length::pct(100.0),
            min_width: 0.0,
        }
    }
}
