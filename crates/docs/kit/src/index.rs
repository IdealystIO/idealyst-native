//! Every page of a site, in reading order.

use crate::{DocsCrate, Kind, Page};

/// One page and where it belongs.
#[derive(Clone, Copy)]
pub(crate) struct Entry {
    pub page: &'static Page,
    pub group: &'static str,
    /// The docs crate's title.
    pub title: &'static str,
    pub kind: Kind,
    /// The first page of its crate.
    pub first: bool,
}

/// A sidebar heading and what is under it.
pub(crate) struct Group {
    pub name: &'static str,
    pub crates: Vec<DocsCrate>,
}

pub(crate) struct Index {
    pub groups: Vec<Group>,
    /// In the order the sidebar shows them, which is reading order.
    pub entries: Vec<Entry>,
}

impl Index {
    /// Core first, then groups in the order they first appear, each with its
    /// crates in the order the site lists them.
    pub fn new(crates: Vec<DocsCrate>) -> Self {
        let (core, sdks): (Vec<_>, Vec<_>) = crates.into_iter().partition(|c| c.kind == Kind::Core);
        let mut groups: Vec<Group> = Vec::new();
        for c in core.into_iter().chain(sdks) {
            match groups.iter_mut().find(|g| g.name == c.group) {
                Some(group) => group.crates.push(c),
                None => groups.push(Group { name: c.group, crates: vec![c] }),
            }
        }
        let entries = groups
            .iter()
            .flat_map(|g| &g.crates)
            .flat_map(|c| {
                c.pages.iter().enumerate().map(|(i, page)| Entry {
                    page,
                    group: c.group,
                    title: c.title,
                    kind: c.kind,
                    first: i == 0,
                })
            })
            .collect();
        Self { groups, entries }
    }

    /// The page a link in a page's prose goes to: `/sdk/storage`, with or
    /// without a `#section`.
    pub fn has_page(&self, href: &str) -> bool {
        let path = href.split('#').next().unwrap_or("");
        self.entries.iter().any(|e| e.page.route.path() == path)
    }

    fn has_target(&self, from: &Page, href: &str) -> bool {
        let (path, anchor) = href.split_once('#').map_or((href, None), |(p, a)| (p, Some(a)));
        let path = if path.is_empty() { from.route.path() } else { path };
        let page = self.entries.iter().map(|e| e.page).find(|p| p.route.path() == path);
        page.is_some_and(|p| anchor.is_none_or(|a| p.headings.iter().any(|(id, _)| *id == a)))
    }
}

/// Every link in `crates`' pages that goes nowhere, as `page: link`. A docs
/// crate's own build checks links between its pages; only the site has every
/// crate, so its tests call this for the rest.
pub fn broken_links(crates: Vec<DocsCrate>) -> Vec<String> {
    let index = Index::new(crates);
    let pages = index.entries.iter().map(|e| e.page);
    pages
        .flat_map(|page| page.links.iter().map(move |link| (page, *link)))
        .filter(|(page, link)| !index.has_target(page, link))
        .map(|(page, link)| format!("{}: {link}", page.route.path()))
        .collect()
}
