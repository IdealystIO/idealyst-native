//! The sidebar and the header it folds into, and the links between pages that
//! are drawn on the page itself.

use std::rc::Rc;
use std::time::Duration;

use icons_lucide::{CHEVRON_DOWN, CHEVRON_RIGHT, MOON, SEARCH, SUN};
use idea_theme::IdeaThemeRef;
use idea_ui::{tone, variant, IconButton};
use idea_ui_layout::{SidebarState, SidebarToggle};
use idealyst::accessibility::{AccessibilityTraits, Role};
use idealyst::animation::{AnimProp, SnapTo, TweenTo};
use idealyst::{
    after_ms_scoped, animated, component, component_styles, derived, effect, memo, on_defer, signal, timeline, ui,
    AlignItems, DisplayKind, Element, FlexDirection, FontWeight, JustifyContent, Length, ReadSignal, Ref, Route,
    ScrollViewHandle, TextAlign, ViewHandle,
};

use crate::context;
use crate::index::Entry;
use crate::logo::{self, Intro, Logo};
use crate::theme::{mark, on_mark, scheme, space};
use crate::{DocsCrate, Kind, Page};

/// With more groups than this, each folds.
const GROUPS_UNFOLDED: usize = 6;
/// How far from the left the site's name slides in, in points. Less than the
/// gap beside the logo, so it never touches the tile.
const NAME_SLIDES: f32 = 6.0;
const REPOSITORY: &str = "https://github.com/IdealystIO/idealyst-native";

/// Where the sidebar's list is scrolled, for its current row to come into view.
#[derive(Clone, Copy)]
struct ListScroll {
    scroller: Ref<ScrollViewHandle>,
    top: Ref<ViewHandle>,
}

/// The logo and the site's name. Opens the first screen.
///
/// The name slides in while the logo's cube is in the air, and settles as it
/// lands.
#[component]
fn Brand(#[prop(required)] home: Route<()>) -> Element {
    let name: Ref<ViewHandle> = Ref::new();
    let x = animated!(-NAME_SLIDES);
    let show = animated!(0.0_f32);
    x.bind(name, AnimProp::TranslateX);
    show.bind(name, AnimProp::Opacity);
    let intro = logo::intro();
    effect!({
        match intro.get() {
            Intro::Waiting => {}
            Intro::Plays => {
                let lasts = Duration::from_millis(u64::from(logo::IN_THE_AIR));
                timeline! {
                    logo::LEAP => {
                        x: TweenTo::new(0.0, lasts).ease_out(),
                        show: TweenTo::new(1.0, lasts).ease_out(),
                    },
                }
            }
            Intro::Skipped => {
                x.animate(SnapTo::new(0.0));
                show.animate(SnapTo::new(1.0));
            }
        }
    });
    ui! {
        link(route = &home, params = (), a11y_label = "idealyst docs, home") {
            view(style = SidebarStyles::brand()) {
                Logo(intro = intro)
                view(style = SidebarStyles::brand_reveal(), bind = name) {
                    text(style = SidebarStyles::brand_name()) { "idealyst docs" }
                }
            }
        }
    }
}

/// One button whose glyph changes, so it keeps the keyboard focus.
#[component]
fn ThemeButton() -> Element {
    let scheme = scheme();
    let dark = scheme.dark();
    let glyph = memo(move || Some(if dark.get() { SUN } else { MOON }));
    ui! {
        IconButton(
            icon = glyph,
            variant = variant::Ghost,
            tone = tone::Neutral,
            label = Some("Change theme".to_string()),
            on_click = move || scheme.toggle(),
        )
    }
}

/// The bar over the page where the sidebar is a drawer.
#[component]
pub(crate) fn Header(#[prop(required)] sidebar: SidebarState, #[prop(required)] home: Route<()>) -> Element {
    let searching = context::site().searching;
    ui! {
        view(style = SidebarStyles::header()) {
            SidebarToggle(sidebar = sidebar, label = "Open the menu".to_string())
            view(style = SidebarStyles::header_brand()) { Brand(home = home) }
            IconButton(
                icon = Some(SEARCH),
                variant = variant::Ghost,
                tone = tone::Neutral,
                label = Some("Search".to_string()),
                on_click = move || searching.set(true),
            )
            ThemeButton()
        }
    }
}

