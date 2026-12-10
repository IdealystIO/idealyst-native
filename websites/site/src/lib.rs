//! The new idealyst.io: what the framework is, how one app runs on each
//! platform, and where to start.
//!
//! Built from the framework's own primitives only (`view`, `text`,
//! `button`, `link`, `scroll_view`, the swap navigator). The site
//! deliberately uses no component kit, so it shows idealyst without
//! implying that an app needs one.
//!
//! Every screen declares its page metadata with `set_page_metadata`: SSG
//! writes it into each page's `<head>`, and the browser keeps the title
//! current as you move between pages.
//!
//! The design these pages follow is the design canvas linked from
//! `docs/proposals/website-redesign.md`.

mod pages;
mod routes;
mod shell;
mod styles;

use idealyst::builders::{navigator_outlet, swap_navigator};
use idealyst::prims::{MountPolicy, SwapNav};
use idealyst::{inject, on_defer, ui, Element, Ref, ScrollViewHandle};

use routes::{HOME, PHILOSOPHY, PLATFORMS};
use shell::{Footer, TopBar};

/// The whole site: one swap navigator, a top bar, the page, the footer.
pub fn app() -> Element {
    swap_navigator(&HOME)
        .screen(HOME, |()| pages::home::page())
        .screen(PHILOSOPHY, |()| pages::philosophy::page())
        .screen(PLATFORMS, |()| pages::platforms::page())
        // A page is rebuilt each time it is opened: its interactive state
        // (the counter, the platform picker) starts fresh, as it would on
        // a page load.
        .mount_policy(MountPolicy::LazyDisposing)
        .layout(|| {
            let nav = inject::<SwapNav>().expect("SwapNav is provided to the layout");
            let active_route = nav.active_route.read_only();
            // A newly opened page starts at its top, as a page load would;
            // the scroll view is shared by every page. Workaround for
            // LumiTask #2852 (navigators don't reset or restore an
            // enclosing scroll view); remove it when that lands.
            let scroller: Ref<ScrollViewHandle> = Ref::new();
            on_defer(active_route, move |_, _| {
                if let Some(handle) = scroller.get() {
                    handle.scroll_to_top();
                }
            });
            ui! {
                view(style = styles::Root()) {
                    TopBar(active_route = active_route)
                    scroll_view(style = styles::Scroll(), bind = scroller) {
                        view(style = styles::Page()) {
                            // The outlet fills its parent by default; here it
                            // sits in a scrolling column, so it takes its
                            // content's height instead.
                            { navigator_outlet().style(styles::Outlet()).build() }
                            Footer()
                        }
                    }
                }
            }
        })
        .build()
}

/// SDK-handler registration seam the CLI-generated wrappers call after the
/// built-ins. The site uses primitives only, so it registers nothing.
pub fn register_scene_extensions<H: idealyst::scene::Host>(
    _registry: &mut idealyst::scene::Registry<H>,
) {
}

/// The runtime-server sidecar's twin of [`register_scene_extensions`].
#[cfg(feature = "sidecar")]
pub fn register_scene_extensions_recorder(_registry: &mut dev_server::newcore::SceneRegistry) {}

/// The SSR and SSG wrapper's registration seam (`idealyst build --ssr` /
/// `--ssg`). Generic over the host, like [`register_scene_extensions`],
/// so the site needs no direct `backend-ssr` dependency.
#[cfg(feature = "ssr")]
pub fn register_ssr_scene_handlers<H: idealyst::scene::Host>(
    registry: &mut idealyst::scene::Registry<H>,
) {
    register_scene_extensions(registry);
}
