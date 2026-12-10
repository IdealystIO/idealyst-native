//! REGRESSION: page metadata declared by a screen reaches the rendered
//! page. After the runtime rewrite nothing forwarded
//! `set_page_metadata` to the backend, so every server-rendered and
//! statically generated page shipped with no `<title>` or description
//! of its own.

use runtime_shared::primitives::navigator::Route;
use runtime_shared::{set_page_metadata, PageMetadata};
use runtime_vocabulary::builders::{swap_navigator, text, view};

static HOME: Route<()> = Route::new("home", "/");
static ABOUT: Route<()> = Route::new("about", "/about");

fn app() -> runtime_scene::Element {
    swap_navigator(&HOME)
        .screen(HOME.clone(), |()| {
            set_page_metadata(PageMetadata {
                title: Some("Home".into()),
                description: Some("The home page".into()),
                ..Default::default()
            });
            view().children(vec![text().content("home").build()]).build()
        })
        .screen(ABOUT.clone(), |()| {
            set_page_metadata(PageMetadata { title: Some("About".into()), ..Default::default() });
            view().children(vec![text().content("about").build()]).build()
        })
        .build()
}

#[test]
fn regression_screen_metadata_reaches_the_rendered_page() {
    let page = backend_ssr::newcore::render_path("/", app);
    assert_eq!(page.metadata.title.as_deref(), Some("Home"));
    assert_eq!(page.metadata.description.as_deref(), Some("The home page"));
}

#[test]
fn each_path_renders_its_own_metadata_on_one_thread() {
    // SSG export renders every route on one thread, one after another:
    // a page must not inherit the previous page's description.
    let home = backend_ssr::newcore::render_path("/", app);
    let about = backend_ssr::newcore::render_path("/about", app);
    assert_eq!(home.metadata.title.as_deref(), Some("Home"));
    assert_eq!(about.metadata.title.as_deref(), Some("About"));
    assert_eq!(about.metadata.description, None);
}
