//! In-page anchors: `view(anchor = "team")` and the `#team` that scrolls
//! to it.
//!
//! A URL's fragment names an anchor on the screen the URL opens. A link
//! (`link(route = …, anchor = "team")`), `navigate("/about#team")`, an
//! inbound deep link and the URL the app launched with all reach it the
//! same way, on every backend:
//!
//! 1. The anchor's `view` registers here at mount: its name, the scroller
//!    that brings it into view ([`nav_scroll::innermost_vertical`],
//!    captured at mount like the outlet's), a read of its window frame and
//!    its `scroll_margin_top`.
//! 2. A navigation carrying a fragment ARMS it ([`with_anchor`] around the
//!    navigation's dispatch; every navigator's dispatch reports through
//!    [`note_dispatch`]). The navigator's driver commits the command and
//!    mounts the new screen, then hands the armed anchor to the backend's
//!    after-layout hook ([`after_commit`]): an anchor can only be measured
//!    once the pass that lays the new screen out has run.
//! 3. [`reveal_pending`] finds the live anchor and moves its scroller so
//!    the anchor's top sits `scroll_padding_top + scroll_margin_top` below
//!    the scroller's top (CSS `scroll-padding-top` / `scroll-margin-top`).
//!    The offset is computed from window frames (`absolute_frame`), so it
//!    goes through the same `ScrollSurface` write the navigators use and
//!    needs nothing per backend.
//!
//! Where the offset lives: on BOTH, summed, as in CSS. The scroller's
//! `scroll_padding_top` is the band a sticky header covers, set once for
//! every anchor in it; an anchor's `scroll_margin_top` is its own breathing
//! room. Both are live values read when the scroll happens.
//!
//! An armed anchor waits: when no live anchor has the name yet (the screen
//! shows it after its data loads), the anchor's own registration reveals
//! it. Any later navigation without a fragment disarms it, so an anchor
//! mounting much later never yanks the page. Once revealed it is disarmed.
//!
//! The navigation that names the screen ALREADY showing moves no navigator
//! (the inbound router leaves an unchanged slice alone; a route link checks
//! [`LinkActivator::showing`](crate::prims::LinkActivator)), so nothing
//! commits: [`reveal_in_place`] reveals it after the next layout pass
//! directly and asks the URL-sync service to put the fragment in the
//! address bar (a replace, see `UrlSyncService::show_fragment`).
//!
//! When two live anchors share a name (a stack screen covered by a pushed
//! one that has the same section), the one mounted LAST wins: it is the one
//! on the screen just shown. Names are meant to be unique per screen.
//!
//! Back restoring each entry's position is not here: a history walk is a
//! dispatch without a fragment and disarms. The navigators' own offset
//! record (`nav_scroll::NavScroll`) is where that belongs.

use std::cell::RefCell;
use std::rc::Rc;

use runtime_shared::primitives::portal::ViewportRect;

use super::nav_scroll::{self, ScrollTarget};

/// The backend's after-layout hook and layout-pass request, as plain fns
/// so a reveal (which runs outside any generic context) can reach them.
/// Installed once per thread by `register_builtins_with`
/// ([`install_layout_hooks`]); `mount_view` asks only for the caps a view
/// draws with, so it can't capture them itself.
#[derive(Clone, Copy)]
struct Hooks {
    after_layout: fn(Box<dyn FnOnce()>),
    request_layout: fn(),
}

impl Default for Hooks {
    /// `LifecycleOps`'s own defaults: a microtask, no pass to request.
    fn default() -> Self {
        Hooks { after_layout: runtime_shared::schedule_microtask, request_layout: || {} }
    }
}

/// One mounted anchor.
struct Anchor {
    id: u64,
    name: Rc<str>,
    scroller: Option<ScrollTarget>,
    frame: Box<dyn Fn() -> Option<ViewportRect>>,
    margin_top: Box<dyn Fn() -> f32>,
}

#[derive(Default)]
struct State {
    /// Mount order: last is newest.
    anchors: Vec<Rc<Anchor>>,
    /// The anchor the last navigation asked for, not yet revealed.
    armed: Option<Rc<str>>,
    /// Set for exactly the synchronous dispatch of a navigation that
    /// carries a fragment ([`with_anchor`]).
    staging: Option<Rc<str>>,
    /// The launch URL's fragment has been read (once per thread).
    launch_read: bool,
    /// Navigator dispatches seen so far ([`note_dispatch`]):
    /// [`navigate_anchored`] tells by it whether its navigation moved a
    /// navigator.
    dispatches: u64,
    hooks: Hooks,
    next_id: u64,
}

