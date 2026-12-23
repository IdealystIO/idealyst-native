//! The `image` primitive — an `<img>` with reactive `src`, or with encoded
//! bytes (`image(bytes = …)`) shown through a Blob URL ([`create_bytes`]).

use crate::WebBackend;
use runtime_shared::image_src::{self, ImageSrc, RejectReason};
use runtime_shared::{AssetId, ImageErrorHandler, ImageLoadEvent, ImageLoadHandler};
use web_glue::JsCast;
use web_glue::dom::{HtmlImageElement, Node};

/// Why an `image()` `src` produced no URL for the `<img>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unresolved {
    /// `image_src::classify` rejected it (relative, `//host`, `blob:`, …).
    Rejected(RejectReason),
    /// `asset://<id>` with an id nobody registered.
    UnregisteredAsset(u64),
}

/// The `docs/image-src.md` contract, for web: the URL to put in
/// `<img src>`, or why there is none.
///
/// `http(s)` and `data:` pass through unchanged; `asset://<id>` becomes
/// the registered asset's URL (`asset_url`, the backend's `asset_urls`
/// table). A root-relative `/x.png` arrives here only when no image base
/// is set (the mount handler joins it otherwise), and goes to the browser
/// unchanged: it resolves against the page origin, the same on every
/// route. Everything else is an error *before* the browser sees it: a
/// document-relative path would change meaning with the route, and
/// `blob:`/`//host` mean nothing on native.
pub(crate) fn resolve_img_src<'a>(
    src: &'a str,
    asset_url: impl FnOnce(AssetId) -> Option<&'a str>,
) -> Result<&'a str, Unresolved> {
    match image_src::classify(src) {
        ImageSrc::Remote(url) | ImageSrc::Data(url) => Ok(url),
        ImageSrc::Asset(id) => asset_url(AssetId(id)).ok_or(Unresolved::UnregisteredAsset(id)),
        ImageSrc::Rejected(RejectReason::Relative) if image_src::is_root_relative(src) => Ok(src.trim()),
        ImageSrc::Rejected(reason) => Err(Unresolved::Rejected(reason)),
    }
}

/// Marks an `<img>` whose `src` failed before reaching the browser:
/// `pending:<src>` until the synthetic `error` event is dispatched,
/// `fired:<src>` after. The two states keep `on_error` at exactly once:
/// a handler installed while `pending` hears the dispatch, one installed
/// after `fired` is replayed (the same late-install rule `install_error`
/// applies to a real `complete && naturalWidth == 0` failure). Living on
/// the element, the state is dropped with it.
const SRC_ERROR_ATTR: &str = "data-src-error";
const PENDING: &str = "pending:";
const FIRED: &str = "fired:";

