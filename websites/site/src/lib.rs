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
    inject, on_defer, set_scrollbar_theme, ui, AllCaps, Color, Element, Ref, Registry,
    ScrollViewHandle, Tokenized,
};

/// Neutral gray at about 40% opacity.
const SCROLLBAR_THUMB: &str = "#8C8C9466";

use routes::{
    ANDROID, GPU, HOME, IOS, LINUX, MACOS, PHILOSOPHY, SERVER, TERMINAL, WEB, WINDOWS,
};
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
        .screen(WEB, |()| pages::platforms::web::page())
        .screen(IOS, |()| pages::platforms::ios::page())
        .screen(ANDROID, |()| pages::platforms::android::page())
        .screen(MACOS, |()| pages::platforms::macos::page())
        .screen(WINDOWS, |()| pages::platforms::windows::page())
        .screen(LINUX, |()| pages::platforms::linux::page())
        .screen(GPU, |()| pages::platforms::gpu::page())
        .screen(TERMINAL, |()| pages::platforms::terminal::page())
        .screen(SERVER, |()| pages::platforms::server::page())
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

/// Installs the site's SDK handlers. Every boot path calls this one hook:
/// the web boot, the SSR/SSG renderer and the dev recorder. The site's
/// one SDK element is the code block.
pub fn register_scene_extensions<H: AllCaps + 'static>(registry: &mut Registry<H>) {
    codeblock::register(registry);
}
