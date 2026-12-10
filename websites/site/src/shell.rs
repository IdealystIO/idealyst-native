//! The frame around every page: the top bar and the footer.

use idealyst::primitives::overlay::{anchored_overlay, AnchorTarget, BackdropMode, ElementAlign};
use idealyst::{
    component, derived, icon, memo, on_defer, signal, ui, Color, Easing, Element, IntoElement,
    ReadSignal, Ref, Route, ViewHandle,
};

use crate::brand::LOGO;

use crate::routes::{
    DOCS_URL, GITHUB_URL, HOME, ISSUES_URL, PHILOSOPHY, PLATFORM_PAGES, RELEASES_URL,
};
use crate::styles::{
    Brand, BrandLogo, BrandRow, ACCENT, Footer as FooterStyle, FooterCol, FooterHead, FooterText,
    MenuItem, MenuItemActive, MenuPanel, NavButton, NavButtonActive, NavRow, NavText,
    NavTextActive, TopBar as TopBarStyle,
};

/// The dark bar on every page. `active_route` marks the current page.
#[component]
pub fn TopBar(#[prop(required)] active_route: ReadSignal<&'static str>) -> Element {
    ui! {
        view(style = TopBarStyle()) {
            link(route = &HOME, params = ()) {
                view(style = BrandRow()) {
                    icon(LOGO)
                        .color(|| Color(ACCENT.into()))
                        .draw_in(1400, Easing::EaseInOut)
                        .with_style(BrandLogo())
                    text(style = Brand()) { "idealyst" }
                }
            }
            view(style = NavRow()) {
                NavLink(label = "Philosophy", route = &PHILOSOPHY, active_route = active_route)
                PlatformsMenu(active_route = active_route)
                link(external = DOCS_URL) {
                    text(style = NavText()) { "Docs ↗" }
                }
                link(external = GITHUB_URL) {
                    text(style = NavText()) { "GitHub ↗" }
                }
            }
        }
    }
}

/// "Platforms" in the top bar: opens a menu of every platform's page.
/// Bold while one of them is shown. Closes on a
/// pick (the route changes), a click outside, or Escape.
#[component]
fn PlatformsMenu(#[prop(required)] active_route: ReadSignal<&'static str>) -> Element {
    let open = signal(false);
    let trigger: Ref<ViewHandle> = Ref::new();
    on_defer(active_route, move |_, _| open.set(false));
    let style = NavButton().active(derived(move || {
        let route = active_route.get();
        if PLATFORM_PAGES.iter().any(|(r, _)| r.name() == route) {
            NavButtonActive::On
        } else {
            NavButtonActive::Off
        }
    }));
    ui! {
        view(bind = trigger) {
            button(
                label = "Platforms ▾",
                on_click = move || open.update(|o| !o),
                style = style,
            )
        }
        if open.get() {
            { platforms_panel(trigger, active_route, move || open.set(false)) }
        }
    }
}

/// The open menu, anchored under the trigger.
fn platforms_panel(
    trigger: Ref<ViewHandle>,
    active_route: ReadSignal<&'static str>,
    close: impl Fn() + 'static,
) -> Element {
    let panel = ui! {
        view(style = MenuPanel()) {
            for (route, name) in PLATFORM_PAGES.iter() {
                MenuLink(label = *name, route = *route, active_route = active_route)
            }
        }
    };
    anchored_overlay(AnchorTarget::from(trigger), vec![panel])
        .align(ElementAlign::Start)
        .offset(10.0)
        .backdrop(BackdropMode::Dismiss)
        .on_dismiss(close)
        .trap_focus(false)
        .into_element()
}

/// One row of the platforms menu, shaded while its page is shown.
#[component]
fn MenuLink(
    #[prop(static)] label: &'static str,
    #[prop(required)] route: &'static Route<()>,
    #[prop(required)] active_route: ReadSignal<&'static str>,
) -> Element {
    let route_name = route.name();
    let on = memo(move || active_route.get() == route_name);
    let row = MenuItem().active(derived(move || if on.get() { MenuItemActive::On } else { MenuItemActive::Off }));
    let label_style = NavText().active(derived(move || {
        if on.get() {
            NavTextActive::On
        } else {
            NavTextActive::Off
        }
    }));
    ui! {
        link(route = route, params = ()) {
            view(style = row) {
                text(style = label_style) { label }
            }
        }
    }
}

/// One in-site link in the top bar, bold while its page is shown.
#[component]
fn NavLink(
    #[prop(static)] label: &'static str,
    #[prop(required)] route: &'static Route<()>,
    #[prop(required)] active_route: ReadSignal<&'static str>,
) -> Element {
    let route_name = route.name();
    let style = NavText().active(derived(move || {
        if active_route.get() == route_name {
            NavTextActive::On
        } else {
            NavTextActive::Off
        }
    }));
    ui! {
        link(route = route, params = ()) {
            text(style = style) { label }
        }
    }
}

/// The footer: what the project is, and where its parts live.
#[component]
pub fn Footer() -> Element {
    ui! {
        view(style = FooterStyle()) {
            view(style = FooterCol()) {
                text(style = FooterHead()) { "idealyst" }
                text(style = FooterText()) { "One app, every platform." }
                text(style = FooterText()) { "Open source under MIT or Apache-2.0." }
            }
            view(style = FooterCol()) {
                text(style = FooterHead()) { "Project" }
                link(external = GITHUB_URL) { text(style = FooterText()) { "Source" } }
                link(external = RELEASES_URL) { text(style = FooterText()) { "Changelog" } }
                link(external = ISSUES_URL) { text(style = FooterText()) { "Issues" } }
            }
        }
    }
}
