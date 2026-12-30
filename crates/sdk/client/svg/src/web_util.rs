//! Pure wasm32 DOM helpers for the web leg: writing the markup into the
//! wrapper ([`set_svg_markup`]) and intrinsic-size introspection off the
//! mounted wrapper. Kept as its own module so the DOM work stays
//! framework-free (web-glue handles only, no scene/world types).

use std::any::Any;
use web_glue::dom::{Element, Node};
use web_glue::JsCast;

web_glue::import! {
    // Parse the markup into an inert `<template>` (the HTML parser
    // `innerHTML` uses, so the same markup parses the same way, but
    // nothing in it runs, loads or fires), strip it to what
    // `set_svg_markup` documents, then move it into the wrapper's shadow
    // root, attached on first use and reused after.
    fn js_set_svg_markup(el: u32, p: usize, l: usize) = r#"(el, p, l) => {
        const SVG = 'http://www.w3.org/2000/svg';
        const t = document.createElement('template');
        t.innerHTML = G.str(p, l);
        const scheme = (v) => {
            const m = /^([a-z][a-z0-9+.-]*):/.exec(v.replace(/[\u0000-\u0020]/g, '').toLowerCase());
            return m ? m[1] : null;
        };
        const hrefOk = (tag, v) => {
            const s = scheme(v);
            if (s === null || s === 'http' || s === 'https') return true;
            if (tag === 'a') return s === 'mailto' || s === 'tel' || s === 'sms';
            return (tag === 'image' || tag === 'feimage') && s === 'data'
                && /^data:image\//i.test(v.replace(/[\u0000-\u0020]/g, ''));
        };
        const clean = (parent) => {
            for (const c of Array.from(parent.childNodes)) {
                if (c.nodeType === 3 || c.nodeType === 4 || c.nodeType === 8) continue;
                if (c.nodeType !== 1 || c.namespaceURI !== SVG) { c.remove(); continue; }
                const tag = c.localName.toLowerCase();
                if (tag === 'script' || tag === 'foreignobject') { c.remove(); continue; }
                if (tag === 'animate' || tag === 'set') {
                    const target = (c.getAttribute('attributeName') || '').trim().toLowerCase().replace(/^.*:/, '');
                    if (target === 'href' || target.startsWith('on')) { c.remove(); continue; }
                }
                for (const a of Array.from(c.attributes)) {
                    const name = a.localName.toLowerCase();
                    if (name.startsWith('on') || (name === 'href' && !hrefOk(tag, a.value))) {
                        c.removeAttributeNode(a);
                    }
                }
                clean(c);
            }
        };
        clean(t.content);
        const w = G.get(el);
        (w.shadowRoot || w.attachShadow({ mode: 'open' })).replaceChildren(t.content);
    }"#;
}

/// Write `markup` into the wrapper as SVG the page can't be attacked
/// through. Markup is often data (an uploaded avatar, a generated chart),
/// and set as `innerHTML` an `onload`, an `<image onerror>` or an HTML
/// `<img onerror>` beside the `<svg>` ran script in the app's page, where
/// the native renderers (usvg) run nothing.
///
/// The markup parses as `innerHTML` would, in an inert `<template>`, and
/// keeps everything in the SVG namespace except:
/// - any element outside the SVG namespace (HTML such as `<img>`,
///   `<iframe>` or `<style>` beside or inside the `<svg>`), with its
///   contents;
/// - `<script>` and `<foreignObject>` (which holds HTML), with their
///   contents;
/// - an `<animate>` or `<set>` that targets `href` or an `on…` attribute;
/// - every `on…` attribute;
/// - an `href` (or `xlink:href`) other than a relative or fragment URL or
///   `http(s)`. A link (`<a>`) may also be `mailto:`, `tel:` or `sms:`,
///   and an `<image>` or `<feImage>` may be a `data:image/…` URL.
///
/// Text, comments and the SVG's own `<style>` stay. The markup goes into an
/// open shadow root on the wrapper, so that `<style>` styles this SVG only,
/// as usvg scopes it on native; in the page's own DOM its rules styled the
/// whole app, and two SVGs' class rules styled each other. The page's CSS
/// doesn't reach in either, and inherited properties (`color`, for
/// `currentColor`) still do.
pub(crate) fn set_svg_markup(wrapper: &Element, markup: &str) {
    let (p, l) = web_glue::string::abi(markup);
    // SAFETY: `p`/`l` borrow `markup`, alive across the call; the snippet
    // only reads them (`G.str`).
    unsafe { js_set_svg_markup(wrapper.as_js().raw(), p, l) }
}

/// Walk from the type-erased backend node (the wrapper `<div>` as a
/// `web_glue::dom::Node`, the web backend's `Host::Node`) to the first
/// `<svg>` in its shadow root ([`set_svg_markup`]) and read its intrinsic
/// size. This is the whole body
/// of `SvgOps::intrinsic_size` on web, shared by the crate's web ops impls.
pub(crate) fn intrinsic_size_of_node(node: &dyn Any) -> Option<(f32, f32)> {
    let wrapper = node.downcast_ref::<Node>()?;
    let wrapper_el: &Element = wrapper.dyn_ref::<Element>()?;
    let svg = wrapper_el.shadow_root()?.query_selector("svg").ok().flatten()?;
    parse_svg_intrinsic_size(&svg)
}

/// Pull intrinsic dimensions off an `<svg>` element. Prefers viewBox
/// (the conventional way to declare logical extents) and falls back
/// to width/height attributes for simpler markup.
pub(crate) fn parse_svg_intrinsic_size(svg: &Element) -> Option<(f32, f32)> {
    if let Some(vb) = svg.get_attribute("viewBox") {
        // `viewBox = "minX minY width height"`. Comma- or space-
        // separated per the SVG spec.
        let parts: Vec<&str> = vb
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .collect();
        if parts.len() == 4 {
            let w: f32 = parts[2].parse().ok()?;
            let h: f32 = parts[3].parse().ok()?;
            return Some((w, h));
        }
    }
    let w_attr = svg.get_attribute("width")?;
    let h_attr = svg.get_attribute("height")?;
    let w: f32 = strip_unit(&w_attr).parse().ok()?;
    let h: f32 = strip_unit(&h_attr).parse().ok()?;
    Some((w, h))
}

/// Drop a trailing unit suffix (`px`, `pt`, `%`, etc.) from an SVG
/// dimension attribute. Returns the leading numeric portion.
fn strip_unit(s: &str) -> &str {
    let end = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == '+'))
        .unwrap_or(s.len());
    &s[..end]
}
