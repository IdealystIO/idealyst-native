//! Page-level metadata — document title, description, Open Graph — the
//! "how this screen is represented when shared or indexed externally"
//! hints. SSR emits these as `<head>` tags for crawlers and link
//! unfurlers (which never run wasm, so they need real HTML); the web
//! backend sets `document.title` and the same tags in the browser, so
//! moving between screens after load updates them too.
//!
//! Author code calls [`set_page_metadata`] while building a screen (or
//! from an effect inside it, for a title that depends on loaded data).
//! Each call records an entry owned by the screen being built. What the
//! backend is told is the merge of every live entry, newest on top:
//! field by field, the topmost entry that sets a field wins, so an app
//! shell can set a site-wide description and each screen only its title.
//!
//! Entries follow the screens that own them:
//!
//! - **A screen goes away** (swap away under `LazyDisposing`, a stack
//!   pop, any unmount): its [`ScreenMeta`] drops and its entries go.
//! - **A kept-alive screen is shown again** (a `LazyPersistent` swap back
//!   to a mounted screen): the navigator calls [`ScreenMeta::raise`],
//!   which moves the screen's entries, and those of screens nested in it,
//!   back to the top. The screen is not rebuilt, so without this the
//!   previously shown screen's title would stay.
//! - **Outside any screen** (an app root with no navigator): the entry is
//!   anchored to the enclosing reactive scope with
//!   [`runtime_world::on_scope_drop`].
//!
//! Every change that alters the merged result is handed to the host the
//! environment installed (`runtime_vocabulary::install_env_services`,
//! which forwards to `AppEnvOps::set_page_metadata`). Platforms with no
//! document concept no-op via the trait default.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// External-representation metadata for a screen. All fields optional;
/// unset fields emit no tag.
///
/// Build it with `..Default::default()`: fields are added in minor
/// releases, and a literal that names every field stops compiling.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageMetadata {
    /// Document title — `<title>` on web, nav-bar title on native.
    pub title: Option<String>,
    /// `<meta name="description">` + `og:description`.
    pub description: Option<String>,
    /// `og:image` — the unfurl preview image URL. Unfurlers need it
    /// absolute (`https://…`); a relative path is written as given.
    pub og_image: Option<String>,
    /// `<link rel="canonical">` — the canonical URL for this page.
    pub canonical_url: Option<String>,
    /// `og:type` — `website`, `article`, … Written as given.
    pub og_type: Option<String>,
    /// `og:url` — the page's absolute URL as shared.
    pub og_url: Option<String>,
    /// `twitter:card`. When set, the title, description and image are
    /// also written as `twitter:title`, `twitter:description` and
    /// `twitter:image`.
    pub twitter_card: Option<TwitterCard>,
    /// `<meta name="robots" content="noindex">`: ask search engines not to
    /// index the page. Merged with OR across live entries (a bool has no
    /// "unset"): an app shell that marks the site `noindex` can't be
    /// overridden by a screen.
    pub noindex: bool,
}

/// The `twitter:card` layout an unfurler draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TwitterCard {
    /// `summary`: a small square thumbnail beside the title.
    Summary,
    /// `summary_large_image`: a full-width image above the title.
    SummaryLargeImage,
}

impl TwitterCard {
    /// The `twitter:card` content value.
    pub fn as_str(self) -> &'static str {
        match self {
            TwitterCard::Summary => "summary",
            TwitterCard::SummaryLargeImage => "summary_large_image",
        }
    }

    /// Parse a `twitter:card` content value; `None` for any other string.
    pub fn parse(s: &str) -> Option<TwitterCard> {
        match s {
            "summary" => Some(TwitterCard::Summary),
            "summary_large_image" => Some(TwitterCard::SummaryLargeImage),
            _ => None,
        }
    }
}

impl PageMetadata {
    /// Fill each unset field of `self` from `below`.
    fn fill_from(&mut self, below: &PageMetadata) {
        fn fill(slot: &mut Option<String>, from: &Option<String>) {
            if slot.is_none() {
                slot.clone_from(from);
            }
        }
        fill(&mut self.title, &below.title);
        fill(&mut self.description, &below.description);
        fill(&mut self.og_image, &below.og_image);
        fill(&mut self.canonical_url, &below.canonical_url);
        fill(&mut self.og_type, &below.og_type);
        fill(&mut self.og_url, &below.og_url);
        if self.twitter_card.is_none() {
            self.twitter_card = below.twitter_card;
        }
        self.noindex |= below.noindex;
    }
}