runtime_tls::thread_local! {
    // One thread-local, not several: Android's TLS key budget.
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// Arm the fragment of the URL the app launched with, once. Called from
/// every entry point, so whichever runs first (an anchor mounting in the
/// first build, or an early navigation that then supersedes it) sees it.
fn read_launch(state: &mut State) {
    if state.launch_read {
        return;
    }
    state.launch_read = true;
    if let Some(url) = runtime_shared::inbound_link::launch_url() {
        if let (_, Some(name)) = split_fragment(&url) {
            state.armed = Some(name);
        }
    }
}

/// A navigator opened the adaptive screen `fragment` (as written) names, so
/// only what follows its `;` is an anchor (`nav_address`). Leaves an anchor
/// armed by a later navigation alone.
pub(crate) fn claim_fragment(fragment: &str, anchor: Option<&str>) {
    let whole = percent_decode(fragment);
    let armed = STATE.with(|s| {
        let mut s = s.borrow_mut();
        read_launch(&mut s);
        let ours = s.armed.as_deref() == Some(whole.as_str()) || (s.armed.is_none() && s.dispatches == 0);
        if ours {
            s.armed = anchor.map(|a| Rc::from(percent_decode(a)));
        }
        s.armed.clone()
    });
    let live = STATE.with(|s| s.borrow().anchors.iter().any(|a| Some(&a.name) == armed.as_ref()));
    if live {
        schedule();
    }
}

/// Split `url` into the part that routes and its fragment, percent-decoded
/// (as a browser matches `#a%20b` against `id="a b"`). An empty fragment
/// (`/about#`) names no anchor.
pub(crate) fn split_fragment(url: &str) -> (&str, Option<Rc<str>>) {
    match url.split_once('#') {
        Some((rest, frag)) if !frag.is_empty() => (rest, Some(Rc::from(percent_decode(frag)))),
        Some((rest, _)) => (rest, None),
        None => (url, None),
    }
}

/// `#` plus `name`, percent-encoding what a URL fragment can't hold as-is
/// (space, `#`, `%`, quotes, angle brackets, backtick, controls).
pub(crate) fn fragment_suffix(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 1);
    out.push('#');
    for b in name.bytes() {
        match b {
            b' ' | b'"' | b'#' | b'%' | b'<' | b'>' | b'`' | 0..=0x1f | 0x7f..=0xff => {
                out.push_str(&format!("%{b:02X}"));
            }
            _ => out.push(b as char),
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok());
            if let Some(b) = hex {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// Register a mounted anchor. Called by `mount_view` for a view with an
/// `anchor` name, inside its mount (so it unregisters when the view's
/// scope tears down). Reveals it after the next layout pass when it is
/// the armed anchor.
/// Install the host's after-layout hook and layout-pass request
/// (`H::after_next_layout_pass`, `H::schedule_layout_pass`).
pub(crate) fn install_layout_hooks(after_layout: fn(Box<dyn FnOnce()>), request_layout: fn()) {
    STATE.with(|s| s.borrow_mut().hooks = Hooks { after_layout, request_layout });
}

pub(crate) fn register(
    name: String,
    frame: Box<dyn Fn() -> Option<ViewportRect>>,
    margin_top: Box<dyn Fn() -> f32>,
) {
    let scroller = nav_scroll::innermost_vertical();
    let name: Rc<str> = Rc::from(name);
    let (id, armed) = STATE.with(|s| {
        let mut s = s.borrow_mut();
        read_launch(&mut s);
        let id = s.next_id;
        s.next_id += 1;
        s.anchors.push(Rc::new(Anchor { id, name: name.clone(), scroller, frame, margin_top }));
        (id, s.armed.as_deref() == Some(&*name))
    });
    crate::style_attach::on_teardown(move || {
        let _ = STATE.try_with(|s| s.borrow_mut().anchors.retain(|a| a.id != id));
    });
    if armed {
        schedule();
    }
}

/// Reveal the armed anchor after the next layout pass, asking for one.
fn schedule() {
    let hooks = STATE.with(|s| s.borrow().hooks);
    (hooks.after_layout)(Box::new(reveal_pending));
    (hooks.request_layout)();
}

/// Run `f` (a navigation's synchronous dispatch) with `anchor` as the
/// fragment it carries. Every navigator dispatch inside reads it
/// ([`note_dispatch`], and the URL-sync service through
/// [`staging_fragment`]).
pub(crate) fn with_anchor<R>(anchor: Option<Rc<str>>, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Rc<str>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let prev = self.0.take();
            let _ = STATE.try_with(|s| s.borrow_mut().staging = prev);
        }
    }
    let prev = STATE.with(|s| std::mem::replace(&mut s.borrow_mut().staging, anchor));
    let _restore = Restore(prev);
    f()
}

/// A navigator staged a command. With a fragment staging, that fragment
/// becomes the armed anchor; without one, the navigation supersedes
/// whatever was armed.
pub(crate) fn note_dispatch() {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        read_launch(&mut s);
        s.armed = s.staging.clone();
        s.dispatches += 1;
    });
}

