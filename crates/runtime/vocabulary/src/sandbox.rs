//! What a sandboxed remote bundle's tree may do with the primitives that
//! reach outside the app's window: `link` (opens a URL), `image` (fetches
//! one) and the portal under `overlay`, `anchored_overlay` and every modal
//! (draws over the whole app).
//!
//! The remote loader provides a [`PrimPolicy`] as context around each tree
//! it decodes from a sandboxed bundle (`remote::host::decode`). Context
//! follows the tree, so the policy reaches every node mounted inside it:
//! the bundle's own primitives and those of the app components it is
//! allowed to build (an idea-ui `Modal` is a portal like any other). The
//! `image`, `link`, text-link and `portal` mount handlers read it with
//! [`current`]; outside a sandboxed tree there is none and they behave as
//! always.
//!
//! What a policy denies degrades instead of failing: a denied image loads
//! as a failed load (nothing fetched, `on_error` fires), a denied link does
//! nothing when activated, a denied portal shows nothing. A plugin asking
//! for something the app stopped offering keeps running.

use std::cell::Cell;
use std::rc::Rc;

/// What a sandboxed tree may do with the primitives that reach outside the
/// app's window. The default denies all three.
#[derive(Clone, Default)]
pub struct PrimPolicy {
    /// Asked with the URL each time a link (a `link` primitive, or a link
    /// run in styled text) would open one; `true` opens it. `None`: no link
    /// opens. An in-app route link (`link(route = …)`) never navigates from
    /// a sandboxed tree: a bundle reaches the app's navigators only through
    /// handles its props pass it.
    pub open_url: Option<Rc<dyn Fn(&str) -> bool>>,
    /// Hosts an `image` may fetch from over `http(s)` (`"avatars.example.com"`,
    /// matched exactly, port ignored). `asset:` and `data:` sources always
    /// load: they fetch nothing.
    pub image_hosts: Vec<String>,
    /// Whether a portal (an overlay, a popover, a modal) may show.
    pub overlays: bool,
}

impl PrimPolicy {
    /// Whether an image may load `src`: an `asset:` or `data:` source, or
    /// an `http(s)` URL on one of [`image_hosts`](Self::image_hosts). A
    /// relative path is the app's own server, which is outside too.
    pub fn image_allowed(&self, src: &str) -> bool {
        if src.starts_with("asset:") || src.starts_with("data:") {
            return true;
        }
        url_host(src).is_some_and(|host| self.image_hosts.iter().any(|h| h.eq_ignore_ascii_case(&host)))
    }

    /// Whether a link may open `url` ([`open_url`](Self::open_url)).
    pub fn may_open(&self, url: &str) -> bool {
        self.open_url.as_ref().is_some_and(|ask| ask(url))
    }
}

/// The host a fetch of an `http(s)` URL goes to, lowercased, without user
/// info, port or an IPv6 literal's brackets. `None` for anything else.
///
/// It is read as the browser and the native fetchers read it (WHATWG URL
/// parsing, through [`origin_headers::origin_of`]): `\` ends an `http(s)`
/// authority as `/` does, so `https://evil.com\@avatars.example.com/x`
/// fetches from `evil.com`, and an authority with a `\`, a space or a
/// control character names no host at all. Splitting on `/` alone would
/// take `avatars.example.com` for the host there and let the image load.
fn url_host(url: &str) -> Option<String> {
    let origin = origin_headers::origin_of(url)?;
    let host_port = origin.strip_prefix("https://").or_else(|| origin.strip_prefix("http://"))?;
    let host = match host_port.strip_prefix('[') {
        // An IPv6 literal: `[::1]:8080`.
        Some(v6) => v6.split(']').next()?,
        None => host_port.split(':').next()?,
    };
    (!host.is_empty()).then(|| host.to_string())
}

/// The context value: a newtype so no other `Rc<PrimPolicy>` provision is
/// mistaken for it.
#[derive(Clone)]
struct Ambient(Rc<PrimPolicy>);

