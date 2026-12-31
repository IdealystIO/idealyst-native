//! `ImagePrim` — an `android.widget.ImageView` that actually loads its
//! `src`, matching the iOS / macOS image views (CLAUDE.md §7).
//!
//! # Sources
//!
//! The contract is `docs/image-src.md`. Routing is
//! `crate::image_policy::plan_load` (host-tested, including the shared
//! `runtime_shared::image_src::vectors::SYNC` table), on the shared
//! `runtime_shared::image_src::classify` rules every backend uses:
//!
//! - **`asset://{id}`** (`image_asset(LOGO)`): `register_asset` records the
//!   asset in the backend's [`ImageCache`] (`image_policy::plan_asset`).
//!   `embed_asset!` bytes are decoded there once (a `Bitmap`, or a parsed
//!   SVG). An `asset!("images/logo.png")` is read on first display from the
//!   APK entry `assets/images/logo.png` — `context.getAssets().open(
//!   "images/logo.png")` — decoded, and the decoded image replaces the cache
//!   entry so later views share it. That read is synchronous on the main
//!   thread, like `ImageView.setImageResource`. A remote asset fetches like a
//!   `https://` src.
//! - **`data:` URI** (base64 or percent-encoded): decoded synchronously via
//!   `backend_image_source::parse_data_uri`.
//! - **`http(s)://`**: fetched on a small background worker pool with
//!   `HttpURLConnection` over JNI (the main thread may not touch the network
//!   — `NetworkOnMainThreadException`), decoded there with
//!   `BitmapFactory.decodeByteArray`, and handed back to the main looper via
//!   the cooperative async executor (`runtime_shared::driver::spawn_detached` —
//!   the worker wakes the future; its `TaskWaker` posts a `RustAsyncPoll` to
//!   the main `Handler`). No Glide/Coil dependency. Needs the app's
//!   `android.permission.INTERNET` (declared via the app manifest's
//!   permissions); cleartext `http://` additionally needs a network-security
//!   exception, like iOS ATS. A build without the `async-driver` feature has
//!   no way back onto the main looper from a worker, so there a remote `src`
//!   fires `on_error` (the CLI's Android builds always enable it).
//! - **anything else** (relative path, `//host`, `file:`, `content:`, empty,
//!   …) is rejected: `image_src::warn_rejected` logs why and `on_error`
//!   fires. A root-relative path only arrives here when no image base is
//!   set; the mount handler joins it to the base otherwise.
//!
//! Bytes are sniffed for SVG first (`backend_image_source::decode_bytes`);
//! everything else goes to `BitmapFactory`, which reads PNG, JPEG, WebP, GIF
//! (first frame), BMP and (API 28+) HEIF. An SVG is kept on the view and
//! rasterized with resvg at the view's displayed pixel size; the layout pass
//! re-rasterizes it when that size changes (`AndroidBackend::run_layout_pass`
//! → [`sync_svg_raster`]), so a vector logo stays sharp at any size.
//!
//! # Size and events
//!
//! The view's Taffy measure function reports the image's natural size in dp
//! (a bitmap's pixel count read as dp — the `UIImage` scale-1 / web
//! `naturalWidth` convention — or the SVG's intrinsic size), with an explicit
//! style dimension winning per axis, exactly like iOS. `on_load` fires with
//! that natural size; a source that can't be loaded or decoded fires
//! `on_error` and logs a warning instead of leaving a silently blank slot.
//! Handlers installed after the outcome (the embedded-asset order) fire
//! immediately, like iOS.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use backend_android_core::helpers::apply_default_layout_params;
use backend_image_source::{self as image_source, DecodedSource, SvgImage};
use jni::objects::{GlobalRef, JObject, JValue};
use jni::JNIEnv;
use runtime_shared::{
    AssetId, AssetSource, AssetTag, ImageErrorHandler, ImageLoadEvent, ImageLoadHandler, LogLevel,
    ObjectFit, ObjectPosition,
};

use crate::image_policy::{self, AssetPlan, DecodedData, ImagePlacement, LoadPlan};
use crate::imp::{with_env, AndroidBackend};

/// Decoded registered assets, keyed by [`AssetId`]. Filled by
/// `register_asset` (`AssetTag::Image`), read when a `src` is
/// `asset://{id}`. A bitmap is decoded once; an SVG is kept parsed because
/// each view rasterizes it at its own size.
pub(crate) type ImageCache = HashMap<AssetId, CachedImage>;

