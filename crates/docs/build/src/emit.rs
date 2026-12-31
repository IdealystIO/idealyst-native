//! The Rust a docs crate includes: `pub fn docs() -> docs_kit::DocsCrate`.

use std::fmt::Write;

use crate::api::ApiEntry;
use crate::manifest::Kind;
use crate::{Docs, Page};

pub(crate) fn docs_rs(docs: &Docs) -> String {
    let m = &docs.manifest;
    let mut out = String::from("/// This crate's pages, read from its source by `docs-build`.\npub fn docs() -> ::docs_kit::DocsCrate {\n");
    let sdk = match &docs.sdk {
        Some(s) => format!("::core::option::Option::Some(::docs_kit::Sdk {{ name: {:?}, version: {:?} }})", s.name, s.version),
        None => "::core::option::Option::None".into(),
    };
    let kind = match m.kind {
        Kind::Core => "Core",
        Kind::Sdk => "Sdk",
    };
    out.push_str("    static PAGES: &[::docs_kit::Page] = &[\n");
    for page in &docs.pages {
        out.push_str(&page_rs(page, &sdk));
    }
    let _ = write!(
        out,
        "    ];\n    ::docs_kit::DocsCrate {{ title: {:?}, group: {:?}, kind: ::docs_kit::Kind::{kind}, pages: PAGES }}\n}}\n",
        m.title, m.group
    );
    out
}

fn page_rs(page: &Page, sdk: &str) -> String {
    let (module, component) = page.entry.component.rsplit_once("::").unwrap_or(("", &page.entry.component));
    let list = |items: Vec<String>| format!("&[{}]", items.join(", "));
    let headings = list(page.headings.iter().map(|(id, title)| format!("({id:?}, {title:?})")).collect());
    let sources = list(page.sources.iter().map(|(file, path)| format!("({file:?}, include_str!({path:?}))")).collect());
    let links = list(page.links.iter().map(|l| format!("{:?}", l.href)).collect());
    let api = list(page.api.iter().map(api_rs).collect());
    let platforms = match &page.platforms {
        Some(p) => format!("::core::option::Option::Some({})", list(p.iter().map(|p| format!("{p:?}")).collect())),
        None => "::core::option::Option::None".into(),
    };
    // The route's name is its path: unique on the site without another table.
    format!(
        "        ::docs_kit::Page {{
            route: ::docs_kit::Route::<()>::new({route:?}, {route:?}),
            title: {title:?},
            summary: {summary:?},
            headings: {headings},
            search: {search:?},
            sources: {sources},
            links: {links},
            api: {api},
            platforms: {platforms},
            sdk: {sdk},
            body: || {{
                use crate::{module}::{component};
                ::idealyst::ui! {{ {component}() }}
            }},
        }},
",
        route = page.route,
        title = page.title,
        summary = page.summary,
        search = page.search,
    )
}

fn api_rs(item: &ApiEntry) -> String {
    let members: Vec<String> = item.members.iter().map(|m| format!("({:?}, {:?})", m.signature, m.doc)).collect();
    format!(
        "::docs_kit::ApiItem {{ name: {:?}, signature: {:?}, doc: {:?}, members: &[{}] }}",
        item.name,
        item.signature,
        item.doc,
        members.join(", ")
    )
}
