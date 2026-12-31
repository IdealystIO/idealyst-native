//! The form of an address that keeps the page an adaptive screen is open
//! over: `/files?sort=name#settings/profile?tab=photo;top`.
//!
//! - The **page** is the path and query in front of `#`: what the screen
//!   beneath the adaptive ones shows.
//! - The fragment holds the adaptive screen's own full path, without the
//!   leading slash, then its query.
//! - `;` joins an in-page anchor to it. A `;` inside the adaptive path or
//!   query is written `%3B`, and only that is undone when reading.
//!
//! A fragment is only an adaptive screen if a navigator has a route for it
//! ([`NavSyncRegistration::in_fragment`](super::nav_url_sync::NavSyncRegistration));
//! any other fragment is an anchor name, `;` and all. So reading is two
//! steps: [`split`] the address, then ask whether [`screen_of`] its
//! fragment names a route.
//!
//! This is the only code that knows the form. Web's URL sync, inbound links
//! and the Robot go through it; navigators, screens and layouts work in a
//! screen's own path and query.

/// An address split at its `#`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address<'a> {
    /// The path and query.
    pub page: &'a str,
    /// What follows `#`, as written. `None` when there is nothing there.
    pub fragment: Option<&'a str>,
}

/// Split `address` at its first `#`.
pub fn split(address: &str) -> Address<'_> {
    match address.split_once('#') {
        Some((page, fragment)) => Address { page, fragment: (!fragment.is_empty()).then_some(fragment) },
        None => Address { page: address, fragment: None },
    }
}

/// A fragment read as an adaptive screen: its full path and query, and the
/// anchor after `;`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FragmentScreen<'a> {
    /// `/path?query`.
    pub screen: String,
    /// As written (still percent-encoded).
    pub anchor: Option<&'a str>,
}

/// `fragment` (without `#`) read as an adaptive screen's path. `None` when
/// it can't be one: empty, or written with a leading `/`.
pub fn screen_of(fragment: &str) -> Option<FragmentScreen<'_>> {
    let (screen, anchor) = match fragment.split_once(';') {
        Some((screen, anchor)) => (screen, (!anchor.is_empty()).then_some(anchor)),
        None => (fragment, None),
    };
    if screen.is_empty() || screen.starts_with(['/', '?']) {
        return None;
    }
    let screen = format!("/{}", screen.replace("%3B", ";"));
    Some(FragmentScreen { screen, anchor })
}

/// The address of `screen` (`/path?query`) over `page`, with `anchor` (as
/// written). Without a screen, the page with the anchor alone.
pub fn join(page: &str, screen: Option<&str>, anchor: Option<&str>) -> String {
    let Some(screen) = screen else {
        return match anchor {
            Some(anchor) => format!("{page}#{anchor}"),
            None => page.to_string(),
        };
    };
    let screen = screen.strip_prefix('/').unwrap_or(screen).replace(';', "%3B");
    match anchor {
        Some(anchor) => format!("{page}#{screen};{anchor}"),
        None => format!("{page}#{screen}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Split an address into page, screen and anchor, and check that
    /// joining them gives the same text back.
    fn parts(address: &str) -> (String, Option<String>, Option<String>) {
        let split = split(address);
        let read = split.fragment.and_then(screen_of);
        let (screen, anchor) = match &read {
            Some(read) => (Some(read.screen.clone()), read.anchor.map(str::to_string)),
            None => (None, None),
        };
        assert_eq!(join(split.page, screen.as_deref(), anchor.as_deref()), address, "round trip");
        (split.page.to_string(), screen, anchor)
    }

    fn some(s: &str) -> Option<String> {
        Some(s.to_string())
    }

    // T-36.
    #[test]
    fn page_and_screen_split_with_and_without_queries() {
        assert_eq!(parts("/files"), ("/files".into(), None, None));
        assert_eq!(parts("/files#settings"), ("/files".into(), some("/settings"), None));
        assert_eq!(parts("/files?sort=name#settings/profile"), ("/files?sort=name".into(), some("/settings/profile"), None));
        assert_eq!(parts("/files#settings?tab=photo"), ("/files".into(), some("/settings?tab=photo"), None));
        assert_eq!(
            parts("/files?sort=name#settings/profile?tab=photo"),
            ("/files?sort=name".into(), some("/settings/profile?tab=photo"), None)
        );
    }

    #[test]
    fn the_root_page_an_anchor_alone_and_both() {
        assert_eq!(parts("/#projects/42"), ("/".into(), some("/projects/42"), None));
        assert_eq!(parts("/about#team"), ("/about".into(), some("/team"), None));
        assert_eq!(parts("/chat#settings/profile;photo"), ("/chat".into(), some("/settings/profile"), some("photo")));
        assert_eq!(join("/about", None, Some("team")), "/about#team");
        assert_eq!(split("/about#").fragment, None);
    }

    #[test]
    fn a_semicolon_inside_a_query_is_escaped_and_no_other_escape_is_undone() {
        let address = join("/files", Some("/search?q=a;b%20c"), Some("top"));
        assert_eq!(address, "/files#search?q=a%3Bb%20c;top");
        assert_eq!(parts(&address), ("/files".into(), some("/search?q=a;b%20c"), some("top")));
    }

    #[test]
    fn a_fragment_with_a_leading_slash_is_no_screen() {
        assert_eq!(screen_of("/settings"), None);
        assert_eq!(screen_of(";photo"), None);
        assert_eq!(screen_of(""), None);
    }
}