#[derive(Clone)]
pub(crate) enum CachedImage {
    Bitmap { bitmap: GlobalRef, natural: (f32, f32) },
    Svg(Rc<SvgImage>),
    /// `asset!` not displayed yet: the `AssetManager.open` path (relative to
    /// the APK's `assets/`). Replaced by `Bitmap` / `Svg` on first load.
    ApkAsset(String),
    /// `AssetSource::Remote` — fetched per view like a `https://` src.
    Remote(&'static str),
    /// A registration that can never load (escaping path, rejected URL,
    /// undecodable bytes); every view showing it fires `on_error` with this.
    Invalid(String),
}

/// Live image views, keyed by node key (the `GlobalRef`'s raw pointer —
/// `AndroidBackend::node_key_of`). The layout pass reads it to re-raster
/// SVGs; the load/error handler installs read it to find a view's state.
pub(crate) type ImageStates = HashMap<usize, Rc<ImageState>>;

/// Per-view load state. Shared (`Rc`) between the backend's [`ImageStates`]
/// table, the view's Taffy measure function, and any in-flight remote load,
/// so none of them needs the backend borrowed.
pub(crate) struct ImageState {
    view: GlobalRef,
    on_load: RefCell<Option<ImageLoadHandler>>,
    on_error: RefCell<Option<ImageErrorHandler>>,
    /// Latched on failure so an `on_error` installed afterwards still fires.
    errored: Cell<bool>,
    /// The `src` displayed / in flight — `image_policy::plan_load`'s
    /// unchanged-`src` guard.
    current_src: RefCell<Option<String>>,
    /// Natural size in dp, once something decoded. Read by the measure fn.
    natural: Cell<Option<(f32, f32)>>,
    /// The SVG on display, kept so the layout pass can re-rasterize it.
    svg: RefCell<Option<Rc<SvgImage>>>,
    /// Pixels per intrinsic dp of the current SVG raster (0 = none).
    svg_raster_scale: Cell<f64>,
    /// The fit and position `apply_style` last set, and the laid-out
    /// content size in dp the layout pass last saw: what an off-centre
    /// image's matrix is computed from (`sync_placement`).
    fit: Cell<ObjectFit>,
    position: Cell<ObjectPosition>,
    frame_dp: Cell<Option<(f32, f32)>>,
    /// Bumped on every `src` change. A remote load captures it and drops
    /// its result if the view has moved on to another `src` meanwhile —
    /// otherwise a slow first fetch could overwrite a newer image.
    generation: Cell<u64>,
}

impl ImageState {
    fn key(&self) -> usize {
        AndroidBackend::node_key_of(&self.view)
    }
}

runtime_tls::thread_local! {
    /// `android.widget.ImageView`, for [`is_image_view`].
    static IMAGE_VIEW_CLASS: std::cell::RefCell<Option<jni::objects::GlobalRef>> =
        std::cell::RefCell::new(None);

    /// Image views (and SDK views sized by
    /// `AndroidBackend::install_intrinsic_size_measure`) whose natural size
    /// changed since the last layout pass.
    /// `run_layout_pass` drains it and `mark_dirty`s their Taffy nodes —
    /// Taffy caches leaf measurements, so without the dirty mark an image
    /// that finished loading would keep its pre-load 0×0 box. A queue
    /// (rather than marking at the call site) because an async load
    /// completes on a looper task with no `&mut AndroidBackend` in hand.
    static NATURAL_SIZE_DIRTY: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

/// Drain [`NATURAL_SIZE_DIRTY`] (called at the top of each layout pass).
pub(crate) fn take_natural_size_dirty() -> Vec<usize> {
    NATURAL_SIZE_DIRTY.with(|d| std::mem::take(&mut *d.borrow_mut()))
}

fn natural_size_changed(state: &ImageState) {
    mark_natural_size_dirty(state.key());
}

/// Queue the view keyed `key` for a re-measure on the next layout pass, and
/// schedule one. The image primitive's loads and an SDK view's
/// [`crate::intrinsic_size_changed`] both come through here.
pub(crate) fn mark_natural_size_dirty(key: usize) {
    NATURAL_SIZE_DIRTY.with(|d| d.borrow_mut().push(key));
    crate::imp::scheduler::schedule_layout_pass_retry(0);
}

// ---------------------------------------------------------------------------
// Create / update
// ---------------------------------------------------------------------------

pub(crate) fn create(b: &mut AndroidBackend, src: &str, _alt: Option<&str>) -> GlobalRef {
    let view = with_env(|env| {
        let class = env.find_class("io/idealyst/runtime/RustImageView").unwrap();
        let local = env
            .new_object(
                &class,
                "(Landroid/content/Context;)V",
                &[JValue::Object(&b.context.as_obj())],
            )
            .unwrap();
        apply_default_layout_params(env, &local);
        // Default the fit to Contain (aspect-fit) so a bare Android image
        // matches the framework-wide default and the other backends. An
        // `ImageView` defaults to `FIT_CENTER` (also aspect-fit), but we set
        // it explicitly so the value is known and a later `apply_style`
        // reset to `None` restores a consistent baseline.
        apply_object_fit(env, &local, ObjectFit::Contain);
        // The picture never draws outside the image's box: `cover`
        // (`CENTER_CROP`) scales past it, and no parent clips it
        // (`crate::overflow_clip_policy`). Same as web's `<img>` and the
        // iOS image view's `clipsToBounds`.
        let _ = env.call_method(&local, "setCropToPadding", "(Z)V", &[JValue::Bool(1)]);
        env.new_global_ref(local).unwrap()
    });
    let state = Rc::new(ImageState {
        view: view.clone(),
        on_load: RefCell::new(None),
        on_error: RefCell::new(None),
        errored: Cell::new(false),
        current_src: RefCell::new(None),
        natural: Cell::new(None),
        svg: RefCell::new(None),
        svg_raster_scale: Cell::new(0.0),
        fit: Cell::new(ObjectFit::Contain),
        position: Cell::new(ObjectPosition::Center),
        frame_dp: Cell::new(None),
        generation: Cell::new(0),
    });
    b.image_states.insert(state.key(), state.clone());

    // Natural-size measure: an explicit style dimension wins per axis,
    // else the decoded size (0×0 until something loads). Without it an
    // unsized image collapses to 0×0 in a flex column.
    let layout = b.layout_for_view(&view);
    let measured = state.clone();
    b.layout.set_measure_fn(
        layout,
        Rc::new(move |known, _available| {
            let (w, h) = image_policy::measure(
                (known.width, known.height),
                measured.natural.get(),
            );
            runtime_layout::Size { width: w, height: h }
        }),
    );

    load(&b.context, &mut b.image_cache, &state, src);
    view
}

/// Reactive `src` swap. A no-op for the `src` already displayed / in flight.
pub(crate) fn update_src(b: &mut AndroidBackend, node: &GlobalRef, src: &str) {
    let Some(state) = b.image_states.get(&AndroidBackend::node_key_of(node)).cloned() else {
        return;
    };
    load(&b.context, &mut b.image_cache, &state, src);
}

fn load(context: &GlobalRef, cache: &mut ImageCache, state: &Rc<ImageState>, src: &str) {
    let plan = image_policy::plan_load(state.current_src.borrow().as_deref(), src);
    if plan == LoadPlan::Unchanged {
        return;
    }
    *state.current_src.borrow_mut() = Some(src.to_string());
    state.generation.set(state.generation.get().wrapping_add(1));
    match plan {
        LoadPlan::Unchanged => {}
        LoadPlan::Asset(id) => load_asset(context, cache, state, AssetId(id)),
        LoadPlan::DataUri => load_data_uri(state, src),
        LoadPlan::Remote(url) => load_remote(state, url),
        LoadPlan::Rejected(why) => {
            image_source::warn_rejected(src, why);
            fail(state);
        }
    }
}

fn load_asset(context: &GlobalRef, cache: &mut ImageCache, state: &Rc<ImageState>, id: AssetId) {
    // First display of an `asset!` image: read it out of the APK and cache
    // the decoded result (or the failure) in place of the path.
    if let Some(CachedImage::ApkAsset(path)) = cache.get(&id) {
        let path = path.clone();
        let decoded = with_env(|env| {
            let bytes = read_apk_asset(env, context, &path)?;
            decode_to_cache(env, &bytes)
                .ok_or_else(|| format!("APK asset assets/{path} is not a decodable image"))
        });
        cache.insert(id, decoded.unwrap_or_else(CachedImage::Invalid));
    }
    match cache.get(&id) {
        Some(CachedImage::Bitmap { bitmap, natural }) => {
            with_env(|env| show_bitmap(env, state, bitmap.as_obj()));
            loaded(state, *natural);
        }
        Some(CachedImage::Svg(svg)) => show_svg(state, svg.clone()),
        Some(CachedImage::Remote(url)) => load_remote(state, url),
        Some(CachedImage::Invalid(why)) => report_error(state, &format!("image: asset {}: {why}", id.0)),
        Some(CachedImage::ApkAsset(_)) => unreachable!("resolved above"),
        None => report_error(state, &format!("image: asset {} is not registered", id.0)),
    }
}

fn load_data_uri(state: &Rc<ImageState>, src: &str) {
    match image_policy::decode_data_uri(src) {
        Err(why) => report_error(state, &format!("image: {why} ({}…)", short(src))),
        Ok(DecodedData::Svg(svg)) => show_svg(state, Rc::new(svg)),
        Ok(DecodedData::Bitmap(bytes)) => {
            let shown = with_env(|env| {
                let (bitmap, natural) = decode_bitmap(env, &bytes)?;
                show_bitmap(env, state, &bitmap);
                Some(natural)
            });
            match shown {
                Some(natural) => loaded(state, natural),
                None => report_error(
                    state,
                    &format!("image: could not decode data URI ({}…)", short(src)),
                ),
            }
        }
    }
}

/// First 48 chars of a `src`, for log lines (a data URI can be megabytes).
fn short(src: &str) -> &str {
    let end = src.char_indices().nth(48).map(|(i, _)| i).unwrap_or(src.len());
    &src[..end]
}

// ---------------------------------------------------------------------------
// Outcomes
// ---------------------------------------------------------------------------

/// Put a decoded `Bitmap` on the view, replacing any SVG it was showing.
/// The caller then fires [`loaded`] — outside its `with_env`, so author
/// `on_load` code never runs nested inside a backend JNI scope.
fn show_bitmap(env: &mut JNIEnv, state: &ImageState, bitmap: &JObject) {
    state.svg.borrow_mut().take();
    state.svg_raster_scale.set(0.0);
    set_image_bitmap(env, &state.view, bitmap);
    sync_placement(env, state);
}

/// Display `svg`: rasterize at the view's current size × density, keep the
/// document for re-rasters, fire `on_load` with the intrinsic size.
fn show_svg(state: &ImageState, svg: Rc<SvgImage>) {
    let ok = with_env(|env| {
        let density = super::super::cached_density(env, &state.view.as_obj());
        let frame = view_size_dp(env, &state.view, density);
        let scale = svg.raster_scale((frame.0 as f64, frame.1 as f64), density as f64);
        match raster_bitmap(env, &svg, scale) {
            Some(bitmap) => {
                set_image_bitmap(env, &state.view, bitmap.as_obj());
                state.svg_raster_scale.set(scale);
                sync_placement(env, state);
                true
            }
            None => false,
        }
    });
    if !ok {
        report_error(state, "image: SVG has no drawable area (zero intrinsic size)");
        return;
    }
    let (w, h) = svg.intrinsic_size();
    *state.svg.borrow_mut() = Some(svg);
    loaded(state, (w as f32, h as f32));
}

fn loaded(state: &ImageState, natural: (f32, f32)) {
    state.errored.set(false);
    if state.natural.replace(Some(natural)) != Some(natural) {
        natural_size_changed(state);
    }
    let handler = state.on_load.borrow().clone();
    if let Some(h) = handler {
        h(&ImageLoadEvent { width: natural.0, height: natural.1 });
    }
}

fn report_error(state: &ImageState, msg: &str) {
    runtime_shared::log(LogLevel::Warn, &format!("[backend-android] {msg} — firing on_error"));
    fail(state);
}

/// Latch the failure and fire `on_error`. The caller has already logged
/// (`report_error`, or `warn_rejected` for a contract rejection).
fn fail(state: &ImageState) {
    state.errored.set(true);
    let handler = state.on_error.borrow().clone();
    if let Some(h) = handler {
        h();
    }
}

/// Install `on_load`, firing at once if the view already holds an image
/// (an embedded asset / data URI decodes inside `create_image`, before
/// realize installs handlers).
pub(crate) fn install_load_handler(b: &AndroidBackend, node: &GlobalRef, handler: ImageLoadHandler) {
    let Some(state) = b.image_states.get(&AndroidBackend::node_key_of(node)).cloned() else {
        return;
    };
    *state.on_load.borrow_mut() = Some(handler.clone());
    if let Some((w, h)) = state.natural.get() {
        if !state.errored.get() {
            handler(&ImageLoadEvent { width: w, height: h });
        }
    }
}

/// Install `on_error`, firing at once if the load already failed.
pub(crate) fn install_error_handler(b: &AndroidBackend, node: &GlobalRef, handler: ImageErrorHandler) {
    let Some(state) = b.image_states.get(&AndroidBackend::node_key_of(node)).cloned() else {
        return;
    };
    *state.on_error.borrow_mut() = Some(handler.clone());
    if state.errored.get() {
        handler();
    }
}

/// Drop a view's load state (its node is being torn down). An in-flight
/// remote load keeps its own `Rc` and lands harmlessly on the detached view.
pub(crate) fn forget(b: &mut AndroidBackend, node: &GlobalRef) {
    b.image_states.remove(&AndroidBackend::node_key_of(node));
}

/// Layout-pass hook: re-rasterize a displayed SVG when the view's laid-out
/// size (dp) needs a different density than its current raster. Plain
/// `setImageBitmap` — the natural size is unchanged, so neither `on_load`
/// nor layout reruns. Mirrors iOS `layoutSubviews` / macOS `setFrameSize:`.
pub(crate) fn sync_svg_raster(env: &mut JNIEnv, state: &ImageState, frame_dp: (f32, f32), density: f32) {
    let svg = state.svg.borrow().clone();
    let Some(svg) = svg else { return };
    let Some(scale) =
        image_policy::svg_reraster_scale(&svg, frame_dp, density, state.svg_raster_scale.get())
    else {
        return;
    };
    if let Some(bitmap) = raster_bitmap(env, &svg, scale) {
        set_image_bitmap(env, &state.view, bitmap.as_obj());
        state.svg_raster_scale.set(scale);
        // A new raster is a new intrinsic pixel size: re-place it.
        sync_placement(env, state);
    }
}

/// Layout-pass hook: record the view's laid-out size (dp) and re-place an
/// off-centre image for it. Uses the frame the pass computed, since
/// `getWidth` still reports the previous size until Android lays the view
/// out.
pub(crate) fn sync_layout(env: &mut JNIEnv, state: &ImageState, frame_dp: (f32, f32)) {
    if state.frame_dp.replace(Some(frame_dp)) != Some(frame_dp) {
        sync_placement(env, state);
    }
}

// ---------------------------------------------------------------------------
// Assets
// ---------------------------------------------------------------------------

/// Record an `AssetTag::Image` asset by id (`image_policy::plan_asset`):
/// embedded bytes are decoded now, once; an `asset!` path is kept until its
/// first display reads it from the APK (`load_asset`); a remote asset is
/// fetched per view.
pub(crate) fn register_asset(cache: &mut ImageCache, id: AssetId, kind: AssetTag, source: &AssetSource) {
    if kind != AssetTag::Image || cache.contains_key(&id) {
        return;
    }
    let cached = match image_policy::plan_asset(source) {
        AssetPlan::Bytes(bytes) => with_env(|env| decode_to_cache(env, bytes)).unwrap_or_else(|| {
            CachedImage::Invalid("embedded bytes are not a decodable image".into())
        }),
        AssetPlan::ApkAsset(path) => CachedImage::ApkAsset(path),
        AssetPlan::Remote(url) => CachedImage::Remote(url),
        AssetPlan::Invalid(why) => CachedImage::Invalid(why),
    };
    if let CachedImage::Invalid(why) = &cached {
        runtime_shared::log(LogLevel::Warn, &format!("[backend-android] image asset {}: {why}", id.0));
    }
    cache.insert(id, cached);
}

/// Decode image bytes into a cache entry: a parsed SVG, or a `Bitmap` held
/// by a global ref. `None` when the bytes are neither.
fn decode_to_cache(env: &mut JNIEnv, bytes: &[u8]) -> Option<CachedImage> {
    match image_source::decode_bytes(bytes)? {
        DecodedSource::Svg(svg) => Some(CachedImage::Svg(Rc::new(svg))),
        DecodedSource::Bitmap(bytes) => {
            let (bitmap, natural) = decode_bitmap(env, &bytes)?;
            let bitmap = env.new_global_ref(bitmap).ok()?;
            Some(CachedImage::Bitmap { bitmap, natural })
        }
    }
}

/// Read the APK entry `assets/<path>` via `context.getAssets().open(path)`
/// (`AssetManager.open` takes a path relative to the APK's `assets/` root).
/// `Err` — with any pending `IOException` cleared — when the file is absent.
fn read_apk_asset(env: &mut JNIEnv, context: &GlobalRef, path: &str) -> Result<Vec<u8>, String> {
    let result = (|| -> Result<Vec<u8>, String> {
        let e = |err: jni::errors::Error| err.to_string();
        let assets = env
            .call_method(context.as_obj(), "getAssets", "()Landroid/content/res/AssetManager;", &[])
            .and_then(|v| v.l())
            .map_err(e)?;
        let jpath = env.new_string(path).map_err(e)?;
        let stream = env
            .call_method(&assets, "open", "(Ljava/lang/String;)Ljava/io/InputStream;", &[JValue::Object(&jpath)])
            .and_then(|v| v.l())
            .map_err(e)?;
        let body = read_stream(env, &stream);
        let _ = env.call_method(&stream, "close", "()V", &[]);
        body
    })();
    // `open` throws `FileNotFoundException` for a missing entry; a pending
    // exception left on the main thread would crash the next JNI call.
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
    result.map_err(|why| format!("APK asset assets/{path} could not be read ({why}) — is it in the crate's assets/ dir?"))
}

/// Refuse bodies past this size: decoding a huge image would allocate a
/// bitmap of `w × h × 4` bytes and can OOM the app.
const MAX_IMAGE_BYTES: usize = 32 * 1024 * 1024;
const READ_CHUNK: i32 = 64 * 1024;

/// Drain a `java.io.InputStream` into bytes (caller closes it and clears
/// any pending exception).
fn read_stream(env: &mut JNIEnv, stream: &JObject) -> Result<Vec<u8>, String> {
    let e = |err: jni::errors::Error| err.to_string();
    let buf = env.new_byte_array(READ_CHUNK).map_err(e)?;
    let mut out: Vec<u8> = Vec::new();
    let mut chunk = vec![0i8; READ_CHUNK as usize];
    loop {
        let n = env
            .call_method(stream, "read", "([B)I", &[JValue::Object(&buf)])
            .and_then(|v| v.i())
            .map_err(e)?;
        if n < 0 {
            break;
        }
        let n = n as usize;
        env.get_byte_array_region(&buf, 0, &mut chunk[..n]).map_err(e)?;
        out.extend(chunk[..n].iter().map(|&b| b as u8));
        if out.len() > MAX_IMAGE_BYTES {
            return Err(format!("body exceeds {MAX_IMAGE_BYTES} bytes"));
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Remote fetch
// ---------------------------------------------------------------------------

/// What a background fetch hands back to the main looper. `GlobalRef` is
/// `Send`, so a bitmap decoded on the worker crosses as-is; SVG crosses as
/// bytes and is parsed + rasterized on main (it needs the view's size).
#[cfg(feature = "async-driver")]
enum Fetched {
    Bitmap { bitmap: GlobalRef, natural: (f32, f32) },
    Svg(Vec<u8>),
    Failed(String),
}

#[cfg(feature = "async-driver")]
fn load_remote(state: &Rc<ImageState>, url: &str) {
    use std::sync::{Arc, Mutex};
    let slot = Arc::new(Mutex::new(fetch::Slot::default()));
    fetch::submit(url.to_string(), slot.clone());
    let state = state.clone();
    let generation = state.generation.get();
    runtime_shared::driver::spawn_detached(async move {
        let fetched = fetch::SlotFuture(slot).await;
        if state.generation.get() != generation {
            // The view moved on to another `src` while this was in flight.
            return;
        }
        match fetched {
            Fetched::Bitmap { bitmap, natural } => {
                with_env(|env| show_bitmap(env, &state, bitmap.as_obj()));
                loaded(&state, natural);
            }
            Fetched::Svg(bytes) => match SvgImage::parse(&bytes) {
                Some(svg) => show_svg(&state, Rc::new(svg)),
                None => report_error(&state, "image: fetched SVG does not parse"),
            },
            Fetched::Failed(why) => report_error(&state, &format!("image: {why}")),
        }
    });
}

/// Without the cooperative executor there is no way back onto the main
/// looper from a worker. The CLI's Android builds always enable
/// `async-driver`; this only fires for a hand-rolled build that doesn't.
#[cfg(not(feature = "async-driver"))]
fn load_remote(state: &Rc<ImageState>, url: &str) {
    report_error(
        state,
        &format!("image: remote src {url:?} needs the backend's `async-driver` feature"),
    );
}

#[cfg(feature = "async-driver")]
mod fetch {
    //! A small fixed worker pool for remote image fetches. Fixed rather than
    //! thread-per-image so a grid of 100 thumbnails doesn't spawn 100
    //! threads (and 100 concurrent connections).

    use super::{decode_bitmap, read_stream, Fetched};
    use backend_image_source as image_source;
    use jni::objects::{JObject, JValue};
    use jni::JNIEnv;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::sync::{Arc, Mutex, OnceLock};
    use std::task::{Context, Poll, Waker};

    /// Concurrent fetches. Browsers allow ~6 connections per host; 4 keeps
    /// a phone's radio busy without starving the app's own requests.
    const FETCH_WORKERS: usize = 4;
    /// Connect / read timeout per fetch, ms.
    const FETCH_TIMEOUT_MS: i32 = 15_000;

    #[derive(Default)]
    pub(super) struct Slot {
        result: Option<Fetched>,
        waker: Option<Waker>,
    }

    /// Resolves once the worker has filled the slot. Polled on the main
    /// looper by the cooperative executor; the worker's `wake()` is what
    /// posts the re-poll there.
    pub(super) struct SlotFuture(pub(super) Arc<Mutex<Slot>>);

    impl Future for SlotFuture {
        type Output = Fetched;
        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Fetched> {
            let mut slot = self.0.lock().unwrap_or_else(|p| p.into_inner());
            match slot.result.take() {
                Some(r) => Poll::Ready(r),
                None => {
                    slot.waker = Some(cx.waker().clone());
                    Poll::Pending
                }
            }
        }
    }

    type Job = (String, Arc<Mutex<Slot>>);

    static QUEUE: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();

    pub(super) fn submit(url: String, slot: Arc<Mutex<Slot>>) {
        let queue = QUEUE.get_or_init(|| {
            let (tx, rx) = channel::<Job>();
            let rx = Arc::new(Mutex::new(rx));
            for i in 0..FETCH_WORKERS {
                let rx = rx.clone();
                let _ = std::thread::Builder::new()
                    .name(format!("idealyst-image-{i}"))
                    .spawn(move || worker(rx));
            }
            Mutex::new(tx)
        });
        let _ = queue.lock().unwrap_or_else(|p| p.into_inner()).send((url, slot));
    }

    fn worker(rx: Arc<Mutex<Receiver<Job>>>) {
        loop {
            // The guard is a temporary: the lock is released before the
            // (slow) fetch runs, so the other workers keep pulling jobs.
            let job = rx.lock().unwrap_or_else(|p| p.into_inner()).recv();
            let Ok((url, slot)) = job else { return };
            // A panic must still resolve the slot — otherwise the view's
            // future stays pending forever and `on_error` never fires.
            let fetched = std::panic::catch_unwind(|| fetch_and_decode(&url))
                .unwrap_or_else(|_| Fetched::Failed(format!("fetch of {url} panicked")));
            let mut s = slot.lock().unwrap_or_else(|p| p.into_inner());
            s.result = Some(fetched);
            if let Some(w) = s.waker.take() {
                w.wake();
            }
        }
    }

    /// Room a fetch's local frame reserves up front: the URL, connection,
    /// stream, read buffer, encoded `byte[]`, bitmap and a header pair or
    /// two. A hint; ART grows a frame past it.
    const FETCH_LOCAL_FRAME: i32 = 16;

    fn fetch_and_decode(url: &str) -> Fetched {
        // `with_env` attaches this worker to the JVM permanently (detached
        // on thread exit). Only platform classes are touched here, which
        // the system class loader a native thread gets can resolve.
        //
        // The worker never returns to Java, so no JNI frame pop frees the
        // local references a fetch makes: without a frame of its own each
        // fetch kept its connection, stream, encoded `byte[]` and decoded
        // `Bitmap` reachable for the life of the process. The frame frees
        // them on return; the bitmap leaves as a `GlobalRef`. A panic is
        // caught inside the frame, so it still pops.
        crate::imp::with_env(|env| {
            let framed = env.with_local_frame(FETCH_LOCAL_FRAME, |env| -> jni::errors::Result<Fetched> {
                let fetched = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| fetch_in_frame(env, url)));
                Ok(fetched.unwrap_or_else(|_| {
                    // A JNI call that threw before the panic leaves its
                    // exception pending, which crashes the worker's loop.
                    let _ = env.exception_clear();
                    Fetched::Failed(format!("fetch of {url} panicked"))
                }))
            });
            framed.unwrap_or_else(|err| {
                // No frame (out of memory, with the error pending).
                let _ = env.exception_clear();
                Fetched::Failed(format!("{url}: {err}"))
            })
        })
    }

    /// The fetch itself, in the frame [`fetch_and_decode`] opened.
    fn fetch_in_frame(env: &mut JNIEnv, url: &str) -> Fetched {
        let result = (|| -> Result<Fetched, String> {
            let bytes = http_get(env, url)?;
            if image_source::looks_like_svg(&bytes) {
                return Ok(Fetched::Svg(bytes));
            }
            let (bitmap, natural) = decode_bitmap(env, &bytes)
                .ok_or_else(|| format!("{url}: bytes are not a decodable image"))?;
            let bitmap = env.new_global_ref(bitmap).map_err(|e| e.to_string())?;
            Ok(Fetched::Bitmap { bitmap, natural })
        })();
        // Any throwing JNI call leaves its exception PENDING; a worker
        // that returns to its loop (or exits) with one pending crashes
        // the process.
        let pending = take_pending_exception(env);
        match result {
            Ok(f) => f,
            Err(e) => Fetched::Failed(match pending {
                Some(ex) => format!("{url}: {ex}"),
                None => e,
            }),
        }
    }

    /// `HttpURLConnection` GET → body bytes. Errors carry a short reason;
    /// the caller clears any pending Java exception.
    fn http_get(env: &mut JNIEnv, url: &str) -> Result<Vec<u8>, String> {
        let e = |err: jni::errors::Error| err.to_string();
        let jurl = env.new_string(url).map_err(e)?;
        let url_obj = env
            .new_object("java/net/URL", "(Ljava/lang/String;)V", &[JValue::Object(&jurl)])
            .map_err(e)?;
        let conn = env
            .call_method(&url_obj, "openConnection", "()Ljava/net/URLConnection;", &[])
            .and_then(|v| v.l())
            .map_err(e)?;
        env.call_method(&conn, "setConnectTimeout", "(I)V", &[JValue::Int(FETCH_TIMEOUT_MS)])
            .map_err(e)?;
        env.call_method(&conn, "setReadTimeout", "(I)V", &[JValue::Int(FETCH_TIMEOUT_MS)])
            .map_err(e)?;
        // The app's headers for this origin (`origin_headers::set`, e.g. an
        // API's `Authorization`), the same headers `net`'s Android
        // transport sends.
        for (name, value) in origin_headers::for_url(url) {
            let jname = env.new_string(&name).map_err(e)?;
            let jvalue = env.new_string(&value).map_err(e)?;
            env.call_method(
                &conn,
                "setRequestProperty",
                "(Ljava/lang/String;Ljava/lang/String;)V",
                &[JValue::Object(&jname), JValue::Object(&jvalue)],
            )
            .map_err(e)?;
        }
        let status = env
            .call_method(&conn, "getResponseCode", "()I", &[])
            .and_then(|v| v.i())
            .map_err(e)?;
        if !(200..300).contains(&status) {
            let _ = env.call_method(&conn, "disconnect", "()V", &[]);
            return Err(format!("{url}: HTTP {status}"));
        }
        let body = read_all(env, &conn);
        let _ = env.call_method(&conn, "disconnect", "()V", &[]);
        body
    }

    fn read_all(env: &mut JNIEnv, conn: &JObject) -> Result<Vec<u8>, String> {
        let stream = env
            .call_method(conn, "getInputStream", "()Ljava/io/InputStream;", &[])
            .and_then(|v| v.l())
            .map_err(|err| err.to_string())?;
        let body = read_stream(env, &stream);
        let _ = env.call_method(&stream, "close", "()V", &[]);
        body
    }

    /// Capture the pending throwable's `toString()` and CLEAR it. Only
    /// `exception_occurred` / `exception_clear` are legal while one is
    /// pending, so clear first, then describe.
    fn take_pending_exception(env: &mut JNIEnv) -> Option<String> {
        if !env.exception_check().unwrap_or(false) {
            return None;
        }
        let ex = env.exception_occurred().ok();
        let _ = env.exception_clear();
        let ex = ex?;
        let s = env
            .call_method(&ex, "toString", "()Ljava/lang/String;", &[])
            .and_then(|v| v.l())
            .ok()?;
        let _ = env.exception_clear();
        let s = jni::objects::JString::from(s);
        env.get_string(&s).ok().map(|s| s.into())
    }
}

// ---------------------------------------------------------------------------
// JNI helpers
// ---------------------------------------------------------------------------

/// `BitmapFactory.decodeByteArray` → `(bitmap, natural size)`, `None` when
/// the bytes aren't an image the platform decodes. No `Options`: the bitmap
/// keeps its true pixel count (no density scaling), which is the natural
/// size in dp by the `UIImage` scale-1 convention. Safe off the main thread.
fn decode_bitmap<'l>(env: &mut JNIEnv<'l>, bytes: &[u8]) -> Option<(JObject<'l>, (f32, f32))> {
    let arr = env.byte_array_from_slice(bytes).ok()?;
    let bitmap = env
        .call_static_method(
            "android/graphics/BitmapFactory",
            "decodeByteArray",
            "([BII)Landroid/graphics/Bitmap;",
            &[JValue::Object(&arr), JValue::Int(0), JValue::Int(bytes.len() as i32)],
        )
        .and_then(|v| v.l())
        .ok();
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
        return None;
    }
    let bitmap = bitmap.filter(|b| !b.is_null())?;
    let w = env.call_method(&bitmap, "getWidth", "()I", &[]).and_then(|v| v.i()).ok()?;
    let h = env.call_method(&bitmap, "getHeight", "()I", &[]).and_then(|v| v.i()).ok()?;
    Some((bitmap, (w as f32, h as f32)))
}

/// Rasterize `svg` at `scale` px per intrinsic dp into an `ARGB_8888`
/// `Bitmap`. resvg's pixmap is premultiplied RGBA in memory order, which is
/// exactly `ARGB_8888`'s in-memory layout (premultiplied, R,G,B,A bytes), so
/// `copyPixelsFromBuffer` takes it without conversion. The direct buffer
/// only aliases `raster`'s Vec for the duration of the synchronous copy.
fn raster_bitmap(env: &mut JNIEnv, svg: &SvgImage, scale: f64) -> Option<GlobalRef> {
    let mut raster = svg.rasterize(scale)?;
    let config = env
        .get_static_field(
            "android/graphics/Bitmap$Config",
            "ARGB_8888",
            "Landroid/graphics/Bitmap$Config;",
        )
        .and_then(|v| v.l())
        .ok()?;
    let bitmap = env
        .call_static_method(
            "android/graphics/Bitmap",
            "createBitmap",
            "(IILandroid/graphics/Bitmap$Config;)Landroid/graphics/Bitmap;",
            &[
                JValue::Int(raster.width_px as i32),
                JValue::Int(raster.height_px as i32),
                JValue::Object(&config),
            ],
        )
        .and_then(|v| v.l())
        .ok()?;
    // SAFETY: the buffer views `raster.rgba_premultiplied`, which outlives
    // the synchronous `copyPixelsFromBuffer` call; nothing retains it after.
    let buffer = unsafe {
        env.new_direct_byte_buffer(
            raster.rgba_premultiplied.as_mut_ptr(),
            raster.rgba_premultiplied.len(),
        )
    }
    .ok()?;
    env.call_method(
        &bitmap,
        "copyPixelsFromBuffer",
        "(Ljava/nio/Buffer;)V",
        &[JValue::Object(&buffer)],
    )
    .ok()?;
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
        return None;
    }
    env.new_global_ref(bitmap).ok()
}

