//! Request headers sent with every load the framework makes for one origin.
//!
//! An app whose API sits behind sign-in sets its token once:
//!
//! ```
//! origin_headers::set("https://api.example.com", "Authorization", "Bearer abc");
//! assert_eq!(
//!     origin_headers::for_url("https://api.example.com/files/7.png"),
//!     vec![("Authorization".to_string(), "Bearer abc".to_string())],
//! );
//! // Never to another origin.
//! assert!(origin_headers::for_url("https://cdn.example.com/x.png").is_empty());
//! # origin_headers::clear("https://api.example.com");
//! ```
//!
//! and every load the framework makes itself for that origin carries it:
//! an `image` with an `http(s)` source on every native host, a `webview`'s
//! URL, a `net` request (where the request's own header of the same name
//! wins). A browser page's `<img>` and `<iframe>` can't carry headers; on
//! web the same-origin cookie covers them.
//!
//! An origin is `scheme://host[:port]`, compared normalized: scheme and host
//! lowercased, a scheme's default port dropped, user info ignored. A header
//! goes to that exact origin only: not a subdomain, not the other scheme.
//!
//! A URL's origin is read as the WHATWG URL Standard reads it, which is how
//! the hosts' HTTP clients and webviews pick the server they connect to. In
//! `http`, `https`, `ws`, `wss`, `ftp` and `file`, a `\` ends the authority
//! just as `/` does: `https://evil.com\@api.example.com/` loads from
//! `evil.com`, so it gets `evil.com`'s headers, not `api.example.com`'s. A URL
//! that parsers read differently gets no headers at all: an authority
//! holding a space, a control character, or a `\` in any other scheme, and
//! the forms WHATWG repairs, such as `https:/host` or `https:///host`.
//!
//! A change applies to loads that start after it. What is already showing
//! is not fetched again.
//!
//! The store is process-wide and thread-safe: several hosts fetch images on
//! worker threads.

#![deny(missing_docs)]

use std::sync::RwLock;

/// `(origin, [(name, value)])`, origins normalized. A `Vec`: an app has a
/// handful of origins at most.
static STORE: RwLock<Vec<(String, Vec<(String, String)>)>> = RwLock::new(Vec::new());

/// Send `name: value` with every framework load for `origin`, replacing a
/// header of the same name (compared case-insensitively, as HTTP does).
///
/// # Panics
/// When `origin` is not `scheme://host[:port]` (a path, query or fragment
/// after it, or no host): a header meant for one URL must not quietly go to
/// the whole origin, or nowhere.
pub fn set(origin: &str, name: &str, value: &str) {
    let origin = parse_origin_arg(origin);
    let mut store = STORE.write().unwrap_or_else(|e| e.into_inner());
    let entry = match store.iter().position(|(o, _)| *o == origin) {
        Some(i) => &mut store[i].1,
        None => {
            store.push((origin, Vec::new()));
            &mut store.last_mut().expect("just pushed").1
        }
    };
    match entry.iter_mut().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
        Some(slot) => *slot = (name.to_string(), value.to_string()),
        None => entry.push((name.to_string(), value.to_string())),
    }
}

/// Stop sending `name` to `origin`. A no-op when it isn't set.
///
/// # Panics
/// As [`set`], for an `origin` that isn't one.
pub fn remove(origin: &str, name: &str) {
    let origin = parse_origin_arg(origin);
    let mut store = STORE.write().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = store.iter().position(|(o, _)| *o == origin) {
        store[i].1.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
        if store[i].1.is_empty() {
            store.remove(i);
        }
    }
}

/// Stop sending any header to `origin` (sign-out).
///
/// # Panics
/// As [`set`], for an `origin` that isn't one.
pub fn clear(origin: &str) {
    let origin = parse_origin_arg(origin);
    STORE.write().unwrap_or_else(|e| e.into_inner()).retain(|(o, _)| *o != origin);
}

/// The headers to send with a request for `url`: those set for its origin,
/// in the order they were first set. Empty for a URL with no origin
/// (`data:`, a relative path) and for an origin with none set.
pub fn for_url(url: &str) -> Vec<(String, String)> {
    let Some(origin) = origin_of(url) else { return Vec::new() };
    let store = STORE.read().unwrap_or_else(|e| e.into_inner());
    store.iter().find(|(o, _)| *o == origin).map(|(_, h)| h.clone()).unwrap_or_default()
}

/// Whether any origin has headers set: a loader with nothing to add can
/// skip building a request object.
pub fn any() -> bool {
    !STORE.read().unwrap_or_else(|e| e.into_inner()).is_empty()
}

