//! The `Svg` leaf for backends whose `image()` draws SVG: Windows and the
//! GPU backend (`render-wgpu`, with the `gpu` feature).
//!
//! Both backends already draw SVG for `image()` (the `docs/image-src.md`
//! contract: SVG on every backend, rasterized by resvg at the size it is
//! displayed and the screen's pixel density, re-rasterized when either
//! changes). So an `Svg` there is one image node whose `src` is the markup
//! as a `data:image/svg+xml,` URI: crispness across DPI changes and the
//! aspect-fit (`Contain`, the image default and SVG's `xMidYMid meet`)
//! come from the image path rather than a second rasterizer in this crate.
//! The output matches the vector leaves: resvg draws every filter and mask
//! the Core Graphics and Android painters draw.
//!
//! The markup is also parsed here, so `on_error` carries the parser's
//! message (the image path reports only that decoding failed) and the
//! handle can answer `intrinsic_size`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use resvg::usvg;
use runtime_shared::accessibility::AccessibilityProps;
use runtime_vocabulary::caps::ImageOps;

use crate::SvgProps;

runtime_tls::thread_local! {
    /// Intrinsic size of each mounted `Svg`, by the backend's node key,
    /// from its last successful parse. The handle reads it; teardown
    /// removes it.
    static INTRINSIC: RefCell<HashMap<usize, (f32, f32)>> = RefCell::new(HashMap::new());
}

/// Build the image node for one `Svg` payload and bind its markup. `key`
/// names a node stably for its lifetime (its id, or its address).
pub(crate) fn build<H: ImageOps + 'static>(
    props: &Rc<SvgProps>,
    backend: &Rc<RefCell<H>>,
    key: fn(&H::Node) -> usize,
) -> H::Node {
    // Created with the current markup (read untracked: the effect below is
    // what subscribes), so the node never holds an empty `src` — the image
    // path rejects one with a dev warning.
    let initial = data_uri(&runtime_world::untrack(|| (props.markup)()));
    let node = backend.borrow_mut().create_image(&initial, None, &AccessibilityProps::default());
    let id = key(&node);

    // Reactive markup. A parse failure keeps the image that was showing
    // (a transient bad string should not blank a working image) and routes
    // the parser's message to `on_error`. Re-pointing the node at the same
    // URI is free: the backend ignores a `src` it already shows.
    let props = props.clone();
    let backend_for_effect = backend.clone();
    let node_for_effect = node.clone();
    runtime_world::effect(move || {
        let markup = (props.markup)();
        match usvg::Tree::from_str(&markup, &usvg::Options::default()) {
            Ok(tree) => {
                let size = tree.size();
                INTRINSIC.with(|m| m.borrow_mut().insert(id, (size.width(), size.height())));
                backend_for_effect.borrow_mut().update_image_src(&node_for_effect, &data_uri(&markup));
                if let Some(cb) = &props.on_load {
                    cb();
                }
            }
            Err(e) => {
                if let Some(cb) = &props.on_error {
                    cb(e.to_string());
                }
            }
        }
    });
    runtime_vocabulary::style_attach::on_teardown(move || {
        INTRINSIC.with(|m| m.borrow_mut().remove(&id));
    });
    node
}

/// The intrinsic size recorded for the node under `key`.
pub(crate) fn intrinsic_size(key: usize) -> Option<(f32, f32)> {
    INTRINSIC.with(|m| m.borrow().get(&key).copied())
}

/// `data:image/svg+xml,` + the markup, percent-encoded (every byte outside
/// RFC 3986's unreserved set), the form `docs/image-src.md` lists.
pub(crate) fn data_uri(markup: &str) -> String {
    let mut out = String::with_capacity(19 + markup.len() * 3);
    out.push_str("data:image/svg+xml,");
    for b in markup.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The URI must survive `image_policy`'s percent-decoding byte-exact,
    /// including the characters SVG markup is made of (`<`, `"`, `#`, `%`,
    /// spaces, non-ASCII).
    #[test]
    fn data_uri_percent_encodes_everything_outside_unreserved() {
        let uri = data_uri(r##"<svg a="#f00">é 50%</svg>"##);
        assert_eq!(uri, "data:image/svg+xml,%3Csvg%20a%3D%22%23f00%22%3E%C3%A9%2050%25%3C%2Fsvg%3E");
    }
}