fn set_image_bitmap(env: &mut JNIEnv, view: &GlobalRef, bitmap: &JObject) {
    let _ = env.call_method(
        view.as_obj(),
        "setImageBitmap",
        "(Landroid/graphics/Bitmap;)V",
        &[JValue::Object(bitmap)],
    );
}

/// The view's current size in dp (`0×0` before its first layout).
fn view_size_dp(env: &mut JNIEnv, view: &GlobalRef, density: f32) -> (f32, f32) {
    let d = if density > 0.0 { density } else { 1.0 };
    let w = env.call_method(view.as_obj(), "getWidth", "()I", &[]).and_then(|v| v.i()).unwrap_or(0);
    let h = env.call_method(view.as_obj(), "getHeight", "()I", &[]).and_then(|v| v.i()).unwrap_or(0);
    (w as f32 / d, h as f32 / d)
}

// ---------------------------------------------------------------------------
// object_fit
// ---------------------------------------------------------------------------


/// Return `true` if `view` is an `android.widget.ImageView` — lets the
/// generic `apply_style` path apply `object_fit` only to images.
pub(crate) fn is_image_view(env: &mut JNIEnv, view: &JObject) -> bool {
    // Every style apply asks, so the class is looked up once.
    let Some(class) = IMAGE_VIEW_CLASS.with(|slot| {
        crate::imp::cached_class(env, slot, "android/widget/ImageView")
    }) else {
        return false;
    };
    env.is_instance_of(view, <&jni::objects::JClass>::from(class.as_obj()))
        .unwrap_or(false)
}

