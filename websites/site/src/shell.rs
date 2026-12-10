//! The frame around every page: the top bar and the footer.

use idealyst::{component, derived, icon, ui, Color, Easing, Element, ReadSignal, Route};

use crate::brand::LOGO;

use crate::routes::{
    DOCS_URL, GITHUB_URL, HOME, ISSUES_URL, PHILOSOPHY, PLATFORMS, RELEASES_URL,
};
use crate::styles::{
    Brand, BrandLogo, BrandRow, ACCENT, Footer as FooterStyle, FooterCol, FooterHead, FooterText,
    NavRow, NavText, NavTextActive, TopBar as TopBarStyle,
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
                NavLink(label = "Platforms", route = &PLATFORMS, active_route = active_route)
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
            view(style = FooterCol()) {
                text(style = FooterHead()) { "Built with idealyst" }
                text(style = FooterText()) { "This site, from the framework's primitives." }
                link(external = "https://ui.idealyst.io") {
                    text(style = FooterText()) { "idea-ui, a design system built with idealyst ↗" }
                }
            }
        }
    }
}
