//! The new idealyst.io: what the framework is, how one app runs on each
//! platform, and where to start.
//!
//! Built from the framework's own primitives (`view`, `text`, `button`,
//! `link`, `scroll_view`, `icon`, the swap navigator), plus the
//! `codeblock` SDK for highlighted code. The site deliberately uses no
//! component kit, so it shows idealyst without implying that an app
//! needs one.
//!
//! Every screen declares its page metadata with `set_page_metadata`: SSG
//! writes it into each page's `<head>`, and the browser keeps the title
//! current as you move between pages.
//!
//! The design these pages follow is the design canvas linked from
//! `docs/proposals/website-redesign.md`.

mod brand;
mod code;
mod pages;
mod routes;
mod shell;
mod styles;

use idealyst::builders::{navigator_outlet, swap_navigator};
use idealyst::prims::{MountPolicy, SwapNav};
use idealyst::{
    inject, on_defer, set_scrollbar_theme, ui, Color, Element, Ref, ScrollViewHandle, Tokenized,
};

/// Neutral gray at about 40% opacity.
const SCROLLBAR_THUMB: &str = "#8C8C9466";

use routes::{HOME, PHILOSOPHY, PLATFORMS};
use shell::{Footer, TopBar};

/// The whole site: one swap navigator, a top bar, the page, the footer.
pub fn app() -> Element {
    // A see-through track and a half-clear gray thumb, so the one
    // scrollbar style sits well on the light page and the dark code
    // panels alike.
    set_scrollbar_theme(
        Tokenized::Literal(Color(SCROLLBAR_THUMB.into())),
        Tokenized::Literal(Color("transparent".into())),
    );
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
/// built-ins: the site's one third-party primitive is the code block.
pub use codeblock::register as register_scene_extensions;

/// The SSR and SSG wrapper's registration seam (`idealyst build --ssr` /
/// `--ssg`), the same registration.
#[cfg(feature = "ssr")]
pub use codeblock::register as register_ssr_scene_handlers;

/// The runtime-server sidecar's twin of [`register_scene_extensions`].
#[cfg(feature = "sidecar")]
pub fn register_scene_extensions_recorder(registry: &mut dev_server::newcore::SceneRegistry) {
    codeblock::register(registry);
}