fn parse_origin_arg(origin: &str) -> String {
    match origin_of(origin) {
        Some(o) if is_bare_origin(origin.trim()) => o,
        _ => panic!("origin_headers: {origin:?} is not an origin (scheme://host[:port])"),
    }
}

/// `true` when nothing follows the authority but an optional `/`.
fn is_bare_origin(s: &str) -> bool {
    matches!(split_authority(s), Some((_, _, after)) if after.is_empty() || after == "/")
}

/// The schemes WHATWG calls special: in them a `\` ends the authority as `/`
/// does. Missing one here would let `scheme://evil\@trusted/` name `trusted`
/// while the host's client connects to `evil`.
const SPECIAL_SCHEMES: [&str; 6] = ["ftp", "file", "http", "https", "ws", "wss"];

/// `url` as `(scheme, authority, after)`: the scheme lowercased, the
/// authority up to the first `/`, `?` or `#` (or `\` in a special scheme),
/// and whatever follows it. `None` without a valid `scheme://`, and for an
/// authority the hosts' parsers read differently, where a guess either way
/// could hand one server's headers to another: one that still holds a `\`
/// (a non-special scheme; WHATWG keeps it in the user info or host, RFC 3986
/// parsers reject it), a space or a control character (WHATWG drops tabs
/// and newlines, so `https://a.test\n.evil.test/` loads from `a.test.evil.test`).
fn split_authority(url: &str) -> Option<(String, &str, &str)> {
    let (scheme, rest) = url.trim().split_once("://")?;
    if scheme.is_empty()
        || !scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        || !scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return None;
    }
    let scheme = scheme.to_ascii_lowercase();
    let end = if SPECIAL_SCHEMES.contains(&scheme.as_str()) {
        rest.find(['/', '\\', '?', '#'])
    } else {
        rest.find(['/', '?', '#'])
    };
    let (authority, after) = rest.split_at(end.unwrap_or(rest.len()));
    if authority.contains(|c: char| c == '\\' || c == ' ' || c.is_ascii_control()) {
        return None;
    }
    Some((scheme, authority, after))
}

