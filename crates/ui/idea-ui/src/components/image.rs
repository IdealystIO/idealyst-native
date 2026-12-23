//! `Image` — a themed wrapper over the framework's `image` primitive
//! with optional explicit dimensions and circular cropping.
//!
//! ```ignore
//! ui! { Image(src = "https://…/avatar.png", alt = Some("Ada".into()), width = Some(64.0f32), height = Some(64.0f32), rounded = true) }
//!
//! static LOGO: Asset<kinds::Image> = asset!("logo.svg");
//! ui! { Image(src = LOGO, alt = Some("Logo".into())) }
//!
//! // Live frames: a `Signal<Rc<[u8]>>` of encoded bytes.
//! ui! { Image(src = frame, width = Some(270.0f32)) }
//!
//! // Responsive: the browser (or, on native, the framework) picks the
//! // file for the shown width and screen density; the space is reserved
//! // at 1600×900's aspect ratio before anything loads.
//! ui! {
//!     Image(
//!         src = "https://cdn.example/hero-800.jpg",
//!         srcset = Some(ImageSrcSet::new()
//!             .width("https://cdn.example/hero-800.jpg", 800)
//!             .width("https://cdn.example/hero-1600.jpg", 1600)
//!             .sizes("(min-width: 900px) 50vw, 100vw")),
//!         intrinsic_size = Some(ImageSize::new(1600.0, 900.0)),
//!         loading = ImageLoading::Lazy,
//!     )
//! }
//! ```
//!
//! `ui!` routes the PascalCase `Image` tag to this component; the
//! lowercase `image` tag is the framework's raw primitive.
//!
//! Sizing is opt-in: with no `width`/`height` the image takes its
//! natural / flex-given size. `rounded` clips to a circle (pair with
//! equal width/height for a round avatar).

use std::rc::Rc;

use runtime_core::{
    component, component_styles, image_from, Element, FetchPriority, IdealystSchema, ImageLoadEvent, ImageLoading,
    ImageSize, ImageSource, ImageSrcSet, IntoElement, Length, Overflow, Reactive, LiveValue, StyleRules, Tokenized,
};

use crate::theme::IdeaThemeRef;

component_styles! {
    /// The styled sections of [`Image`].
    pub Image<IdeaThemeRef> {
        slot root {
            base(_t) {
                overflow: Overflow::Hidden,
            }
            /// `rounded`: clip to a circle.
            variant rounded {
                #[default]
                off(_t) {}
                on(t) { border_radius: t.radius.pill() }
            }
        }
    }
}

// Reactive-by-default: `#[props]` wraps each scalar-DATA field `T` →
// `Reactive<T>`, except `src`: an `ImageSource` already carries its own
// `Reactive<String>` URL (or a bundled asset), so it is `#[prop(static)]` and a
// `Signal`/`rx!` URL still repaints the image in place. `width`/`height`/`rounded` drive the style sink (`.get()`
// read INSIDE the closure). A live `alt` routes to the primitive's reactive
// `.alt_reactive()` sink (swaps the alt / a11y label in place); a `Static` alt
// is set once. A bare value stays a zero-cost `Static` snapshot.
#[runtime_core::props(styles = ImageStyles)]
#[derive(IdealystSchema)]
pub struct ImageProps {
    /// What to show: a URL (`https://…`, `data:…`, or a root-relative
    /// `/path` resolved against the server base), a bundled
    /// [`Asset`](runtime_core::assets::Asset) from `asset!` /
    /// `embed_asset!`, or encoded bytes (`Rc<[u8]>`). Static or live (a
    /// `Signal`/`rx!` URL, or a `Signal` of bytes: each new frame replaces
    /// the image in place and none is cached — `docs/image-src.md#bytes`).
    #[schema(constraint = "ImageSource — URL string, bundled Asset or encoded bytes (Rc<[u8]>)")]
    #[prop(static)]
    #[prop(example = runtime_core::previews::SAMPLE_IMAGE_URL)]
    pub src: ImageSource,
    /// Accessible description. Maps to `alt` on web.
    #[prop(example = Some(String::from("A sample image")))]
    pub alt: Option<String>,
    /// Explicit width in px. `None` = natural / flex-sized.
    #[prop(example = Some(160.0_f32))]
    pub width: Option<f32>,
    /// Explicit height in px.
    #[prop(example = Some(160.0_f32))]
    pub height: Option<f32>,
    /// Clip to a circle (pill radius).
    pub rounded: bool,
    /// Other files of the same picture at other sizes or densities, for
    /// the shown width and screen density to choose from. A browser picks
    /// itself; native backends show the candidate the framework picks
    /// (`docs/primitives.md`, "Responsive sources"). `None` = `src` only.
    #[schema(constraint = "ImageSrcSet — width (`800w`) or density (`2x`) candidates, plus an optional HTML `sizes`")]
    pub srcset: Option<ImageSrcSet>,
    /// When to start loading. `Lazy` waits until the image is near the
    /// viewport on web and in server-rendered HTML; native backends load
    /// on mount either way.
    #[prop(static)]
    pub loading: ImageLoading,
    /// How urgent this image is next to the page's other downloads (web
    /// and server-rendered HTML; ignored natively). `High` for the one
    /// image that matters most above the fold.
    #[prop(static)]
    pub fetch_priority: FetchPriority,
    /// The picture's size in image pixels, known before it loads. Every
    /// backend reserves the space (and its aspect ratio) up front, so
    /// nothing below jumps when the file arrives. `width` / `height`
    /// still win.
    #[schema(constraint = "ImageSize — (width, height) in image pixels")]
    pub intrinsic_size: Option<ImageSize>,
    /// Fires once the bitmap has decoded, with its natural pixel
    /// [dimensions](runtime_core::ImageLoadEvent). Delivered on web + Apple;
    /// a no-op on Android / headless. `None` = no observer.
    pub on_load: Option<Rc<dyn Fn(ImageLoadEvent)>>,
    /// Fires when the image fails to load / decode. Same backend coverage
    /// as [`on_load`](Self::on_load).
    pub on_error: Option<Rc<dyn Fn()>>,
}