/// Apply an [`ObjectFit`] to an `ImageView` via `setScaleType`. No-op on
/// non-image views (the caller in `apply_style` guards via [`is_image_view`],
/// but this re-checks so it's safe to call broadly). `CENTER_CROP` (Cover)
/// crops the overflow to the view's bounds for free — the Android analog of
/// CSS `object-fit: cover`.
pub(crate) fn apply_object_fit(env: &mut JNIEnv, view: &JObject, fit: ObjectFit) {
    // `setScaleType` is an `ImageView` method — calling it on any other View
    // throws (leaving a pending Java exception). Guard first.
    if !is_image_view(env, view) {
        return;
    }
    set_scale_type(env, view, image_policy::scale_type_field(fit));
}

/// Apply an [`ObjectFit`] and [`ObjectPosition`] to an image view. A centred
/// image takes [`apply_object_fit`] (its `ScaleType`), exactly as before;
/// an off-centre one is placed by a matrix ([`sync_placement`]), which the
/// layout pass and each new bitmap keep current. `state` is the view's load
/// state (`None` for any view that isn't one of our images).
pub(crate) fn apply_fit_and_position(
    env: &mut JNIEnv,
    state: Option<&ImageState>,
    view: &JObject,
    fit: ObjectFit,
    position: ObjectPosition,
) {
    let Some(state) = state else {
        apply_object_fit(env, view, fit);
        return;
    };
    state.fit.set(fit);
    state.position.set(position);
    if position == ObjectPosition::Center {
        apply_object_fit(env, view, fit);
    } else {
        sync_placement(env, state);
    }
}