/// The logo, search, every page, and the foot. Only the pages scroll.
#[component]
pub(crate) fn Sidebar(
    #[prop(required)] sidebar: SidebarState,
    #[prop(required)] home: Route<()>,
    #[prop(required)] open: ReadSignal<&'static str>,
) -> Element {
    let site = context::site();
    let searching = site.searching;
    let index = site.index.clone();
    let folds = index.groups.len() > GROUPS_UNFOLDED;
    let scroll = ListScroll { scroller: Ref::new(), top: Ref::new() };
    ui! {
        view(style = SidebarStyles::root()) {
            Brand(home = home)
            pressable(
                style = SidebarStyles::search(),
                a11y_label = "Search",
                on_click = move || searching.set(true),
            ) {
                icon(data = SEARCH, size = 16.0, color = || idea_ui::tokens().color.text_muted().resolve())
                text(style = SidebarStyles::search_text()) { "Search" }
                if !sidebar.is_drawer() {
                    text(style = SidebarStyles::hint(), a11y_hidden = true) { "/" }
                }
            }
            scroll_view(style = SidebarStyles::list(), bind = scroll.scroller) {
                view(style = SidebarStyles::list_body(), bind = scroll.top, a11y_role = Role::Navigation, a11y_label = "Pages") {
                    for (i, group) in index.groups.iter().enumerate() {
                        NavGroup(
                            name = group.name,
                            crates = Rc::<[DocsCrate]>::from(group.crates.as_slice()),
                            folds = folds,
                            first = i == 0,
                            open = open,
                            scroll = scroll,
                        )
                    }
                }
            }
            view(style = SidebarStyles::foot()) {
                link(external = REPOSITORY) {
                    text(style = SidebarStyles::foot_link()) { "GitHub" }
                }
                ThemeButton()
            }
        }
    }
}

fn holds(crates: &[DocsCrate], route: &str) -> bool {
    crates.iter().flat_map(|c| c.pages).any(|p| p.route.name() == route)
}

#[component]
fn NavGroup(
    #[prop(static)] name: &'static str,
    #[prop(static, required)] crates: Rc<[DocsCrate]>,
    #[prop(static)] folds: bool,
    #[prop(static)] first: bool,
    #[prop(required)] open: ReadSignal<&'static str>,
    #[prop(static, required)] scroll: ListScroll,
) -> Element {
    let shown = signal(!folds || first || holds(&crates, open.peek()));
    // Opening a page by a link or a search opens its group too.
    let ours = crates.clone();
    on_defer(open, move |now: &&'static str, _| {
        if holds(&ours, now) {
            shown.set(true);
        }
    });
    ui! {
        view(style = SidebarStyles::group()) {
            if folds {
                pressable(
                    style = SidebarStyles::fold(),
                    on_click = move || shown.set(!shown.peek()),
                    a11y_state = move || {
                        if shown.get() { AccessibilityTraits::EXPANDED } else { AccessibilityTraits::COLLAPSED }
                    },
                ) {
                    text(style = SidebarStyles::group_name()) { name }
                    icon(
                        data = move || if shown.get() { CHEVRON_DOWN } else { CHEVRON_RIGHT },
                        size = 14.0,
                        color = || idea_ui::tokens().color.text_muted().resolve(),
                    )
                }
            } else {
                text(style = SidebarStyles::group_name()) { name }
            }
            if shown.get() {
                for docs in crates.iter().copied() {
                    NavCrate(docs = docs, open = open, scroll = scroll)
                }
            }
        }
    }
}

/// A core crate's pages, or an SDK's row with its later pages under it while
/// one of them is open.
#[component]
fn NavCrate(
    #[prop(static, required)] docs: DocsCrate,
    #[prop(required)] open: ReadSignal<&'static str>,
    #[prop(static, required)] scroll: ListScroll,
) -> Element {
    let inside = memo(move || holds(&[docs], open.get()));
    ui! {
        if docs.kind == Kind::Core {
            for page in docs.pages.iter() {
                NavRow(page = page, label = page.title, open = open, scroll = scroll)
            }
        } else if let Some((first, rest)) = docs.pages.split_first() {
            NavRow(page = first, label = docs.title, open = open, scroll = scroll)
            if inside.get() {
                for page in rest.iter() {
                    NavRow(page = page, label = page.title, under = true, open = open, scroll = scroll)
                }
            }
        }
    }
}