runtime_tls::thread_local! {
    /// Set once a sandboxed tree has been decoded on this thread: until
    /// then [`current`] skips the context lookup, so apps without a
    /// sandbox pay one `Cell` read per image, link and portal mount.
    static ANY: Cell<bool> = const { Cell::new(false) };
}

/// Provide `policy` to everything built from here on in the current tree
/// (see [`runtime_world::provide`]: owned by the ambient scope, visible
/// only inside the tree that provided it).
pub fn provide(policy: Rc<PrimPolicy>) {
    ANY.with(|a| a.set(true));
    runtime_world::provide(Ambient(policy));
}

/// The policy of the sandboxed tree being mounted, if this spot is inside
/// one.
pub fn current() -> Option<Rc<PrimPolicy>> {
    if !ANY.with(|a| a.get()) {
        return None;
    }
    runtime_world::inject::<Ambient>().map(|a| a.0)
}

/// Note a denial in the log: the app sees why a plugin's link or image did
/// nothing.
pub(crate) fn denied(what: &str) {
    runtime_shared::logging::log(runtime_shared::logging::LogLevel::Warn, &format!("sandbox: denied {what}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_sources_need_a_listed_host_unless_they_fetch_nothing() {
        let p = PrimPolicy { image_hosts: vec!["avatars.example.com".into()], ..Default::default() };
        for ok in [
            "asset://3",
            "data:image/png;base64,AAAA",
            "https://avatars.example.com/u/1.png",
            "HTTPS://Avatars.Example.com:443/u/1.png",
            "http://user@avatars.example.com/x",
        ] {
            assert!(p.image_allowed(ok), "{ok}");
        }
        for denied in [
            "https://evil.example.com/x.png",
            "https://avatars.example.com.evil.com/x.png",
            "https://evil.com/?h=avatars.example.com",
            "/uploads/x.png",
            "uploads/x.png",
            "ftp://avatars.example.com/x",
            "",
        ] {
            assert!(!p.image_allowed(denied), "{denied}");
        }
        assert!(!PrimPolicy::default().image_allowed("https://avatars.example.com/x"), "no hosts by default");
    }

    #[test]
    fn links_open_only_when_the_app_says_so() {
        assert!(!PrimPolicy::default().may_open("https://example.com"));
        let p = PrimPolicy { open_url: Some(Rc::new(|u: &str| u.starts_with("https://ok."))), ..Default::default() };
        assert!(p.may_open("https://ok.example"));
        assert!(!p.may_open("https://no.example"));
    }

    #[test]
    fn ipv6_hosts_parse() {
        assert_eq!(url_host("http://[::1]:8080/x").as_deref(), Some("::1"));
        assert_eq!(url_host("https://a.b").as_deref(), Some("a.b"));
        assert_eq!(url_host("https://"), None);
    }

    /// The host check split the authority at `/`, `?` and `#` only, so
    /// `https://evil.com\@avatars.example.com/x.png` passed as
    /// `avatars.example.com` while the browser, which ends an `http(s)`
    /// authority at `\` too, fetched it from `evil.com`.
    #[test]
    fn regression_a_backslash_url_does_not_pass_as_a_listed_image_host() {
        let p = PrimPolicy { image_hosts: vec!["avatars.example.com".into()], ..Default::default() };
        for denied in [
            "https://evil.com\\@avatars.example.com/x.png",
            "https://evil.com\\avatars.example.com/x.png",
            "https://avatars.example.com .evil.com/x.png",
        ] {
            assert!(!p.image_allowed(denied), "{denied}");
        }
        // A backslash after the host starts the path: these do fetch from
        // the listed host.
        for ok in ["https://avatars.example.com\\x.png", "https://avatars.example.com\\@evil.com/x.png"] {
            assert_eq!(url_host(ok).as_deref(), Some("avatars.example.com"), "{ok}");
            assert!(p.image_allowed(ok), "{ok}");
        }
    }
}
