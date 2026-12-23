//! Image primitive.
//!
//! Backed by `<img>` on web, `UIImageView` on iOS, `ImageView` on
//! Android, and a layer-backed image view on macOS. How the bitmap
//! fits its box is controlled by the `object_fit` style property
//! ([`ObjectFit`](crate::ObjectFit)) — `Fill` / `Contain` / `Cover`,
//! defaulting to `Contain` (aspect-fit) on every backend. Where the fitted
//! bitmap sits is `object_position` ([`ObjectPosition`](crate::ObjectPosition)),
//! centred by default. Two construction paths:
//!
//! - **URL-based**: [`image`] takes a free-form `&str`/`String` or a
//!   closure returning `String`. Every backend applies the same `src`
//!   contract ([`crate::image_src`], `docs/image-src.md`): `http(s)://`
//!   URLs, `data:` URIs (base64 or percent-encoded) and asset URLs load,
//!   including SVG (the native backends rasterize it at the view's
//!   displayed size); a root-relative `/path` is joined to the image base
//!   (`docs/image-src.md`); anything else — a document-relative path,
//!   `//host`, `file:`, `blob:` — is rejected on every backend, web
//!   included, with `on_error` and a warning. An undecodable source or an unregistered
//!   asset id also fires `on_error`.
//!   On Android a remote URL needs the app's `internet` capability
//!   (`[package.metadata.idealyst] capabilities = ["internet"]`, or depend
//!   on the `net` SDK, which declares it); without it the image fires
//!   `on_error`. The backend deliberately doesn't declare it, so apps that
//!   never load remote images don't ask for the permission.
//! - **Asset-based**: [`image_asset`] takes a declarative
//!   [`Asset<kinds::Image>`](crate::assets::Asset). The framework calls
//!   `AssetOps::register_asset` once before `ImageOps::create_image`, and the
//!   backend resolves the asset to its locally-correct URL (web's
//!   `dist/assets/` path, iOS bundle resource, Android `AssetManager`,
//!   etc.). Internally the framework still hands the backend a URL —
//!   the sentinel `"asset://{id}"` — which backends rewrite to the
//!   resolved location.
//! - **Bytes-based**: `image_bytes` (glue) / `image(bytes = …)` in `ui!` /
//!   [`ImageSource::Bytes`] takes encoded image bytes ([`ImageBytes`]) the
//!   app already holds — a frame from a camera or a remote screen, a
//!   thumbnail out of a database. New bytes decode and replace that node's
//!   bitmap in place and are never cached by key, so a source that changes
//!   10 times a second holds one frame. Backends with a bytes path of their
//!   own use it (the wgpu renderer decodes in place and reuses the GPU
//!   texture, the web DOM backend hands `<img>` a Blob URL); every other
//!   backend receives the bytes as a `data:` URI through its `src` path
//!   (`ImageOps::create_image_bytes` / `update_image_bytes` defaults).

use crate::assets::{kinds, Asset};
use std::any::Any;
use std::rc::Rc;

/// Handle exposed to a parent via `Ref<ImageHandle>`. No methods in
/// v1 — image is a passive widget. Future additions could include
/// `reload()`, `measure()`, or load-state callbacks.
#[derive(Clone)]
pub struct ImageHandle {
    #[allow(dead_code)]
    node: Rc<dyn Any>,
    #[allow(dead_code)]
    ops: &'static dyn ImageOps,
}

impl ImageHandle {
    pub fn new(node: Rc<dyn Any>, ops: &'static dyn ImageOps) -> Self {
        Self { node, ops }
    }
}

pub trait ImageOps {
    // Reserved for future image-specific operations (reload, measure).
}

/// Payload delivered to an image builder's `on_load` handler once an
/// image's bitmap has decoded. `width`/`height` are the image's
/// **natural** (intrinsic) pixel dimensions — `naturalWidth`/
/// `naturalHeight` on web, the `NSImage`/`UIImage` `size` on Apple.
/// These are otherwise awkward to obtain (they require a live ref +
/// a measure op), so the load event surfaces them directly — e.g. to
/// compute an aspect ratio for a placeholder box before the image
/// paints.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ImageLoadEvent {
    pub width: f32,
    pub height: f32,
}