#[component]
fn NavRow(
    #[prop(static, required)] page: &'static Page,
    #[prop(static)] label: &'static str,
    #[prop(static)] under: bool,
    #[prop(required)] open: ReadSignal<&'static str>,
    #[prop(static, required)] scroll: ListScroll,
) -> Element {
    let name = page.route.name();
    let current = memo(move || open.get() == name);
    let row: Ref<ViewHandle> = Ref::new();
    if current.peek() {
        // Once laid out, bring the page a reader arrived at into view.
        after_ms_scoped(0, move || {
            let top = scroll.top.with(|h| h.absolute_frame()).flatten();
            let row = row.with(|h| h.absolute_frame()).flatten();
            if let (Some(top), Some(row)) = (top, row) {
                let y = row.y - top.y - ROWS_ABOVE_CURRENT * row.height;
                if y > 0.0 {
                    scroll.scroller.with(|s| s.scroll_to(0.0, y));
                }
            }
        });
    }
    // Called once for each part that lights.
    let state = move || derived(move || if current.get() { SidebarCurrent::On } else { SidebarCurrent::Off });
    let depth = if under { SidebarUnder::Yes } else { SidebarUnder::No };
    let traits = move || if current.get() { AccessibilityTraits::CURRENT } else { AccessibilityTraits::empty() };
    ui! {
        link(route = &page.route, params = (), test_id = name, a11y_traits = traits) {
            view(style = SidebarStyles::row().current(state()).under(depth), bind = row) {
                text(style = SidebarStyles::row_label().current(state())) { label }
            }
        }
    }
}

/// How many rows are left above the current one when the list opens on it.
const ROWS_ABOVE_CURRENT: f32 = 6.0;