impl Default for ImageProps {
    fn default() -> Self {
        Self {
            src: ImageSource::from(""),
            alt: Reactive::Static(None),
            width: Reactive::Static(None),
            height: Reactive::Static(None),
            rounded: Reactive::Static(false),
            srcset: Reactive::Static(None),
            loading: ImageLoading::Eager,
            fetch_priority: FetchPriority::Auto,
            intrinsic_size: Reactive::Static(None),
            on_load: None,
            on_error: None,
            styles: Default::default(),
        }
    }
}

/// Themed wrapper over the framework's `image` primitive. Adds opt-in
/// explicit `width`/`height` sizing and a `rounded` (circular) clip on
/// top of the raw image.
#[component]
pub fn Image(props: &ImageProps) -> Element {
    // `rounded` is an axis (an enumerated arm with build-time CSS); the
    // author's pixel dims are continuous, so they ride the inline layer
    // rather than minting a cache entry per (w, h).
    let dims = |w: Option<f32>, h: Option<f32>| StyleRules {
        width: w.map(|w| Tokenized::Literal(Length::Px(w))),
        height: h.map(|h| Tokenized::Literal(Length::Px(h))),
        ..Default::default()
    };
    let style = ImageStyles::root().set(props.rounded.clone().map(ImageRounded::from));
    let style = match (props.width.live(), props.height.live()) {
        (LiveValue::Static(None), LiveValue::Static(None)) => style,
        (LiveValue::Static(w), LiveValue::Static(h)) => style.inline(dims(w, h)),
        (w, h) => style.inline_with(move || dims(w.get(), h.get())),
    };
    let style = style.overridden(props.styles.root.as_ref());

    // `image_from` picks the primitive's URL or asset path. A live URL
    // repaints the image in place (the primitive's handler re-runs
    // `update_image_src`); an asset is registered with the backend first.
    let mut img = image_from(props.src.clone()).with_style(style);

    // A live `alt` routes to the primitive's reactive `.alt_reactive()` sink
    // (the handler installs an Effect → `update_image_alt`); a `Static` alt is
    // set once via the one-shot `.alt()` setter.
    if props.alt.is_static() {
        if let Some(alt) = props.alt.get() {
            img = img.alt(alt);
        }
    } else {
        let alt = props.alt.clone();
        img = img.alt_reactive(move || alt.get());
    }

    // Responsive sources, loading and the intrinsic size: each bound only
    // when given, so a plain image carries no hints (and a native backend
    // takes the plain `create_image` path).
    match props.srcset.live() {
        LiveValue::Static(None) => {}
        LiveValue::Static(Some(set)) => img = img.srcset(set),
        live => img = img.srcset(move || live.get().unwrap_or_default()),
    }
    if props.loading != ImageLoading::Eager {
        img = img.loading(props.loading);
    }
    if props.fetch_priority != FetchPriority::Auto {
        img = img.fetch_priority(props.fetch_priority);
    }
    match props.intrinsic_size.live() {
        LiveValue::Static(None) => {}
        LiveValue::Static(Some(size)) => img = img.intrinsic_size(size),
        // An absent size is `0×0`, which the layout ignores
        // (`ImageSize::is_usable`).
        live => img = img.intrinsic_size(move || live.get().unwrap_or(ImageSize::new(0.0, 0.0))),
    }

    // Optional load / error observers — bind only when present so the
    // primitive installs no handler otherwise (§9.6). The primitive's
    // handler borrows `&ImageLoadEvent`; the component's prop takes it by
    // value (`ImageLoadEvent` is `Copy`).
    if let Some(cb) = props.on_load.clone() {
        img = img.on_load(move |ev| cb(*ev));
    }
    if let Some(cb) = props.on_error.clone() {
        img = img.on_error(move || cb());
    }
    img.into_element()
}