/// Installed via the image builder's `on_load`. Fires once, when the
/// image's bitmap has finished decoding, with its natural
/// [dimensions](ImageLoadEvent). Reactive `src` swaps re-fire it when the
/// new bitmap loads. Born batched — one reactive cycle per call, like the
/// touch / hover handlers.
///
/// The mount guards it with the mounting scope: a load that lands after
/// that scope was rebuilt or dropped is a no-op, so the handler may write
/// signals the component owns (`ScopeAlive`, the guard every author
/// callback crossing the backend seam gets). Same for [`ImageErrorHandler`].
///
/// Delivered on web (`<img>` `load`), Apple, Android, Windows, Linux and
/// the wgpu renderer (async URL completion + synchronous asset / `data:`
/// assignment). A no-op on
/// headless / CPU backends (no real decode). See
/// `runtime_vocabulary::caps::ImageOps::install_image_load_handler`.
pub type ImageLoadHandler = Rc<dyn Fn(&ImageLoadEvent)>;

/// Installed via the image builder's `on_error`. Fires when the image
/// fails to load or decode — a network error, a 404, or bytes no decoder
/// accepts. Carries no payload (there's nothing to report but the
/// failure). Born batched like [`ImageLoadHandler`].
///
/// Same backend coverage as [`ImageLoadHandler`]: web (`<img>` `error`),
/// Apple, Android, Windows, Linux and wgpu (load / decode failure, or a src
/// the contract rejects); no-op on headless / CPU backends. See
/// `runtime_vocabulary::caps::ImageOps::install_image_error_handler`.
pub type ImageErrorHandler = Rc<dyn Fn()>;

/// Trait the macro emits for `src = ...`. Accepts a bare string, a
/// `String`, or a closure returning `String` — closures enable
/// reactive sources without explicit `move ||` from the caller.
pub trait IntoImageSource {
    fn into_image_source(self) -> Box<dyn Fn() -> String>;
}

impl IntoImageSource for &str {
    fn into_image_source(self) -> Box<dyn Fn() -> String> {
        let s = self.to_string();
        Box::new(move || s.clone())
    }
}

impl IntoImageSource for String {
    fn into_image_source(self) -> Box<dyn Fn() -> String> {
        Box::new(move || self.clone())
    }
}

impl<F> IntoImageSource for F
where
    F: Fn() -> String + 'static,
{
    fn into_image_source(self) -> Box<dyn Fn() -> String> {
        Box::new(self)
    }
}



/// Encoded image bytes (PNG, JPEG, GIF, WebP, SVG — whatever the `src`
/// contract decodes), shared without copying. What [`ImageSource::Bytes`]
/// carries.
pub type ImageBytes = Rc<[u8]>;

/// A unified source for an image — a (reactive) URL, a declarative bundled
/// [`Asset`], **or** encoded bytes. The construction paths ([`image`] for a
/// free-form URL, [`image_asset`] for a registered asset, `image_bytes` for
/// bytes) converge here so an image-bearing API (an `Avatar`, a card, …)
/// can accept any of them with a single prop instead of forcing a string
/// URL.
///
/// `#[non_exhaustive]`: future modes (a pre-decoded handle, a blob) can be
/// added as new variants without breaking call sites — construct via the
/// `From` impls (`&str` / `String` / `Reactive<String>` / `Signal<String>` /
/// `ReadSignal<String>` / `Memo<String>` / `rx!` / `Asset<Image>`, and for
/// bytes `Rc<[u8]>` / `Vec<u8>` / `Reactive<ImageBytes>` /
/// `Signal<ImageBytes>` / `ReadSignal<ImageBytes>` / `Memo<ImageBytes>`)
/// rather than matching exhaustively.
#[non_exhaustive]
#[derive(Clone)]
pub enum ImageSource {
    /// A URL string (`http(s)://`, `data:`, or a root-relative `/path`;
    /// see `docs/image-src.md`). Reactive — a static literal or a
    /// signal-driven getter; the image repaints when it changes.
    Url(crate::Reactive<String>),
    /// A declarative bundled asset, resolved to a backend-local path
    /// (web `/assets/<path>`, iOS bundle resource, Android `AssetManager`).
    Asset(Asset<kinds::Image>),
    /// Encoded image bytes. Reactive — each new value decodes and replaces
    /// the bitmap in place (module docs, "Bytes-based"). A value with the
    /// same allocation as the one shown (`Rc::ptr_eq`) is not reloaded.
    Bytes(crate::Reactive<ImageBytes>),
}

