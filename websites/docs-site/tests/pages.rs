//! The whole site, drawn to HTML as the static export draws it.

use std::collections::HashMap;

use backend_ssr::newcore::render_all;
use docs_kit::{broken_links, Page};

fn pages() -> Vec<&'static Page> {
    docs_site::crates().into_iter().flat_map(|c| c.pages).collect()
}

/// Every page's text, by address.
fn exported() -> HashMap<String, String> {
    let site = render_all(docs_site::register_scene_extensions, docs_site::app);
    site.pages.into_iter().map(|(path, page)| (path, text_of(&page.html))).collect()
}

/// The words of `html`, without tags, entities or the way they are spaced.
fn text_of(html: &str) -> String {
    let mut text = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => text.push(c),
            _ => {}
        }
    }
    let entities = [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&#39;", "'"), ("&#x27;", "'"), ("&amp;", "&")];
    squeeze(&entities.iter().fold(text, |t, (entity, c)| t.replace(entity, c)))
}

fn squeeze(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// T-4: a search engine, and a reader whose app hasn't started, get all of it.
#[test]
fn the_static_page_has_every_heading_word_and_source() {
    let exported = exported();
    for page in pages() {
        let path = page.route.path();
        let text = exported.get(path).unwrap_or_else(|| panic!("{path} is not in the export"));
        let has = |what: &str, part: &str| assert!(text.contains(&squeeze(part)), "{path} has no {what}: {part}");
        has("title", page.title);
        has("summary", page.summary);
        for (_, title) in page.headings {
            has("heading", title);
        }
        for (file, source) in page.sources {
            has(file, source);
        }
        for item in page.api {
            has(item.name, item.signature);
            for (member, _) in item.members {
                has(item.name, member);
            }
        }
    }
}

#[test]
fn every_link_between_pages_lands() {
    assert_eq!(broken_links(docs_site::crates()), [""; 0]);
}

#[test]
fn an_unknown_address_says_so() {
    let page = backend_ssr::newcore::render_path_with("/sdk/gone", docs_site::register_scene_extensions, docs_site::app);
    assert!(text_of(&page.html).contains("Pagenotfound"));
    let home = backend_ssr::newcore::render_path_with("/", docs_site::register_scene_extensions, docs_site::app);
    assert!(!text_of(&home.html).contains("Pagenotfound"));
}