fn apply_src(b: &WebBackend, img: &web_glue::dom::Element, src: &str) {
    match resolve_img_src(src, |id| b.asset_urls.get(&id).map(String::as_str)) {
        Ok(url) => {
            let _ = img.remove_attribute(SRC_ERROR_ATTR);
            // Guard the write: the mount path calls `create_image` and then
            // `update_image_src` with the same src, and re-setting `src`
            // re-runs the browser's image update (a cached image can
            // re-fire `load`).
            if img.get_attribute("src").as_deref() != Some(url) {
                let _ = img.remove_attribute(REPLAYED_ATTR);
                let _ = img.set_attribute("src", url);
            }
        }
        Err(why) => {
            if let Some(state) = img.get_attribute(SRC_ERROR_ATTR) {
                let same = state.strip_prefix(PENDING).or_else(|| state.strip_prefix(FIRED));
                if same == Some(src) {
                    return; // already failed on exactly this src
                }
            }
            match why {
                Unresolved::Rejected(reason) => image_src::warn_rejected(src, reason),
                Unresolved::UnregisteredAsset(_id) => {
                    #[cfg(debug_assertions)]
                    runtime_shared::log_warn!(
                        "image(): asset id {_id} is not registered; use image_asset(..)"
                    );
                }
            }
            // Removing `src` aborts any in-flight load of the previous
            // src (so its `load`/`error` cannot land after this one) and,
            // with no `src` attribute, the browser queues no event of its
            // own (HTML "update the image data": selected source null).
            let _ = img.remove_attribute("src");
            let _ = img.remove_attribute(REPLAYED_ATTR);
            let _ = img.set_attribute(SRC_ERROR_ATTR, &format!("{PENDING}{src}"));
            // Dispatch the failure as the element's own `error` event, the
            // path a DOM load error takes, on a microtask (the browser's
            // error is a queued task too; and this runs inside the
            // backend's `borrow_mut`). A later `src` change that lands
            // first rewrites the marker, which cancels this dispatch.
            let img = img.clone();
            let src = src.to_string();
            runtime_shared::schedule_microtask(move || {
                let pending = format!("{PENDING}{src}");
                if img.get_attribute(SRC_ERROR_ATTR).as_deref() != Some(pending.as_str()) {
                    return; // superseded
                }
                let _ = img.set_attribute(SRC_ERROR_ATTR, &format!("{FIRED}{src}"));
                if let Ok(ev) = web_glue::dom::Event::new("error") {
                    let _ = img.dispatch_event(&ev);
                }
            });
        }
    }
}

pub(crate) fn create(b: &mut WebBackend, src: &str, alt: Option<&str>) -> Node {
    let img = img_element(b);
    apply_src(b, &img, src);
    if let Some(a) = alt {
        let _ = img.set_attribute("alt", a);
    }
    img.unchecked_into::<Node>()
}

/// An `<img>` with [`ImageHints`](runtime_shared::ImageHints): the hint
/// attributes go on BEFORE `src`. An `<img>` that gets its `src` first
/// starts that download at once, `loading="lazy"` or not, and with
/// `srcset` arriving later the browser picks a second time.
pub(crate) fn create_hinted(
    b: &mut WebBackend,
    src: &str,
    alt: Option<&str>,
    hints: &runtime_shared::ImageHints,
) -> Node {
    let img = img_element(b);
    apply_hints(b, &img, hints);
    apply_src(b, &img, src);
    if let Some(a) = alt {
        let _ = img.set_attribute("alt", a);
    }
    img.unchecked_into::<Node>()
}

pub(crate) fn update_hints(b: &WebBackend, node: &Node, hints: &runtime_shared::ImageHints) {
    if let Ok(el) = node.clone().dyn_into::<web_glue::dom::Element>() {
        apply_hints(b, &el, hints);
    }
}