/// The backend seam: hand it the merged metadata; return `false` when the
/// backend is busy (borrowed), which retries on the next microtask.
pub type PageMetaHost = Rc<dyn Fn(&PageMetadata) -> bool>;

#[derive(Default)]
struct State {
    /// Live entries, oldest first: `(owner, metadata)`.
    entries: Vec<(u64, PageMetadata)>,
    /// Parent screen of each live screen key (`None` at the top level).
    parents: Vec<(u64, Option<u64>)>,
    /// Screen keys currently being built, innermost last.
    building: Vec<u64>,
    host: Option<PageMetaHost>,
    /// What the host last accepted — publishing the same value is skipped.
    published: Option<PageMetadata>,
    retry_pending: bool,
}

runtime_tls::thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
    static NEXT_KEY: Cell<u64> = const { Cell::new(1) };
}

/// The screen that owns metadata declared here: the one being built,
/// else the one whose subtree provided its [`ScreenOwner`] (an effect
/// inside a mounted screen, long after its build).
fn ambient_owner() -> Option<u64> {
    if let Some(k) = STATE.with(|s| s.borrow().building.last().copied()) {
        return Some(k);
    }
    if runtime_world::is_entered() {
        return runtime_world::inject::<ScreenOwner>().map(|o| o.0);
    }
    None
}

fn next_key() -> u64 {
    NEXT_KEY.with(|n| {
        let k = n.get();
        n.set(k + 1);
        k
    })
}

/// Declare the current screen's page metadata. Call while building a
/// screen, or from an effect inside it. A second call for the same screen
/// replaces the first.
pub fn set_page_metadata(meta: PageMetadata) {
    let key = match ambient_owner() {
        Some(k) => k,
        None => {
            // No screen is being built: own the entry by the enclosing
            // reactive scope instead. A fresh key per call, so each call
            // site's entry leaves with its own scope.
            let k = next_key();
            runtime_world::on_scope_drop(move || remove_entries(k));
            k
        }
    };
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.entries.retain(|(k, _)| *k != key);
        s.entries.push((key, meta));
    });
    publish();
}

/// The merged metadata the backend is (or will be) showing: field by
/// field, the newest live entry that sets it.
pub fn current_page_metadata() -> PageMetadata {
    STATE.with(|s| merged(&s.borrow().entries))
}

fn merged(entries: &[(u64, PageMetadata)]) -> PageMetadata {
    let mut out = PageMetadata::default();
    for (_, m) in entries.iter().rev() {
        out.fill_from(m);
    }
    out
}

fn remove_entries(key: u64) {
    let changed = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let before = s.entries.len();
        s.entries.retain(|(k, _)| *k != key);
        s.entries.len() != before
    });
    if changed {
        publish();
    }
}

/// Wire the backend. Called once per boot by
/// `runtime_vocabulary::install_env_services`; `None` detaches. Metadata
/// declared before the host is installed is delivered now.
#[doc(hidden)]
pub fn install_page_metadata_host(host: Option<PageMetaHost>) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.host = host;
        // A new backend has been told nothing yet.
        s.published = None;
    });
    publish();
}

/// Hand the merged metadata to the host if it changed. Called outside any
/// `STATE` borrow: the host re-enters the backend.
fn publish() {
    let plan = STATE.with(|s| {
        let s = s.borrow();
        let host = s.host.clone()?;
        let want = merged(&s.entries);
        // Nothing declared and nothing shown yet: leave the document's own
        // values alone.
        if s.published.is_none() && want == PageMetadata::default() {
            return None;
        }
        (s.published.as_ref() != Some(&want)).then_some((host, want))
    });
    let Some((host, want)) = plan else {
        return;
    };
    if host(&want) {
        STATE.with(|s| s.borrow_mut().published = Some(want));
    } else {
        schedule_retry();
    }
}

/// The backend was busy — try again once the current stack unwinds. One
/// retry in flight at a time.
fn schedule_retry() {
    let first = STATE.with(|s| !std::mem::replace(&mut s.borrow_mut().retry_pending, true));
    if !first {
        return;
    }
    crate::scheduling::schedule_microtask(|| {
        STATE.with(|s| s.borrow_mut().retry_pending = false);
        publish();
    });
}

/// A screen's identity as context: the navigator `provide`s it for the
/// screen's subtree, so metadata set from an effect inside the screen is
/// owned by that screen and moves with it on [`ScreenMeta::raise`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenOwner(u64);

/// The page-metadata identity of one navigator screen. The navigator
/// makes one per mounted screen, builds the screen inside
/// [`ScreenMeta::building`], calls [`ScreenMeta::raise`] when it shows the
/// screen again without rebuilding it, and drops it with the screen.
pub struct ScreenMeta {
    key: u64,
}

