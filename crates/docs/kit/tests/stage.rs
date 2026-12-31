//! T-10 and T-12: one docs crate alone, and an example where the SDK it uses
//! has no mechanism.

use docs_kit::{DocPage, DocsCrate, Example, Kind, Page, Route};
use idealyst::runtime_vocabulary::backend::runtime_shared::host::install_current_platform;
use idealyst::{component, ui, Element, Platform};

#[component]
fn Ping() -> Element {
    ui! { text { "the example is running" } }
}

#[component(declarative)]
fn PingPage() -> Element {
    ui! { DocPage(title = "Ping", summary = "Sends one.") { Example(file = "ping") { Ping() } } }
}

static PAGES: [Page; 1] = [Page {
    route: Route::<()>::new("/sdk/ping", "/sdk/ping"),
    title: "Ping",
    summary: "Sends one.",
    headings: &[],
    search: "",
    sources: &[("ping", "fn ping() {}")],
    links: &[],
    api: &[],
    platforms: Some(&["web", "ios"]),
    sdk: None,
    body: || ui! { PingPage() },
}];

fn docs() -> DocsCrate {
    DocsCrate { title: "Ping", group: "Network", kind: Kind::Sdk, pages: &PAGES }
}

fn drawn_on(platform: Platform) -> String {
    let build = || {
        // Here, because the renderer says it is the web before it builds.
        install_current_platform(platform);
        docs_kit::site(vec![docs()], None)
    };
    backend_ssr::newcore::render_path_with("/sdk/ping", docs_kit::register, build).html
}

#[test]
fn an_example_runs_only_where_its_sdk_does() {
    let web = drawn_on(Platform::Web);
    assert!(web.contains("the example is running"));
    assert!(!web.contains("doesn't run on"));

    let windows = drawn_on(Platform::Custom("windows"));
    assert!(!windows.contains("the example is running"));
    assert!(windows.contains("run on Windows"), "{windows}");
    assert!(windows.contains("It runs on web and iOS."));
    // The source is still there to read.
    assert!(windows.contains("ping"));
}

/// `idealyst dev` in a docs crate starts at `/`, where the whole site has its
/// home page.
#[test]
fn a_docs_crate_alone_opens_its_first_page() {
    let build = || docs_kit::site(vec![docs()], None);
    let page = backend_ssr::newcore::render_path_with("/", docs_kit::register, build);
    assert!(page.html.contains("the example is running"));
    assert!(!page.html.contains("Find an SDK"));
}