/// Run `go`, a navigation the caller makes its own way (a route-id
/// callback, as a design-live preview or a generated app frame provides),
/// carrying in-page anchor `anchor`, and scroll to the anchor once its
/// screen shows.
///
/// When `go` moves a navigator, the anchor rides that dispatch as a
/// `link(route = …, anchor = …)`'s does: the URL-sync service writes
/// `path#anchor` and the reveal waits for the commit. When it moves none
/// (the route already shows, or the host swaps screens without a
/// navigator), the anchor is revealed in place: now if a live anchor has
/// the name, else when one mounts.
pub fn navigate_anchored(anchor: &str, go: impl FnOnce()) {
    let anchor: Rc<str> = Rc::from(anchor);
    let before = STATE.with(|s| s.borrow().dispatches);
    with_anchor(Some(anchor.clone()), go);
    if STATE.with(|s| s.borrow().dispatches) == before {
        reveal_in_place(anchor);
    }
}

/// `url` with `#anchor` appended, percent-encoded as a URL fragment: the
/// href of a link to `anchor` on the screen at `url`.
pub fn anchor_href(url: &str, anchor: &str) -> String {
    format!("{url}{}", fragment_suffix(anchor))
}

/// The fragment the navigation being dispatched right now carries, if any:
/// what a URL-sync service appends to the URL it writes.
pub fn staging_fragment() -> Option<String> {
    STATE.with(|s| s.borrow().staging.as_deref().map(fragment_suffix))
}

/// A navigator's driver committed its queued commands (and scheduled the
/// layout pass). An armed anchor is revealed once that pass has run.
pub(crate) fn after_commit<H: crate::caps::LifecycleOps>() {
    // The driver's own `H` is the authority; it also covers a host whose
    // registry skipped `register_builtins_with`.
    if STATE.with(|s| s.borrow().armed.is_some()) {
        H::after_next_layout_pass(Box::new(reveal_pending));
    }
}

/// Reveal `name` on the screen already showing: nothing navigates, so
/// nothing commits. Arms it, reveals it after the next layout pass when it
/// is live (otherwise its registration does), and puts the fragment in the
/// address bar.
pub(crate) fn reveal_in_place(name: Rc<str>) {
    let live = STATE.with(|s| {
        let mut s = s.borrow_mut();
        read_launch(&mut s);
        s.armed = Some(name.clone());
        s.anchors.iter().any(|a| a.name == name)
    });
    if live {
        schedule();
    }
    if let Some(service) = super::navigator::url_sync::service() {
        service.show_fragment(&fragment_suffix(&name));
    }
}

/// Scroll to the armed anchor when one with its name is live and laid out;
/// disarm once it moved. Runs from an after-layout hook, outside every
/// backend borrow.
fn reveal_pending() {
    let found = STATE.with(|s| {
        let s = s.borrow();
        let name = s.armed.clone()?;
        s.anchors.iter().rev().find(|a| a.name == name).cloned()
    });
    let Some(anchor) = found else { return };
    if reveal(&anchor) {
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            if s.armed.as_deref() == Some(&*anchor.name) {
                s.armed = None;
            }
        });
    }
}

/// Where `anchor`'s scroller must move to put the anchor at its top, as
/// `(x, y)`; `None` when either has no frame yet (not laid out, or a
/// document host). The x offset stays where it is.
fn target_offset(anchor: &Anchor, surface: &nav_scroll::ScrollSurface) -> Option<(f32, f32)> {
    let geometry = surface.geometry()?;
    let at = (anchor.frame)()?;
    let top = (geometry.frame)()?;
    let (x, y) = surface.offset();
    let inset = (geometry.padding_top)() + (anchor.margin_top)();
    Some((x, (y + at.y - top.y - inset).max(0.0)))
}

fn reveal(anchor: &Anchor) -> bool {
    let Some(surface) = anchor.scroller.as_ref().and_then(ScrollTarget::resolve) else { return false };
    let Some((x, y)) = target_offset(anchor, &surface) else { return false };
    surface.jump(x, y);
    true
}

/// Forget every anchor and armed fragment, and read the launch URL again.
/// Test hook: thread-locals outlive one test on a shared test thread.
#[doc(hidden)]
pub fn reset_for_tests() {
    let _ = STATE.try_with(|s| {
        let mut s = s.borrow_mut();
        let hooks = s.hooks;
        *s = State::default();
        // The hooks are the host's, installed once at registration.
        s.hooks = hooks;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_fragment_decodes_and_drops_an_empty_one() {
        assert_eq!(split_fragment("/about#team").1.as_deref(), Some("team"));
        assert_eq!(split_fragment("/about#team").0, "/about");
        assert_eq!(split_fragment("/#a%20b").1.as_deref(), Some("a b"));
        assert_eq!(split_fragment("/about#").1, None);
        assert_eq!(split_fragment("/about#").0, "/about");
        assert_eq!(split_fragment("/x?q=1#s").0, "/x?q=1");
        assert_eq!(split_fragment("/about").1, None);
        // A stray `%` that is not an escape stays as written.
        assert_eq!(split_fragment("/#100%").1.as_deref(), Some("100%"));
    }

    #[test]
    fn fragment_suffix_round_trips_through_split() {
        for name in ["team", "a b", "50%", "x#y", "café"] {
            let url = format!("/p{}", fragment_suffix(name));
            assert_eq!(split_fragment(&url).1.as_deref(), Some(name), "{url}");
        }
        assert_eq!(fragment_suffix("moran-mining"), "#moran-mining");
    }
}