impl ScreenMeta {
    /// A new screen identity, nested in the screen currently being built
    /// (if any).
    pub fn new() -> Self {
        let key = next_key();
        let parent = ambient_owner();
        STATE.with(|s| s.borrow_mut().parents.push((key, parent)));
        ScreenMeta { key }
    }

    /// This screen's identity, to `provide` around its subtree.
    pub fn owner(&self) -> ScreenOwner {
        ScreenOwner(self.key)
    }

    /// Run `f` (the screen's build) with this screen as the owner of any
    /// [`set_page_metadata`] call inside it.
    pub fn building<R>(&self, f: impl FnOnce() -> R) -> R {
        struct Pop;
        impl Drop for Pop {
            fn drop(&mut self) {
                STATE.with(|s| {
                    s.borrow_mut().building.pop();
                });
            }
        }
        STATE.with(|s| s.borrow_mut().building.push(self.key));
        let _pop = Pop;
        f()
    }

    /// The screen is on show again: move its entries, and those of every
    /// screen nested in it, above all others (keeping their order).
    pub fn raise(&self) {
        let changed = STATE.with(|s| {
            let mut s = s.borrow_mut();
            let within = |k: u64, parents: &[(u64, Option<u64>)]| {
                let mut cur = Some(k);
                while let Some(c) = cur {
                    if c == self.key {
                        return true;
                    }
                    cur = parents.iter().find(|(p, _)| *p == c).and_then(|(_, up)| *up);
                }
                false
            };
            let parents = s.parents.clone();
            let (mut mine, rest): (Vec<_>, Vec<_>) =
                s.entries.drain(..).partition(|(k, _)| within(*k, &parents));
            let changed = !mine.is_empty();
            s.entries = rest;
            s.entries.append(&mut mine);
            changed
        });
        if changed {
            publish();
        }
    }
}

impl Default for ScreenMeta {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for ScreenMeta {
    fn drop(&mut self) {
        let key = self.key;
        STATE.with(|s| {
            // `try_borrow_mut`: a thread-local torn down at thread exit, or
            // a drop during a `STATE` borrow, must not panic in a destructor.
            if let Ok(mut s) = s.try_borrow_mut() {
                s.parents.retain(|(k, _)| *k != key);
            }
        });
        remove_entries(key);
    }
}

/// Drain the merged metadata, clearing every entry. Kept for callers that
/// read the value once after a build; new code reads
/// [`current_page_metadata`] or receives it through the host.
#[deprecated(note = "metadata reaches the backend through the env host; read current_page_metadata()")]
pub fn take_page_metadata() -> Option<PageMetadata> {
    let out = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let m = merged(&s.entries);
        s.entries.clear();
        m
    });
    (out != PageMetadata::default()).then_some(out)
}