impl From<&str> for ImageSource {
    fn from(s: &str) -> Self {
        ImageSource::Url(s.into())
    }
}
impl From<String> for ImageSource {
    fn from(s: String) -> Self {
        ImageSource::Url(s.into())
    }
}
impl From<crate::Reactive<String>> for ImageSource {
    fn from(r: crate::Reactive<String>) -> Self {
        ImageSource::Url(r)
    }
}
impl From<crate::Signal<String>> for ImageSource {
    fn from(s: crate::Signal<String>) -> Self {
        ImageSource::Url(s.into())
    }
}
// The kernel handles an author's `signal()` / `memo()` returns. Each reads
// inside the URL closure, so the image repaints when the handle changes.
impl From<runtime_world::Signal<String>> for ImageSource {
    fn from(s: runtime_world::Signal<String>) -> Self {
        ImageSource::Url(crate::Reactive::Dynamic(Rc::new(move || s.get())))
    }
}
impl From<runtime_world::ReadSignal<String>> for ImageSource {
    fn from(s: runtime_world::ReadSignal<String>) -> Self {
        ImageSource::Url(crate::Reactive::Dynamic(Rc::new(move || s.get())))
    }
}
impl From<runtime_world::Memo<String>> for ImageSource {
    fn from(m: runtime_world::Memo<String>) -> Self {
        ImageSource::Url(crate::Reactive::Dynamic(Rc::new(move || m.get())))
    }
}
impl From<Asset<kinds::Image>> for ImageSource {
    fn from(a: Asset<kinds::Image>) -> Self {
        ImageSource::Asset(a)
    }
}
impl From<ImageBytes> for ImageSource {
    fn from(b: ImageBytes) -> Self {
        ImageSource::Bytes(crate::Reactive::Static(b))
    }
}
impl From<Vec<u8>> for ImageSource {
    fn from(b: Vec<u8>) -> Self {
        ImageSource::Bytes(crate::Reactive::Static(b.into()))
    }
}
impl From<crate::Reactive<ImageBytes>> for ImageSource {
    fn from(r: crate::Reactive<ImageBytes>) -> Self {
        ImageSource::Bytes(r)
    }
}
impl From<runtime_world::Signal<ImageBytes>> for ImageSource {
    fn from(s: runtime_world::Signal<ImageBytes>) -> Self {
        ImageSource::Bytes(crate::Reactive::Dynamic(Rc::new(move || s.get())))
    }
}
impl From<runtime_world::ReadSignal<ImageBytes>> for ImageSource {
    fn from(s: runtime_world::ReadSignal<ImageBytes>) -> Self {
        ImageSource::Bytes(crate::Reactive::Dynamic(Rc::new(move || s.get())))
    }
}
impl From<runtime_world::Memo<ImageBytes>> for ImageSource {
    fn from(m: runtime_world::Memo<ImageBytes>) -> Self {
        ImageSource::Bytes(crate::Reactive::Dynamic(Rc::new(move || m.get())))
    }
}