component_styles! {
    pub(crate) Sidebar<IdeaThemeRef> {
        axis current { #[default] off, on }
        slot root {
            base(t) {
                flex_direction: FlexDirection::Column,
                flex_grow: 1.0,
                flex_basis: 0.0,
                min_height: 0.0,
                gap: t.spacing.md(),
                padding: t.spacing.md(),
                background: t.color.background(),
            }
        }
        slot brand {
            base(t) {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                gap: t.spacing.sm(),
                padding_horizontal: t.spacing.xs(),
                min_height: 36.0,
            }
        }
        // Invisible until the logo's cube jumps.
        slot brand_reveal { base(_t) { opacity: 0.0 } }
        slot brand_name { base(t) { font_size: t.typography.body_size(), font_weight: FontWeight::SemiBold, color: t.color.text() } }
        slot search {
            base(t) {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                gap: t.spacing.sm(),
                height: 36.0,
                padding_horizontal: t.spacing.sm(),
                background: t.color.control(),
                border_width: 1.0,
                border_color: t.color.border(),
                border_radius: t.radius.md(),
            }
            state hovered(t) { border_color: t.color.border_hover() }
        }
        slot search_text { base(t) { font_size: t.typography.body_size(), flex_grow: 1.0, color: t.color.text_muted() } }
        slot hint {
            base(t) {
                font_size: t.typography.caption_size(),
                line_height: 18.0,
                width: 20.0,
                text_align: TextAlign::Center,
                border_width: 1.0,
                border_color: t.color.border(),
                border_radius: t.radius.sm(),
                color: t.color.text_muted(),
            }
        }
        slot list { base(_t) { flex_grow: 1.0, flex_basis: 0.0, min_height: 0.0 } }
        slot list_body { base(t) { flex_direction: FlexDirection::Column, gap: t.spacing.lg(), padding_bottom: t.spacing.md() } }
        slot group { base(t) { flex_direction: FlexDirection::Column, gap: t.spacing.xs() } }
        slot group_name {
            base(t) {
                font_size: t.typography.body_sm_size(),
                line_height: 20.0,
                font_weight: FontWeight::Medium,
                padding_horizontal: t.spacing.sm(),
                padding_vertical: t.spacing.xs(),
                flex_grow: 1.0,
                color: t.color.text_muted(),
            }
        }
        slot fold {
            base(t) {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                padding_right: t.spacing.sm(),
                border_radius: t.radius.sm(),
            }
            state hovered(t) { background: t.color.surface_alt() }
        }
        slot row {
            // Tall enough to touch in the drawer, closer together beside a page.
            base(t) {
                min_height: 44.0,
                justify_content: JustifyContent::Center,
                padding_horizontal: t.spacing.sm(),
                border_radius: t.radius.sm(),
            }
            variant current { off(_t) {} on(_t) { background: mark() } }
            variant under {
                #[default]
                no(_t) {}
                yes(t) { margin_left: t.spacing.md() }
            }
            state hovered(t) { background: t.color.surface_alt() }
            // A state beats a variant and a compound beats a state, so these
            // keep the current row lit under the pointer.
            compound (current: on, under: no)(_t) { background: mark() }
            compound (current: on, under: yes)(_t) { background: mark() }
            breakpoint lg(_t) { min_height: 32.0 }
        }
        slot row_label {
            base(t) { font_size: t.typography.body_size(), line_height: 20.0, color: t.color.text_muted() }
            variant current { off(_t) {} on(_t) { color: on_mark(), font_weight: FontWeight::Medium } }
        }
        slot foot {
            base(t) {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::SpaceBetween,
                padding_top: t.spacing.sm(),
                padding_left: t.spacing.sm(),
                border_top_width: 1.0,
                border_top_color: t.color.border(),
            }
        }
        slot foot_link { base(t) { font_size: t.typography.body_size(), color: t.color.text_muted() } state hovered(t) { color: t.color.text() } }
        // By breakpoint, so the static page has it right at every width.
        slot header {
            base(t) {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                gap: t.spacing.xs(),
                height: 56.0,
                flex_shrink: 0.0,
                padding_horizontal: t.spacing.sm(),
                border_bottom_width: 1.0,
                border_bottom_color: t.color.border(),
            }
            breakpoint lg(_t) { display: DisplayKind::None }
        }
        slot header_brand { base(_t) { flex_grow: 1.0, flex_basis: 0.0, min_width: 0.0 } }
    }
}

/// The open page's group, over its title.
#[component]
pub(crate) fn PageGroup() -> Element {
    let group = context::page().map(|p| p.entry.group);
    ui! {
        if let Some(group) = group {
            text(style = NeighboursStyles::group()) { group }
        }
    }
}

/// Links to the pages before and after, in reading order.
#[component]
pub(crate) fn Neighbours() -> Element {
    let index = context::site().index;
    let at = context::page()
        .and_then(|p| index.entries.iter().position(|e| std::ptr::eq(e.page, p.entry.page)));
    let before = at.and_then(|i| i.checked_sub(1)).map(|i| index.entries[i]);
    let after = at.and_then(|i| index.entries.get(i + 1).copied());
    ui! {
        if before.is_some() || after.is_some() {
            view(style = NeighboursStyles::root()) {
                if let Some(entry) = before { Neighbour(entry = entry, word = "Previous") } else { view {} }
                if let Some(entry) = after { Neighbour(entry = entry, word = "Next", next = true) }
            }
        }
    }
}

#[component]
fn Neighbour(#[prop(static, required)] entry: Entry, word: String, #[prop(static)] next: bool) -> Element {
    let side = if next { NeighboursSide::After } else { NeighboursSide::Before };
    ui! {
        link(route = &entry.page.route, params = ()) {
            view(style = NeighboursStyles::link().side(side)) {
                text(style = NeighboursStyles::word()) { word }
                text(style = NeighboursStyles::title()) { entry.page.title }
            }
        }
    }
}

component_styles! {
    pub(crate) Neighbours<IdeaThemeRef> {
        slot group { base(t) { font_size: t.typography.body_size(), line_height: 20.0, color: t.color.text_muted() } }
        slot root {
            base(t) {
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::SpaceBetween,
                gap: t.spacing.lg(),
                width: Length::pct(100.0),
                margin_top: space::section(),
                padding_top: t.spacing.xl(),
                border_top_width: 1.0,
                border_top_color: t.color.border(),
            }
        }
        slot link {
            base(t) { flex_direction: FlexDirection::Column, gap: t.spacing.xs(), padding: t.spacing.sm(), border_radius: t.radius.md() }
            variant side {
                #[default]
                // idealyst-lint-disable-next-line theme-only -- cancels the padding, so the words line up with the page
                before(_t) { margin_left: -8.0 }
                // idealyst-lint-disable-next-line theme-only -- cancels the padding, so the words line up with the page
                after(_t) { margin_right: -8.0, align_items: AlignItems::FlexEnd }
            }
            state hovered(t) { background: t.color.surface_alt() }
        }
        slot word { base(t) { font_size: t.typography.body_sm_size(), color: t.color.text_muted() } }
        slot title { base(t) { font_size: t.typography.body_lg_size(), font_weight: FontWeight::Medium, color: t.color.text() } }
    }
}