/// Reset all state. Tests only.
#[doc(hidden)]
pub fn reset_for_tests() {
    STATE.with(|s| *s.borrow_mut() = State::default());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(title: &str) -> PageMetadata {
        PageMetadata { title: Some(title.into()), ..Default::default() }
    }

    /// A host that records every value it is handed.
    fn wire() -> Rc<RefCell<Vec<PageMetadata>>> {
        reset_for_tests();
        let seen = Rc::new(RefCell::new(Vec::new()));
        let s = seen.clone();
        install_page_metadata_host(Some(Rc::new(move |m: &PageMetadata| {
            s.borrow_mut().push(m.clone());
            true
        })));
        seen
    }

    fn last_title(seen: &Rc<RefCell<Vec<PageMetadata>>>) -> Option<String> {
        seen.borrow().last().and_then(|m| m.title.clone())
    }

    #[test]
    fn screen_metadata_reaches_the_host() {
        let seen = wire();
        let a = ScreenMeta::new();
        a.building(|| set_page_metadata(meta("A")));
        assert_eq!(last_title(&seen), Some("A".into()));
    }

    #[test]
    fn regression_dropping_a_screen_reverts_to_the_one_below() {
        let seen = wire();
        let a = ScreenMeta::new();
        a.building(|| set_page_metadata(meta("A")));
        let b = ScreenMeta::new();
        b.building(|| set_page_metadata(meta("B")));
        assert_eq!(last_title(&seen), Some("B".into()));
        drop(b);
        assert_eq!(last_title(&seen), Some("A".into()));
    }

    #[test]
    fn regression_reshown_persistent_screen_takes_the_title_back() {
        // Swap A → B → back to the still-mounted A: A is not rebuilt.
        let seen = wire();
        let a = ScreenMeta::new();
        a.building(|| set_page_metadata(meta("A")));
        let b = ScreenMeta::new();
        b.building(|| set_page_metadata(meta("B")));
        a.raise();
        assert_eq!(last_title(&seen), Some("A".into()));
        b.raise();
        assert_eq!(last_title(&seen), Some("B".into()));
    }

    #[test]
    fn raising_a_screen_brings_its_nested_screens_with_it() {
        let seen = wire();
        let outer = ScreenMeta::new();
        let inner = outer.building(|| {
            set_page_metadata(meta("Outer"));
            let inner = ScreenMeta::new();
            inner.building(|| set_page_metadata(meta("Inner")));
            inner
        });
        let other = ScreenMeta::new();
        other.building(|| set_page_metadata(meta("Other")));
        outer.raise();
        // The nested screen stays above its parent.
        assert_eq!(last_title(&seen), Some("Inner".into()));
        drop(inner);
        assert_eq!(last_title(&seen), Some("Outer".into()));
    }

    #[test]
    fn fields_merge_from_the_top_down() {
        let seen = wire();
        let shell = ScreenMeta::new();
        shell.building(|| {
            set_page_metadata(PageMetadata {
                title: Some("Site".into()),
                description: Some("About the site".into()),
                ..Default::default()
            })
        });
        let page = ScreenMeta::new();
        page.building(|| set_page_metadata(meta("Page")));
        let m = seen.borrow().last().cloned().unwrap();
        assert_eq!(m.title.as_deref(), Some("Page"));
        assert_eq!(m.description.as_deref(), Some("About the site"));
    }

    #[test]
    fn share_fields_merge_from_the_top_down_and_noindex_ors() {
        let seen = wire();
        let shell = ScreenMeta::new();
        shell.building(|| {
            set_page_metadata(PageMetadata {
                og_type: Some("website".into()),
                twitter_card: Some(TwitterCard::Summary),
                noindex: true,
                ..Default::default()
            })
        });
        let page = ScreenMeta::new();
        page.building(|| {
            set_page_metadata(PageMetadata {
                og_url: Some("https://acme.test/pricing".into()),
                twitter_card: Some(TwitterCard::SummaryLargeImage),
                ..Default::default()
            })
        });
        let m = seen.borrow().last().cloned().unwrap();
        assert_eq!(m.og_type.as_deref(), Some("website"));
        assert_eq!(m.og_url.as_deref(), Some("https://acme.test/pricing"));
        assert_eq!(m.twitter_card, Some(TwitterCard::SummaryLargeImage));
        // The page left noindex false; the shell's true still holds.
        assert!(m.noindex);
        drop(shell);
        let m = seen.borrow().last().cloned().unwrap();
        assert!(!m.noindex);
        assert_eq!(m.og_type, None);
    }

    #[test]
    fn twitter_card_strings_round_trip() {
        for c in [TwitterCard::Summary, TwitterCard::SummaryLargeImage] {
            assert_eq!(TwitterCard::parse(c.as_str()), Some(c));
        }
        assert_eq!(TwitterCard::parse("player"), None);
    }

    #[test]
    fn a_second_call_replaces_the_screens_entry() {
        let seen = wire();
        let a = ScreenMeta::new();
        a.building(|| set_page_metadata(meta("Loading")));
        a.building(|| set_page_metadata(meta("Project X")));
        assert_eq!(last_title(&seen), Some("Project X".into()));
        drop(a);
        // One entry, now gone: the host is told the empty value.
        assert_eq!(seen.borrow().last(), Some(&PageMetadata::default()));
    }

    #[test]
    fn metadata_set_before_the_host_is_delivered_at_install() {
        reset_for_tests();
        let a = ScreenMeta::new();
        a.building(|| set_page_metadata(meta("Early")));
        let seen = Rc::new(RefCell::new(Vec::new()));
        let s = seen.clone();
        install_page_metadata_host(Some(Rc::new(move |m: &PageMetadata| {
            s.borrow_mut().push(m.clone());
            true
        })));
        assert_eq!(last_title(&seen), Some("Early".into()));
    }

    #[test]
    fn unchanged_metadata_is_not_republished() {
        let seen = wire();
        let a = ScreenMeta::new();
        a.building(|| set_page_metadata(meta("A")));
        a.building(|| set_page_metadata(meta("A")));
        a.raise();
        assert_eq!(seen.borrow().len(), 1);
    }

    #[test]
    fn nothing_declared_leaves_the_document_alone() {
        let seen = wire();
        let a = ScreenMeta::new();
        a.raise();
        drop(a);
        assert!(seen.borrow().is_empty());
    }
}
