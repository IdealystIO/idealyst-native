//! `svg-filters` — the `svg` SDK's filters next to a reference.
//!
//! Each row draws one SVG twice: on the left through `svg::Svg` (on iOS and
//! Android the native vector walker, whose filter layers are rasterized and
//! blurred by the SDK), on the right through `image()` with the same markup
//! as a `data:` URI (resvg on iOS and Android, the browser on web). The two
//! should match: the glow and the shadow present, the same size and
//! softness, nothing clipped at the region's edge. The last row's filter
//! (`feColorMatrix`) is one the native walker doesn't draw, so its left copy
//! renders unfiltered (in colour) while resvg greys it.

use runtime_core::{stylesheet, ui, AlignItems, Color, Element, FlexDirection, IntoElement, Length};

/// LumiTask's launch logo: a check mark whose glow is the stroke blurred
/// (stdDeviation 6) and merged under the sharp stroke. The same markup is
/// the svg crate's planner and walker test fixture.
const CHECK_GLOW: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="120" viewBox="0 0 120 120">
        <defs>
            <filter id="glow">
                <feGaussianBlur in="SourceGraphic" stdDeviation="6" result="blur"/>
                <feMerge>
                    <feMergeNode in="blur"/>
                    <feMergeNode in="SourceGraphic"/>
                </feMerge>
            </filter>
        </defs>
        <path d="M30 62 L52 84 L92 38" fill="none" stroke="#34d399" stroke-width="10"
              stroke-linecap="round" stroke-linejoin="round" filter="url(#glow)"/>
    </svg>"##;

/// The drop-shadow recipe: a blurred, offset silhouette tinted by a flood,
/// under the shape.
const DROP_SHADOW: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="120" viewBox="0 0 120 120">
        <defs>
            <filter id="shadow" x="-30%" y="-30%" width="160%" height="160%">
                <feGaussianBlur in="SourceAlpha" stdDeviation="4"/>
                <feOffset dx="4" dy="6" result="offset"/>
                <feFlood flood-color="#1e293b" flood-opacity="0.5"/>
                <feComposite in2="offset" operator="in"/>
                <feMerge><feMergeNode/><feMergeNode in="SourceGraphic"/></feMerge>
            </filter>
        </defs>
        <rect x="25" y="25" width="64" height="64" rx="14" fill="#6366f1" filter="url(#shadow)"/>
    </svg>"##;

/// A filter outside the native set: the left copy renders unfiltered.
const UNSUPPORTED: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="120" viewBox="0 0 120 120">
        <defs><filter id="grey"><feColorMatrix type="saturate" values="0"/></filter></defs>
        <circle cx="60" cy="60" r="40" fill="#f97316" filter="url(#grey)"/>
    </svg>"##;

stylesheet! {
    pub Screen<()> {
        base(_t) {
            flex_grow: 1.0,
            padding: 16,
            gap: 16,
            background: Color("#ffffff".into()),
        }
    }
}

stylesheet! {
    pub Row<()> {
        base(_t) {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            gap: 16,
        }
    }
}

stylesheet! {
    pub Tile<()> {
        base(_t) {
            width: Length::Px(120.0),
            height: Length::Px(120.0),
            background: Color("#f8fafc".into()),
        }
    }
}

/// `data:image/svg+xml,` + the markup, percent-encoded (`docs/image-src.md`).
fn data_uri(markup: &str) -> String {
    let mut out = String::from("data:image/svg+xml,");
    for b in markup.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// One drawing: the svg SDK on the left, `image()` on the right.
#[runtime_core::component]
fn Comparison(label: String, markup: &'static str) -> Element {
    ui! {
        view {
            text { label }
            view(style = Row()) {
                view(style = Tile()) {
                    { svg::Svg(svg::SvgProps {
                        markup: svg::markup(markup),
                        on_load: None,
                        on_error: None,
                    })
                    .into_element() }
                }
                image(src = data_uri(markup), style = Tile())
            }
        }
    }
}

pub fn app() -> Element {
    ui! {
        scroll_view {
            view(style = Screen(), safe_area = runtime_core::SafeAreaSides::TOP) {
                text { "Left: svg SDK. Right: image() (resvg / browser)." }
                Comparison(label = "feGaussianBlur + feMerge (glow)".to_string(), markup = CHECK_GLOW)
                Comparison(label = "Drop shadow (blur, offset, flood, composite in)".to_string(), markup = DROP_SHADOW)
                Comparison(label = "feColorMatrix (not drawn natively: left stays orange)".to_string(), markup = UNSUPPORTED)
            }
        }
    }
}

/// The Android wrapper's entry (see `examples/README.md`).
pub fn scene_app() -> Element {
    app()
}

/// Register the `svg` handler. An unregistered payload panics at realize.
pub fn register_scene_extensions<H>(registry: &mut runtime_scene::Registry<H>)
where
    H: runtime_vocabulary::caps::ExternalOps + runtime_vocabulary::style_attach::StyleServices + 'static,
{
    // On web `svg::register` is `WebBackend`-concrete, while this seam is
    // generic over the backend; the web boot always passes the web registry.
    #[cfg(target_arch = "wasm32")]
    {
        let any: &mut dyn std::any::Any = registry;
        if let Some(web) = any.downcast_mut::<runtime_scene::Registry<backend_web::WebBackend>>() {
            svg::register(web);
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    svg::register(registry);
}
