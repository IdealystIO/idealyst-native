//! Web: the Badging API (`navigator.setAppBadge`), which browsers show only
//! for an installed web app, and the page's favicon.

use crate::{Attention, Badge, Capability, Icon};

web_glue::import! {
    // 1 when the page has the Badging API.
    fn js_has_badging() -> u32 =
        "() => typeof navigator !== 'undefined' && typeof navigator.setAppBadge === 'function' ? 1 : 0";
    // -1 clears, 0 is a dot, n a count. A refusal (not installed, no
    // permission) rejects the promise: caught, since there is nothing to do.
    fn js_set_badge(n: i32) =
        "(n) => { const p = n < 0 ? navigator.clearAppBadge() : n === 0 ? navigator.setAppBadge() \
           : navigator.setAppBadge(n); if (p && p.catch) p.catch(() => {}); }";
    // 1 when there is a document to carry a favicon.
    fn js_has_document() -> u32 = "() => typeof document !== 'undefined' ? 1 : 0";
    // Draw the pixels into a canvas and point every icon link at its PNG,
    // keeping each link's own href to put back (a link the page did not have
    // is made, and marked to be removed).
    fn js_set_icon(p: usize, l: usize, w: u32, h: u32) =
        "(p, l, w, h) => { \
           const px = new Uint8ClampedArray(G.u8().slice(p >>> 0, (p >>> 0) + (l >>> 0))); \
           const c = document.createElement('canvas'); c.width = w; c.height = h; \
           c.getContext('2d').putImageData(new ImageData(px, w, h), 0, 0); \
           const url = c.toDataURL('image/png'); \
           let links = [...document.querySelectorAll('link[rel~=\"icon\"]')]; \
           if (links.length === 0) { const k = document.createElement('link'); k.rel = 'icon'; \
             k.dataset.appIconOriginal = ''; document.head.appendChild(k); links = [k]; } \
           for (const k of links) { if (k.dataset.appIconOriginal === undefined) \
             k.dataset.appIconOriginal = k.getAttribute('href') || ''; k.href = url; } }";
    fn js_restore_icon() =
        "() => { for (const k of document.querySelectorAll('link[data-app-icon-original]')) { \
           const o = k.dataset.appIconOriginal; delete k.dataset.appIconOriginal; \
           if (o) k.setAttribute('href', o); else k.remove(); } }";
}

pub(crate) fn set_badge(badge: Option<Badge>) {
    if !supports(Capability::Badge) {
        return;
    }
    let n = match badge {
        None => -1,
        Some(Badge::Dot) => 0,
        Some(Badge::Count(n)) => n.min(i32::MAX as u32) as i32,
    };
    unsafe { js_set_badge(n) }
}

pub(crate) fn set_icon(icon: Option<&Icon>) {
    if !supports(Capability::Icon) {
        return;
    }
    match icon {
        Some(icon) => unsafe {
            js_set_icon(icon.rgba().as_ptr() as usize, icon.rgba().len(), icon.width(), icon.height())
        },
        None => unsafe { js_restore_icon() },
    }
}

/// The system draws the badge itself here.
pub(crate) fn set_badge_image(_image: Option<Icon>) {}

pub(crate) fn supports(capability: Capability) -> bool {
    match capability {
        Capability::Badge | Capability::BadgeDot => unsafe { js_has_badging() != 0 },
        Capability::Icon => unsafe { js_has_document() != 0 },
        Capability::BadgeImage | Capability::Progress | Capability::Attention => false,
    }
}

/// No progress bar on the icon here.
pub(crate) fn set_progress(_fraction: Option<f32>) {}

/// Nothing to ask the reader's attention with here.
pub(crate) fn request_attention(_kind: Attention) {}

pub(crate) fn is_focused() -> bool {
    false
}