/// Place an off-centre image by `ScaleType.MATRIX`, from
/// [`image_policy::placement`] over the view's content box and the
/// drawable's intrinsic pixel size. A no-op for a centred image (its
/// `ScaleType` needs no upkeep) and until there is both a bitmap and a
/// laid-out size.
fn sync_placement(env: &mut JNIEnv, state: &ImageState) {
    let position = state.position.get();
    if position == ObjectPosition::Center {
        return;
    }
    let view = state.view.as_obj();
    let box_px = content_box_px(env, state);
    let drawable_px = drawable_size_px(env, view);
    let Some(ImagePlacement::Matrix { sx, sy, tx, ty }) =
        image_policy::placement(state.fit.get(), position, box_px, drawable_px)
    else {
        return;
    };
    set_scale_type(env, view, "MATRIX");
    let Ok(matrix) = env.new_object("android/graphics/Matrix", "()V", &[]) else {
        return;
    };
    let _ = env.call_method(&matrix, "setScale", "(FF)V", &[JValue::Float(sx), JValue::Float(sy)]);
    let _ = env.call_method(&matrix, "postTranslate", "(FF)Z", &[JValue::Float(tx), JValue::Float(ty)]);
    let _ = env.call_method(view, "setImageMatrix", "(Landroid/graphics/Matrix;)V", &[JValue::Object(&matrix)]);
}