/// The `<img>` attributes for `hints`: `loading`, `fetchpriority`,
/// `srcset` + `sizes`, `width` + `height`. A default value removes its
/// attribute (eager loading and auto priority are the browser's
/// defaults). Each write is skipped when the attribute already holds the
/// value: re-setting `srcset` re-runs the browser's image selection, and
/// a hydrated `<img>` arrives with the server's attributes in place.
/// A candidate URL the image-source contract rejects (`docs/image-src.md`)
/// is left out of `srcset`, with the same warning a bad `src` gets.
fn apply_hints(b: &WebBackend, img: &web_glue::dom::Element, hints: &runtime_shared::ImageHints) {
    use runtime_shared::{FetchPriority, ImageLoading};
    let set = |name: &str, value: Option<&str>| match value {
        Some(v) if img.get_attribute(name).as_deref() != Some(v) => {
            let _ = img.set_attribute(name, v);
        }
        Some(_) => {}
        None if img.has_attribute(name) => {
            let _ = img.remove_attribute(name);
        }
        None => {}
    };
    set(
        "loading",
        match hints.loading {
            ImageLoading::Lazy => Some("lazy"),
            ImageLoading::Eager => None,
        },
    );
    set(
        "fetchpriority",
        match hints.fetch_priority {
            FetchPriority::High => Some("high"),
            FetchPriority::Low => Some("low"),
            FetchPriority::Auto => None,
        },
    );
    let srcset = hints.srcset.as_ref().and_then(|set| {
        let mut kept = set.clone();
        kept.candidates = set
            .candidates
            .iter()
            .filter_map(|c| {
                match resolve_img_src(&c.url, |id| b.asset_urls.get(&id).map(String::as_str)) {
                    Ok(url) => Some(runtime_shared::ImageCandidate { url: url.to_string(), descriptor: c.descriptor }),
                    Err(Unresolved::Rejected(reason)) => {
                        image_src::warn_rejected(&c.url, reason);
                        None
                    }
                    Err(Unresolved::UnregisteredAsset(_)) => None,
                }
            })
            .collect();
        let attr = kept.to_srcset_attr(str::to_string);
        attr.map(|a| (a, kept.sizes.clone()))
    });
    // `sizes` before `srcset`: with `w` candidates and no `sizes` yet, the
    // browser would pick against a 100vw slot first.
    set("sizes", srcset.as_ref().and_then(|(_, sizes)| sizes.as_deref()));
    set("srcset", srcset.as_ref().map(|(attr, _)| attr.as_str()));
    let (w, h) = match hints.size {
        // HTML wants non-negative integers here.
        Some(size) if size.is_usable() => (
            Some((size.width.round() as u32).max(1).to_string()),
            Some((size.height.round() as u32).max(1).to_string()),
        ),
        _ => (None, None),
    };
    set("width", w.as_deref());
    set("height", h.as_deref());
}

/// Marks an `<img>` showing bytes: its `src` is a Blob URL this module
/// minted, which it revokes when the next bytes replace it and when the
/// node is released ([`release_bytes_under`]).
const BYTES_ATTR: &str = "data-src-bytes";