/// The normalized origin of an absolute URL with an authority, or `None`.
pub fn origin_of(url: &str) -> Option<String> {
    let (scheme, authority, _) = split_authority(url)?;
    // User info never names the origin.
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    // An IPv6 literal carries colons of its own: the port follows `]`.
    let (host, port) = if host_port.starts_with('[') {
        let end = host_port.find(']')?;
        let port = host_port[end + 1..].strip_prefix(':');
        (&host_port[..=end], port)
    } else {
        match host_port.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (host_port, None),
        }
    };
    if host.is_empty() {
        return None;
    }
    let port = port.filter(|p| !p.is_empty());
    if port.is_some_and(|p| !p.chars().all(|c| c.is_ascii_digit())) {
        return None;
    }
    let default = match scheme.as_str() {
        "http" | "ws" => Some("80"),
        "https" | "wss" => Some("443"),
        _ => None,
    };
    let mut out = format!("{scheme}://{}", host.to_ascii_lowercase());
    if let Some(p) = port.filter(|p| Some(*p) != default) {
        out.push(':');
        out.push_str(p);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    // The store is process-wide and tests run in parallel: each test uses
    // origins of its own.

    #[test]
    fn origin_normalizes() {
        assert_eq!(origin_of("HTTPS://Api.Example.com:443/a?b#c").as_deref(), Some("https://api.example.com"));
        assert_eq!(origin_of("http://h:8080").as_deref(), Some("http://h:8080"));
        assert_eq!(origin_of("http://u:p@h/x").as_deref(), Some("http://h"));
        assert_eq!(origin_of("http://[::1]:4010/x").as_deref(), Some("http://[::1]:4010"));
        assert_eq!(origin_of("myapp://open/x").as_deref(), Some("myapp://open"));
        assert_eq!(origin_of("data:image/png;base64,AA"), None);
        assert_eq!(origin_of("/relative.png"), None);
        assert_eq!(origin_of("http:///nohost"), None);
    }

    #[test]
    fn exact_origin_only() {
        set("https://one.test", "Authorization", "Bearer t");
        let h = vec![("Authorization".to_string(), "Bearer t".to_string())];
        assert_eq!(for_url("https://one.test/img/1.png"), h);
        assert_eq!(for_url("https://ONE.test:443/x"), h, "normalized");
        assert!(for_url("http://one.test/x").is_empty(), "not the other scheme");
        assert!(for_url("https://sub.one.test/x").is_empty(), "not a subdomain");
        assert!(for_url("https://one.test:8443/x").is_empty(), "not another port");
        assert!(for_url("https://one.test.evil/x").is_empty());
        clear("https://one.test");
        assert!(for_url("https://one.test/x").is_empty());
    }

    #[test]
    fn set_replaces_case_insensitively_and_remove_drops() {
        set("http://two.test:4010/", "authorization", "Bearer old");
        set("http://two.test:4010", "X-Client", "ade");
        set("http://two.test:4010", "Authorization", "Bearer new");
        assert_eq!(
            for_url("http://two.test:4010/f"),
            vec![
                ("Authorization".to_string(), "Bearer new".to_string()),
                ("X-Client".to_string(), "ade".to_string()),
            ]
        );
        remove("http://two.test:4010", "AUTHORIZATION");
        assert_eq!(for_url("http://two.test:4010/f"), vec![("X-Client".to_string(), "ade".to_string())]);
        remove("http://two.test:4010", "x-client");
        assert!(for_url("http://two.test:4010/f").is_empty());
    }

    #[test]
    #[should_panic(expected = "is not an origin")]
    fn a_url_with_a_path_is_not_an_origin() {
        set("https://three.test/api", "Authorization", "x");
    }

    #[test]
    #[should_panic(expected = "is not an origin")]
    fn a_backslash_after_an_origin_is_a_path() {
        set("https://three.test\\", "Authorization", "x");
    }

    /// #4249: `https://evil.test\@four.test/` loads from `evil.test` (a `\`
    /// ends a special scheme's authority), yet it was sent `four.test`'s
    /// headers because only `/`, `?` and `#` ended the authority here.
    #[test]
    fn backslash_userinfo_does_not_borrow_another_origins_headers() {
        set("https://four.test", "Authorization", "Bearer four");
        assert!(for_url("https://evil.test\\@four.test/a.png").is_empty());
        assert_eq!(origin_of("https://evil.test\\@four.test/a.png").as_deref(), Some("https://evil.test"));
        assert_eq!(origin_of("WSS://evil.test\\@four.test").as_deref(), Some("wss://evil.test"));
        // A `\` after the authority starts the path: still four.test.
        assert_eq!(for_url("https://four.test\\@evil.test").len(), 1);
        // Parsers disagree on a `\` in a non-special scheme's authority.
        assert_eq!(origin_of("myapp://evil.test\\@four.test/x"), None);
        clear("https://four.test");
    }

    /// Wherever this crate names an origin, it is the one the WHATWG URL
    /// parser loads from (the `url` crate implements it; the hosts' clients
    /// and webviews follow it), so headers only reach the server they were
    /// set for. A URL that parsers read differently is refused: no origin,
    /// no headers. The corpus is the authority-boundary tricks: user info,
    /// delimiters before an `@`, whitespace WHATWG strips, slashes it repairs,
    /// IPv6 literals and ports.
    #[test]
    fn an_origin_named_here_is_the_one_whatwg_loads_from() {
        let named = [
            "https://evil.test\\@four.test/a.png",
            "https://four.test\\@evil.test/",
            "https://four.test:443\\@evil.test",
            "ws://evil.test\\@four.test/",
            "ftp://evil.test\\@four.test/",
            "file://evil.test\\@four.test/x",
            "https://evil.test/@four.test",
            "https://evil.test?@four.test",
            "https://evil.test#@four.test",
            "https://u:p@four.test/x",
            "https://a@b@four.test/",
            "HTTPS://Four.TEST:443/x",
            "http://four.test:80/",
            "https://four.test:8443/",
            "http://[::1]:4010/x",
            "https://[::1]@four.test/",
            "https://four.test.evil.test/",
            "myapp://open/x",
        ];
        for u in named {
            let ours = origin_of(u).unwrap_or_else(|| panic!("{u:?}: no origin"));
            let parsed = url::Url::parse(u).unwrap_or_else(|e| panic!("{u:?}: origin {ours}, WHATWG rejects it: {e}"));
            let host = parsed.host_str().unwrap_or_else(|| panic!("{u:?}: origin {ours}, WHATWG finds no host"));
            let mut theirs = format!("{}://{host}", parsed.scheme());
            if let Some(port) = parsed.port() {
                theirs.push_str(&format!(":{port}"));
            }
            assert_eq!(ours, theirs, "{u:?}");
        }
        let refused = [
            "myapp://evil.test\\@four.test/x",
            "https://evil.test\t@four.test/",
            "https://four.test\n.evil.test/",
            "https://four.test\r\n/",
            "https://four .test/",
            "https:/four.test/x",
            "https:///four.test",
            "https:\\\\evil.test\\@four.test",
        ];
        for u in refused {
            assert_eq!(origin_of(u), None, "{u:?}");
        }
    }
}