/// The view's content box in pixels: the last laid-out frame (or the
/// current size before the first pass) less its padding. The matrix maps
/// the drawable into this box.
fn content_box_px(env: &mut JNIEnv, state: &ImageState) -> (f32, f32) {
    let view = state.view.as_obj();
    let density = super::super::cached_density(env, &view);
    let (w, h) = match state.frame_dp.get() {
        Some((w, h)) => (w * density, h * density),
        None => {
            let (w, h) = view_size_dp(env, &state.view, density);
            (w * density, h * density)
        }
    };
    let mut int = |name: &str| env.call_method(&view, name, "()I", &[]).and_then(|v| v.i()).unwrap_or(0) as f32;
    let (l, r, t, b) = (int("getPaddingLeft"), int("getPaddingRight"), int("getPaddingTop"), int("getPaddingBottom"));
    (w - l - r, h - t - b)
}

/// The drawable's intrinsic size in pixels, or `(-1, -1)` with no drawable
/// (`Drawable.getIntrinsicWidth`'s own "none").
fn drawable_size_px(env: &mut JNIEnv, view: &JObject) -> (f32, f32) {
    let drawable = env
        .call_method(view, "getDrawable", "()Landroid/graphics/drawable/Drawable;", &[])
        .and_then(|v| v.l());
    let Ok(drawable) = drawable else {
        return (-1.0, -1.0);
    };
    if drawable.is_null() {
        return (-1.0, -1.0);
    }
    let mut int = |name: &str| env.call_method(&drawable, name, "()I", &[]).and_then(|v| v.i()).unwrap_or(-1) as f32;
    (int("getIntrinsicWidth"), int("getIntrinsicHeight"))
}

/// `setScaleType(ImageView.ScaleType.<field>)`.
fn set_scale_type(env: &mut JNIEnv, view: &JObject, field: &str) {
    let Ok(scale_type_class) = env.find_class("android/widget/ImageView$ScaleType") else {
        return;
    };
    let st = env
        .get_static_field(&scale_type_class, field, "Landroid/widget/ImageView$ScaleType;")
        .and_then(|v| v.l());
    if let Ok(st) = st {
        let _ = env.call_method(
            view,
            "setScaleType",
            "(Landroid/widget/ImageView$ScaleType;)V",
            &[JValue::Object(&st)],
        );
    }
}
