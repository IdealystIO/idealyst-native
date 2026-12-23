//! `image()` `src` in server-rendered HTML — the `docs/image-src.md`
//! contract, SSR half. SSR fires no events; what it owes the client is an
//! `<img>` whose `src` the browser can load, or no `src` at all for a
//! src that fails on every backend (the hydrating client then fails the
//! same `<img>` and fires `on_error`).

use runtime_shared::assets::{Asset, AssetId, AssetSource};
use runtime_shared::image_src::{classify, vectors, ImageSrc};
use runtime_vocabulary::builders::{image, view};

const PNG_1X1: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
];

fn img_html(build: impl FnOnce() -> runtime_scene::Element) -> String {
    backend_ssr::newcore::render_path("/", build).html
}

/// REGRESSION: an `image_asset(..)` rendered `<img src="asset://N">` —
/// the framework's internal sentinel, which no browser can load, so the
/// first paint showed a broken image until hydration rewrote it.
#[test]
fn regression_ssr_does_not_leak_asset_sentinel() {
    let html = img_html(|| {
        view()
            .child(image().asset(Asset::new(AssetId(11), AssetSource::Bundled { path: "images/logo.png" })))
            .child(image().asset(Asset::new(
                AssetId(12),
                AssetSource::Embedded { bytes: PNG_1X1, extension: "png" },
            )))
            .child(image().asset(Asset::new(
                AssetId(13),
                AssetSource::Remote { url: "https://cdn.example.com/x.png" },
            )))
            .build()
    });
    assert!(!html.contains("asset://"), "{html}");
    // Bundled: root-absolute, the same URL the live web build uses.
    assert!(html.contains(r#"<img src="/assets/images/logo.png""#), "{html}");
    // Embedded: no served file, so its bytes are inlined.
    let data = css::data_uri("image/png", PNG_1X1);
    assert!(html.contains(&format!(r#"<img src="{data}""#)), "{html}");
    assert!(html.contains(r#"<img src="https://cdn.example.com/x.png""#), "{html}");
}

/// A src that fails everywhere gets no `src` attribute — never its raw
/// text, which a browser would resolve against the page.
#[test]
fn regression_ssr_rejected_src_has_no_src_attribute() {
    let html = img_html(|| {
        view()
            .child(image().src("attachments/abc").alt("a"))
            .child(image().src("asset://424242").alt("b"))
            .build()
    });
    assert!(html.contains(r#"<img alt="a">"#), "{html}");
    assert!(html.contains(r#"<img alt="b">"#), "{html}");
}

/// REGRESSION: a root-relative `src` (`/assets/logo.svg`) rendered with no
/// `src`, so a same-origin image the browser had always loaded was broken.
/// With no image base set it is emitted unchanged, as the web backend
/// hands it to `<img>`, so hydration agrees.
#[test]
fn regression_ssr_root_relative_src_is_emitted() {
    let html = img_html(|| image().src("/assets/logo.svg").alt("a").build());
    assert!(html.contains(r#"<img src="/assets/logo.svg""#), "{html}");
}

/// Every conformance vector: `http(s)`/`data:` reach the HTML unchanged
/// (the browser decodes, and fails, a bad `data:` payload itself); every
/// other `Errors` vector renders with no `src`.
#[test]
fn ssr_conformance_vectors() {
    for &(src, _expect) in vectors::SYNC {
        let html = img_html(|| image().src(src).alt("x").build());
        match classify(src) {
            ImageSrc::Data(_) | ImageSrc::Remote(_) => {
                assert!(html.contains(&format!(r#"src="{src}""#)), "{src:?}: {html}")
            }
            ImageSrc::Asset(_) | ImageSrc::Rejected(_) => {
                assert!(!html.contains("src="), "{src:?}: {html}")
            }
        }
    }
}

/// #3859: an image's responsive sources, loading hints and intrinsic size
/// are in the server's HTML. The browser picks from `srcset` before any
/// wasm runs, a lazy image below the fold isn't fetched at first paint,
/// and `width`/`height` reserve the space, so nothing moves when it loads.
/// A candidate that fails the source contract is left out of `srcset`,
/// as a bad `src` is left off the tag.
#[test]
fn regression_ssr_image_emits_srcset_loading_and_intrinsic_size() {
    use runtime_shared::{FetchPriority, ImageLoading, ImageSrcSet};
    let html = img_html(|| {
        view()
            .child(
                image()
                    .src("https://img.test/a-400.jpg")
                    .alt("Hero")
                    .srcset(
                        ImageSrcSet::new()
                            .width("https://img.test/a-400.jpg", 400)
                            .width("https://img.test/a 800.jpg", 800)
                            .width("relative/a-1600.jpg", 1600)
                            .sizes("(min-width: 900px) 50vw, 100vw"),
                    )
                    .loading(ImageLoading::Lazy)
                    .fetch_priority(FetchPriority::Low)
                    .intrinsic_size((1600, 900)),
            )
            .child(image().src("https://img.test/plain.jpg").alt("Plain"))
            .build()
    });
    for attr in [
        r#"srcset="https://img.test/a-400.jpg 400w, https://img.test/a%20800.jpg 800w""#,
        r#"sizes="(min-width: 900px) 50vw, 100vw""#,
        r#"loading="lazy""#,
        r#"fetchpriority="low""#,
        r#"width="1600""#,
        r#"height="900""#,
    ] {
        assert!(html.contains(attr), "missing {attr}: {html}");
    }
    assert!(!html.contains("relative/a-1600"), "a rejected candidate must not reach the HTML: {html}");
    assert!(
        html.contains(r#"<img src="https://img.test/plain.jpg" alt="Plain">"#),
        "an image with no hints carries none: {html}"
    );
}