impl ImageSource {
    /// The variant's name (`"Url"`, `"Asset"`, `"Bytes"`), for diagnostics that must
    /// name a variant they can't handle — code outside this crate can't
    /// match exhaustively (`#[non_exhaustive]`), so this match is where a
    /// new variant gets its name.
    #[doc(hidden)]
    pub fn variant_name(&self) -> &'static str {
        match self {
            ImageSource::Url(_) => "Url",
            ImageSource::Asset(_) => "Asset",
            ImageSource::Bytes(_) => "Bytes",
        }
    }
}





// ---------------------------------------------------------------------------
// Loading hints: responsive sources, loading priority, intrinsic size
// ---------------------------------------------------------------------------

/// What one [`ImageCandidate`] says about its own resolution: the width of
/// the file in image pixels (`800w`), or the screen density it was made
/// for (`2x`). The same two forms as an HTML `srcset`.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub enum CandidateDescriptor {
    /// The file is this many image pixels wide.
    Width(u32),
    /// The file is for screens of this density (`1.0`, `2.0`, `3.0`).
    Density(f32),
}

/// One file of an [`ImageSrcSet`]: a URL (the same `src` contract as
/// [`ImageSource::Url`], `docs/image-src.md`) and its descriptor.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ImageCandidate {
    pub url: String,
    pub descriptor: CandidateDescriptor,
}

/// The same picture in several resolutions, so a phone downloads a small
/// file and a desktop a large one. On web and in server-rendered HTML it is
/// the `<img>`'s `srcset` and `sizes`, and the browser picks. Every native
/// backend picks one candidate by the width the image is shown at times the
/// display scale (`runtime_shared::display_scale`), re-picking when the
/// set, the `src` or the scale changes.
///
/// Build it with [`width`](Self::width) / [`density`](Self::density):
///
/// ```ignore
/// ImageSrcSet::new()
///     .width("/photos/hero-640.jpg", 640)
///     .width("/photos/hero-1280.jpg", 1280)
///     .width("/photos/hero-1920.jpg", 1920)
///     .sizes("(max-width: 600px) 100vw, 50vw")
/// ```
///
/// `sizes` tells the picker how wide the image is shown, as in HTML: a
/// comma-separated list of `(min-width: Npx)` / `(max-width: Npx)`
/// conditions, each followed by a length in `px` or `vw`, and a last
/// length with no condition. Without it the image is taken to be as wide
/// as the viewport (`100vw`), which is also what a browser assumes.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ImageSrcSet {
    pub candidates: Vec<ImageCandidate>,
    pub sizes: Option<String>,
}

impl ImageSrcSet {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a file `w` image pixels wide.
    pub fn width(mut self, url: impl Into<String>, w: u32) -> Self {
        self.candidates.push(ImageCandidate { url: url.into(), descriptor: CandidateDescriptor::Width(w) });
        self
    }

    /// Add a file for screens of density `x` (`2.0` for a 2x screen).
    pub fn density(mut self, url: impl Into<String>, x: f32) -> Self {
        self.candidates.push(ImageCandidate { url: url.into(), descriptor: CandidateDescriptor::Density(x) });
        self
    }

    /// How wide the image is shown (see the type docs).
    pub fn sizes(mut self, sizes: impl Into<String>) -> Self {
        self.sizes = Some(sizes.into());
        self
    }

    /// No candidates: nothing to choose from, the `src` shows.
    pub fn is_empty(&self) -> bool {
        self.candidates.is_empty()
    }

    /// The HTML `srcset` attribute value (`a.jpg 640w, b.jpg 1280w`), with
    /// each URL passed through `map` (the image base join), or `None` with
    /// no candidates. Commas and spaces in a URL are percent-encoded, since
    /// they separate entries in the attribute.
    pub fn to_srcset_attr(&self, map: impl Fn(&str) -> String) -> Option<String> {
        if self.candidates.is_empty() {
            return None;
        }
        let entries: Vec<String> = self
            .candidates
            .iter()
            .map(|c| {
                let url = map(&c.url).replace(' ', "%20").replace(',', "%2C");
                match c.descriptor {
                    CandidateDescriptor::Width(w) => format!("{url} {w}w"),
                    CandidateDescriptor::Density(x) => format!("{url} {x}x"),
                }
            })
            .collect();
        Some(entries.join(", "))
    }
}