thread_local! {
    /// `<img>`s created for bytes and not yet released. While zero,
    /// [`release_bytes_under`] skips its query: most apps show no bytes
    /// image, and every released subtree passes through it.
    static BYTES_IMAGES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// An `<img>` showing encoded `bytes` (`ImageSource::Bytes`). The bytes
/// become a Blob typed by their signature (`image_src::sniff_image_mime`;
/// the browser only renders SVG from a blob typed `image/svg+xml`) and the
/// `<img>` loads its URL, so `load` / `error` and the natural size behave
/// as for any src, with no base64 round trip.
pub(crate) fn create_bytes(b: &mut WebBackend, bytes: &[u8], alt: Option<&str>) -> Node {
    let img = img_element(b);
    let _ = img.set_attribute(BYTES_ATTR, "");
    BYTES_IMAGES.with(|n| n.set(n.get() + 1));
    show_bytes(&img, bytes);
    if let Some(a) = alt {
        let _ = img.set_attribute("alt", a);
    }
    img.unchecked_into::<Node>()
}

pub(crate) fn update_bytes(node: &Node, bytes: &[u8]) {
    if let Ok(el) = node.clone().dyn_into::<web_glue::dom::Element>() {
        show_bytes(&el, bytes);
    }
}

/// Point `img` at a fresh Blob URL for `bytes` and revoke the one it
/// showed. The previous URL's load is abandoned by the `src` change, so
/// nothing reads it again; the decoded bitmap on screen stays until the
/// new one loads. The new URL is not revoked on `load`: a `load` queued
/// for the previous URL can arrive after the `src` change, before the
/// browser has fetched the new one.
fn show_bytes(img: &web_glue::dom::Element, bytes: &[u8]) {
    let previous = img.get_attribute("src");
    let _ = img.remove_attribute(REPLAYED_ATTR);
    match crate::assets::blob_url_for(bytes, image_src::sniff_image_mime(bytes)) {
        Some(url) => {
            let _ = img.set_attribute("src", &url);
        }
        None => {
            // `Blob` / `createObjectURL` refused (out of memory): fail the
            // image like an undecodable src, on a microtask as in `apply_src`.
            let _ = img.remove_attribute("src");
            let img = img.clone();
            runtime_shared::schedule_microtask(move || {
                if let Ok(ev) = web_glue::dom::Event::new("error") {
                    let _ = img.dispatch_event(&ev);
                }
            });
        }
    }
    if let Some(prev) = previous.filter(|p| p.starts_with("blob:")) {
        let _ = web_glue::dom::Url::revoke_object_url(&prev);
    }
}

/// Revoke the Blob URL of every bytes `<img>` in the released subtree at
/// `node` (itself included). Without it the last frame's blob would live
/// until the page unloads.
pub(crate) fn release_bytes_under(node: &Node) {
    if BYTES_IMAGES.with(|n| n.get()) == 0 {
        return;
    }
    let Ok(root) = node.clone().dyn_into::<web_glue::dom::Element>() else {
        return;
    };
    let selector = format!("img[{BYTES_ATTR}]");
    let mut found = Vec::new();
    if root.matches(&selector).unwrap_or(false) {
        found.push(root.clone());
    }
    if let Ok(list) = root.query_selector_all(&selector) {
        for i in 0..list.length() {
            if let Some(el) = list.item(i).and_then(|n| n.dyn_into::<web_glue::dom::Element>().ok()) {
                found.push(el);
            }
        }
    }
    for img in found {
        if let Some(src) = img.get_attribute("src").filter(|s| s.starts_with("blob:")) {
            let _ = web_glue::dom::Url::revoke_object_url(&src);
        }
        let _ = img.remove_attribute("src");
        let _ = img.remove_attribute(BYTES_ATTR);
        BYTES_IMAGES.with(|n| n.set(n.get().saturating_sub(1)));
    }
}

/// A fresh `<img>`, or the server-rendered one hydration adopts.
fn img_element(b: &mut WebBackend) -> web_glue::dom::Element {
    // Hydration adoption — see `text_input::create` for the rationale.
    if let Some(el) = b.hydrate_next("img") {
        el
    } else {
        let fresh = b
            .doc
            .create_element("img")
            .expect("create_element img failed");
        let node: Node = fresh.clone().unchecked_into();
        b.hydrate_note_fresh(&node);
        fresh
    }
}

pub(crate) fn update_src(b: &WebBackend, node: &Node, src: &str) {
    if let Ok(el) = node.clone().dyn_into::<web_glue::dom::Element>() {
        apply_src(b, &el, src);
    }
}

/// Install an `on_load` handler: fire the framework's [`ImageLoadHandler`]
/// with the decoded bitmap's natural dimensions.
///
/// The `<img>` may already be complete by the time the media handler
/// installs this (a hydrated SSR `<img>` loaded before the wasm booted; a cached
/// image is complete synchronously), so we check
/// `HtmlImageElement::complete()` up front and fire — if the `load` event
/// already fired we would otherwise drop it. If it is merely queued (the
/// cached case), [`take_replayed`] drops it so `on_load` fires once.
/// `complete && naturalWidth > 0` distinguishes a decoded image from
/// a still-loading or errored one. The `<img>` owns the closure (see
/// `glue_dom::listen_for_element_lifetime`) — same pattern as touch/hover.
///
/// The already-decoded fire is **deferred to a microtask** rather than
/// invoked inline. This install runs from inside the vocabulary's image
/// handler (`handlers/media.rs`) while the backend `RefCell` is
/// `borrow_mut`'d; a user `on_load` that writes a signal a reactive style
/// depends on would re-enter that same borrow through the style effect
/// and panic ("RefCell already borrowed"). Deferring also matches the browser: a cached
/// `<img>`'s real `load` event dispatches as a queued task, never inline.
pub(crate) fn install_load(node: &Node, handler: ImageLoadHandler) {
    let Ok(img) = node.clone().dyn_into::<HtmlImageElement>() else {
        return;
    };
    // Already decoded before we could attach — notify on a microtask
    // (out of the backend borrow, and consistent with async `load`).
    if img.complete() && img.natural_width() > 0 {
        let event = ImageLoadEvent {
            width: img.natural_width() as f32,
            height: img.natural_height() as f32,
        };
        mark_replayed(&img);
        let handler = handler.clone();
        runtime_shared::schedule_microtask(move || handler(&event));
        // Still attach the listener: a reactive `src` swap loads a new
        // bitmap and re-fires `load`, which should re-notify.
    }
    let img_for_cb = img.clone();
    crate::glue_dom::listen_for_element_lifetime(&img, "load", Default::default(), move |_| {
        if take_replayed(&img_for_cb) {
            return;
        }
        handler(&ImageLoadEvent {
            width: img_for_cb.natural_width() as f32,
            height: img_for_cb.natural_height() as f32,
        });
    });
}

/// Records that `install_load`/`install_error` already replayed the
/// current `src`'s outcome. `complete` can't tell "the event already
/// fired" from "the event is queued": an image in the browser's
/// list of available images (the same URL decoded earlier in the page,
/// e.g. the second row of a list showing one avatar) is `complete`
/// synchronously after `src` is set, yet its `load` is still a queued
/// task. Without this the replay AND that queued event both reached the
/// handler — `on_load` twice. The listener drops the one event whose
/// `src` matches the replay; any write to `src` clears the record.
const REPLAYED_ATTR: &str = "data-src-replayed";

fn mark_replayed(img: &HtmlImageElement) {
    if let Some(src) = img.get_attribute("src") {
        let _ = img.set_attribute(REPLAYED_ATTR, &src);
    }
}

fn take_replayed(img: &HtmlImageElement) -> bool {
    let Some(replayed) = img.get_attribute(REPLAYED_ATTR) else {
        return false;
    };
    let _ = img.remove_attribute(REPLAYED_ATTR);
    img.get_attribute("src").as_deref() == Some(replayed.as_str())
}

/// Install an `on_error` handler: fire the framework's
/// [`ImageErrorHandler`] when the `<img>` fails to load/decode. Mirrors
/// [`install_load`], including the already-settled check — a `complete`
/// image with `naturalWidth == 0` has already errored, so notify. The
/// already-errored fire is deferred to a microtask for the same reason
/// as `install_load`: this runs inside the backend `borrow_mut`, and a
/// user `on_error` writing a style-affecting signal would re-enter it.
pub(crate) fn install_error(node: &Node, handler: ImageErrorHandler) {
    let Ok(img) = node.clone().dyn_into::<HtmlImageElement>() else {
        return;
    };
    // Already errored before we could attach: the browser failed it
    // (complete but no bitmap), or `apply_src` failed it and already
    // dispatched its `error` (`fired:`). A `pending:` failure needs no
    // replay — its dispatch is still queued and reaches the listener below.
    let browser_failed = img.complete() && img.natural_width() == 0 && !img.src().is_empty();
    let src_failed = img
        .get_attribute(SRC_ERROR_ATTR)
        .is_some_and(|s| s.starts_with(FIRED));
    if browser_failed || src_failed {
        if browser_failed {
            mark_replayed(&img);
        }
        let handler = handler.clone();
        runtime_shared::schedule_microtask(move || handler());
    }
    let img_for_cb = img.clone();
    crate::glue_dom::listen_for_element_lifetime(&img, "error", Default::default(), move |_| {
        if take_replayed(&img_for_cb) {
            return;
        }
        handler();
    });
}

/// Swap the `<img alt>` in place when a reactive `alt` source fires.
/// `None` removes the attribute. Mirrors `create`'s alt handling — the
/// alt attribute IS the accessibility text for an image on web.
pub(crate) fn update_alt(node: &Node, alt: Option<&str>) {
    if let Ok(el) = node.clone().dyn_into::<web_glue::dom::Element>() {
        match alt {
            Some(a) => {
                let _ = el.set_attribute("alt", a);
            }
            None => {
                let _ = el.remove_attribute("alt");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_shared::image_src::vectors::{self, Expect};

    fn no_assets(_: AssetId) -> Option<&'static str> {
        None
    }

    /// REGRESSION: `/assets/logo.svg` was rejected on web, so same-origin
    /// apps showed broken images where the browser had loaded them fine.
    /// With no image base set, a root-relative path goes to the browser.
    #[test]
    fn regression_root_relative_src_reaches_the_img_on_web() {
        assert_eq!(resolve_img_src("/assets/logo.svg", no_assets), Ok("/assets/logo.svg"));
        assert_eq!(resolve_img_src(" /uploads/x.png", no_assets), Ok("/uploads/x.png"));
        assert_eq!(
            resolve_img_src("/\\cdn.example.com/x.png", no_assets),
            Err(Unresolved::Rejected(RejectReason::Relative)),
            "browsers read /\\host as scheme-relative"
        );
    }

    /// A document-relative path would resolve against the current route,
    /// and the forms below mean nothing on native; none reaches the `<img>`.
    #[test]
    fn document_relative_and_browser_only_srcs_are_rejected() {
        for src in ["logo.png", "./logo.png", "../x.png"] {
            assert_eq!(
                resolve_img_src(src, no_assets),
                Err(Unresolved::Rejected(RejectReason::Relative)),
                "{src}"
            );
        }
        // The other forms only a browser could read.
        assert_eq!(
            resolve_img_src("//cdn.example.com/x.png", no_assets),
            Err(Unresolved::Rejected(RejectReason::SchemeRelative))
        );
        for src in ["blob:https://example.com/0f2c", "file:///tmp/x.png", "ftp://a.io/x.png"] {
            assert_eq!(
                resolve_img_src(src, no_assets),
                Err(Unresolved::Rejected(RejectReason::UnsupportedScheme)),
                "{src}"
            );
        }
    }

    #[test]
    fn remote_and_data_pass_through() {
        assert_eq!(resolve_img_src("https://x.io/a.png", no_assets), Ok("https://x.io/a.png"));
        assert_eq!(resolve_img_src("HTTP://x.io/a.png", no_assets), Ok("HTTP://x.io/a.png"));
        assert_eq!(
            resolve_img_src(vectors::SVG_2X1_PERCENT, no_assets),
            Ok(vectors::SVG_2X1_PERCENT)
        );
    }

    /// `asset://` was matched case-sensitively and an unregistered id fell
    /// through to the browser as the literal sentinel.
    #[test]
    fn assets_resolve_case_insensitively_and_unregistered_ids_fail() {
        let table = |id: AssetId| (id == AssetId(7)).then_some("/assets/images/logo.png");
        assert_eq!(resolve_img_src("asset://7", table), Ok("/assets/images/logo.png"));
        assert_eq!(resolve_img_src("ASSET://7", table), Ok("/assets/images/logo.png"));
        assert_eq!(resolve_img_src("asset://8", table), Err(Unresolved::UnregisteredAsset(8)));
        assert_eq!(
            resolve_img_src("asset://x", table),
            Err(Unresolved::Rejected(RejectReason::BadAssetId))
        );
    }

    /// Every conformance vector: an `Errors` vector either never reaches
    /// the `<img>` or is a `data:` URI the browser fails to decode (that
    /// half is checked against a real browser in `tests.rs`); a `Loads`
    /// vector reaches it unchanged.
    #[test]
    fn conformance_vectors_resolve_per_contract() {
        for &(src, expect) in vectors::SYNC {
            match (resolve_img_src(src, no_assets), expect) {
                (Ok(url), Expect::Loads { .. }) => assert_eq!(url, src),
                (Ok(url), Expect::Errors) => {
                    assert!(url.to_ascii_lowercase().starts_with("data:"), "{src:?} reached <img>")
                }
                (Err(_), Expect::Errors) => {}
                (got, want) => panic!("{src:?}: {got:?}, want {want:?}"),
            }
        }
    }
}
