//! What a docs page is written with, and the site that shows it.
//!
//! A docs crate holds declarative pages and the examples they show.
//! `docs-build` reads them into [`DocsCrate`], and [`site`] draws the whole
//! site from a list of those: sidebar, contents list, search and home page. A
//! page names what it contains and no layout.
//!
//! ```ignore
//! // src/lib.rs of a docs crate
//! docs_kit::include_docs!();
//!
//! // websites/docs-site
//! docs_kit::site(vec![storage_docs::docs()], None)
//! ```

mod contents;
mod context;
#[path = "../../build/src/dedent.rs"]
mod dedent;
mod example;
mod figure;
mod home;
mod index;
mod logo;
mod page;
mod prose;
mod reference;
mod search;
mod sidebar;
mod site;
pub mod theme;

pub use example::{Code, Example, ExampleFailed, ExampleLoading, LazyExampleStyle};
pub use figure::{figure_caption, figure_playing, Figure};
pub use idealyst::Route;
pub use index::broken_links;
pub use page::{DocPage, Note, Section};
pub use prose::Prose;
pub use reference::{Api, Install, Platforms};
pub use site::{register, site};

use idealyst::Element;

/// One docs crate, as its `docs()` returns it.
#[derive(Clone, Copy)]
pub struct DocsCrate {
    pub title: &'static str,
    /// The sidebar heading it is under.
    pub group: &'static str,
    pub kind: Kind,
    /// In reading order.
    pub pages: &'static [Page],
}

/// What a docs crate documents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The framework itself.
    Core,
    Sdk,
}

/// One page, as `docs-build` read it. The site is drawn from these fields; the
/// page itself is only built when it is opened.
pub struct Page {
    pub route: Route<()>,
    pub title: &'static str,
    pub summary: &'static str,
    /// `(section id, title)`, in order.
    pub headings: &'static [(&'static str, &'static str)],
    /// Every word on the page, for search.
    pub search: &'static str,
    /// `(file, text)` of each example the page shows. The file has no `.rs`.
    pub sources: &'static [(&'static str, &'static str)],
    /// The page's links to other pages.
    pub links: &'static [&'static str],
    pub api: &'static [ApiItem],
    /// The platforms the page's `Platforms` gives a mechanism for. `None`
    /// means the page has no `Platforms`, and its examples run everywhere.
    pub platforms: Option<&'static [&'static str]>,
    pub sdk: Option<Sdk>,
    pub body: fn() -> Element,
}

/// The crate a page documents, as a reader adds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sdk {
    pub name: &'static str,
    pub version: &'static str,
}

/// A public item of the documented crate, read from its source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ApiItem {
    pub name: &'static str,
    pub signature: &'static str,
    /// Markdown.
    pub doc: &'static str,
    /// `(signature, doc)` of its methods, fields, variants or props.
    pub members: &'static [(&'static str, &'static str)],
}

/// The running example on the home page.
#[derive(Clone, Copy)]
pub struct Hero {
    /// The example's file, without `.rs`.
    pub file: &'static str,
    pub source: &'static str,
    pub body: fn() -> Element,
}

/// Brings in what `docs-build` wrote for this crate: `pub fn docs() ->
/// DocsCrate`. Goes in the docs crate's `lib.rs`.
#[macro_export]
macro_rules! include_docs {
    () => {
        include!(concat!(env!("OUT_DIR"), "/docs.rs"));
    };
}

/// Names a lazy example so that a page can place it. A page is data and can't
/// hold the `loading` and `error` closures a lazy component takes where it is
/// placed, so this defines a component of the same name that passes the kit's.
///
/// ```ignore
/// // src/examples/mod.rs
/// pub mod revenue_chart;
/// docs_kit::lazy_example!(revenue_chart::RevenueChart);
/// ```
#[macro_export]
macro_rules! lazy_example {
    ($module:ident :: $name:ident) => {
        #[::idealyst::component]
        pub fn $name() -> ::idealyst::Element {
            use $module::$name as Lazy;
            // `ui!` takes a name for a tag, not a path.
            use $crate::{ExampleFailed, ExampleLoading};
            ::idealyst::ui! {
                Lazy(
                    // An application, since the wrapper clones its style for a retry.
                    style = $crate::LazyExampleStyle().into_style_application(),
                    loading = || ::idealyst::ui! { ExampleLoading() },
                    error = |e: &::idealyst::primitives::lazy::LazyError| {
                        let retry = e.retry();
                        ::idealyst::ui! { ExampleFailed(retry = retry) }
                    },
                )
            }
        }
    };
}