/// When an image starts loading. On web and in server-rendered HTML it is
/// the `<img loading>` attribute: `Lazy` waits until the image is near the
/// viewport, so a long gallery doesn't fetch every photo up front. Native
/// backends load when the image mounts, whichever you pick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ImageLoading {
    /// Load at once (the browser default; no attribute is written).
    #[default]
    Eager,
    /// Load when the image nears the viewport.
    Lazy,
}

/// How urgent an image's download is next to the page's other requests.
/// On web and in server-rendered HTML it is `<img fetchpriority>`: `High`
/// for the hero image that is the largest thing on first paint, `Low` for
/// images that can wait. Native backends ignore it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub enum FetchPriority {
    /// The browser decides (no attribute is written).
    #[default]
    Auto,
    High,
    Low,
}

/// The size of the picture in image pixels, given by the author before it
/// loads. On web and in server-rendered HTML it is the `<img>`'s `width`
/// and `height` attributes. Every backend lays the image out with it as
/// the intrinsic size and aspect ratio before the file has decoded, so the
/// space is reserved and nothing below the image moves when it arrives.
/// A style width or height still wins; with only a width styled, the
/// height follows the aspect ratio. The default, `0 × 0`, is not
/// [usable](Self::is_usable): no hint.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ImageSize {
    pub width: f32,
    pub height: f32,
}

impl ImageSize {
    pub const fn new(width: f32, height: f32) -> Self {
        Self { width, height }
    }

    /// Both sides positive: a size the layout can take as an aspect ratio.
    pub fn is_usable(&self) -> bool {
        self.width > 0.0 && self.height > 0.0 && self.width.is_finite() && self.height.is_finite()
    }
}

impl From<(u32, u32)> for ImageSize {
    fn from((w, h): (u32, u32)) -> Self {
        Self::new(w as f32, h as f32)
    }
}

impl From<(f32, f32)> for ImageSize {
    fn from((w, h): (f32, f32)) -> Self {
        Self::new(w, h)
    }
}

/// Everything about an image except its `src` and `alt` that the backend
/// gets: the responsive sources, the loading hints and the author's
/// intrinsic size. Passed to `ImageOps::create_image_hinted` at creation
/// (so a browser sees `loading` and `srcset` before `src` and doesn't
/// start the wrong download) and again to `ImageOps::update_image_hints`
/// when the reactive parts (`srcset`, `size`) change.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ImageHints {
    /// The sources a browser picks from. Native backends never see it:
    /// the vocabulary picks for them and sends the pick as the `src`.
    pub srcset: Option<ImageSrcSet>,
    pub loading: ImageLoading,
    pub fetch_priority: FetchPriority,
    pub size: Option<ImageSize>,
}

impl ImageHints {
    /// Nothing set: what an image without hints gets.
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

// `IntoValue` for the reactive hint props: a plain value is Const; a
// closure, signal or memo (the blanket impls in `runtime_world`) is Dyn.
impl runtime_world::IntoValue<ImageSrcSet> for ImageSrcSet {
    fn into_value(self) -> runtime_world::Value<ImageSrcSet> {
        runtime_world::Value::Const(self)
    }
}
impl runtime_world::IntoValue<ImageSize> for ImageSize {
    fn into_value(self) -> runtime_world::Value<ImageSize> {
        runtime_world::Value::Const(self)
    }
}
impl runtime_world::IntoValue<ImageSize> for (u32, u32) {
    fn into_value(self) -> runtime_world::Value<ImageSize> {
        runtime_world::Value::Const(self.into())
    }
}

impl runtime_world::IntoValue<ImageSize> for (f32, f32) {
    fn into_value(self) -> runtime_world::Value<ImageSize> {
        runtime_world::Value::Const(self.into())
    }
}
