//! `TextOps::font_metrics` for the DOM backend.
//!
//! The advance and line height come from a hidden probe `<span>` laid out
//! by the browser with the same `font-family` value the text primitive's
//! CSS writes (`css::font_family_css_value`) and `line-height: normal`, so
//! they are what a `text` in that font lays out at. The ascent and descent
//! come from a canvas `measureText`, which reports the face's own
//! (`fontBoundingBoxAscent` / `Descent`). The browser resolves the stack
//! itself and doesn't say which face it picked, so `resolved_family` is the
//! CSS value as written.
//!
//! `document.fonts` fires `loadingdone` when a web font arrives;
//! [`install_fonts_listener`] turns that into
//! `runtime_shared::backend::fonts_changed`, so a signal answered from the
//! fallback face is answered again from the real one.

use std::cell::RefCell;

use runtime_shared::{FontMetrics, FontSpec, FontStyle};

web_glue::import! {
    /// Measure `font` (a CSS `font-family` value) at `size` px: writes
    /// `"advance,line_height,ascent,descent,mono"` to `o`, or `""` with no
    /// document.
    fn js_font_metrics(fp: usize, fl: usize, size: f64, weight: u32, italic: u32, o: usize) =
        "(fp, fl, size, weight, italic, o) => { \
           if (typeof document === 'undefined' || !document.body) { G.retStr('', o); return; } \
           const fam = G.str(fp, fl); \
           let p = globalThis.__iyFontProbe; \
           if (!p) { p = document.createElement('span'); p.setAttribute('aria-hidden', 'true'); \
             p.style.cssText = 'position:absolute;left:-100000px;top:0;visibility:hidden;' + \
               'white-space:pre;line-height:normal;letter-spacing:normal;padding:0;border:0;margin:0'; \
             globalThis.__iyFontProbe = p; } \
           if (!p.isConnected) document.body.appendChild(p); \
           p.style.fontFamily = fam; p.style.fontSize = size + 'px'; \
           p.style.fontWeight = String(weight); p.style.fontStyle = italic ? 'italic' : 'normal'; \
           p.textContent = 'M'.repeat(100); const m = p.getBoundingClientRect(); \
           p.textContent = 'i'.repeat(100); const i = p.getBoundingClientRect().width; \
           p.textContent = ''; \
           const c = (globalThis.__iyFontCtx ||= document.createElement('canvas').getContext('2d')); \
           c.font = (italic ? 'italic ' : '') + weight + ' ' + size + 'px ' + fam; \
           const t = c.measureText('M'); \
           G.retStr([m.width / 100, m.height, t.fontBoundingBoxAscent || 0, \
             t.fontBoundingBoxDescent || 0, Math.abs(i - m.width) < 0.5 ? 1 : 0].join(','), o); }";

    /// `document.fonts`, or 0 where there is none.
    fn js_document_fonts() -> u32 =
        "() => (typeof document !== 'undefined' && document.fonts) ? G.add(document.fonts) : 0";
}

/// The metrics of `spec` as the browser lays its text out.
pub(crate) fn font_metrics(spec: &FontSpec) -> Option<FontMetrics> {
    let family = css::font_family_css_value(&spec.family);
    let (fp, fl) = web_glue::string::abi(&family);
    let weight: u32 = css::font_weight_css(spec.weight).parse().unwrap_or(400);
    let italic = u32::from(spec.style == FontStyle::Italic);
    let out = web_glue::string::receive(|o| unsafe {
        js_font_metrics(fp, fl, f64::from(spec.size), weight, italic, o)
    });
    parse(&out, family)
}

/// Parse the probe's `"advance,line_height,ascent,descent,mono"`.
fn parse(out: &str, family: String) -> Option<FontMetrics> {
    let v: Vec<f32> = out.split(',').map(|s| s.parse().ok()).collect::<Option<_>>()?;
    let [advance, line_height, ascent, descent, mono] = v[..] else { return None };
    // No layout (a detached document) measures 0: not an answer.
    if advance <= 0.0 || line_height <= 0.0 {
        return None;
    }
    Some(FontMetrics::new(advance, line_height, ascent, descent, mono != 0.0, family))
}

thread_local! {
    static FONTS_LISTENER: RefCell<Option<web_glue::dom::Listener>> = const { RefCell::new(None) };
}

/// Ask every `font_metrics` signal again when a web font finishes loading
/// (`document.fonts` `loadingdone`), then flush. Called once by `start`.
pub(crate) fn install_fonts_listener() {
    let raw = unsafe { js_document_fonts() };
    if raw == 0 {
        return;
    }
    let fonts = unsafe { web_glue::JsValue::from_raw(raw) };
    let listener = crate::glue_dom::listen(
        &fonts,
        "loadingdone",
        web_glue::dom::ListenerOptions::default(),
        |_| {
            runtime_shared::backend::fonts_changed();
            crate::newcore::schedule_flush();
        },
    );
    FONTS_LISTENER.with(|l| *l.borrow_mut() = Some(listener));
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_bindgen_test::wasm_bindgen_test;

    #[wasm_bindgen_test]
    fn parse_reads_the_probe_answer() {
        let m = parse("7.5,15,11.6,3.4,1", "monospace".into()).unwrap();
        assert_eq!((m.advance, m.line_height, m.ascent, m.descent), (7.5, 15.0, 11.6, 3.4));
        assert!(m.monospace);
        assert_eq!(m.resolved_family, "monospace");
        assert!(parse("", "x".into()).is_none(), "no document");
        assert!(parse("0,0,0,0,0", "x".into()).is_none(), "nothing laid out");
    }
}
