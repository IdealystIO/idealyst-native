//! Android-specific implementation of [`crate::AndroidBackend`].
//!
//! This module is the parent of every per-primitive file and shared
//! helper. The `Backend` impl at the bottom delegates each method to
//! the matching submodule.

// First: `jcall!` is textually scoped, so it must precede its users.
#[macro_use]
pub(crate) mod jcall;
mod a11y;
mod animation;
pub(crate) mod app_state;
mod cookies;
pub(crate) mod hosted_root;
/// Cooperative main-thread async executor. Gated on `async-driver` since it
/// needs `runtime_shared::driver` (which the feature brings in). Mirrors the
/// Apple backend's `async_executor` module gating.
#[cfg(feature = "async-driver")]
pub(crate) mod async_executor;
pub(crate) mod callbacks;
pub(crate) mod focus_restore;
mod font;
mod jni_exports;
mod live;
pub(crate) mod keyboard;
pub(crate) mod pending_focus;
pub(crate) mod pointer;
mod primitives;
pub(crate) use primitives::image::mark_natural_size_dirty;
pub(crate) mod scheduler;
pub(crate) mod soft_keyboard;
pub(crate) mod system_back;
pub(crate) mod user_activity;
mod screenshot;
pub(crate) mod sticky;
mod style;
// `view_screen_rect` lives here because it depends on this crate's
// `with_env` / `JAVA_VM` state (owned by `JNI_OnLoad`, which is a
// per-cdylib singleton). The rest of the JNI helpers — and the
// render loop driver — live in `backend-android-core` and are
// imported directly by their callers.
pub(crate) mod introspect;
pub(crate) mod view_rect;
pub(crate) mod native_key;
pub(crate) mod content_sensitivity;
pub(crate) mod text_focus;
pub(crate) mod text_size;
pub(crate) mod focus_within;
pub(crate) mod focus_view;
pub(crate) mod hit_slop;
pub(crate) mod pointer_events;

use crate::phase_timer;
use runtime_shared::primitives::navigator::NavigatorOps;
use runtime_shared::{ButtonHandle, StyleRules};

/// No-op `NavigatorOps`. Unused — nothing on this backend builds a
/// navigator handle.
struct NoopNavOps;
impl NavigatorOps for NoopNavOps {}
static NOOP_NAV_OPS: NoopNavOps = NoopNavOps;
use jni::objects::{GlobalRef, JObject, JValue};
use jni::sys::{jint, jlong, JNI_VERSION_1_6};
use jni::{JNIEnv, JavaVM};
use std::collections::HashMap;
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::OnceLock;

use callbacks::StateCallback;

/// Cached `JavaVM`. Filled by `JNI_OnLoad` when the .so is dlopen'd
/// by the Android runtime. Every JNI call inside the backend goes
/// through this to attach the current thread.
static JAVA_VM: OnceLock<JavaVM> = OnceLock::new();

/// The app's `ClassLoader`, captured off the Android `Context` on the main
/// thread in [`init_ndk_context`]. Needed because a bare `JNIEnv::find_class`
/// on a thread attached via `AttachCurrentThread` resolves against the JVM's
/// SYSTEM classloader, which only sees platform classes — never the app's
/// `io.idealyst.*` runtime classes. The async executor's `TaskWaker` fires on
/// arbitrary background threads (a future completing on a worker), so the
/// `RustAsyncPoll` it constructs there hit a `ClassNotFoundException` and
/// aborted the process. Resolving app classes through this loader's
/// `loadClass` (see [`find_app_class`]) fixes it.
static APP_CLASS_LOADER: OnceLock<GlobalRef> = OnceLock::new();

/// Resolve a class by its JNI binary name (slash-separated, e.g.
/// `"io/idealyst/runtime/RustAsyncPoll"`), going through the captured app
/// [`APP_CLASS_LOADER`] when available so the lookup works from ANY thread —
/// not just the main thread / JVM-originated threads where `find_class`'s
/// system-classloader resolution happens to see app classes.
///
/// Falls back to `env.find_class` if the loader hasn't been captured yet
/// (pre-mount, or platform classes which the system loader can resolve
/// anywhere). Use this for any `io.idealyst.*` class that might be resolved
/// off a background thread; plain `find_class` is fine for `android.*` /
/// `java.*` platform classes.
pub(crate) fn find_app_class<'a>(
    env: &mut JNIEnv<'a>,
    binary_name: &str,
) -> jni::errors::Result<jni::objects::JClass<'a>> {
    let Some(loader) = APP_CLASS_LOADER.get() else {
        return env.find_class(binary_name);
    };
    // `ClassLoader.loadClass` wants the dotted binary name, not the
    // slash-separated JNI form.
    let dotted = binary_name.replace('/', ".");
    let jname = env.new_string(dotted)?;
    let class = env
        .call_method(
            loader.as_obj(),
            "loadClass",
            "(Ljava/lang/String;)Ljava/lang/Class;",
            &[JValue::Object(&jname)],
        )?
        .l()?;
    Ok(jni::objects::JClass::from(class))
}

/// Capture the `JavaVM` at library load time.
///
/// # Safety
///
/// Called by the JVM via dlsym. The `vm` pointer is valid for the
/// process lifetime; the `OnceLock` stores it safely.
#[no_mangle]
pub extern "system" fn JNI_OnLoad(vm: JavaVM, _reserved: *mut c_void) -> jint {
    // Set up logging once — panics in tag setup are non-fatal.
    let _ = std::panic::catch_unwind(|| {
        android_logger::init_once(
            android_logger::Config::default()
                .with_max_level(log::LevelFilter::Info)
                .with_tag("idealyst"),
        );
        // Route `runtime_shared::log` / `log_info!` through the same `log`
        // facade so author-level logs reach logcat instead of vanishing
        // into Android's discarded native stderr (the `StderrLogger`
        // fallback). Idempotent.
        crate::logger::install_logger();
    });
    let _ = JAVA_VM.set(vm);
    JNI_VERSION_1_6
}

/// Attach the current thread to the JVM and run `f` with the
/// resulting `JNIEnv`. Panics if `JNI_OnLoad` hasn't fired (which
/// can only happen if the library was loaded incorrectly).
pub(super) fn with_env<R>(f: impl FnOnce(&mut JNIEnv) -> R) -> R {
    let vm = JAVA_VM.get().expect("JNI_OnLoad has not been called");
    let mut env = vm
        .attach_current_thread_permanently()
        .expect("attach_current_thread_permanently");
    f(&mut env)
}

/// Publish the JVM + Android `Context` to the ecosystem-standard
/// [`ndk_context`] global. SDKs such as `camera`, `permissions` and
/// `device-admin` obtain the `JavaVM` / `Context` via
/// `ndk_context::android_context()` and call `Activity` methods on it
/// (`requestPermissions`, `startLockTask`, `startActivityForResult`);
/// since the idealyst host is a Kotlin `MainActivity` + JNI bridge (not a
/// `NativeActivity`), nothing populates that global unless we do here.
///
/// Runs on EVERY attach, not once per process: when an Activity finishes
/// and a new one starts in the same process (Back at a kiosk's root, then
/// the home app relaunching it), the published Context must be the live
/// Activity. Publishing only the first one left every SDK calling into a
/// destroyed Activity after a relaunch.
///
/// Each Activity is published through its own `GlobalRef`, kept in
/// [`PUBLISHED_CONTEXT`] rather than leaked. The previous one is held for
/// one more generation: a thread that read the old pointer just before the
/// swap may still be using it, so it is freed only at the swap after next.
/// The swap itself is `release` + `initialize` (`ndk_context` 0.1 has no
/// replace) on the main thread; off-main readers only take the JavaVM,
/// which never changes.
pub fn init_ndk_context(context: &GlobalRef) {
    use std::sync::Once;
    static LOADER: Once = Once::new();
    let Some(vm) = JAVA_VM.get() else { return };
    LOADER.call_once(|| {
        // Capture the app's ClassLoader off the Context while we're on the
        // main thread. `find_app_class` uses it to resolve `io.idealyst.*`
        // classes from background threads (e.g. the async executor's waker),
        // where a bare `find_class` would hit the system loader and fail. See
        // [`APP_CLASS_LOADER`]. One loader serves the whole process.
        let loader = with_env(|env| {
            let cl = env
                .call_method(
                    context.as_obj(),
                    "getClassLoader",
                    "()Ljava/lang/ClassLoader;",
                    &[],
                )
                .ok()?
                .l()
                .ok()?;
            env.new_global_ref(&cl).ok()
        });
        if let Some(loader) = loader {
            let _ = APP_CLASS_LOADER.set(loader);
        }
    });
    let vm_ptr = vm.get_java_vm_pointer() as *mut std::ffi::c_void;
    let ctx_ref = with_env(|env| {
        env.new_global_ref(context.as_obj())
            .expect("ndk_context: new_global_ref(context)")
    });
    let ctx_ptr = ctx_ref.as_obj().as_raw() as *mut std::ffi::c_void;
    let mut published = PUBLISHED_CONTEXT
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    // SAFETY: `vm_ptr` is the process-lifetime JavaVM captured in
    // `JNI_OnLoad`; `ctx_ptr` is a global ref stored in `PUBLISHED_CONTEXT`
    // below, which outlives its publication by one generation. `release`
    // runs only when a context was published before (its assert).
    unsafe {
        if published.current.is_some() {
            ndk_context::release_android_context();
        }
        ndk_context::initialize_android_context(vm_ptr, ctx_ptr);
    }
    let retired = published.previous.take();
    published.previous = published.current.replace(ctx_ref);
    drop(published);
    // Two generations old: no reader can still hold its pointer.
    drop(retired);
}

/// The Context refs published to `ndk_context` (see [`init_ndk_context`]).
#[derive(Default)]
struct PublishedContext {
    current: Option<GlobalRef>,
    previous: Option<GlobalRef>,
}

static PUBLISHED_CONTEXT: std::sync::Mutex<PublishedContext> =
    std::sync::Mutex::new(PublishedContext { current: None, previous: None });

/// Per-node animation state. Keyed by the raw `*JObject` pointer
/// extracted from each node's `GlobalRef` — the JVM keeps the
/// underlying object alive as long as we hold the `GlobalRef`, so the
/// pointer is stable for the node's lifetime.
///
/// We track:
/// - the *last applied* value for each animatable property, so
///   `apply_style` can detect "this property actually changed"
///   before launching an animator;
/// - the *running animator* per property, so a value change mid-
///   animation cancels the current animator and starts fresh without
///   leaking JVM objects;
/// - the persistent `GradientDrawable` used for background + border +
///   radii, so corner/stroke animation can mutate one drawable
///   instead of rebuilding it every frame.
#[derive(Default)]
pub(crate) struct NodeAnim {
    // Last-applied snapshots (Android pixel-space values).
    pub(crate) last_bg: Option<i32>,           // packed ARGB
    pub(crate) last_text_color: Option<i32>,   // packed ARGB
    pub(crate) last_caret_color: Option<i32>,  // packed ARGB — short-circuits redundant setTextCursorDrawable
    /// Effective `max_lines` last pushed to the TextView (`None` = the
    /// widget's own defaults: never limited, or the limit was removed).
    /// See `crate::text_truncation_policy`.
    pub(crate) last_max_lines: Option<u32>,
    /// The `TextView`'s horizontal gravity from before `text_align` first moved
    /// it, while an alignment is in force; `None` = no alignment to undo. See
    /// `crate::layout_policy::text_align_update`.
    pub(crate) natural_horizontal_gravity: Option<i32>,
    /// The opacity the last style stated, `Some(1.0)` once it has been dropped;
    /// `None` while no style has stated one. See `layout_policy::stated_or_rest`.
    pub(crate) last_alpha: Option<f32>,
    /// `AnimProp::Opacity` has written `alpha`, which is the one field for static
    /// and animated values. The animated value overrides the stylesheet from then
    /// on, as it does on web.
    pub(crate) anim_alpha_owned: bool,
    /// A presence state stating an opacity is in force on this view.
    pub(crate) presence_alpha_owned: bool,
    /// `AnimProp::BackgroundColor` has written the view's background.
    pub(crate) anim_background_owned: bool,
    /// `AnimProp::ForegroundColor` has written the text colour.
    pub(crate) anim_text_color_owned: bool,
    /// What each of these was before a style first replaced it, for a style that
    /// drops it. Read from the view, since each control has its own: an `EditText`'s
    /// text colours follow its theme, a `Button` has a text size and a background.
    /// The outer `None` is "not read yet"; the background, cursor and typeface can
    /// each be null.
    pub(crate) natural_text_colors: Option<GlobalRef>,
    pub(crate) natural_text_size_px: Option<f32>,
    pub(crate) natural_typeface: Option<Option<GlobalRef>>,
    pub(crate) natural_cursor: Option<Option<GlobalRef>>,
    pub(crate) natural_background: Option<Option<GlobalRef>>,
    /// `translationZ` (device px) the last style apply wrote for the
    /// node's stacking value; `None` = never written (still `0`). See
    /// `crate::z_index_policy`.
    pub(crate) last_translation_z: Option<f32>,
    /// The `LayoutParams` width and height the style last wrote, each
    /// `None` when the style left it alone; `None` while no style has set
    /// either. See `crate::layout_policy::size_hint_needs_write`.
    pub(crate) last_size_hint: Option<crate::layout_policy::SizeHint>,
    /// `true` once the view's outline shadow colors were cleared so its
    /// stacking Z casts no elevation shadow (API 28+). Set by
    /// `style::suppress_z_shadow`.
    pub(crate) z_shadow_suppressed: bool,
    /// `true` while the style states a visible `shadow`, drawn as an
    /// elevation shadow. Set by `style::apply_box_shadow`.
    pub(crate) box_shadow: bool,
    /// `true` while the TextView carries a `text_shadow` shadow layer, so
    /// a style without one clears it once instead of on every apply.
    pub(crate) text_shadow: bool,
    /// `true` while a stated `overflow` has the view's clip overridden, so
    /// a style that drops it restores the view's default. Set by
    /// `style::apply_overflow`.
    pub(crate) overflow_overridden: bool,
    pub(crate) last_padding: [Option<i32>; 4], // L, T, R, B
    /// The view was created with zero padding (`note_zero_padding`), so
    /// a first apply that wants zero has nothing to write.
    pub(crate) zero_padding_at_create: bool,
    pub(crate) last_radii: [Option<f32>; 4],   // tl, tr, br, bl (px)
    pub(crate) last_stroke_w: Option<i32>,
    pub(crate) last_stroke_color: Option<i32>,

    // Running animator handles, one per animatable bucket. Each is a
    // JVM `Animator` we cancel + restart on value change.
    pub(crate) anim_bg: Option<GlobalRef>,
    pub(crate) anim_text_color: Option<GlobalRef>,
    pub(crate) anim_alpha: Option<GlobalRef>,
    pub(crate) anim_padding: [Option<GlobalRef>; 4],
    pub(crate) anim_radii: [Option<GlobalRef>; 4],
    /// Single animator drives both stroke width and color (one
    /// `setStroke` call interpolates both at once via the Kotlin
    /// helper); no separate color slot needed.
    pub(crate) anim_stroke_w: Option<GlobalRef>,

    // Persistent drawable for backgrounds that have border/radius.
    // Held so corner/stroke animators can mutate one drawable
    // instead of `setBackground`-ing a fresh one every tick.
    pub(crate) drawable: Option<GlobalRef>,

    /// Persistent `RustBorderDrawable` set as the view's foreground
    /// when any of `border_{top,right,bottom,left}_width` is non-
    /// zero. The framework's per-side border API doesn't map onto
    /// Android's `GradientDrawable.setStroke` (uniform-only), so we
    /// paint per-side via this custom Drawable. Stashed across
    /// apply-style calls so repeated style applies mutate the same
    /// instance instead of churning the GC. `None` until the first
    /// border is requested.
    pub(crate) border_drawable: Option<GlobalRef>,
    /// Last-applied per-side border state (px widths, packed ARGB
    /// colors). Used to short-circuit the JNI call when nothing
    /// changed. Stored as an option array so a `0`-width side with a
    /// stale color doesn't trip an unnecessary update.
    pub(crate) last_border_widths: [Option<i32>; 4],
    pub(crate) last_border_colors: [Option<i32>; 4],
    /// Running ValueAnimator driving per-side border interpolation.
    /// Cancelled + restarted on each transitionable border change.
    pub(crate) anim_border: Option<GlobalRef>,
    /// Line pattern last pushed to `border_drawable` via
    /// `setBorderStyle`. `None` = nothing pushed to the current
    /// drawable yet (reset whenever the drawable is created or
    /// detached), so the first apply always sends it.
    pub(crate) last_border_style: Option<runtime_shared::BorderStyle>,

    /// The node's `background_gradient` stops, resolved to sRGB: the
    /// authored list (sorted by offset, what `GradientStopColor(idx)`
    /// indexes) and its CSS-premultiplied rewrite, which is what
    /// `GradientDrawable` is handed (it mixes straight alpha; see
    /// `runtime_shared::gradient`). Stashed by
    /// `apply_gradient_to_drawable` so the per-frame
    /// `set_animated_color(GradientStopColor)` path can overwrite one
    /// stop and call `setColors` on the stored drawable without
    /// re-resolving the stylesheet. Empty when the node has no gradient.
    pub(crate) gradient_stops: runtime_shared::gradient::GradientStops,

    /// Static `transform: translate(N%, …)` requests, stashed at
    /// apply-style time and resolved against the view's actual
    /// pixel dimensions in the layout pass. CSS-spec translate-% is
    /// BOX-relative, so we can't compute the px shift until Taffy
    /// produces a frame. `None` on an axis means "no percent
    /// translate requested" (a `Length::Px` translate was already
    /// applied directly at style time). The axis's px share is in it:
    /// the list's translates add up.
    pub(crate) transform_translate_x: Option<runtime_shared::AxisTranslate>,
    pub(crate) transform_translate_y: Option<runtime_shared::AxisTranslate>,

    /// Last statically-applied transform, as (axis-write mask,
    /// [tx_px, ty_px, sx, sy, rot_deg]). `None` before the first
    /// `apply_transform`. Gates `transitions { transform: … }`: the
    /// first apply snaps (CSS parity — transitions fire on *changes*)
    /// and identical re-applies (theme toggles re-firing a cohort)
    /// don't restart the slide. See
    /// `crate::transform_transition_policy`.
    pub(crate) last_static_transform: Option<(u8, [f32; 5])>,

    /// Radial gradient extent + radius factor, stashed when a
    /// `GradientKind::Radial` is applied. `GradientDrawable.setGradientRadius`
    /// takes pixels, but at apply-style time the view hasn't been
    /// measured yet — `getMeasuredWidth/Height` both return 0, and
    /// the apply path falls back to a fixed default. The layout
    /// pass calls `sync_radial_gradient_radius` with the just-laid-
    /// out frame to recompute the radius and write the real value.
    pub(crate) gradient_radial_extent: Option<runtime_shared::RadialExtent>,
    pub(crate) gradient_radial_radius_factor: Option<f32>,

    /// Handle of the node's `StateCallback` (`callback_registry`), held
    /// by the JVM-side `RustStateListener`. Freed when the node is
    /// unstyled; a late dispatch then finds nothing. Zero means none
    /// made yet.
    pub(crate) state_callback_ptr: jlong,
}

pub struct AndroidBackend {
    /// Application/Activity context — used as the first argument to
    /// every `View(Context)` constructor.
    pub(crate) context: GlobalRef,
    /// Root container provided by the Activity. `finish` is a no-op
    /// because we don't own the root; we just append into it.
    pub(crate) root: GlobalRef,
    /// Per-node animation state, keyed by raw `JObject*` pointer.
    /// Entries created lazily on first `apply_style`; removed on
    /// `on_node_unstyled` via the framework's lifecycle hook.
    pub(crate) anim_state: HashMap<usize, NodeAnim>,
    /// Views made `INVISIBLE` for `display: none`, keyed like
    /// `anim_state`. See `runtime_shared::display_none`: only these are
    /// ever made visible again, so a portal hidden behind another screen
    /// (`overlay::set_hidden`) stays hidden.
    pub(crate) display_none: runtime_shared::DisplayNoneTracker<usize>,
    /// Icons and spinners, keyed like `anim_state`: whether each one's tint
    /// is its `color` prop or its own style's `color`
    /// (`runtime_shared::glyph_tint`), painted by
    /// `primitives::icon::paint_tint` / `activity_indicator::paint_tint`.
    pub(crate) glyph_tints: runtime_shared::GlyphTints<usize>,
    /// What live setters write through (`live.rs`).
    pub(crate) live: live::LiveState,
    /// External single-axis scrollers (SDK leaves like `codeblock`) by node
    /// key. `apply_style` diverts the author's `padding_*` on these to the
    /// view's own `setPadding` (the widget sets `clipToPadding = false`, so
    /// the padding scrolls with the content — web's `<pre> { padding }`
    /// model) and strips it from the Taffy style; the generic
    /// `View.measure` measure_fn already includes view padding. Populated
    /// by [`Self::register_external_scroller`]. Mirrors the iOS/macOS
    /// `external_content_measures` registries.
    pub(crate) external_scrollers: std::collections::HashSet<usize>,
    /// An external scroller's content font: the base text style its SDK
    /// registered ([`Self::set_external_content_font`]) and the font facets
    /// last set on the content. `apply_style` layers the author's font
    /// facets over the base (`StyleRules::typography_over`) and sets them
    /// on the widget's content TextView (`contentView()`), as it diverts
    /// padding to `setPadding`: the author styles the scroller, the text
    /// lives in the TextView, and a TextView inherits nothing from the view
    /// around it.
    pub(crate) external_content_fonts: HashMap<usize, (StyleRules, Option<StyleRules>)>,
    /// ScrollView outer→inner mapping. Keyed by the outer
    /// (framework-visible) ScrollView's raw `JObject*` pointer; value
    /// is a `GlobalRef` to its inner LinearLayout, where child
    /// inserts actually land. Populated by `scroll_view::create`,
    /// cleared in `on_node_unstyled` (most ScrollViews are styled;
    /// for unstyled instances the entry persists for the backend's
    /// lifetime — small and bounded).
    pub(crate) scroll_view_inner: HashMap<usize, GlobalRef>,
    /// Per-portal state. Keyed by the dialog's content-holder
    /// node's raw `JObject*` pointer. Populated by `overlay::create`,
    /// removed by `release_portal`. `view::insert` looks here to
    /// detect that a portal's content holder shouldn't be spliced
    /// into the surrounding parent view — the dialog window owns
    /// its parenting.
    pub(crate) portal_instances: primitives::overlay::PortalInstances,
    /// Taffy layout tree. Mirrors the iOS backend: every backend-
    /// created view registers a Taffy node, every `insert` adds the
    /// child to the parent's Taffy node, every `apply_style` mirrors
    /// the resolved style into Taffy. `finish` (and any later
    /// `apply_style` on a mounted view) runs `compute(root, vw, vh)`
    /// and writes per-child `FrameLayout.LayoutParams { leftMargin,
    /// topMargin, width, height }` so absolute-positioned and
    /// flex-laid-out children both land where Taffy says they should.
    pub(crate) layout: runtime_layout::LayoutTree,
    /// Live `keyboard_avoiding_view`s, keyed like `view_to_layout`. See
    /// `imp::soft_keyboard`.
    pub(crate) keyboard_avoiders: HashMap<usize, soft_keyboard::Avoider>,
    /// Per-`text_input` `(keyboard kind, secure)`, keyed like `anim_state`.
    /// Android has ONE native setting for both (`setInputType`), so a
    /// change to either recomputes from the pair
    /// (`primitives::text_input::input_type`). Written fresh by every
    /// `create_text_input` — which also makes a reused key from a released
    /// field harmless — and dropped in `on_node_unstyled`.
    pub(crate) text_input_modes:
        HashMap<usize, (runtime_shared::primitives::text_input::KeyboardKind, bool)>,
    /// Per-editor theme hint colors (`getHintTextColors`), captured before
    /// a placeholder ink first replaces them, so `None` can put them back.
    /// Keyed and dropped like `text_input_modes`.
    pub(crate) natural_hint_colors: HashMap<usize, GlobalRef>,
    /// View pointer → (`GlobalRef`, Taffy node). Indexed by the same
    /// raw `JObject*` pointer scheme as `anim_state`. Iterated in the
    /// layout pass to apply computed frames.
    pub(crate) view_to_layout:
        HashMap<usize, (GlobalRef, runtime_layout::LayoutNode)>,
    /// Per-`Typeface` registry of custom fonts. Filled by
    /// `register_asset_impl` for `AssetTag::Font`
    /// (bytes → Android `Typeface.createFromFile`) and
    /// `register_typeface_impl` (records the (weight, style) →
    /// Typeface map per family). Consulted by the style applier to
    /// drive `TextView.setTypeface`.
    pub(crate) font_registry: font::FontRegistry,
    /// `Position::Sticky` bookkeeping. Keyed by the enclosing
    /// scroller's JObject pointer (any axis); the
    /// entry holds a Kotlin `RustStickyScrollListener` that
    /// dispatches per-scroll-event recompute back into
    /// [`sticky::on_scroll_event`]. See [`sticky`] for the rationale
    /// (side registry over ScrollView subclass).
    pub(crate) sticky_registry: sticky::StickyRegistry,
    /// User-supplied `on_scroll` callbacks for `scroll_view` nodes.
    /// Keyed by the scroll view's JObject pointer. Lives parallel to
    /// `sticky_registry` so both subsystems can ride the single
    /// `setOnScrollChangeListener` slot Android allows per view \u{2014}
    /// the JNI dispatch fans out to both registries on every scroll
    /// event.
    pub(crate) scroll_observers: std::collections::HashMap<usize, Rc<dyn Fn(f32, f32)>>,
    /// `on_end_reached` watchers on `RecyclerView`s, keyed like
    /// `scroll_observers`, called with `(offset, viewport, content)` in
    /// device px. A `scroll_view`'s watcher lives in `scroll_observers`;
    /// see `primitives::scroll_view::observe_end`.
    pub(crate) list_end_watchers: std::collections::HashMap<usize, Rc<dyn Fn(i32, i32, i32)>>,
    /// Centralized "Kotlin `RustStickyScrollListener` attached to
    /// this scroll view" map, refcounted across the sticky subsystem
    /// and `on_scroll`. Both call into [`sticky::ensure_scroll_listener`]
    /// to install once; the listener is detached only when both
    /// subsystems release.
    pub(crate) scroll_listeners: std::collections::HashMap<usize, jni::objects::GlobalRef>,
    /// Sticky views whose `apply_style` ran BEFORE their first
    /// `insert`, so the parent walk couldn't yet find an enclosing
    /// scroll view. Realize calls `apply_style` (via
    /// `attach_style`) while building the primitive, then inserts it
    /// into its parent (`insert_impl`) afterwards — so at apply-style time the child is still a
    /// detached floating view. We stash `(view_ptr, threshold)`
    /// here and complete the registration in `insert` once the
    /// view is actually in a parent chain. Mirrors iOS's
    /// `pending_sticky`.
    pub(crate) pending_sticky: HashMap<usize, runtime_shared::sticky::StickyInsets>,
    /// `virtual_grid` instances, keyed by their view's JObject pointer.
    pub(crate) virtual_grid_registry: primitives::virtual_grid::GridRegistry,
    /// Portal overlays awaiting their first laid-out frame. Each is the
    /// overlay `FrameLayout`'s `GlobalRef`, set `View.INVISIBLE` at
    /// `create_overlay_portal` time and flipped back to `View.VISIBLE`
    /// at the END of the next `run_layout_pass`. Prevents the bug where
    /// a portal overlay paints one unlaid-out frame at the 0,0 origin on
    /// mount (children not yet centered) — the overlay literally cannot
    /// paint until it's been laid out, so the modal is centered from its
    /// first VISIBLE frame regardless of AV/Choreographer timing.
    pub(crate) pending_reveal: Vec<jni::objects::GlobalRef>,
    /// Content-view pointers of "detached window roots" — views that
    /// live in their OWN `WindowManager` window (the `screen_recorder`
    /// private layer's PixelCopy-excluded overlay) rather than in the
    /// Activity `root`. Two consult sites:
    ///
    /// - `view::insert` SKIPS the `parent.addView` reparent for these,
    ///   exactly like a portal content holder. Realize's
    ///   `insert(parent, private_layer_node)` would otherwise try to splice
    ///   the window-root into the main (captured) tree — Android would
    ///   throw `IllegalStateException("child already has a parent")`
    ///   because it's already added via `WindowManager.addView`, and
    ///   even if it didn't, reparenting into the captured window would
    ///   defeat exclusion.
    /// - `run_layout_pass` SKIPS these roots when building the frame
    ///   batch: the top-level view of a `WindowManager` window is
    ///   positioned by its `WindowManager.LayoutParams` (full-screen),
    ///   not by a `MarginLayoutParams` — wrapping it would break the
    ///   window. Its CHILDREN still get Taffy frames normally.
    ///
    /// The entry holds the `WindowManager.LayoutParams` `GlobalRef`
    /// used at `addView` time; `removeView` in
    /// `release_private_layer_window` tears the window down.
    pub(crate) detached_window_roots:
        HashMap<usize, jni::objects::GlobalRef>,
    /// The app-level keyboard source installed by `set_keyboard_sink`: the
    /// leaked `KeyboardSinkCallback` box plus the `RustGlobalKeyListener` on
    /// the root view that holds its pointer and trampolines into
    /// `nativeGlobalKey` / `nativeKeyFocusLost`. `Some` while a sink is
    /// installed; detached + freed when replaced or cleared.
    pub(crate) app_key: Option<keyboard::AppKeySource>,
    /// The app-level pointer source installed by `set_pointer_sink`: the
    /// leaked `PointerSinkCallback` box plus the `RustGlobalPointerListener`
    /// (window-callback wrapper, captured-pointer listener, cursor shield)
    /// holding its pointer. `Some` while a sink is installed; detached +
    /// freed when replaced or cleared. See `imp::pointer`.
    pub(crate) app_pointer: Option<pointer::AppPointerSource>,
    /// Decoded `image_asset` sources by id (`register_asset`,
    /// `AssetTag::Image`). See `primitives::image`.
    pub(crate) image_cache: primitives::image::ImageCache,
    /// Load state of every live image view, by node key. The layout pass
    /// re-rasterizes SVGs from here. See `primitives::image`.
    pub(crate) image_states: primitives::image::ImageStates,
    /// The Kotlin `RustSystemBack` routing system Back to the app's
    /// `on_back` handlers; `None` when the staged runtime lacks it. Removed
    /// from the Activity's dispatcher at `newcore::stop`. See
    /// `imp::system_back`.
    pub(crate) system_back: Option<system_back::SystemBack>,
    /// Taffy nodes heading subtrees the scene discarded
    /// (`Host::release_subtree`) and the content of released portals,
    /// awaiting [`AndroidBackend::drain_released_subtrees`] at the start of
    /// the next layout pass. Batched there so freeing N removed rows costs
    /// one reverse index, not N.
    pub(crate) released_subtrees: Vec<runtime_layout::LayoutNode>,
}

/// Read the device's `density` (screen-pixels-per-dp) from the
/// host view's resources. `1.0` on the unlikely happy-path where
/// the call fails (preserves the dp-as-pixel fallback in the rest
/// of the style path).
pub(crate) fn density_of(env: &mut JNIEnv, view: &JObject) -> Option<f32> {
    let resources = env
        .call_method(view, "getResources", "()Landroid/content/res/Resources;", &[])
        .and_then(|v| v.l())
        .ok()?;
    let metrics = env
        .call_method(
            &resources,
            "getDisplayMetrics",
            "()Landroid/util/DisplayMetrics;",
            &[],
        )
        .and_then(|v| v.l())
        .ok()?;
    let density: f32 = env
        .get_field(&metrics, "density", "F")
        .and_then(|v| v.f())
        .ok()?;
    Some(density)
}

runtime_tls::thread_local! {
    /// Cached `android.widget.TextView` class. Used by `is_text_view`
    /// (apply_style's padding + text-styling branches), which fires
    /// once per styled view per apply pass — easily the busiest
    /// classloader probe in the backend.
    static TEXTVIEW_CLASS: std::cell::RefCell<Option<GlobalRef>> =
        std::cell::RefCell::new(None);

    /// Cached `android.widget.EditText` class. Used by `is_edit_text` to
    /// distinguish editable inputs (which keep their native default text
    /// color) from display text views (which default to the theme color).
    static EDITTEXT_CLASS: std::cell::RefCell<Option<GlobalRef>> =
        std::cell::RefCell::new(None);

    /// Cached `android.view.View` class. Used as the element type when
    /// building the `View[]` handed to the batch frame applier.
    static VIEW_CLASS: std::cell::RefCell<Option<GlobalRef>> =
        std::cell::RefCell::new(None);

    /// Cached `io.idealyst.runtime.RustLayoutApply` class — the JVM-side
    /// batch frame applier. `find_class` is a slow classloader probe; the
    /// layout pass calls its static `applyFrames` every pass (60 Hz under
    /// animation), so resolve the class once and reuse.
    static LAYOUT_APPLY_CLASS: std::cell::RefCell<Option<GlobalRef>> =
        std::cell::RefCell::new(None);

    /// `RustViewMeasure.probe`, the one-call size probe every measure_fn
    /// goes through ([`probe_measure`]).
    static VIEW_MEASURE_PROBE: std::cell::RefCell<Option<StaticMethod>> =
        std::cell::RefCell::new(None);

    /// `io.idealyst.runtime.RustLabel`, for [`is_label`].
    static LABEL_CLASS: std::cell::RefCell<Option<GlobalRef>> =
        std::cell::RefCell::new(None);

    /// `android.view.ViewGroup`, for `is_view_group` (the sticky and
    /// teardown walks ask it of every view they visit).
    static VIEW_GROUP_CLASS: std::cell::RefCell<Option<GlobalRef>> =
        std::cell::RefCell::new(None);

    /// `RustViewStyle.scrollSurface`, written on every style pass.
    static SCROLL_SURFACE: std::cell::RefCell<Option<StaticMethod>> =
        std::cell::RefCell::new(None);

    /// This layout pass's answers to `View.measure` probes, keyed by view
    /// and `(widthSpec, heightSpec)`. Open only while a pass runs
    /// ([`MeasurePass`]); see `crate::measure_memo_policy`.
    static MEASURE_MEMO: std::cell::RefCell<
        crate::measure_memo_policy::PassMemo<(usize, i32, i32), (i32, i32)>,
    > = std::cell::RefCell::new(crate::measure_memo_policy::PassMemo::new());

    /// This layout pass's text min-content widths in px, keyed by view.
    pub(crate) static MIN_CONTENT_MEMO: std::cell::RefCell<
        crate::measure_memo_policy::PassMemo<usize, i32>,
    > = std::cell::RefCell::new(crate::measure_memo_policy::PassMemo::new());

    /// Display density (dp → px scaling), constant for the lifetime of
    /// the Activity. Cached after the first successful read; reused on
    /// every dp-to-px conversion in the per-view layout path. The 5
    /// JNI calls behind a fresh density read add up fast on big trees.
    static CACHED_DENSITY: std::cell::Cell<Option<f32>> =
        std::cell::Cell::new(None);

    /// Last viewport size (dp) mirrored into the reactive
    /// `runtime_shared::viewport_size()` signal. `viewport_size()` is
    /// called every layout pass to feed Taffy; we only want to *notify*
    /// reactive subscribers when the size actually changes, and we must
    /// do it OUTSIDE the layout pass (see `viewport_size` for why), so
    /// this dedups repeated same-size samples and coalesces the deferred
    /// mirror to one microtask per real change.
    ///
    /// The third component is the display density the size was read at,
    /// mirrored as the display scale (`srcset` image picks): a density
    /// change re-mirrors even when the dp size happens to match.
    static LAST_MIRRORED_VIEWPORT: std::cell::Cell<Option<(f32, f32, f32)>> =
        std::cell::Cell::new(None);
}

/// Get the display density, computing on the first call and reusing
/// the cached value afterwards. Density is per-display and we don't
/// support display changes mid-mount, so the cache lifetime equals
/// the Activity lifetime — see `CACHED_DENSITY` for the thread-local
/// hand-off. Falls back to 1.0 (caller-side default) on JNI failure;
/// the layout writes are best-effort.
/// The display density from an Android `Context` (an Activity), 1.0 when
/// the JNI read fails. The boot's first `display_scale` report, before the
/// host view is measured (newcore.rs, `start`).
pub(crate) fn display_density(context: &jni::objects::GlobalRef) -> f32 {
    with_env(|env| match density_of(env, context.as_obj()) {
        Some(d) => d,
        None => {
            let _ = env.exception_clear();
            1.0
        }
    })
}

fn cached_density(env: &mut JNIEnv, view: &JObject) -> f32 {
    if let Some(d) = CACHED_DENSITY.with(|c| c.get()) {
        return d;
    }
    let d = density_of(env, view).unwrap_or(1.0);
    CACHED_DENSITY.with(|c| c.set(Some(d)));
    d
}

/// `dp` in device px at the display's density, rounded: the conversion
/// every style write uses. Reads the cached density
/// ([`cached_density`]) rather than `backend_android_core`'s
/// `dp_to_px`, which reads it through three JNI calls each time and runs
/// for every padding side, border width and radius a style applies.
pub(crate) fn dp_to_px(env: &mut JNIEnv, view: &JObject, dp: f32) -> i32 {
    (dp * cached_density(env, view)).round() as i32
}

/// A class pinned by a global reference, looked up once into `slot` (a
/// thread-local's cell). `find_class` is a classloader probe, and a mount
/// creates drawables by the dozen.
pub(crate) fn cached_class(
    env: &mut JNIEnv,
    slot: &std::cell::RefCell<Option<GlobalRef>>,
    name: &str,
) -> Option<GlobalRef> {
    if slot.borrow().is_none() {
        match env.find_class(name).and_then(|c| env.new_global_ref(&c)) {
            Ok(g) => *slot.borrow_mut() = Some(g),
            Err(_) => {
                let _ = env.exception_clear();
                return None;
            }
        }
    }
    slot.borrow().clone()
}

/// Install a generic `View.measure(...)`-based Taffy measure_fn on
/// the given view's layout node. Used by `create_external` so author-
/// supplied native views (HorizontalScrollView, CardView, …) report a
/// sensible preferred size to the flex layout instead of collapsing
/// to 0×0.
///
/// The measure function:
///   - Maps Taffy's `AvailableSpace` to Android `MeasureSpec` modes:
///     `Definite(w)` → `AT_MOST | w_px`, `MaxContent` → UNSPECIFIED
///     (TextView's natural max width), `MinContent` → `EXACTLY 0`.
///   - Calls `view.measure(width_spec, height_spec)`.
///   - Reads `getMeasuredWidth/Height` and converts back to dp.
///
/// Container views (FrameLayout, the HorizontalScrollView used by
/// RustCodeBlock) measure their children internally during this call,
/// so the reported size accounts for the whole subtree.
fn install_external_measure_fn(b: &mut AndroidBackend, view: &GlobalRef) {
    let layout = b.layout_for_view(view);
    let view_for_measure = view.clone();
    b.layout.set_measure_fn(
        layout,
        std::rc::Rc::new(move |known_dimensions, available_space| {
            measure_external_view(&view_for_measure, known_dimensions, available_space)
        }),
    );
}

/// Implementation of [`install_external_measure_fn`]'s measure
/// callback. Split out for clarity; the closure body is just a
/// shim that hands its args here.
fn measure_external_view(
    view: &GlobalRef,
    known_dimensions: runtime_layout::Size<Option<f32>>,
    available_space: runtime_layout::Size<runtime_layout::AvailableSpace>,
) -> runtime_layout::Size<f32> {
    use crate::measure_memo_policy::{at_most_or_unspecified, exactly, UNSPECIFIED};
    use runtime_layout::AvailableSpace;
    with_env(|env| {
        let view_obj = view.as_obj();
        let density = cached_density(env, &view_obj);
        let make_spec = |known: Option<f32>, avail: AvailableSpace| -> i32 {
            // Only honor a positive known dimension as EXACTLY — a
            // known=Some(0.0) is Taffy's MinContent intrinsic-size
            // probe, NOT "you must be 0 tall", and Android's
            // MeasureSpec.EXACTLY clamps the view to literally 0
            // pixels (the codeblock vanishes). For zero / min-content
            // / non-finite cases, fall through to UNSPECIFIED so the
            // view returns its preferred size — same convention the
            // text primitive's measure_fn uses.
            if let Some(dp) = known {
                if dp > 0.0 {
                    return exactly((dp * density).round() as i32);
                }
            }
            match avail {
                AvailableSpace::Definite(dp) if dp > 0.0 => at_most_or_unspecified(dp, density),
                _ => UNSPECIFIED,
            }
        };
        let w_spec = make_spec(known_dimensions.width, available_space.width);
        let h_spec = make_spec(known_dimensions.height, available_space.height);
        let (w_px, h_px) = probe_measure(env, &view_obj, w_spec, h_spec);
        runtime_layout::Size {
            width: w_px as f32 / density,
            height: h_px as f32 / density,
        }
    })
}

/// A Kotlin runtime static method, resolved once: the class pinned by a
/// global reference (which keeps the method id valid) and the method id.
/// `find_class` and a by-name call each probe the classloader / method
/// table, which on a measure path run hundreds of times a pass.
pub(crate) struct StaticMethod {
    class: GlobalRef,
    id: jni::objects::JStaticMethodID,
}

impl StaticMethod {
    /// Resolve `class.name(sig)`, caching it in `slot`. `None` (a pending
    /// exception cleared) when the runtime lacks it.
    pub(crate) fn cached<'s>(
        env: &mut JNIEnv,
        slot: &'s std::cell::RefCell<Option<StaticMethod>>,
        class: &str,
        name: &str,
        sig: &str,
    ) -> Option<std::cell::Ref<'s, StaticMethod>> {
        if slot.borrow().is_none() {
            let resolved = (|| -> jni::errors::Result<StaticMethod> {
                let local = env.find_class(class)?;
                let id = env.get_static_method_id(&local, name, sig)?;
                Ok(StaticMethod { class: env.new_global_ref(&local)?, id })
            })();
            match resolved {
                Ok(m) => *slot.borrow_mut() = Some(m),
                Err(_) => {
                    let _ = env.exception_clear();
                    return None;
                }
            }
        }
        std::cell::Ref::filter_map(slot.borrow(), Option::as_ref).ok()
    }

    /// Call the method, returning `long`. 0 on a Java exception (cleared).
    ///
    /// # Safety
    /// `args` must match the signature the method was resolved with, and
    /// that signature must return `J`.
    pub(crate) unsafe fn call_long(&self, env: &mut JNIEnv, args: &[jni::sys::jvalue]) -> i64 {
        let class = <&jni::objects::JClass>::from(self.class.as_obj());
        let ret = jni::signature::ReturnType::Primitive(jni::signature::Primitive::Long);
        env.call_static_method_unchecked(class, self.id, ret, args)
            .and_then(|v| v.j())
            .unwrap_or_else(|_| {
                let _ = env.exception_clear();
                0
            })
    }

    /// [`Self::call_long`] for a method returning an object. `None` on a
    /// Java exception (cleared) or a null result.
    ///
    /// # Safety
    /// As [`Self::call_long`], for a signature returning an object.
    pub(crate) unsafe fn call_object<'local>(
        &self,
        env: &mut JNIEnv<'local>,
        args: &[jni::sys::jvalue],
    ) -> Option<JObject<'local>> {
        let class = <&jni::objects::JClass>::from(self.class.as_obj());
        match env
            .call_static_method_unchecked(class, self.id, jni::signature::ReturnType::Object, args)
            .and_then(|v| v.l())
        {
            Ok(o) if !o.is_null() => Some(o),
            Ok(_) => None,
            Err(_) => {
                let _ = env.exception_clear();
                None
            }
        }
    }

    /// [`Self::call_long`] for a method returning `void`. A Java exception
    /// is cleared.
    ///
    /// # Safety
    /// As [`Self::call_long`], for a signature returning `V`.
    pub(crate) unsafe fn call_void(&self, env: &mut JNIEnv, args: &[jni::sys::jvalue]) {
        let class = <&jni::objects::JClass>::from(self.class.as_obj());
        let ret = jni::signature::ReturnType::Primitive(jni::signature::Primitive::Void);
        if env.call_static_method_unchecked(class, self.id, ret, args).is_err() {
            let _ = env.exception_clear();
        }
    }

    /// [`Self::call_long`] for a method returning `int`.
    ///
    /// # Safety
    /// As [`Self::call_long`], for a signature returning `I`.
    pub(crate) unsafe fn call_int(&self, env: &mut JNIEnv, args: &[jni::sys::jvalue]) -> i32 {
        let class = <&jni::objects::JClass>::from(self.class.as_obj());
        let ret = jni::signature::ReturnType::Primitive(jni::signature::Primitive::Int);
        env.call_static_method_unchecked(class, self.id, ret, args)
            .and_then(|v| v.i())
            .unwrap_or_else(|_| {
                let _ = env.exception_clear();
                0
            })
    }
}

/// Opens this thread's measure memos for one layout pass and closes them
/// on drop, so no answer outlives the pass it was measured in.
pub(crate) struct MeasurePass(());

impl MeasurePass {
    pub(crate) fn begin() -> Self {
        MEASURE_MEMO.with(|m| m.borrow_mut().begin());
        MIN_CONTENT_MEMO.with(|m| m.borrow_mut().begin());
        MeasurePass(())
    }
}

impl Drop for MeasurePass {
    fn drop(&mut self) {
        MEASURE_MEMO.with(|m| m.borrow_mut().end());
        MIN_CONTENT_MEMO.with(|m| m.borrow_mut().end());
    }
}

/// `view.measure(width_spec, height_spec)`'s measured size in px, through
/// `RustViewMeasure.probe` (which also puts the view back at its laid-out
/// frame). Within a layout pass a repeated spec is answered from the pass's
/// memo instead of re-running the measure: see `crate::measure_memo_policy`.
pub(crate) fn probe_measure(
    env: &mut JNIEnv,
    view: &JObject,
    width_spec: i32,
    height_spec: i32,
) -> (i32, i32) {
    memoized_measure(view, width_spec, height_spec, || {
        let packed = VIEW_MEASURE_PROBE.with(|slot| {
            let method = StaticMethod::cached(
                env,
                slot,
                "io/idealyst/runtime/RustViewMeasure",
                "probe",
                "(Landroid/view/View;II)J",
            )?;
            // SAFETY: the arguments match `(Landroid/view/View;II)J`.
            Some(unsafe {
                method.call_long(
                    env,
                    &[
                        JValue::Object(view).as_jni(),
                        JValue::Int(width_spec).as_jni(),
                        JValue::Int(height_spec).as_jni(),
                    ],
                )
            })
        });
        packed.map_or((0, 0), |p| ((p >> 32) as i32, p as i32))
    })
}

/// This pass's answer for `(view, width_spec, height_spec)`, or `measure`'s,
/// recorded for the rest of the pass (`MEASURE_MEMO`).
pub(crate) fn memoized_measure(
    view: &JObject,
    width_spec: i32,
    height_spec: i32,
    measure: impl FnOnce() -> (i32, i32),
) -> (i32, i32) {
    let key = (view.as_raw() as usize, width_spec, height_spec);
    if let Some(hit) = MEASURE_MEMO.with(|m| m.borrow().get(&key)) {
        return hit;
    }
    let _t = phase_timer::PhaseTimer::start("measure_probe");
    let answer = measure();
    MEASURE_MEMO.with(|m| m.borrow_mut().put(key, answer));
    answer
}

/// Install a `text_area`-specific measure_fn: measure the EditText's content
/// height via [`measure_external_view`], then re-bound it by `min_rows`/
/// `max_rows` using the widget's REAL `getLineHeight()` (the shared
/// cross-backend rows→px contract — not an estimate). Past the cap the EditText
/// scrolls its own content. With no row bounds it's the plain external measure.
pub(crate) fn install_text_area_measure_fn(
    b: &mut AndroidBackend,
    view: &GlobalRef,
    min_rows: Option<u32>,
    max_rows: Option<u32>,
) {
    if min_rows.is_none() && max_rows.is_none() {
        install_external_measure_fn(b, view);
        return;
    }
    let layout = b.layout_for_view(view);
    let view_for_measure = view.clone();
    b.layout.set_measure_fn(
        layout,
        std::rc::Rc::new(move |known_dimensions, available_space| {
            let base = measure_external_view(&view_for_measure, known_dimensions, available_space);
            // Read the widget's line height + vertical padding (px → dp). A
            // separate `with_env` from `measure_external_view`'s — sequential,
            // not nested.
            let (line_dp, vpad_dp) = with_env(|env| {
                let obj = view_for_measure.as_obj();
                let density = cached_density(env, &obj);
                let read_i = |env: &mut JNIEnv, m: &str| {
                    env.call_method(&obj, m, "()I", &[]).and_then(|v| v.i()).unwrap_or(0) as f32
                };
                let line = read_i(env, "getLineHeight") / density;
                let pad = (read_i(env, "getPaddingTop") + read_i(env, "getPaddingBottom"))
                    / density
                    / 2.0;
                (line, pad)
            });
            let content_h = base.height - vpad_dp * 2.0;
            let h = runtime_shared::primitives::text_area::resolve_text_area_height(
                content_h, line_dp, vpad_dp, min_rows, max_rows,
            );
            runtime_layout::Size {
                width: known_dimensions.width.unwrap_or(base.width),
                height: known_dimensions.height.unwrap_or(h),
            }
        }),
    );
}

/// `true` when `view` is a `TextView` (or any subclass like
/// `EditText`, `IdealystLabel`). Used by `apply_rules` to gate the
/// `setPadding` / text-styling branches without hitting `find_class`
/// per call.
pub(crate) fn is_text_view(env: &mut JNIEnv, view: &JObject) -> bool {
    TEXTVIEW_CLASS.with(|slot| {
        let mut borrow = slot.borrow_mut();
        if borrow.is_none() {
            if let Ok(class) = env.find_class("android/widget/TextView") {
                if let Ok(g) = env.new_global_ref(&class) {
                    *borrow = Some(g);
                }
            }
        }
        let Some(g) = borrow.as_ref() else {
            return false;
        };
        let class_obj = g.as_obj();
        let class: &jni::objects::JClass = unsafe {
            std::mem::transmute::<&JObject, &jni::objects::JClass>(class_obj)
        };
        env.is_instance_of(view, class).unwrap_or(false)
    })
}

/// `true` when `view` is a `RustLabel` — the `text` primitive. It is not a
/// `TextView`, so code that styles or reads text asks [`is_text_view`] OR
/// this, and calls the shared setters through `text_call!`.
pub(crate) fn is_label(env: &mut JNIEnv, view: &JObject) -> bool {
    let Some(class) = LABEL_CLASS.with(|slot| cached_class(env, slot, "io/idealyst/runtime/RustLabel")) else {
        return false;
    };
    env.is_instance_of(view, <&jni::objects::JClass>::from(class.as_obj()))
        .unwrap_or(false)
}

/// `true` when `view` is an `EditText` (or subclass). Used by
/// `apply_rules` to keep editable inputs on their native default text
/// color — only non-editable display text (`text()`, button titles) gets
/// the theme-color default for an unstyled `color`. `EditText` extends
/// `TextView`, so `is_text_view` alone can't tell them apart.
pub(crate) fn is_edit_text(env: &mut JNIEnv, view: &JObject) -> bool {
    EDITTEXT_CLASS.with(|slot| {
        let mut borrow = slot.borrow_mut();
        if borrow.is_none() {
            if let Ok(class) = env.find_class("android/widget/EditText") {
                if let Ok(g) = env.new_global_ref(&class) {
                    *borrow = Some(g);
                }
            }
        }
        let Some(g) = borrow.as_ref() else {
            return false;
        };
        let class_obj = g.as_obj();
        let class: &jni::objects::JClass = unsafe {
            std::mem::transmute::<&JObject, &jni::objects::JClass>(class_obj)
        };
        env.is_instance_of(view, class).unwrap_or(false)
    })
}

/// Get the `android.view.View` class as a pinned `GlobalRef`, looked up
/// once (mirrors the other lazily-cached class refs). Used as the
/// element type when allocating the `View[]` handed to
/// [`apply_frames_batch`].
fn cached_view_class(env: &mut JNIEnv) -> Option<GlobalRef> {
    VIEW_CLASS.with(|slot| {
        let mut borrow = slot.borrow_mut();
        if borrow.is_none() {
            let class = env.find_class("android/view/View").ok()?;
            *borrow = Some(env.new_global_ref(&class).ok()?);
        }
        borrow.clone()
    })
}

/// Get the `io.idealyst.runtime.RustLayoutApply` class as a pinned
/// `GlobalRef`, looked up once. `find_class` is a slow classloader probe
/// and the layout pass calls the class's static `applyFrames` every
/// pass, so cache the class to skip the probe each time.
fn cached_layout_apply_class(env: &mut JNIEnv) -> Option<GlobalRef> {
    LAYOUT_APPLY_CLASS.with(|slot| {
        let mut borrow = slot.borrow_mut();
        if borrow.is_none() {
            let class = env
                .find_class("io/idealyst/runtime/RustLayoutApply")
                .ok()?;
            *borrow = Some(env.new_global_ref(&class).ok()?);
        }
        borrow.clone()
    })
}

/// Apply every Taffy-computed frame in ONE Rust→JVM call.
///
/// `views[i]` pairs with the px quad `packed[i*4 .. i*4+4]` =
/// `[leftMargin, topMargin, width, height]`. We hand the parallel arrays
/// to `RustLayoutApply.applyFrames`, which performs all the
/// `MarginLayoutParams` writes JVM-side (cheap virtual calls, no JNI
/// transition). Per-view JNI writes cost ~9 crossings per view — for a
/// 200-view tree, ~1800 crossings a pass collapse to the array
/// marshalling plus one call.
///
/// The drawer-panel skip and the "wrap non-`MarginLayoutParams`" fallback
/// live in the Kotlin loop; the caller pre-filters zero-size
/// views and detached window roots. Best-effort: a JNI failure here drops
/// the whole pass's frame write, which the next pass retries.
///
/// NOTE: building the `View[]` still costs one `set_object_array_element`
/// per view. A future refinement could maintain a persistent JVM-side
/// `View` registry updated at insert/remove time so a pass passes only
/// the int quads — getting total crossings per pass down to ~2.
fn apply_frames_batch(env: &mut JNIEnv, views: &[&GlobalRef], packed: &[i32]) {
    debug_assert_eq!(views.len() * 4, packed.len());
    if views.is_empty() {
        return;
    }
    let Some(view_class) = cached_view_class(env) else {
        return;
    };
    let Some(apply_class) = cached_layout_apply_class(env) else {
        return;
    };
    let view_arr = match env.new_object_array(views.len() as i32, &view_class, JObject::null()) {
        Ok(a) => a,
        Err(_) => return,
    };
    for (i, v) in views.iter().enumerate() {
        if env
            .set_object_array_element(&view_arr, i as i32, v.as_obj())
            .is_err()
        {
            return;
        }
    }
    // One bulk copy for all frame data (`set_int_array_region` is a
    // single region copy, not per-element).
    let int_arr = match env.new_int_array(packed.len() as i32) {
        Ok(a) => a,
        Err(_) => return,
    };
    if env.set_int_array_region(&int_arr, 0, packed).is_err() {
        return;
    }
    let _ = env.call_static_method(
        &apply_class,
        "applyFrames",
        "([Landroid/view/View;[I)V",
        &[JValue::Object(&view_arr), JValue::Object(&int_arr)],
    );
}

/// Make the host root the window's resting focus: focusable in touch mode,
/// taking focus before its descendants.
///
/// When the focused view goes away (a modal closes with its field focused,
/// a focused row unmounts) or the window regains focus with nothing
/// focused, Android re-requests focus from the window's root, and in touch
/// mode that walk lands on the first visible view focusable in touch mode:
/// a text field. The field the user never touched took focus, its
/// `on_focus` ran and the keyboard could come up. iOS and web leave focus
/// nowhere. With the host root focusable, the walk stops at the root (no
/// keyboard, no field event); a field focused on purpose (a tap, `focus()`,
/// D-pad/Tab) is still reached directly. The app-level key listener makes
/// the same root focusable for its own reason (`keyboard.rs`). The root
/// draws no focus highlight while it holds focus.
fn install_focus_sink(root: &GlobalRef) {
    /// `ViewGroup.FOCUS_BEFORE_DESCENDANTS`.
    const FOCUS_BEFORE_DESCENDANTS: i32 = 0x20000;
    with_env(|env| {
        let _ = env.call_method(root, "setFocusableInTouchMode", "(Z)V", &[JValue::Bool(1)]);
        let _ = env.call_method(root, "setDescendantFocusability", "(I)V", &[JValue::Int(FOCUS_BEFORE_DESCENDANTS)]);
        // A sink, not a control: holding focus it must draw nothing. Android
        // (API 26+) paints a translucent default focus highlight over a
        // focused view outside touch mode, and the root covers the whole app
        // — a focused field removed after a key event left everything dimmed.
        // Missing below API 26; the throw is cleared below.
        let _ = env.call_method(root, "setDefaultFocusHighlightEnabled", "(Z)V", &[JValue::Bool(0)]);
        // A root that isn't a ViewGroup (or a failed call) throws; a
        // pending exception would poison the next JNI call.
        let _ = env.exception_clear();
    });
}

/// A pressable that is a dialog surface, or hidden from assistive tech (a
/// backdrop's hit area), is no control to the user: a tap on it puts the
/// keyboard away like one on blank space.
fn mark_surface_press(node: &GlobalRef, a11y: &runtime_shared::accessibility::AccessibilityProps) {
    if a11y.hidden || a11y.role == Some(runtime_shared::accessibility::Role::Dialog) {
        with_env(|env| hit_slop::mark_surface(env, node.as_obj()));
    }
}

impl AndroidBackend {
    /// Construct a backend rooted at the provided Android `Context`
    /// and a parent `ViewGroup` to mount under.
    pub fn new(context: GlobalRef, root: GlobalRef) -> Self {
        // Publish the JVM + Android Context to the ecosystem-standard
        // `ndk_context` global so SDKs that obtain the VM/Context that way
        // (e.g. `camera`'s `ndk_context::android_context()`) work. We don't use
        // NativeActivity, so nothing else populates it. Without this, the first
        // SDK call panics "android context was not initialized" → abort.
        init_ndk_context(&context);
        view_rect::set_viewport_root(&root);
        install_focus_sink(&root);
        let mut backend = Self {
            context,
            root,
            anim_state: HashMap::new(),
            display_none: runtime_shared::DisplayNoneTracker::new(),
            glyph_tints: runtime_shared::GlyphTints::new(),
            live: live::LiveState::default(),
            external_scrollers: std::collections::HashSet::new(),
            external_content_fonts: HashMap::new(),
            scroll_view_inner: HashMap::new(),
            portal_instances: HashMap::new(),
            image_cache: HashMap::new(),
            image_states: HashMap::new(),
            layout: runtime_layout::LayoutTree::new(),
            keyboard_avoiders: HashMap::new(),
            text_input_modes: HashMap::new(),
            natural_hint_colors: HashMap::new(),
            view_to_layout: HashMap::new(),
            font_registry: font::FontRegistry::new(),
            sticky_registry: HashMap::new(),
            scroll_observers: HashMap::new(),
            list_end_watchers: HashMap::new(),
            scroll_listeners: HashMap::new(),
            pending_sticky: HashMap::new(),
            virtual_grid_registry: HashMap::new(),
            pending_reveal: Vec::new(),
            detached_window_roots: HashMap::new(),
            app_key: None,
            app_pointer: None,
            system_back: None,
            released_subtrees: Vec::new(),
        };
        cookies::install(&backend);
        backend.install_viewport_resize_listener();
        soft_keyboard::install(&backend);
        app_state::install(&backend);
        user_activity::install(&backend);
        // Before the tree mounts, so stack presenters register later and
        // take Back first (see `imp::system_back`).
        backend.system_back =
            system_back::SystemBack::install(&backend.context, crate::newcore::dispatch_system_back);
        backend
    }

    /// Attach a one-time `OnLayoutChangeListener` to the host root so ANY
    /// size change — orientation flip, split-screen, AND the soft keyboard
    /// (IME) opening/closing — schedules a layout pass. The layout pass
    /// re-reads `getHeight()` and re-mirrors the reactive viewport (see
    /// [`Self::viewport_size`]).
    ///
    /// Without this hook the viewport only re-mirrors when something *else*
    /// happens to drive a layout pass. The keyboard OPEN is covered
    /// incidentally (focus + IME animation keep frames running), but the
    /// CLOSE is a quiet moment with no frames in flight, so the restored
    /// height is never re-read and the layout stays stuck shrunk. The
    /// listener makes open and close symmetric.
    ///
    /// Best-effort: if the staged Kotlin runtime lacks the class (e.g. a
    /// stale CLI staged an older runtime), `find_class`
    /// throws — we clear the pending JNI exception and no-op so boot never
    /// breaks, mirroring [`keyboard::set_keyboard_sink`]. The view holds a
    /// strong ref to the listener, so there's nothing to retain or free on
    /// the Rust side.
    fn install_viewport_resize_listener(&self) {
        let root = self.root.clone();
        with_env(|env| {
            let class = match env.find_class("io/idealyst/runtime/RustViewportResizeListener") {
                Ok(c) => c,
                Err(_) => {
                    let _ = env.exception_clear();
                    return;
                }
            };
            let listener = match env.new_object(&class, "()V", &[]) {
                Ok(o) => o,
                Err(_) => {
                    let _ = env.exception_clear();
                    return;
                }
            };
            let _ = env.call_method(
                &root,
                "addOnLayoutChangeListener",
                "(Landroid/view/View$OnLayoutChangeListener;)V",
                &[JValue::Object(&listener)],
            );
            // Clear any exception a call left pending so it can't surface on
            // an unrelated later JNI call.
            let _ = env.exception_clear();
        });
    }

    /// SDK extension helper: mark an external content-measured scroller
    /// (e.g. the `codeblock` SDK's `RustCodeBlock`) so `apply_style`
    /// diverts the author's `padding_*` to the view's own `setPadding`
    /// (paired with `clipToPadding = false` in the widget) instead of
    /// Taffy padding. See the `external_scrollers` field doc.
    pub fn register_external_scroller(&mut self, view: &GlobalRef) {
        self.external_scrollers.insert(Self::node_key_of(view));
    }

    /// SDK extension helper: give an external scroller's content its base
    /// text style (family, size, weight, slant), the font it draws in when
    /// the author's style on `view` sets none. `view` must be registered
    /// with [`Self::register_external_scroller`] and expose its text as
    /// `contentView(): TextView` (`RustCodeBlock` does). The font is set
    /// now and re-derived on every `apply_style`, with the author's font
    /// facets layered over `base`.
    pub fn set_external_content_font(&mut self, view: &GlobalRef, base: StyleRules) {
        let key = Self::node_key_of(view);
        assert!(
            self.external_scrollers.contains(&key),
            "set_external_content_font: the view is not a registered external scroller"
        );
        let font = base.typography_over(&StyleRules::default());
        with_env(|env| style::set_content_font(env, view, &font, &self.font_registry));
        self.external_content_fonts.insert(key, (base, Some(font)));
    }

    /// SDK extension helper: register an SDK-built `ViewGroup` as a
    /// layout-TRANSPARENT node (`display: contents`), the way
    /// [`Host::create_anchor`](runtime_scene::Host::create_anchor)
    /// registers its `FrameLayout`. Call it before inserting children.
    ///
    /// Its children then lay out as children of its nearest real ancestor,
    /// and its own frame is that ancestor's box at the origin
    /// (`LayoutTree::new_contents_node`). So the view MUST place each child
    /// at the child's own `MarginLayoutParams` (left/top margin + size), as
    /// a `FrameLayout` does, and must not take touches outside its
    /// children — it spans the whole ancestor box. The `pull-refresh`
    /// SDK's `RustSwipeRefresh` is the user: a wrapper that adds a native
    /// behaviour around a child without changing the child's layout.
    pub fn register_contents_view(&mut self, view: &GlobalRef) {
        let _ = self.layout_for_view_with(view, |layout| layout.new_contents_node());
    }

    /// SDK extension entry point: run a closure with a JNI env and the
    /// backend's Activity/Application context. Third-party
    /// `register_external` handlers use this to construct Android
    /// `View`s (every `View(Context)` constructor takes the context as
    /// its first argument).
    ///
    /// The context is reference-stable for the backend's lifetime — it
    /// matches the `Context` passed to `AndroidBackend::new`. Returning
    /// a `GlobalRef` from the closure is the usual pattern (the SDK
    /// stashes it as its node).
    pub fn with_jni<R>(&self, f: impl FnOnce(&mut jni::JNIEnv, &GlobalRef) -> R) -> R {
        with_env(|env| f(env, &self.context))
    }

    /// Create a capture-excluded overlay surface for the
    /// `screen_recorder` private layer and return its content view's
    /// `GlobalRef`. The `screen_recorder` SDK calls this from its
    /// `PrivateLayer` registry handler; realize then parents the
    /// layer's children into the returned content view and tries to
    /// `insert` it into the surrounding tree — which `view::insert`
    /// skips because we register the content view as a detached window
    /// root.
    ///
    /// ## Why a separate `WindowManager` window excludes it from capture
    ///
    /// MediaProjection capture on this SDK uses `PixelCopy` against the
    /// **app's main window** (`activity.getWindow()` decor view). A view
    /// added through `WindowManager.addView` lives in its OWN window,
    /// outside that decor view, so PixelCopy never copies it — the
    /// overlay is visible to the user but absent from the recording.
    /// The orchestrator verifies this on the emulator.
    ///
    /// ## Touch passthrough
    ///
    /// The window's `LayoutParams` carry
    /// `FLAG_NOT_FOCUSABLE | FLAG_NOT_TOUCH_MODAL | FLAG_LAYOUT_NO_LIMITS`
    /// with a `TRANSLUCENT` pixel format. `NOT_TOUCH_MODAL` lets touches
    /// outside the window's own (full-screen) bounds reach the app
    /// beneath — but a full-screen window with `NOT_TOUCH_MODAL` alone
    /// would still swallow touches INSIDE its bounds. So the content
    /// view is a `FrameLayout` that is left non-clickable: a child that
    /// doesn't consume a touch returns `false` from
    /// `dispatchTouchEvent`, and combined with `NOT_FOCUSABLE` the touch
    /// falls through to the app window. Touches that DO land on an
    /// interactive private-layer child are consumed by that child. (A
    /// non-modal overlay must not steal touches it has no interactive
    /// child for, or the app's hamburger/buttons go dead.)
    ///
    /// ## Layout
    ///
    /// The content view is registered in `view_to_layout`, making it a
    /// Taffy ROOT sized to the viewport by `run_layout_pass`. The
    /// window itself is full-screen (`MATCH_PARENT`), so the content
    /// view fills it; the layer's controls position inside via normal
    /// flex/absolute style. The root view itself is excluded from the
    /// frame batch in `run_layout_pass` (it's positioned by the window's
    /// `WindowManager.LayoutParams`, not margin params).
    pub fn create_private_layer_window(&mut self) -> GlobalRef {
        // Content holder: a FrameLayout (like the portal overlay) so children
        // are placed by Taffy frames on FrameLayout.LayoutParams.
        let content = with_env(|env| {
            // `RustOverlayPassthrough` is a `FrameLayout` subclass: the overlay
            // is a full-screen window (so screen capture can exclude it), but a
            // full-screen window would swallow ALL app touches. This view
            // forwards any touch that misses an interactive child to the MAIN
            // activity window's decor view — both windows are in the same
            // process, so `dispatchTouchEvent` reaches the app's real view tree
            // (the drawable canvas behind). The overlay's own controls (a
            // toolbar) still get their taps. This is the Android analog of
            // iOS's `OverlayPassthroughView` hit-test passthrough.
            let cls = env
                .find_class("io/idealyst/runtime/RustOverlayPassthrough")
                .expect("RustOverlayPassthrough class missing — bundle the kotlin runtime");
            let content = env
                .new_object(
                    &cls,
                    "(Landroid/content/Context;)V",
                    &[JValue::Object(&self.context.as_obj())],
                )
                .unwrap();
            // Point it at the main window's decor view to forward through to.
            if let Some(decor) = env
                .call_method(
                    &self.context.as_obj(),
                    "getWindow",
                    "()Landroid/view/Window;",
                    &[],
                )
                .ok()
                .and_then(|v| v.l().ok())
                .filter(|w| !w.is_null())
                .and_then(|w| {
                    env.call_method(&w, "getDecorView", "()Landroid/view/View;", &[])
                        .ok()
                        .and_then(|v| v.l().ok())
                })
            {
                let _ = env.call_method(
                    &content,
                    "setBehind",
                    "(Landroid/view/View;)V",
                    &[JValue::Object(&decor)],
                );
            }
            env.new_global_ref(content).unwrap()
        });

        // Register as a Taffy root + detached window root BEFORE attaching the
        // OS window. Children insert + lay out against this root immediately;
        // only the `WindowManager.addView` is deferred — see
        // `try_attach_private_layer_window` for why (the activity window token
        // is null during the initial mount). The map value is the content
        // GlobalRef so `release_private_layer_window` can `removeView` it.
        self.layout_for_view(&content);
        let key = Self::node_key_of(&content);
        self.detached_window_roots.insert(key, content.clone());

        self.try_attach_private_layer_window(&content, 0);

        content
    }

    /// Attach the private-layer content view to its own `WindowManager`
    /// window. A `TYPE_APPLICATION_PANEL` window needs the host activity's
    /// window token, which is **null until the activity's window is attached
    /// to the WindowManager** — a frame or two after `onCreate`. Since this
    /// handler runs during the initial mount (inside `attach` → `mount`),
    /// `addView` would throw `BadTokenException` and the overlay would never
    /// show. So if the token isn't live yet — or
    /// `addView` throws — we re-post on the main looper with a short backoff
    /// and try again, up to a bounded number of attempts.
    fn try_attach_private_layer_window(&mut self, content: &GlobalRef, retry: u32) {
        const MAX_RETRIES: u32 = 30;

        let attached = with_env(|env| -> bool {
            // WindowManager from the Activity context (Context.WINDOW_SERVICE).
            let svc_name = env.new_string("window").unwrap();
            let wm = match env
                .call_method(
                    &self.context.as_obj(),
                    "getSystemService",
                    "(Ljava/lang/String;)Ljava/lang/Object;",
                    &[JValue::Object(&svc_name)],
                )
                .ok()
                .and_then(|v| v.l().ok())
            {
                Some(wm) if !wm.is_null() => wm,
                _ => return false,
            };

            // The activity's window token via getWindow().getDecorView()
            // .getWindowToken(). Null until the window is attached — bail and
            // retry. A non-null token is the signal the window is live.
            let token = env
                .call_method(
                    &self.context.as_obj(),
                    "getWindow",
                    "()Landroid/view/Window;",
                    &[],
                )
                .ok()
                .and_then(|v| v.l().ok())
                .filter(|w| !w.is_null())
                .and_then(|window| {
                    env.call_method(&window, "getDecorView", "()Landroid/view/View;", &[])
                        .ok()
                        .and_then(|v| v.l().ok())
                })
                .filter(|d| !d.is_null())
                .and_then(|decor| {
                    env.call_method(&decor, "getWindowToken", "()Landroid/os/IBinder;", &[])
                        .ok()
                        .and_then(|v| v.l().ok())
                });
            let token = match token {
                Some(t) if !t.is_null() => t,
                _ => return false, // window not attached yet — retry
            };

            // WindowManager.LayoutParams — full-screen, passthrough,
            // translucent. TYPE_APPLICATION_PANEL (1000) is a child window of
            // the app's own window (uses the activity token, so no
            // SYSTEM_ALERT_WINDOW permission).
            const MATCH_PARENT: i32 = -1;
            const TYPE_APPLICATION_PANEL: i32 = 1000;
            const FLAG_NOT_FOCUSABLE: i32 = 0x0000_0008;
            // The window is TOUCHABLE (no FLAG_NOT_TOUCHABLE): its content view
            // is a `RustOverlayPassthrough` that handles taps on the overlay's
            // controls and FORWARDS every other touch to the main window's
            // decor view (same process), so the app behind stays interactive.
            // A full-screen NOT_TOUCHABLE window would make the overlay's own
            // controls dead; FLAG_NOT_TOUCH_MODAL alone can't help a
            // full-screen window (it only passes through touches OUTSIDE the
            // bounds). Forwarding is the Android analog of iOS's hit-test
            // passthrough.
            const FLAG_NOT_TOUCH_MODAL: i32 = 0x0000_0020;
            const FLAG_LAYOUT_NO_LIMITS: i32 = 0x0000_0200;
            const TRANSLUCENT: i32 = -3;
            let flags = FLAG_NOT_FOCUSABLE | FLAG_NOT_TOUCH_MODAL | FLAG_LAYOUT_NO_LIMITS;

            let lp_class = env
                .find_class("android/view/WindowManager$LayoutParams")
                .unwrap();
            // (int w, int h, int type, int flags, int format)
            let lp = env
                .new_object(
                    &lp_class,
                    "(IIIII)V",
                    &[
                        JValue::Int(MATCH_PARENT),
                        JValue::Int(MATCH_PARENT),
                        JValue::Int(TYPE_APPLICATION_PANEL),
                        JValue::Int(flags),
                        JValue::Int(TRANSLUCENT),
                    ],
                )
                .unwrap();
            let _ = env.set_field(&lp, "token", "Landroid/os/IBinder;", JValue::Object(&token));

            // addView(content, lp) — creates the separate window.
            let _ = env.call_method(
                &wm,
                "addView",
                "(Landroid/view/View;Landroid/view/ViewGroup$LayoutParams;)V",
                &[JValue::Object(content.as_obj()), JValue::Object(&lp)],
            );
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
                return false; // BadToken (token went stale mid-attach) — retry
            }
            true
        });

        if attached {
            // Window is up — compute the detached root against the viewport so
            // the layer's children position (its frame is skipped in the pass,
            // but its children get frames).
            crate::imp::scheduler::schedule_layout_pass_retry(0);
            return;
        }

        if retry >= MAX_RETRIES {
            log::error!(
                "[backend-android] private layer: window token never became valid \
                 after {MAX_RETRIES} retries — overlay not shown"
            );
            return;
        }

        // Re-try on the main looper after one frame. The closure can't capture
        // `&mut self`, so it re-reaches the backend via the global self-handle.
        let content = content.clone();
        crate::imp::scheduler::post_runnable(
            16,
            Box::new(move || {
                if let Some(rc) = crate::imp::backend_self_weak().and_then(|w| w.upgrade()) {
                    if let Ok(mut b) = rc.try_borrow_mut() {
                        b.try_attach_private_layer_window(&content, retry + 1);
                    }
                }
            }),
        );
    }

    /// Tear down the private-layer overlay window created by
    /// [`Self::create_private_layer_window`] — `WindowManager.removeView`
    /// + drop the Taffy node / view-table entry (mirrors the portal
    /// `release` path).
    pub fn release_private_layer_window(&mut self, node: &GlobalRef) {
        let key = Self::node_key_of(node);
        if self.detached_window_roots.remove(&key).is_none() {
            return;
        }
        with_env(|env| {
            let svc_name = env.new_string("window").unwrap();
            if let Ok(wm) = env
                .call_method(
                    &self.context.as_obj(),
                    "getSystemService",
                    "(Ljava/lang/String;)Ljava/lang/Object;",
                    &[JValue::Object(&svc_name)],
                )
                .and_then(|v| v.l())
            {
                let _ = env.call_method(
                    &wm,
                    "removeView",
                    "(Landroid/view/View;)V",
                    &[JValue::Object(&node.as_obj())],
                );
                // removeView throws if the view was never added (token
                // failure above); swallow so teardown stays best-effort.
                if env.exception_check().unwrap_or(false) {
                    let _ = env.exception_clear();
                }
            }
        });
        let layout_node = self.layout_for_view(node);
        // Its content is registered like any subtree; queue it before
        // `remove_node` orphans it (see `drain_released_subtrees`).
        let content = self.layout.logical_children_of(layout_node);
        self.released_subtrees.extend(content);
        crate::imp::scheduler::schedule_layout_pass_retry(0);
        self.layout.remove_node(layout_node);
        self.view_to_layout.remove(&key);
        soft_keyboard::unregister(self, key);
        // A detached window root is left to this release by
        // `drain_released_subtrees`.
        crate::callback_registry::release_view(key);
    }

    /// Get or create a Taffy layout node for the given view. Called
    /// from every `create_*` so each backend-created view has a
    /// corresponding node in the layout tree.
    pub(crate) fn layout_for_view(
        &mut self,
        view: &GlobalRef,
    ) -> runtime_layout::LayoutNode {
        self.layout_for_view_with(view, |layout| layout.new_node())
    }

    /// `layout_for_view` with the caller choosing the Taffy node a
    /// first-time registration mints — a reactive anchor registers a
    /// `display: contents` node (`create_anchor_impl`); everything else
    /// a flex item.
    fn layout_for_view_with(
        &mut self,
        view: &GlobalRef,
        mint: impl FnOnce(&mut runtime_layout::LayoutTree) -> runtime_layout::LayoutNode,
    ) -> runtime_layout::LayoutNode {
        let key = Self::node_key(view);
        if let Some((_, node)) = self.view_to_layout.get(&key) {
            return *node;
        }
        let node = mint(&mut self.layout);
        self.view_to_layout.insert(key, (view.clone(), node));
        node
    }

    /// `true` once the host has a non-zero size — the layout pass
    /// can produce meaningful frames. Used by the retry loop in
    /// `scheduler::schedule_layout_pass_retry`.
    pub(crate) fn viewport_is_ready(&self) -> bool {
        let (vw, vh) = self.viewport_size();
        vw > 0.0 && vh > 0.0
    }

    /// Read the viewport (host_root) size in device-independent
    /// pixels. Taffy works in dp so the layout pass needs the host
    /// size in the same units the rest of the style path uses.
    fn viewport_size(&self) -> (f32, f32) {
        let (w, h, density) = with_env(|env| {
            let host = self.root.as_obj();
            let (w_px, h_px) = (
                env.call_method(host, "getWidth", "()I", &[])
                    .and_then(|v| v.i())
                    .unwrap_or(0),
                env.call_method(host, "getHeight", "()I", &[])
                    .and_then(|v| v.i())
                    .unwrap_or(0),
            );
            if w_px <= 0 || h_px <= 0 {
                return (0.0, 0.0, 1.0);
            }
            // `getResources().getDisplayMetrics().density` converts
            // device pixels back to dp so Taffy reasons in the same
            // unit the StyleRules use.
            let density = density_of(env, host).unwrap_or(1.0);
            (w_px as f32 / density, h_px as f32 / density, density)
        });
        // Mirror into the framework's reactive viewport signal so
        // `viewport_size()` subscribers (breakpoint hooks, responsive
        // containers, a page-level drawer menu button) re-fire on size
        // changes. Skip pushing when both dims are zero — pre-layout
        // reads shouldn't overwrite a previously-valid value.
        //
        // CRITICAL: this method is called from `run_layout_pass` to feed
        // Taffy, so we are INSIDE a layout pass here. Calling
        // `set_viewport_size` synchronously would notify reactive
        // subscribers re-entrantly mid-layout — an effect that rebuilds
        // (and thus schedules another layout / borrows backend state the
        // pass already holds) panics, and the panic-during-notify aborts
        // the process (observed as a startup SIGABRT once any screen read
        // `viewport_size()`). So defer the mirror to a microtask: the
        // notify then runs AFTER the pass completes, the same way iOS
        // mirrors the viewport from a UIKit resize callback rather than
        // inside layout (see `callbacks.rs`). Dedup by last-mirrored size
        // so a resize schedules exactly one microtask and the steady
        // state (unchanged size every pass) schedules none.
        if w > 0.0 && h > 0.0 {
            let changed = LAST_MIRRORED_VIEWPORT.with(|c| c.get()) != Some((w, h, density));
            if changed {
                LAST_MIRRORED_VIEWPORT.with(|c| c.set(Some((w, h, density))));
                runtime_shared::schedule_microtask(move || {
                    // Display scale = density (device px per dp), so a
                    // `srcset` image re-picks on a move to another display.
                    crate::newcore::forward_display_scale(density);
                    runtime_shared::set_viewport_size(runtime_shared::ViewportSize {
                        width: w,
                        height: h,
                    });
                    // World mirror (see newcore.rs, "Viewport
                    // source"): the same deferred push also lands in
                    // the mounted world's viewport ctx so breakpoint-
                    // dependent author reactivity re-fires on
                    // rotation/resize (no-op TLS read when no app is
                    // booted).
                    crate::newcore::forward_viewport(runtime_shared::ViewportSize {
                        width: w,
                        height: h,
                    });
                });
            }
        }
        // The keyboard never shrinks the app viewport: only
        // `keyboard_avoiding_view`s avoid it (`imp::soft_keyboard`).
        (w, h)
    }

    /// Run Taffy over every layout root WITHOUT applying frames to views.
    /// The first half of [`Self::run_layout_pass`]; the keyboard avoider
    /// also uses it alone to measure where views WILL be (see
    /// `soft_keyboard::begin_padding`).
    pub(crate) fn compute_layout_roots(&mut self, vw: f32, vh: f32) {
        let _measure_pass = MeasurePass::begin();
        // Carries the view key as well as the node: a root that is a
        // mounted `virtual_grid` cell is computed against its own box
        // rather than the viewport. A cell is a root only because it
        // has no Taffy PARENT — the grid engine places it in the
        // scroller's content space — so the viewport would stretch it
        // to the full screen. See `primitives::virtual_grid::CELL_BOXES`.
        let roots: Vec<(usize, runtime_layout::LayoutNode)> = self
            .view_to_layout
            .iter()
            .map(|(k, (_, n))| (*k, *n))
            .filter(|(_, n)| self.layout.is_root(*n))
            .collect();
        // A stack presenter's screen is a root computed against its
        // outlet, not the viewport (`hosted_root_policy`). Split those
        // off: they need their host's size, which the ordinary roots
        // produce, so they run second and in nesting order.
        let mut hosted: Vec<(runtime_layout::LayoutNode, runtime_layout::LayoutNode)> = Vec::new();
        let _t = phase_timer::PhaseTimer::start("layout_taffy_compute");
        for (key, root_node) in &roots {
            if let Some(row) = primitives::virtualizer::row(*key) {
                if let Some(cross) = primitives::virtualizer::row_cross(&row) {
                    self.compute_list_row(*root_node, &row, cross);
                }
                continue;
            }
            if let Some(host) = hosted_root::host_of(*key)
                .and_then(|h| self.view_to_layout.get(&h))
                .map(|(_, n)| *n)
            {
                hosted.push((*root_node, host));
                continue;
            }
            let (rw, rh) = crate::layout_policy::root_pass(
                primitives::virtual_grid::cell_box(*key),
                (vw, vh),
            )
            .compute_against;
            self.layout.compute(*root_node, rw, rh);
        }
        let layout = &self.layout;
        let root_of = |mut n| {
            while let Some(p) = layout.parent_of(n) {
                n = p;
            }
            n
        };
        for (root_node, host) in crate::hosted_root_policy::hosted_root_order(&hosted, root_of) {
            let host_frame = self.layout.frame_of(host);
            self.layout.compute(root_node, host_frame.width, host_frame.height);
        }
    }

    /// Lay the virtualizer row rooted at `root_node` out in its slot,
    /// `cross` dp across: the one computation both the layout pass and the
    /// row's measure ([`Self::measure_list_row`]) run, so the two agree.
    fn compute_list_row(
        &mut self,
        root_node: runtime_layout::LayoutNode,
        row: &primitives::virtualizer::Row,
        cross: f32,
    ) {
        let layout = &mut self.layout;
        let (w, h) = crate::layout_policy::list_row_box(
            row.horizontal,
            cross,
            row.known_main,
            || layout.measure_main(root_node, row.horizontal, cross),
        );
        self.layout.compute(root_node, w, h);
    }

    /// The frame of the bound row with root view `key` laid out `cross` dp
    /// across, for `RustRowContainer.onMeasure`. `None` when the row's
    /// root is not a layout root (not realized yet).
    ///
    /// `RecyclerView` places a row by the size it measures, before the
    /// layout pass has applied the row's Taffy frame. Measured natively
    /// the row takes its views' own size (a label's text height, 43 px),
    /// and the pass then grows it to Taffy's (whole dp, 45 px). An
    /// end-anchored list keeps the last row in view where it was across
    /// that growth, so every row on screen that grew moved what was
    /// placed — `scroll_to_index` landed rows away from its row.
    pub(crate) fn measure_list_row(
        &mut self,
        key: usize,
        row: &primitives::virtualizer::Row,
        cross: f32,
    ) -> Option<runtime_layout::Frame> {
        let root_node = self.view_to_layout.get(&key).map(|(_, n)| *n)?;
        if !self.layout.is_root(root_node) {
            return None;
        }
        let _measure_pass = MeasurePass::begin();
        self.compute_list_row(root_node, row, cross);
        Some(self.layout.frame_of(root_node))
    }

    /// Public wrapper around [`Self::run_layout_pass`]. Used by the
    /// runtime-server shell — in runtime-server mode the backend lives by-value inside an
    /// `RuntimeServerClient`, so `install_global_self` is never called and the
    /// `schedule_layout_pass_retry` path bails on the missing
    /// `ANDROID_BACKEND_SELF.upgrade()`. The shell calls this
    /// synchronously after each `apply_batch` instead. Mirrors the
    /// iOS runtime-server shell's synchronous `run_layout()` shape.
    pub fn run_layout(&mut self) {
        self.run_layout_pass();
    }

    /// The safe-area insets a `.safe_area(...)` view still owes, in dp:
    /// the part of the display cutout that the host root does not
    /// already keep clear of.
    ///
    /// The root never sits under a system bar. With the keyboard
    /// tracker installed the window is edge to edge and
    /// `RustKeyboardInsets` re-applies the system-bar insets as margins
    /// on the root; without it the window fits the bars itself. Reporting
    /// the bars again here insets the content twice — a tablet's taskbar
    /// left a band its own height above it. What can still overlap the
    /// root is a cutout the bars do not cover: hidden bars (pinned or
    /// fullscreen) draw into it under `SHORT_EDGES`. So each side is the
    /// cutout minus the bars, which is zero whenever the bars are shown.
    ///
    /// `getRootWindowInsets` is null before the host is attached; that
    /// reads as no inset.
    fn platform_safe_area_insets(&self) -> runtime_shared::EdgeInsets {
        let host = self.root.as_obj();
        let result = with_env(|env| -> Option<runtime_shared::EdgeInsets> {
            let density = density_of(env, &host).unwrap_or(1.0);
            let insets_obj = env
                .call_method(
                    &host,
                    "getRootWindowInsets",
                    "()Landroid/view/WindowInsets;",
                    &[],
                )
                .ok()
                .and_then(|v| v.l().ok())?;
            if insets_obj.is_null() {
                return None;
            }
            // `WindowInsets.getInsets(int)` is API 30+. Below it there is
            // no hidden-bars cutout to report, so no inset.
            // `Type.systemBars()` is 7 (statusBars | navigationBars |
            // captionBar) and `Type.displayCutout()` is 128; the bits are
            // hardcoded to skip the static-method lookups, and have been
            // stable since API 30.
            let mut insets_of = |type_mask: i32| -> Option<[i32; 4]> {
                let s = env
                    .call_method(
                        &insets_obj,
                        "getInsets",
                        "(I)Landroid/graphics/Insets;",
                        &[jni::objects::JValue::Int(type_mask)],
                    )
                    .ok()
                    .and_then(|v| v.l().ok())
                    .filter(|s| !s.is_null())?;
                // Insets is a final class with public int fields.
                let mut field = |name: &str| -> i32 {
                    env.get_field(&s, name, "I").and_then(|v| v.i()).unwrap_or(0)
                };
                Some([field("top"), field("right"), field("bottom"), field("left")])
            };
            let bars = insets_of(7)?;
            let cutout = insets_of(128)?;
            let [top, right, bottom, left] =
                crate::safe_area_policy::owed_insets(bars, cutout, density);
            Some(runtime_shared::EdgeInsets { top, right, bottom, left })
        });
        result.unwrap_or(runtime_shared::EdgeInsets::ZERO)
    }

    /// Run the layout pass: for every Taffy root (the framework's
    /// app root plus any disconnected sub-roots), compute, then
    /// iterate every registered view and write its frame onto the
    /// view's `FrameLayout.LayoutParams`.
    pub(crate) fn run_layout_pass(&mut self) {
        // Before the viewport check: freeing a discarded subtree doesn't
        // need a measured host, and must not wait for one.
        self.drain_released_subtrees();
        let (vw, vh) = self.viewport_size();
        if vw <= 0.0 || vh <= 0.0 {
            return;
        }
        let _t_total = phase_timer::PhaseTimer::start("layout_pass_total");
        // Image views whose natural size changed (a load finished) since
        // the last pass: Taffy caches leaf measurements, so re-measure them.
        for key in primitives::image::take_natural_size_dirty() {
            if let Some((_, node)) = self.view_to_layout.get(&key) {
                self.layout.mark_dirty(*node);
            }
        }
        self.compute_layout_roots(vw, vh);
        // Snapshot the entries up front so the mutable JNI calls
        // below don't conflict with the borrow on `self.view_to_layout`.
        let mut frames: Vec<(GlobalRef, runtime_layout::Frame)> = {
            let _t = phase_timer::PhaseTimer::start("layout_snapshot_frames");
            self.view_to_layout
                .iter()
                // The grid engine owns a mounted cell's frame: Taffy
                // would place this root at the origin and undo the
                // windowing. The cell's CHILDREN are ordinary entries
                // and still get theirs, relative to the cell.
                .filter(|(k, _)| {
                    !crate::layout_policy::root_pass(
                        primitives::virtual_grid::cell_box(**k),
                        (vw, vh),
                    )
                    .engine_owns_frame
                })
                .map(|(_, (view, n))| (view.clone(), self.layout.frame_of(*n)))
                .collect()
        };
        // Anchored portals: move each content child from its in-flow spot
        // to the anchor, using the size Taffy just computed.
        primitives::overlay::place_anchored_contents(self, (vw, vh), &mut frames);
        // Portal overlays fill the window on their own, and a scrim inside
        // one takes a window frame instead of Taffy's viewport frame.
        let window_layout = primitives::overlay::window_layout(self, (vw, vh));
        with_env(|env| {
            // Build the batch: a parallel `View[]` + packed px quads,
            // skipping zero-size views and detached window roots. The
            // drawer-panel skip + non-`MarginLayoutParams` wrap live in the
            // Kotlin `applyFrames` loop. Density is a per-display constant — read
            // once off the first view and reuse for every conversion.
            let _t_apply = phase_timer::PhaseTimer::start("apply_frames_batch");
            let density = frames
                .first()
                .map(|(v, _)| cached_density(env, &v.as_obj()))
                .unwrap_or(1.0);
            let mut batch_views: Vec<&GlobalRef> = Vec::with_capacity(frames.len());
            let mut packed: Vec<i32> = Vec::with_capacity(frames.len() * 4);
            for (view, frame) in &frames {
                if frame.width <= 0.0 && frame.height <= 0.0 {
                    continue;
                }
                // Detached window root (screen_recorder private layer):
                // its top-level view is positioned by its
                // `WindowManager.LayoutParams` (full-screen), NOT a
                // `MarginLayoutParams` — applying a Taffy frame here
                // would wrap it in margin params and break the window.
                // Its CHILDREN are ordinary views that DO flow through
                // the batch, so the layer's controls position correctly.
                if self.detached_window_roots.contains_key(&Self::node_key(view)) {
                    continue;
                }
                let key = Self::node_key(view);
                if window_layout.hosts.contains(&key) {
                    continue;
                }
                batch_views.push(view);
                if let Some(px) = window_layout.fills.get(&key) {
                    packed.extend_from_slice(px);
                    continue;
                }
                packed.push(crate::layout_policy::frame_px(frame.x, density));
                packed.push(crate::layout_policy::frame_px(frame.y, density));
                packed.push(crate::layout_policy::frame_px(frame.width, density));
                packed.push(crate::layout_policy::frame_px(frame.height, density));
            }
            // One Rust→JVM call applies every frame (vs ~9 crossings/view).
            apply_frames_batch(env, &batch_views, &packed);
            drop(_t_apply);
            // Per-view animation/gradient sync — only the minority of
            // views with active anim state. Kept per-view: it reads
            // `anim_state` and does percent/radius resolution that doesn't
            // batch cleanly. Independent of the `LayoutParams` write above
            // (both read the frame dims passed directly, not the applied
            // LP), so running it after the batch is equivalent to
            // interleaving it per view.
            for (view, frame) in &frames {
                if frame.width <= 0.0 && frame.height <= 0.0 {
                    continue;
                }
                if self.detached_window_roots.contains_key(&Self::node_key(view)) {
                    continue;
                }
                let key = Self::node_key(view);
                // Feed any `on_layout` subscribers (a `.container()` view's
                // inline-size signal) with this view's resolved size in dp.
                // The callbacks change-guard, so re-firing at an unchanged
                // width is a no-op — which keeps the container-query
                // restyle→relayout loop convergent.
                fire_layout_for_view(key, frame.width, frame.height);
                // A displayed SVG re-rasterizes at its laid-out size so it
                // stays sharp (no-op for bitmaps / an unchanged density).
                if let Some(image) = self.image_states.get(&key) {
                    primitives::image::sync_svg_raster(
                        env,
                        image,
                        (frame.width, frame.height),
                        density,
                    );
                    // An off-centre image's matrix follows its box.
                    primitives::image::sync_layout(env, image, (frame.width, frame.height));
                }
                if let Some(state) = self.anim_state.get(&key) {
                    {
                        let _t = phase_timer::PhaseTimer::start("transform_pct");
                        // Resolve any percent-valued `transform: translate`
                        // requests now that the box has real pixel
                        // dimensions.
                        style::sync_transform_translate_percent(
                            env,
                            view.as_obj(),
                            state,
                            frame.width,
                            frame.height,
                        );
                    }
                    let _t = phase_timer::PhaseTimer::start("radial_gradient_resize");
                    // Recompute the radial gradient's px radius now that
                    // the view has a real size.
                    style::sync_radial_gradient_radius(
                        env,
                        state,
                        frame.width,
                        frame.height,
                        density,
                    );
                }
            }
            // Refresh the cached layout position for every Position::Sticky child
            // now that Taffy has re-laid out the tree. Without
            // this, a tree rebuild (route switch, branch swap)
            // leaves stale layout positions and the sticky child
            // pins to the wrong place — most visibly when the
            // user scrolls a freshly-mounted screen for the first
            // time. Cheap walk; the registry is tiny by
            // construction. Mirrors iOS's
            // `sticky::refresh_layout_positions` call in
            // `run_layout_pass_global`.
            {
                let _t = phase_timer::PhaseTimer::start("sticky_refresh");
                sticky::refresh_layout_positions(
                    env,
                    &mut self.sticky_registry,
                    &self.layout,
                    &self.view_to_layout,
                );
            }
        });
        // Reveal any portal overlays that were created INVISIBLE and
        // are now laid out. `create_overlay_portal` sets a fresh overlay
        // to `View.INVISIBLE` and queues it here; the frames above have
        // just positioned its content, so flip it to `View.VISIBLE`.
        // The overlay stays INVISIBLE until its first layout pass
        // positions its content, else it paints one unlaid-out frame at
        // the 0,0 origin on mount (children not yet centered) — a
        // visible snap. `setVisibility` on an overlay that was since
        // detached from the window is a harmless no-op, so no guard is
        // needed beyond not panicking. INVISIBLE (not GONE) keeps the
        // overlay in the layout pass; only its painting is suppressed.
        if !self.pending_reveal.is_empty() {
            let to_reveal = std::mem::take(&mut self.pending_reveal);
            with_env(|env| {
                const VISIBLE: i32 = 0; // View.VISIBLE
                for overlay in &to_reveal {
                    // Hidden before its first reveal (its screen went
                    // behind): stays INVISIBLE until `set_portal_hidden`
                    // shows it.
                    let key = AndroidBackend::node_key_of(overlay);
                    if self.portal_instances.get(&key).is_some_and(|p| p.hidden) {
                        continue;
                    }
                    let _ = env.call_method(
                        overlay,
                        "setVisibility",
                        "(I)V",
                        &[JValue::Int(VISIBLE)],
                    );
                    // A modal overlay (focusable, see `make_overlay_view`)
                    // takes focus now that it is attached and visible, so
                    // Back / Escape reach it; an INVISIBLE or
                    // detached view refuses focus. Not when focus is already
                    // inside it (an autofocus field in the modal).
                    let focusable = env
                        .call_method(overlay, "isFocusable", "()Z", &[])
                        .and_then(|v| v.z())
                        .unwrap_or(false);
                    let holds = env
                        .call_method(overlay, "hasFocus", "()Z", &[])
                        .and_then(|v| v.z())
                        .unwrap_or(false);
                    if focusable && !holds {
                        let _ = env.call_method(overlay, "requestFocus", "()Z", &[]);
                    }
                    let _ = env.exception_clear();
                }
            });
        }
        drop(_t_total);
        // Drain the per-phase counters accumulated during this pass
        // and the apply-style work that preceded it. Logging here
        // (rather than at app exit) gives a per-pass histogram so
        // we can spot regressions immediately — and clears the
        // table so the next pass starts fresh.
        phase_timer::drain_and_log_phase_counters();
    }

    /// Stable key for the node's animation state. The pointer comes
    /// from the `JObject` the `GlobalRef` wraps; the JVM guarantees
    /// it's stable for as long as we hold the global ref.
    fn node_key(node: &GlobalRef) -> usize {
        node.as_obj().as_raw() as usize
    }

    /// Public sibling of `node_key`. Used by per-primitive modules
    /// (navigator) that need to key off the same JObject pointer
    /// stability the animation state relies on.
    pub(crate) fn node_key_of(node: &GlobalRef) -> usize {
        node.as_obj().as_raw() as usize
    }
}

// ---------------------------------------------------------------------------
// Typed-handle ops impls. These ZSTs sit behind `make_view_handle` /
// `make_text_handle`'s `&'static dyn` slots so author-level code can
// hold a `Ref<ViewHandle>` and reach the underlying `GlobalRef` via
// `as_any().downcast_ref::<GlobalRef>()`. They expose no methods
// today; if a primitive grows operations (e.g. `ViewOps::rect`), the
// impls below are the place to wire them.
// ---------------------------------------------------------------------------

/// Fire every `on_layout` callback registered for `view_key` with the
/// view's resolved inline-size (`w`) and block-size (`h`) in dp — the
/// Android analog of the web `ResizeObserver`. The registry lives in the
/// host-testable `crate::layout_subs`, which also schedules the world
/// flush after the callbacks run.
pub(crate) fn fire_layout_for_view(view_key: usize, w: f32, h: f32) {
    crate::layout_subs::fire(view_key, w, h);
}

pub(crate) struct AndroidViewOps;
impl runtime_shared::ViewOps for AndroidViewOps {
    fn focus(&self, node: &dyn std::any::Any) {
        if let Some(view) = node.downcast_ref::<GlobalRef>() {
            focus_view::focus(view);
        }
    }

    fn blur(&self, node: &dyn std::any::Any) {
        if let Some(view) = node.downcast_ref::<GlobalRef>() {
            focus_view::blur(view);
        }
    }

    /// Viewport-relative rect in dp — what an anchored portal targeting a
    /// `Ref<ViewHandle>` places against (the trait default's zero rect
    /// left a view-anchored popover pinned to the top-left).
    fn rect(&self, node: &dyn std::any::Any) -> runtime_shared::primitives::portal::ViewportRect {
        node.downcast_ref::<GlobalRef>()
            .map(view_rect::view_viewport_rect)
            .unwrap_or_default()
    }

    /// The same viewport rect, or `None` while the view isn't laid out.
    /// Hit-testing a moving point against a view (a drag-and-drop target,
    /// a menu panel under a held press) reads this; the trait default's
    /// `None` made every such test miss on Android.
    fn absolute_frame(&self, node: &dyn std::any::Any) -> Option<runtime_shared::primitives::portal::ViewportRect> {
        let rect = view_rect::view_viewport_rect(node.downcast_ref::<GlobalRef>()?);
        (rect.width > 0.0 || rect.height > 0.0).then_some(rect)
    }

    fn subscribe_layout(
        &self,
        node: &dyn std::any::Any,
        callback: Box<dyn Fn(f32, f32)>,
    ) -> runtime_shared::LayoutSubscription {
        let Some(view) = node.downcast_ref::<GlobalRef>() else {
            return runtime_shared::LayoutSubscription::noop();
        };
        // Same key derivation as `node_key` / `view_to_layout`.
        let key = view.as_obj().as_raw() as usize;
        crate::layout_subs::subscribe(key, callback)
    }

    /// Node's rect in its parent's coordinate system, in dp. Mirrors
    /// `IosViewOps::frame` so author-level code reading
    /// `Ref<ViewHandle>::frame()` gets equivalent behavior on both
    /// native platforms. The welcome example's planet-orbit driver
    /// depends on this — without an override the trait default returns
    /// `None` and the orbit falls back to a hard-coded portrait
    /// viewport even after rotation.
    ///
    /// `View.getX/getY` return device pixels (float); `getWidth/
    /// getHeight` return device pixels (int). Divide by display
    /// density to land in the same dp units Taffy / `StyleRules`
    /// reason in. Returns `None` when the view hasn't been measured
    /// yet (width/height == 0).
    fn frame(
        &self,
        node: &dyn std::any::Any,
    ) -> Option<runtime_shared::primitives::portal::ViewportRect> {
        let view = node.downcast_ref::<GlobalRef>()?;
        with_env(|env| {
            let obj = view.as_obj();
            let w_px = env
                .call_method(&obj, "getWidth", "()I", &[])
                .and_then(|v| v.i())
                .unwrap_or(0);
            let h_px = env
                .call_method(&obj, "getHeight", "()I", &[])
                .and_then(|v| v.i())
                .unwrap_or(0);
            if w_px <= 0 || h_px <= 0 {
                return None;
            }
            let x_px = env
                .call_method(&obj, "getX", "()F", &[])
                .and_then(|v| v.f())
                .unwrap_or(0.0);
            let y_px = env
                .call_method(&obj, "getY", "()F", &[])
                .and_then(|v| v.f())
                .unwrap_or(0.0);
            let density = density_of(env, &obj).unwrap_or(1.0);
            Some(runtime_shared::primitives::portal::ViewportRect {
                x: x_px / density,
                y: y_px / density,
                width: w_px as f32 / density,
                height: h_px as f32 / density,
            })
        })
    }

    /// Route `AnimatedValue::bind` writes through the existing
    /// `backend_android_mobile::set_animated_f32` free function so
    /// the framework's animation-binding helper doesn't have to
    /// know about `GlobalRef`. Mirrors `IosViewOps::set_animated_f32`.
    fn set_animated_f32(
        &self,
        node: &dyn std::any::Any,
        prop: runtime_shared::animation::AnimProp,
        value: f32,
    ) {
        if let Some(n) = node.downcast_ref::<GlobalRef>() {
            crate::set_animated_f32(n, prop, value);
        }
    }

    /// Color-family analog of [`Self::set_animated_f32`].
    fn set_animated_color(
        &self,
        node: &dyn std::any::Any,
        prop: runtime_shared::animation::AnimProp,
        value: [f32; 4],
    ) {
        if let Some(n) = node.downcast_ref::<GlobalRef>() {
            crate::set_animated_color(n, prop, value);
        }
    }
}
pub(crate) static ANDROID_VIEW_OPS: AndroidViewOps = AndroidViewOps;

pub(crate) struct AndroidPressableOps;
impl runtime_shared::PressableOps for AndroidPressableOps {
    fn click(&self, node: &dyn std::any::Any) {
        if let Some(view) = node.downcast_ref::<GlobalRef>() {
            with_env(|env| {
                let _ = env.call_method(view.as_obj(), "performClick", "()Z", &[]);
            });
        }
    }

    fn rect(&self, node: &dyn std::any::Any) -> runtime_shared::primitives::portal::ViewportRect {
        node.downcast_ref::<GlobalRef>()
            .map(view_rect::view_viewport_rect)
            .unwrap_or_default()
    }
}
pub(crate) static ANDROID_PRESSABLE_OPS: AndroidPressableOps = AndroidPressableOps;

pub(crate) struct AndroidTextOps;
impl runtime_shared::TextOps for AndroidTextOps {
    /// Route text-color animations through the backend's
    /// `set_animated_color` — Android's `ForegroundColor` branch
    /// dispatches to `TextView.setTextColor`, which is what makes
    /// the welcome headline's dark→light transition visible on
    /// label nodes.
    fn set_animated_color(
        &self,
        node: &dyn std::any::Any,
        prop: runtime_shared::animation::AnimProp,
        value: [f32; 4],
    ) {
        if let Some(n) = node.downcast_ref::<GlobalRef>() {
            crate::set_animated_color(n, prop, value);
        }
    }
}
pub(crate) static ANDROID_TEXT_OPS: AndroidTextOps = AndroidTextOps;

pub(crate) struct AndroidScrollViewOps;
impl runtime_shared::primitives::scroll_view::ScrollViewOps for AndroidScrollViewOps {
    /// Programmatic scroll for the author `scroll_view().bind(r)` →
    /// `scroll_to` path and the robot `set_scroll` action. Framework
    /// units are dp; `View.scrollTo` takes px, so convert through the
    /// view's own display density. Every scroller shape (`ScrollView`,
    /// `HorizontalScrollView`, `RustTwoAxisScrollView`) clamps the target
    /// to the content extent, matching UIScrollView
    /// and the web `scrollTo` behavior.
    fn scroll_to(&self, node: &dyn std::any::Any, x: f32, y: f32) {
        let Some(n) = node.downcast_ref::<GlobalRef>() else {
            return;
        };
        with_env(|env| {
            let view = n.as_obj();
            let d = density_of(env, &view).unwrap_or(1.0);
            let _ = env.call_method(
                &view,
                "scrollTo",
                "(II)V",
                &[
                    JValue::Int((x * d).round() as i32),
                    JValue::Int((y * d).round() as i32),
                ],
            );
        });
    }
}
pub(crate) static ANDROID_SCROLL_VIEW_OPS: AndroidScrollViewOps = AndroidScrollViewOps;

/// `VirtualizerOps` for Android — the node is the `RecyclerView`
/// itself, so every method is a direct call on it. Offsets are dp on
/// both the read and write side, matching `AndroidScrollViewOps` and
/// therefore web/iOS/macOS.
pub(crate) struct AndroidVirtualizerOps;
impl runtime_shared::primitives::virtualizer::VirtualizerOps for AndroidVirtualizerOps {
    fn scroll_to_index(&self, node: &dyn std::any::Any, index: usize) {
        if let Some(n) = node.downcast_ref::<GlobalRef>() {
            primitives::virtualizer::scroll_to_index(n, index);
        }
    }

    fn hold_leading(&self, node: &dyn std::any::Any, key: runtime_shared::primitives::virtualizer::ItemKey) {
        if let Some(n) = node.downcast_ref::<GlobalRef>() {
            primitives::virtualizer::hold_leading(n, key);
        }
    }

    fn scroll_offset(&self, node: &dyn std::any::Any) -> (f32, f32) {
        match node.downcast_ref::<GlobalRef>() {
            Some(n) => primitives::virtualizer::scroll_offset(n),
            None => (0.0, 0.0),
        }
    }

    fn scroll_to(&self, node: &dyn std::any::Any, x: f32, y: f32) {
        if let Some(n) = node.downcast_ref::<GlobalRef>() {
            primitives::virtualizer::scroll_to(n, x, y);
        }
    }

    fn scroll_to_end(&self, node: &dyn std::any::Any) {
        if let Some(n) = node.downcast_ref::<GlobalRef>() {
            primitives::virtualizer::scroll_to_end(n);
        }
    }

    fn is_at_end(&self, node: &dyn std::any::Any) -> bool {
        match node.downcast_ref::<GlobalRef>() {
            Some(n) => primitives::virtualizer::is_at_end(n),
            None => true,
        }
    }
}
pub(crate) static ANDROID_VIRTUALIZER_OPS: AndroidVirtualizerOps = AndroidVirtualizerOps;

/// `VirtualGridOps` for Android. The node is the `RustVirtualGrid`
/// ViewGroup, so offsets are its own scroll position — dp on both the
/// read and the write side, matching every other primitive.
pub(crate) struct AndroidVirtualGridOps;
impl runtime_shared::primitives::virtual_grid::VirtualGridOps for AndroidVirtualGridOps {
    fn scroll_to_cell(&self, node: &dyn std::any::Any, col: usize, row: usize) {
        let Some(n) = node.downcast_ref::<GlobalRef>() else { return };
        // The cell origin lives in the registry's metrics, so this one
        // method needs the backend; a handle call is a user gesture,
        // not a per-frame path, so the global-self borrow is safe.
        ANDROID_BACKEND_SELF.with(|s| {
            let weak = s.borrow().clone();
            let Some(rc) = weak.and_then(|w| w.upgrade()) else { return };
            let Ok(b) = rc.try_borrow() else { return };
            primitives::virtual_grid::scroll_to_cell(&b, n, col, row);
        });
    }

    fn keep_row_mounted(&self, node: &dyn std::any::Any, row: Option<usize>) {
        let Some(n) = node.downcast_ref::<GlobalRef>() else { return };
        // The kept row lives in the registry's state — the same
        // global-self reach as `scroll_to_cell`.
        ANDROID_BACKEND_SELF.with(|s| {
            let weak = s.borrow().clone();
            let Some(rc) = weak.and_then(|w| w.upgrade()) else { return };
            let Ok(b) = rc.try_borrow() else { return };
            primitives::virtual_grid::set_kept_row(&b, n, row);
        });
    }

    fn keep_col_mounted(&self, node: &dyn std::any::Any, col: Option<usize>) {
        let Some(n) = node.downcast_ref::<GlobalRef>() else { return };
        // The kept column lives in the registry's state — the same
        // global-self reach as `scroll_to_cell`.
        ANDROID_BACKEND_SELF.with(|s| {
            let weak = s.borrow().clone();
            let Some(rc) = weak.and_then(|w| w.upgrade()) else { return };
            let Ok(b) = rc.try_borrow() else { return };
            primitives::virtual_grid::set_kept_col(&b, n, col);
        });
    }

    fn scroll_offset(&self, node: &dyn std::any::Any) -> (f32, f32) {
        match node.downcast_ref::<GlobalRef>() {
            Some(n) => primitives::virtual_grid::scroll_offset(n),
            None => (0.0, 0.0),
        }
    }

    fn scroll_to(&self, node: &dyn std::any::Any, x: f32, y: f32) {
        if let Some(n) = node.downcast_ref::<GlobalRef>() {
            primitives::virtual_grid::scroll_to(n, x, y);
        }
    }

    /// `RustVirtualGrid` draws no scrollbars that take room (it enables
    /// none; Android's are `insideOverlay` by default), so the scrollport
    /// is the view's whole box in dp and both thicknesses are `0` — the
    /// same reading as `AndroidViewOps::frame`.
    fn scrollport(
        &self,
        node: &dyn std::any::Any,
    ) -> Option<runtime_shared::primitives::virtual_grid::Scrollport> {
        let frame = runtime_shared::ViewOps::frame(&AndroidViewOps, node)?;
        Some(runtime_shared::primitives::virtual_grid::Scrollport::overlay(frame.width, frame.height))
    }

    /// With no room-taking scrollbars the scrollport changes only with the
    /// frame, so this rides the layout pass's `on_layout` registry (which
    /// also schedules the flush after the callback).
    fn subscribe_scrollport(
        &self,
        node: &dyn std::any::Any,
        callback: Box<dyn Fn(runtime_shared::primitives::virtual_grid::Scrollport)>,
    ) -> runtime_shared::LayoutSubscription {
        let Some(view) = node.downcast_ref::<GlobalRef>() else {
            return runtime_shared::LayoutSubscription::noop();
        };
        // Same key derivation as `node_key` / `AndroidViewOps::subscribe_layout`.
        let key = view.as_obj().as_raw() as usize;
        crate::layout_subs::subscribe(
            key,
            Box::new(move |w, h| {
                callback(runtime_shared::primitives::virtual_grid::Scrollport::overlay(w, h))
            }),
        )
    }
}
pub(crate) static ANDROID_VIRTUAL_GRID_OPS: AndroidVirtualGridOps = AndroidVirtualGridOps;

// ---------------------------------------------------------------------------
// Global self-handle. Mirrors `IOS_BACKEND_SELF` — host code installs
// a `Weak<RefCell<AndroidBackend>>` once at `attach` so the
// cross-platform animation system's per-frame subscribers can reach
// the backend without the welcome example having to thread the
// `Rc<RefCell<AndroidBackend>>` through every closure.
// ---------------------------------------------------------------------------

runtime_tls::thread_local! {
    pub(crate) static ANDROID_BACKEND_SELF: std::cell::RefCell<Option<std::rc::Weak<std::cell::RefCell<AndroidBackend>>>> =
        const { std::cell::RefCell::new(None) };
}

/// Walk the subtree rooted at `view`, checking each view's pointer
/// against `pending_sticky`. Any pending entry whose view can now
/// resolve a ScrollView ancestor (i.e. the just-inserted subtree is
/// now wired into one) gets promoted into the live registry via
/// [`sticky::register`]. The view keys to remove from
/// `pending_sticky` are collected in `to_remove` so the caller can
/// drop them after the walk (avoids borrowing `pending_sticky`
/// mutably across the recursion).
///
/// Subtree walk (not just the root view): a `view`
/// containing a `view { position: Sticky }` child will see the
/// outer View as `child_view` in `insert`, with the sticky child
/// nested inside. Both flagged in `pending_sticky` until this walk
/// promotes them. Mirrors iOS's `promote_pending_sticky_recursive`.
fn promote_pending_sticky_recursive(
    env: &mut JNIEnv,
    view: &GlobalRef,
    pending: &mut HashMap<usize, runtime_shared::sticky::StickyInsets>,
    registry: &mut sticky::StickyRegistry,
    scroll_listeners: &mut HashMap<usize, GlobalRef>,
    scroll_observers: &HashMap<usize, Rc<dyn Fn(f32, f32)>>,
    to_remove: &mut Vec<usize>,
) {
    let key = view.as_obj().as_raw() as usize;
    if let Some(&insets) = pending.get(&key) {
        if sticky::register(env, registry, scroll_listeners, view, insets, scroll_observers) {
            to_remove.push(key);
        }
        // If register returned false, the view STILL has no scroll
        // ancestor — leave it in `pending` so a future re-parent
        // could pick it up.
    }
    // `getChildCount`/`getChildAt` live on ViewGroup, NOT on every
    // View — TextView/ImageView/etc. extend View directly. iOS gets
    // away without a runtime check here because `UIView.subviews` is
    // defined on the base UIView class and a UILabel just returns an
    // empty array. On Android, calling getChildCount on a TextView
    // raises `NoSuchMethodError`. The Rust call site's `unwrap_or(0)`
    // masks the error from our side, but the JNI **pending exception**
    // stays live on `env` and the next ART-side bookkeeping check
    // aborts the process ("No pending exception expected"). Gate the
    // call on `instanceof ViewGroup` so leaf views short-circuit before
    // touching the missing method.
    if !is_view_group(env, view.as_obj()) {
        return;
    }
    let child_count = env
        .call_method(view.as_obj(), "getChildCount", "()I", &[])
        .and_then(|v| v.i())
        .unwrap_or(0);
    for i in 0..child_count {
        let Ok(child_obj) = env
            .call_method(
                view.as_obj(),
                "getChildAt",
                "(I)Landroid/view/View;",
                &[JValue::Int(i)],
            )
            .and_then(|v| v.l())
        else {
            continue;
        };
        if child_obj.is_null() {
            continue;
        }
        // Need a `GlobalRef` to recurse (sticky::register takes
        // `&GlobalRef`). Wrap the local — short-lived; dropped at
        // end of the recursive call.
        let Ok(child_global) = env.new_global_ref(&child_obj) else {
            continue;
        };
        promote_pending_sticky_recursive(
            env,
            &child_global,
            pending,
            registry,
            scroll_listeners,
            scroll_observers,
            to_remove,
        );
    }
}

/// `instanceof android.view.ViewGroup`. Used by the sticky walkers
/// before calling `getChildCount`/`getChildAt`, which only exist on
/// ViewGroup — invoking them on a leaf View (TextView, ImageView,
/// etc.) raises `NoSuchMethodError` and crashes the runtime via the
/// JNI pending-exception path. Returns `false` (don't recurse) on
/// class-lookup failure to stay safe.
fn is_view_group(env: &mut JNIEnv, view: &JObject) -> bool {
    let Some(class) = VIEW_GROUP_CLASS.with(|slot| cached_class(env, slot, "android/view/ViewGroup")) else {
        return false;
    };
    env.is_instance_of(view, <&jni::objects::JClass>::from(class.as_obj()))
        .unwrap_or(false)
}

/// Recursive cleanup helper used by `clear_children`. For each
/// view in the subtree being removed: deregister it as a sticky
/// child (if any), drop its `pending_sticky` entry (if any), and
/// if it IS a scroll view, deregister it as a scroll-host so its
/// descendants' sticky bookkeeping is cleaned up too. Mirrors iOS's
/// `walk_and_deregister`.
fn walk_and_deregister_sticky(
    env: &mut JNIEnv,
    view: &JObject,
    registry: &mut sticky::StickyRegistry,
    scroll_listeners: &mut HashMap<usize, GlobalRef>,
    scroll_observers: &mut HashMap<usize, Rc<dyn Fn(f32, f32)>>,
    pending: &mut HashMap<usize, runtime_shared::sticky::StickyInsets>,
    scroll_classes: &[jni::objects::JClass],
) {
    // Wrap into a temporary GlobalRef so we can reuse the
    // GlobalRef-based deregister helpers. Dropping the ref at end
    // of scope releases the temporary handle; the underlying
    // Java view is still parented and reachable elsewhere.
    let Ok(global) = env.new_global_ref(view) else {
        return;
    };
    sticky::deregister(env, registry, scroll_listeners, &global, scroll_observers);
    let key = global.as_obj().as_raw() as usize;
    pending.remove(&key);

    // If this view itself is a scroll view, deregister the whole
    // scroll-host entry so descendants under it are cleaned up.
    let is_scroll = primitives::scroll_view::is_scroll_container(env, view, scroll_classes);
    if is_scroll {
        // Drop any user-supplied on_scroll callback for this scroll
        // view BEFORE we ask `deregister_scroll_view` to release the
        // shared listener \u{2014} otherwise the listener slot stays
        // pinned and the JVM-side listener leaks.
        scroll_observers.remove(&key);
        sticky::deregister_scroll_view(
            env,
            registry,
            scroll_listeners,
            &global,
            scroll_observers,
        );
    }

    // Recurse into children. Same ViewGroup-guard rationale as
    // `promote_pending_sticky_recursive` — getChildCount on a leaf
    // View raises a JNI pending exception that crashes the next
    // ART check.
    if !is_view_group(env, view) {
        return;
    }
    let child_count = env
        .call_method(view, "getChildCount", "()I", &[])
        .and_then(|v| v.i())
        .unwrap_or(0);
    for i in 0..child_count {
        let Ok(child_obj) = env
            .call_method(view, "getChildAt", "(I)Landroid/view/View;", &[JValue::Int(i)])
            .and_then(|v| v.l())
        else {
            continue;
        };
        if child_obj.is_null() {
            continue;
        }
        walk_and_deregister_sticky(
            env,
            &child_obj,
            registry,
            scroll_listeners,
            scroll_observers,
            pending,
            scroll_classes,
        );
    }
}

impl AndroidBackend {
    /// The Activity-provided host `ViewGroup` this backend mounts
    /// under. Crate-internal diagnostic seam — `newcore::
    /// live_view_count` walks the REAL view hierarchy from here so the
    /// smoke self-test proves realize/finish attached actual Views
    /// (the field is module-private to `imp`, so the accessor lives
    /// here).
    pub(crate) fn host_root(&self) -> &GlobalRef {
        &self.root
    }
}

/// Run `f` against the live backend, if one is installed and not
/// already borrowed. Mirrors iOS/macOS's `with_backend`; used by the
/// `virtual_grid` JNI trampolines, which are called from Kotlin with
/// no backend handle in hand.
pub(crate) fn with_backend_mut(f: impl FnOnce(&mut AndroidBackend)) {
    let weak = ANDROID_BACKEND_SELF.with(|s| s.borrow().clone());
    let Some(rc) = weak.and_then(|w| w.upgrade()) else { return };
    // Bind the borrow to a named local so `rc` outlives it — the
    // `if let` temporary would otherwise drop `rc` at the end of the
    // condition expression.
    let borrow = rc.try_borrow_mut();
    if let Ok(mut b) = borrow {
        f(&mut b);
    }
}

/// Whether the installed backend is borrowed: work that borrows it itself
/// (mounting a `virtual_grid` cell) must wait.
pub(crate) fn backend_is_borrowed() -> bool {
    let rc = ANDROID_BACKEND_SELF.with(|s| s.borrow().clone()).and_then(|weak| weak.upgrade());
    rc.is_some_and(|rc| rc.try_borrow_mut().is_err())
}

/// Install the backend's self-reference. Called once by the host
/// wrapper after wrapping the backend in `Rc<RefCell<>>`. Without it,
/// `set_animated_f32` / `set_animated_color` quietly no-op.
pub fn install_global_self(weak: std::rc::Weak<std::cell::RefCell<AndroidBackend>>) {
    ANDROID_BACKEND_SELF.with(|s| {
        *s.borrow_mut() = Some(weak);
    });
}

/// Read the installed backend self-handle without consuming it.
/// Returns `None` if `install_global_self` hasn't fired (e.g. in
/// runtime-server-client mode where the backend is moved by value).
/// Crates outside this one use this to reach the backend from JNI
/// trampolines and SDK helper code without each having to wire up
/// its own thread-local.
pub fn backend_self_weak() -> Option<std::rc::Weak<std::cell::RefCell<AndroidBackend>>> {
    ANDROID_BACKEND_SELF.with(|s| s.borrow().clone())
}

/// Push a scalar animation property update to `node` on the installed
/// global backend. Same shape as `backend_ios::set_animated_f32`.
/// No-ops cleanly if no backend is installed, the install has been
/// dropped, or the backend is currently borrowed (the in-flight call
/// will see the new AV value on its next frame).
pub fn set_animated_f32(
    node: &GlobalRef,
    prop: runtime_shared::animation::AnimProp,
    value: f32,
) {
    let weak = ANDROID_BACKEND_SELF.with(|s| s.borrow().clone());
    let Some(weak) = weak else { return };
    let Some(rc) = weak.upgrade() else { return };
    if let Ok(mut b) = rc.try_borrow_mut() {
        b.set_animated_f32_impl(node, prop, value);
    };
}

/// Color-family counterpart of [`set_animated_f32`]. Routes through
/// the global backend's `set_animated_color`.
pub fn set_animated_color(
    node: &GlobalRef,
    prop: runtime_shared::animation::AnimProp,
    value: [f32; 4],
) {
    let weak = ANDROID_BACKEND_SELF.with(|s| s.borrow().clone());
    let Some(weak) = weak else { return };
    let Some(rc) = weak.upgrade() else { return };
    if let Ok(mut b) = rc.try_borrow_mut() {
        b.set_animated_color_impl(node, prop, value);
    };
}

// The backend mechanism, as inherent methods. `newcore.rs` adapts them
// onto `runtime_scene::Host` + the `runtime_vocabulary::caps::*Ops`
// capability traits, one delegation per method. Each delegates to the
// matching primitive module (or to the style helpers); keep these thin —
// anything substantial belongs in the primitive's file. `_impl` suffix
// keeps the adapter's call sites unambiguous.
// ---------------------------------------------------------------------------
impl AndroidBackend {

    /// Size an SDK's own view by an intrinsic size it supplies, so flex
    /// layout gives an unsized instance its natural box instead of 0×0
    /// (Taffy has no other way to learn it — the backend's generic
    /// `View.measure` probe reads pixels, and a drawable's pixel size is
    /// not its size in dp). `size` is in dp, `None` until known (measures
    /// 0×0). An axis the author's style pins wins, exactly as for
    /// `image()` ([`crate::image_policy::intrinsic_measure`]). After
    /// changing `size`, call [`crate::intrinsic_size_changed`] — Taffy
    /// re-measures only a dirty node. Mirrors iOS's
    /// `install_intrinsic_content_measure`.
    pub fn install_intrinsic_size_measure(
        &mut self,
        view: &GlobalRef,
        size: std::rc::Rc<std::cell::Cell<Option<(f32, f32)>>>,
    ) {
        let layout = self.layout_for_view(view);
        let measure = crate::image_policy::intrinsic_measure(size);
        self.layout.set_measure_fn(
            layout,
            std::rc::Rc::new(move |known, _available| {
                let (width, height) = measure((known.width, known.height));
                runtime_layout::Size { width, height }
            }),
        );
    }

    /// Navigator abstraction calls this after every command (see the trait doc).
    pub(crate) fn schedule_layout_pass_impl() {
        crate::schedule_layout_pass();
    }

    pub(crate) fn platform_impl(&self) -> runtime_shared::Platform {
        runtime_shared::Platform::Android
    }

    pub(crate) fn supports_screenshot_impl(&self) -> bool {
        // Capability, not current state: Android can always draw a view
        // hierarchy to a Bitmap. A capture before the root is laid out
        // returns an error rather than failing this gate.
        true
    }

    pub(crate) fn capture_screenshot_impl(
        &self,
        done: Box<dyn FnOnce(Result<runtime_shared::Screenshot, String>)>,
    ) {
        done(screenshot::capture(&self.root));
    }

    pub(crate) fn url_opener_impl(&self) -> Option<std::rc::Rc<dyn Fn(&str)>> {
        // The OS service, shared with the GPU shells on this OS.
        Some(std::rc::Rc::new(url_opener::open))
    }

    pub(crate) fn fullscreen_setter_impl(&self) -> Option<std::rc::Rc<dyn Fn(bool)>> {
        // The Activity Context's
        // GlobalRef rides into the closure (JVM keeps it alive). The
        // closure calls the static Kotlin helper `RustSystemUi`, which
        // owns the per-API-level WindowInsetsController dance.
        let context = self.context.clone();
        Some(std::rc::Rc::new(move |enabled: bool| {
            with_env(|env| {
                // `RustSystemUi` is additive runtime — an embedded Kotlin
                // runtime older than this native lib won't have it. Clear
                // the pending exception and soft-fail so full-screen is
                // silently absent rather than poisoning later JNI calls.
                let class = match env.find_class("io/idealyst/runtime/RustSystemUi") {
                    Ok(c) => c,
                    Err(_) => {
                        let _ = env.exception_clear();
                        runtime_shared::log(
                            runtime_shared::LogLevel::Warn,
                            "set_fullscreen: RustSystemUi runtime class unavailable — \
                             full-screen skipped; rebuild the idealyst CLI to ship it.",
                        );
                        return;
                    }
                };
                if let Err(e) = env.call_static_method(
                    class,
                    "setFullscreen",
                    "(Landroid/content/Context;Z)V",
                    &[
                        JValue::Object(&context.as_obj()),
                        JValue::Bool(enabled as jni::sys::jboolean),
                    ],
                ) {
                    let _ = env.exception_clear();
                    runtime_shared::log(
                        runtime_shared::LogLevel::Warn,
                        &format!("set_fullscreen: RustSystemUi.setFullscreen failed: {e:?}"),
                    );
                }
            });
        }))
    }

    pub(crate) fn color_scheme_impl(&self) -> runtime_shared::ColorScheme {
        // context.getResources().getConfiguration().uiMode & UI_MODE_NIGHT_MASK
        // UI_MODE_NIGHT_UNDEFINED = 0x00, UI_MODE_NIGHT_NO = 0x10,
        // UI_MODE_NIGHT_YES = 0x20
        with_env(|env| {
            let resources = env
                .call_method(&self.context, "getResources", "()Landroid/content/res/Resources;", &[])
                .and_then(|r| r.l());
            let config = resources.and_then(|res| {
                env.call_method(&res, "getConfiguration", "()Landroid/content/res/Configuration;", &[])
                    .and_then(|c| c.l())
            });
            let ui_mode = config.and_then(|cfg| {
                env.get_field(&cfg, "uiMode", "I").and_then(|v| v.i())
            });
            match ui_mode {
                Ok(mode) => crate::app_pointer_policy::color_scheme_from_ui_mode(mode),
                Err(_) => runtime_shared::ColorScheme::Auto,
            }
        })
    }

    /// Record that `node` was just created with zero padding (a
    /// `FrameLayout`, or a `text`'s `RustLabel`), so its
    /// first style apply doesn't write `setPadding(0, 0, 0, 0)` — on a
    /// container that is every apply, since its padding is Taffy's.
    fn note_zero_padding(&mut self, node: &GlobalRef) {
        self.anim_state.entry(Self::node_key(node)).or_default().zero_padding_at_create = true;
    }

    pub(crate) fn create_view_impl(&mut self, a11y: &runtime_shared::accessibility::AccessibilityProps) -> GlobalRef {
        let node = primitives::view::create(self);
        self.note_zero_padding(&node);
        a11y::apply_new(&node, a11y, None);
        node
    }

    /// A reactive anchor (`Host::create_anchor`): the node the scene
    /// swaps a hole's subtree under. It is a real `FrameLayout` — the
    /// scene holds it as a stable handle and parents the subtree's views
    /// under it — but it must not exist for layout, because the author
    /// never wrote it: web renders it `display: contents`, and a plain
    /// view in its place is a flex item that hugs a fill-me child and
    /// stacks a row's children vertically (every native backend shares
    /// `runtime_layout`, which pins the shapes). So it registers a
    /// contents node, whose children link into the real ancestor and
    /// whose own frame is that ancestor's box at the origin, so the
    /// children's margin frames stay correct under this view unchanged.
    /// It clips nothing, as every `view` the factory builds
    /// (`RustViewStyle.unclipped`).
    /// Touch needs nothing: a non-clickable `ViewGroup` that no child
    /// consumes for returns `false` from `dispatchTouchEvent`, and the
    /// parent goes on to the sibling behind it.
    pub(crate) fn create_anchor_impl(&mut self) -> GlobalRef {
        let node = primitives::view::create(self);
        let _ = self.layout_for_view_with(&node, |layout| layout.new_contents_node());
        node
    }

    /// Opt into ANCHORLESS reactive regions. The framework then splices a
    /// `when`/`switch`/`for` region's children DIRECTLY into the real
    /// parent (via `insert_at` / `remove_child`) instead of nesting them
    /// under a `create_reactive_anchor` wrapper FrameLayout.
    ///
    /// This is the native analog of web's `display: contents` anchor and
    /// the root fix for the "`when`-mounted box never appears on Android"
    /// bug: a wrapper FrameLayout AUTO-sizes to its in-flow children, so a
    /// branch whose only content is `position: Absolute` (the whiteboard's
    /// bottom-right camera box) collapsed the wrapper to 0×0 and the
    /// absolute child — though Taffy gave it a correct frame — never
    /// painted (a 0×0 ViewGroup doesn't lay out a larger child). Splicing
    /// the branch into the real parent gives in-flow content normal flow
    /// AND absolute content the real parent as its native parent, both
    /// matching web with no per-case wrapper hack. It also upgrades
    /// reactive `for` to keyed reconciliation (per-row state survives).
    pub(crate) fn supports_child_splice_impl(&self) -> bool {
        true
    }

    pub(crate) fn remove_child_impl(&mut self, parent: &GlobalRef, child: &GlobalRef) {
        primitives::view::remove_child(self, parent, child);
        crate::imp::scheduler::schedule_layout_pass_retry(0);
    }

    pub(crate) fn insert_at_impl(&mut self, parent: &mut GlobalRef, child: GlobalRef, index: usize) {
        primitives::overlay::note_inserted_child(self, parent, &child);
        primitives::view::insert_at(self, parent, child, index);
        // Same dynamic-mount layout-pass policy as `insert`: a region
        // splicing rows into an already-attached parent mounts after the
        // initial `finish()` pass, so it must kick its own (coalesced)
        // pass or the new views render at default 0×0.
        let is_portal_parent = self.portal_instances.contains_key(&Self::node_key_of(parent));
        let parent_attached = with_env(|env| {
            jcall!(env, parent.as_obj(), "android/view/View", "isAttachedToWindow", "()Z", [])
                .and_then(|v| v.z())
                .unwrap_or(false)
        });
        if crate::layout_policy::insert_needs_layout_pass(is_portal_parent, parent_attached) {
            crate::imp::scheduler::schedule_layout_pass_retry(0);
        }
    }

    /// Override the trait default (which silently falls back to
    /// `create_view`, dropping `on_click`) so Pressable's tap handler
    /// actually fires on Android. Same `FrameLayout + setClickable +
    /// setOnClickListener` shape `create_link` uses — the only
    /// difference between a Link and a Pressable at this layer is the
    /// trigger semantics (nav dispatch vs author closure), and
    /// `link::create` already takes the bare `Rc<dyn Fn()>` we have
    /// here. The default fall-through was the root cause of the
    /// `Switch` rewrite's track-tap-doesn't-toggle bug — and any
    /// other author Pressable on Android.
    pub(crate) fn create_pressable_impl(
        &mut self,
        on_click: std::rc::Rc<dyn Fn()>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> GlobalRef {
        let node = primitives::link::create_as(self, "io/idealyst/runtime/RustPressDownLayout", on_click);
        self.set_pressable_activation_impl(&node, runtime_shared::PressActivation::Release);
        self.note_zero_padding(&node);
        a11y::apply_new(&node, a11y, None);
        mark_surface_press(&node, a11y);
        node
    }

    /// `PressActivation::Down` pressable: [`Self::create_pressable_impl`]
    /// with the `RustPressDownLayout` left in its press mode: its
    /// `onTouchEvent` calls `performClick()` on a primary
    /// `ACTION_DOWN` and consumes the rest of that gesture. The click
    /// listener is the same `RustClickListener`, so keyboard, TalkBack's
    /// ACTION_CLICK and `PressableOps::click` (`performClick`) activate it
    /// once exactly as they do a release-mode pressable. An `onTouchEvent`
    /// override and not an `OnTouchListener`: the style system's
    /// `RustStateListener` takes the view's one touch-listener slot.
    pub(crate) fn create_pressable_on_down_impl(
        &mut self,
        on_press: std::rc::Rc<dyn Fn()>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> GlobalRef {
        let node = primitives::link::create_as(self, "io/idealyst/runtime/RustPressDownLayout", on_press);
        self.note_zero_padding(&node);
        a11y::apply_new(&node, a11y, None);
        mark_surface_press(&node, a11y);
        node
    }

    pub(crate) fn create_link_impl(
        &mut self,
        config: runtime_shared::primitives::link::LinkConfig,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> GlobalRef {
        // A link with no label is named by its text, as `<a>` is. One that
        // holds no text either (a bare icon) falls back to where it goes.
        let fallback_name = if config.external { config.url } else { config.route.to_string() };
        let node = primitives::link::create(self, config.on_activate, &fallback_name);
        a11y::apply(
            &node,
            a11y,
            Some(runtime_shared::accessibility::Role::Link),
        );
        node
    }

    pub(crate) fn create_text_impl(
        &mut self,
        content: &str,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
        selectable: bool,
    ) -> GlobalRef {
        let node = primitives::text::create(self, content, selectable);
        self.note_zero_padding(&node);
        a11y::apply_new(&node, a11y, Some(runtime_shared::accessibility::Role::Text));
        node
    }

    pub(crate) fn create_styled_text_impl(
        &mut self,
        runs: &[runtime_shared::TextRun],
        a11y: &runtime_shared::accessibility::AccessibilityProps,
        selectable: bool,
    ) -> GlobalRef {
        let node = primitives::text::create_styled(self, runs, selectable);
        self.note_zero_padding(&node);
        a11y::apply_new(&node, a11y, Some(runtime_shared::accessibility::Role::Text));
        node
    }

    /// `TextOps::set_text_link_handler` (see `primitives::text::set_link_handler`).
    pub(crate) fn set_text_link_handler_impl(&mut self, node: &GlobalRef, on_activate: Rc<dyn Fn(&str)>) {
        primitives::text::set_link_handler(node, on_activate);
    }

    pub(crate) fn update_styled_text_impl(&mut self, node: &GlobalRef, runs: &[runtime_shared::TextRun]) {
        // A reactive run list's change, or the theme-cohort
        // re-realization: rebuild the SpannableString so run token
        // colors resolve against the current theme. No paragraph state
        // to merge — unspanned ranges take the TextView's own
        // properties, which `apply_style` keeps current independently.
        primitives::text::set_styled(node, runs);
        // New runs can wrap to a different height: the TextView's Taffy
        // measure_fn re-runs only for a dirty node — same reason as
        // `update_text_impl`.
        let layout = self.layout_for_view(node);
        self.layout.mark_dirty(layout);
        crate::imp::scheduler::schedule_layout_pass_retry(0);
    }

    pub(crate) fn create_button_impl(&mut self, label: &str, on_click: &runtime_shared::Action, leading_icon: Option<&runtime_shared::IconData>, trailing_icon: Option<&runtime_shared::IconData>, a11y: &runtime_shared::accessibility::AccessibilityProps) -> GlobalRef {
        let node = primitives::button::create(self, label, on_click.fire.clone());
        if leading_icon.is_some() || trailing_icon.is_some() {
            primitives::button::set_icons(self, &node, leading_icon, trailing_icon);
        }
        // A bare `android.widget.Button` is a 0×0 Taffy leaf without a
        // measure_fn — as a flex child with no explicit height it collapses
        // and vanishes (the "Start camera button is missing" bug). Hook its
        // intrinsic `measure()` like Switch/SeekBar do.
        primitives::measure::install_intrinsic_measure(self, &node);
        a11y::apply(&node, a11y, Some(runtime_shared::accessibility::Role::Button));
        node
    }

    /// Set or swap a button's icons; its size follows.
    pub(crate) fn update_button_icons_impl(
        &mut self,
        node: &GlobalRef,
        leading_icon: Option<&runtime_shared::IconData>,
        trailing_icon: Option<&runtime_shared::IconData>,
    ) {
        primitives::button::set_icons(self, node, leading_icon, trailing_icon);
        let layout = self.layout_for_view(node);
        self.layout.mark_dirty(layout);
        crate::imp::scheduler::schedule_layout_pass_retry(0);
    }

    pub(crate) fn insert_impl(&mut self, parent: &mut GlobalRef, child: GlobalRef) {
        let child_for_sticky = child.clone();
        primitives::view::insert(self, parent, child);
        // An anchored portal places its LATEST child (the content, inserted
        // after any backdrop) against the anchor.
        primitives::overlay::note_inserted_child(self, parent, &child_for_sticky);
        // Retry pending sticky registrations now that this subtree
        // is wired into the parent chain. Realize fires
        // `apply_style` before `insert`, so any `Position::Sticky`
        // child created in this build cycle deferred its
        // registration to `pending_sticky`. Walk the just-inserted
        // subtree's view tree (with the child as root) and promote
        // each pending entry that can now resolve a scroll
        // ancestor. Entries that still can't — genuinely no
        // scroll-view ancestor — stay in the pending map until the
        // view is removed. Mirrors iOS's `promote_pending_sticky_recursive`.
        //
        // The walk is a JNI call per view in the subtree, and a subtree is
        // walked again by every ancestor's insert as a mount assembles
        // bottom-up; with nothing pending it can promote nothing, so
        // skip it.
        if !self.pending_sticky.is_empty() {
            let mut to_remove = Vec::new();
            with_env(|env| {
                promote_pending_sticky_recursive(
                    env,
                    &child_for_sticky,
                    &mut self.pending_sticky,
                    &mut self.sticky_registry,
                    &mut self.scroll_listeners,
                    &self.scroll_observers,
                    &mut to_remove,
                );
            });
            for k in to_remove {
                self.pending_sticky.remove(&k);
            }
        }

        // A dynamically-mounted subtree needs a layout pass that the initial
        // build's `finish()` hook can't provide, because it mounts AFTER
        // `finish()` already ran. This covers three cases:
        //
        //   1. Portals (their open signal flips) — parent is a portal holder.
        //   2. ANY reactive control-flow child — `when` toggling true, a
        //      `switch`/`match` branch swapping, an `Each`/list inserting a
        //      row, a `presence` entering — mounting into a parent that's
        //      already live in the window hierarchy.
        //
        // Without a pass here the new views keep their default LayoutParams
        // (0×0 at the origin), so the subtree is invisible — exactly the
        // "the `when`-mounted camera widget never appears" bug.
        //
        // Discriminate mid-build vs. post-mount the same way iOS does
        // (`parent.window != nil`):
        // if the parent is already attached to the window, this is a
        // post-`finish()` dynamic insert → kick a pass. If it's a floating
        // parent still being built, defer to the upcoming `finish()` pass;
        // scheduling here would compute against a partial tree and cache wrong
        // sizes. The coalescing flag (LAYOUT_PASS_QUEUED) collapses a burst of
        // sibling inserts in one runloop turn into a single pass, so this is
        // cheap even when a list mounts many rows at once.
        let is_portal_parent = self.portal_instances.contains_key(&Self::node_key_of(parent));
        // `isAttachedToWindow()` is true exactly when the parent is live in the
        // window's view hierarchy — i.e. the initial build's `finish()` pass
        // already ran and this is a later dynamic mount. A floating parent
        // still being built returns false (defer to `finish()`).
        let parent_attached = with_env(|env| {
            jcall!(env, parent.as_obj(), "android/view/View", "isAttachedToWindow", "()Z", [])
                .and_then(|v| v.z())
                .unwrap_or(false)
        });
        if crate::layout_policy::insert_needs_layout_pass(is_portal_parent, parent_attached) {
            crate::imp::scheduler::schedule_layout_pass_retry(0);
        }
    }

    pub(crate) fn install_touch_handler_impl(
        &mut self,
        node: &GlobalRef,
        handler: runtime_shared::TouchHandler,
    ) {
        primitives::touch::install(self, node, handler)
    }

    /// `InputOps::mark_keeps_keyboard`: a fact `RustHitSlop.walk` reports,
    /// read by `crate::keyboard_dismiss_policy`.
    pub(crate) fn mark_keeps_keyboard_impl(&mut self, node: &GlobalRef) {
        with_env(|env| hit_slop::mark_keeps_keyboard(env, node.as_obj()));
    }

    pub(crate) fn mark_preserves_focus_impl(&mut self, node: &GlobalRef) {
        // Read back by the tap-outside dismiss, `RustKeyboardDismiss`.
        with_env(|env| {
            let class = match env.find_class("io/idealyst/runtime/RustKeyboardDismiss") {
                Ok(c) => c,
                Err(_) => {
                    let _ = env.exception_clear();
                    return;
                }
            };
            let _ = env.call_static_method(
                &class,
                "markPreservesFocus",
                "(Landroid/view/View;)V",
                &[JValue::Object(node.as_obj())],
            );
            let _ = env.exception_clear();
        });
    }

    pub(crate) fn claim_touch_impl(
        &mut self,
        node: &GlobalRef,
        _touch_id: runtime_shared::TouchId,
    ) {
        // The Kotlin `RustTouchListener` already calls
        // `requestDisallowInterceptTouchEvent` inline when a touch
        // returns `claim: true`; the Backend trait method exists for
        // symmetry with the framework's abstract claim protocol and
        // any future code path that wants to claim outside a
        // `MotionEvent` dispatch.
        primitives::touch::claim(self, node)
    }

    pub(crate) fn update_text_impl(&mut self, node: &GlobalRef, content: &str) {
        primitives::text::update_text(node, content);
        // `TextView.setText` repaints the glyphs itself, but Android
        // never tells Taffy the intrinsic content size changed — the
        // TextView's measure_fn (installed in `primitives::text::create`)
        // only re-runs when its Taffy node is marked dirty. Without this,
        // the cached measure from the previous content keeps winning:
        // a reactive `text(|| ...)` that grows (e.g. "" → "1") stays
        // clipped to its old frame — often 0×0, hence the "the number
        // never renders on select" symptom — and one that shrinks leaves
        // stale blank space. Mark the node dirty so it re-measures on the
        // next coalesced layout pass. Mirrors iOS `update_text` and the
        // sibling `update_text_area_value`.
        let layout = self.layout_for_view(node);
        self.layout.mark_dirty(layout);
        crate::imp::scheduler::schedule_layout_pass_retry(0);
    }

    pub(crate) fn create_image_impl(&mut self, src: &str, alt: Option<&str>, a11y: &runtime_shared::accessibility::AccessibilityProps) -> GlobalRef {
        let node = primitives::image::create(self, src, alt);
        a11y::apply(&node, a11y, Some(runtime_shared::accessibility::Role::Image));
        node
    }

    pub(crate) fn update_image_src_impl(&mut self, node: &GlobalRef, src: &str) {
        primitives::image::update_src(self, node, src);
    }

    pub(crate) fn install_image_load_handler_impl(
        &mut self,
        node: &GlobalRef,
        handler: runtime_shared::ImageLoadHandler,
    ) {
        primitives::image::install_load_handler(self, node, handler);
    }

    pub(crate) fn install_image_error_handler_impl(
        &mut self,
        node: &GlobalRef,
        handler: runtime_shared::ImageErrorHandler,
    ) {
        primitives::image::install_error_handler(self, node, handler);
    }

    pub(crate) fn create_icon_impl(
        &mut self,
        data: &runtime_shared::primitives::icon::IconData,
        color: Option<&runtime_shared::Color>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> GlobalRef {
        let node = primitives::icon::create(self, data, color);
        self.glyph_tints.register(Self::node_key(&node), color);
        // Give the icon a Taffy intrinsic size. The ImageView's drawable
        // has a 24dp intrinsic size and `FIT_CENTER` scaling, but Taffy
        // overwrites the create-time LayoutParams during apply_frames, so
        // without a measure_fn the icon collapsed to 0 width in a flex
        // row (letting the sibling label overlap it) and stretched on the
        // cross axis. The generic `View.measure`-based measure_fn reports
        // the drawable's intrinsic 24dp (and an explicit style
        // width/height still wins); FIT_CENTER then scales the glyph to
        // whatever box Taffy assigns. Mirrors iOS `install_icon_measure`.
        install_external_measure_fn(self, &node);
        a11y::apply(&node, a11y, Some(runtime_shared::accessibility::Role::Image));
        node
    }

    pub(crate) fn update_icon_color_impl(&mut self, node: &GlobalRef, color: &runtime_shared::Color) {
        self.glyph_tints.set_explicit(Self::node_key(node));
        primitives::icon::update_color(node, color)
    }

    pub(crate) fn update_icon_data_impl(
        &mut self,
        node: &GlobalRef,
        data: &runtime_shared::primitives::icon::IconData,
    ) {
        primitives::icon::update_data(node, data)
    }

    pub(crate) fn update_icon_stroke_impl(&mut self, node: &GlobalRef, progress: f32) {
        primitives::icon::update_stroke(node, progress)
    }

    pub(crate) fn animate_icon_stroke_impl(
        &mut self,
        node: &GlobalRef,
        from: f32,
        to: f32,
        duration_ms: u32,
        easing: runtime_shared::Easing,
        infinite: bool,
        autoreverses: bool,
    ) {
        primitives::icon::animate_stroke(node, from, to, duration_ms, easing, infinite, autoreverses)
    }

    pub(crate) fn create_text_input_impl(
        &mut self,
        initial_value: &str,
        placeholder: Option<&str>,
        on_change: Rc<dyn Fn(String)>,
        on_key_down: Option<runtime_shared::primitives::key::KeyDownHandler>,
        on_blur: Option<runtime_shared::primitives::text_input::BlurHandler>,
        secure: bool,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> GlobalRef {
        let node = primitives::text_input::create(self, initial_value, placeholder, on_change, on_key_down);
        content_sensitivity::created(&node);
        // The field's focus listener: `on_blur` now, `on_focus` when the
        // framework installs it (`text_focus`).
        with_env(|env| text_focus::install(env, &node, on_blur));
        // `secure` and the keyboard hint share `setInputType`; record the
        // pair (the hint arrives right after via
        // `update_text_input_keyboard`) and mask now. `create` already set
        // the plain single-line TYPE_CLASS_TEXT, so an unmasked field needs
        // no second call.
        let kind = runtime_shared::primitives::text_input::KeyboardKind::Default;
        self.text_input_modes.insert(Self::node_key(&node), (kind, secure));
        if secure {
            primitives::text_input::apply_input_type(&node, kind, true);
        }
        // Give the field a Taffy intrinsic size: `View.measure` reports the
        // EditText's single-line height (font + its own padding). Without a
        // measure_fn Taffy had no content size for it, so an unstyled field
        // laid out 0 tall and vanished (a composer showed only its padding);
        // iOS/web size their fields intrinsically. Explicit style width /
        // height still win. Same seam as `create_icon_impl`.
        install_external_measure_fn(self, &node);
        a11y::apply(&node, a11y, Some(runtime_shared::accessibility::Role::TextField));
        node
    }

    pub(crate) fn update_text_input_value_impl(&mut self, node: &GlobalRef, value: &str) {
        primitives::text_input::update_value(node, value)
    }

    /// Live mask toggle: recompute the input type from the stored keyboard
    /// kind + the new mask (see `text_input_modes`). The EditText is not
    /// recreated, so the typed value survives (password show/hide).
    pub(crate) fn update_text_input_secure_impl(&mut self, node: &GlobalRef, secure: bool) {
        let entry = self
            .text_input_modes
            .entry(Self::node_key(node))
            .or_insert((Default::default(), false));
        entry.1 = secure;
        let (kind, secure) = *entry;
        primitives::text_input::apply_input_type(node, kind, secure);
    }

    /// Soft-keyboard hint: recompute the input type from the new kind + the
    /// stored mask, so the two compose in either order.
    pub(crate) fn update_text_input_keyboard_impl(
        &mut self,
        node: &GlobalRef,
        keyboard: runtime_shared::primitives::text_input::KeyboardKind,
    ) {
        let entry = self
            .text_input_modes
            .entry(Self::node_key(node))
            .or_insert((Default::default(), false));
        entry.0 = keyboard;
        let (kind, secure) = *entry;
        primitives::text_input::apply_input_type(node, kind, secure);
    }

    pub(crate) fn update_text_input_return_key_impl(
        &mut self,
        node: &GlobalRef,
        key: runtime_shared::primitives::text_input::ReturnKey,
    ) {
        primitives::text_input::apply_return_key(node, key);
    }

    pub(crate) fn create_text_area_impl(
        &mut self,
        initial_value: &str,
        placeholder: Option<&str>,
        wrap: bool,
        min_rows: Option<u32>,
        max_rows: Option<u32>,
        on_change: Rc<dyn Fn(String)>,
        on_key_down: Option<runtime_shared::primitives::key::KeyDownHandler>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> GlobalRef {
        let node = primitives::text_input::create_multiline(self, initial_value, placeholder, wrap, on_change, on_key_down);
        with_env(|env| text_focus::install(env, &node, None));
        // Intrinsic content sizing in wrap mode (only): give the EditText
        // a `View.measure`-based measure_fn so Taffy sizes it to the
        // height the wrapped text needs. With no pinned height it grows to
        // fit; `min_rows`/`max_rows` floor/cap it in real `getLineHeight()`
        // units (the EditText scrolls past the cap); a pinned `height` wins.
        // The code-editor shape (`wrap == false`) is a fixed-height
        // horizontal scroller, so it gets no measure_fn — mirrors iOS/web.
        if wrap {
            install_text_area_measure_fn(self, &node, min_rows, max_rows);
        }
        a11y::apply(&node, a11y, Some(runtime_shared::accessibility::Role::TextArea));
        node
    }

    /// A placeholder's ink is the EditText's hint color, for both editors.
    /// `None` restores the theme's hint colors, captured on first change.
    pub(crate) fn update_placeholder_color_impl(&mut self, node: &GlobalRef, color: Option<&runtime_shared::Color>) {
        let key = Self::node_key(node);
        let packed = color.and_then(|c| backend_android_core::helpers::parse_color(&c.0));
        with_env(|env| {
            if !self.natural_hint_colors.contains_key(&key) {
                if let Ok(list) = env
                    .call_method(node.as_obj(), "getHintTextColors", "()Landroid/content/res/ColorStateList;", &[])
                    .and_then(|v| v.l())
                {
                    if let Ok(global) = env.new_global_ref(list) {
                        self.natural_hint_colors.insert(key, global);
                    }
                }
                crate::imp::style::clear_pending_exception(env);
            }
            match (color, packed) {
                (Some(_), Some(argb)) => {
                    let _ = env.call_method(node.as_obj(), "setHintTextColor", "(I)V", &[JValue::Int(argb)]);
                }
                // An unparseable color leaves the ink as it is.
                (Some(_), None) => {}
                (None, _) => {
                    if let Some(natural) = self.natural_hint_colors.get(&key) {
                        let _ = env.call_method(
                            node.as_obj(),
                            "setHintTextColor",
                            "(Landroid/content/res/ColorStateList;)V",
                            &[JValue::Object(natural.as_obj())],
                        );
                    }
                }
            }
            crate::imp::style::clear_pending_exception(env);
        });
    }

    pub(crate) fn update_text_area_value_impl(&mut self, node: &GlobalRef, value: &str) {
        primitives::text_input::update_value(node, value);
        // The text changed, so the EditText's measured height changed,
        // but Android doesn't invalidate Taffy. Mark the node dirty so a
        // wrap-mode textarea's measure_fn re-runs on the next (coalesced)
        // layout pass; a code-mode textarea has no measure_fn, so this
        // just reproduces its style-given size. Mirrors iOS.
        let layout = self.layout_for_view(node);
        self.layout.mark_dirty(layout);
        crate::imp::scheduler::schedule_layout_pass_retry(0);
    }

    pub(crate) fn make_text_input_handle_impl(
        &self,
        node: &GlobalRef,
    ) -> runtime_shared::primitives::text_input::TextInputHandle {
        primitives::text_input::make_text_input_handle(node)
    }

    pub(crate) fn make_text_area_handle_impl(
        &self,
        node: &GlobalRef,
    ) -> runtime_shared::primitives::text_area::TextAreaHandle {
        primitives::text_input::make_text_area_handle(node)
    }

    pub(crate) fn set_text_input_paste_handler_impl(&mut self, node: &GlobalRef, handler: runtime_shared::PasteHandler) {
        primitives::text_input::set_paste_handler(node, handler);
    }

    pub(crate) fn set_text_area_selection_listener_impl(&mut self, node: &GlobalRef, listener: Rc<dyn Fn(usize, usize)>) {
        primitives::text_input::set_selection_listener(node, listener);
    }

    pub(crate) fn create_toggle_impl(&mut self, initial_value: bool, on_change: Rc<dyn Fn(bool)>, a11y: &runtime_shared::accessibility::AccessibilityProps) -> GlobalRef {
        // `primitives::toggle::create` now installs an intrinsic-size
        // `measure_fn`, so it needs `&mut self` to reach Taffy. Without
        // the measure_fn the Switch was a 0×0 leaf in flex layout, the
        // surrounding column gave it no height, and the widget got
        // clipped behind the next sibling — visible as a missing
        // dark-mode toggle in the docs sidebar.
        let node = primitives::toggle::create(self, initial_value, on_change);
        a11y::apply(&node, a11y, Some(runtime_shared::accessibility::Role::Switch));
        node
    }

    pub(crate) fn update_toggle_value_impl(&mut self, node: &GlobalRef, value: bool) {
        primitives::toggle::update_value(node, value)
    }

    pub(crate) fn set_keyboard_sink_impl(
        &mut self,
        sink: Option<runtime_shared::primitives::key::KeyboardSink>,
    ) {
        keyboard::set_keyboard_sink(self, sink);
    }

    pub(crate) fn set_pointer_sink_impl(
        &mut self,
        sink: Option<runtime_shared::pointer_input::PointerSink>,
    ) {
        pointer::set_pointer_sink(self, sink);
    }

    pub(crate) fn set_pointer_lock_impl(&mut self, locked: bool) {
        pointer::set_pointer_lock(self, locked);
    }

    pub(crate) fn set_cursor_hidden_impl(&mut self, hidden: bool) {
        pointer::set_cursor_hidden(self, hidden);
    }

    pub(crate) fn set_app_background_impl(&mut self, color: &runtime_shared::Tokenized<runtime_shared::Color>) {
        // Paint the activity window's DECOR view — NOT a content view — so the
        // app background fills the ENTIRE screen, behind any safe-area-inset
        // content and behind hidden system bars / the display cutout. Without
        // this, a full-screen (immersive) screen shows the decor view's default
        // black in the now-uncovered status/nav-bar strips and the cutout. The
        // framework calls this on theme install + swap (see
        // `style::set_app_background`), so the window tracks the theme bg.
        let Some(packed) = backend_android_core::helpers::parse_color(&color.value().0) else {
            return;
        };
        with_env(|env| {
            let decor = env
                .call_method(
                    &self.context.as_obj(),
                    "getWindow",
                    "()Landroid/view/Window;",
                    &[],
                )
                .ok()
                .and_then(|v| v.l().ok())
                .filter(|w| !w.is_null())
                .and_then(|w| {
                    env.call_method(&w, "getDecorView", "()Landroid/view/View;", &[])
                        .ok()
                        .and_then(|v| v.l().ok())
                });
            if let Some(decor) = decor {
                let _ = jcall!(env, &decor, "android/view/View", "setBackgroundColor", "(I)V", [JValue::Int(packed)]);
            }
        });
    }

    pub(crate) fn apply_safe_area_padding_impl(
        &mut self,
        node: &GlobalRef,
        sides: runtime_shared::SafeAreaSides,
    ) {
        let insets = self.platform_safe_area_insets();
        log::info!(
            "[safe-area] apply_safe_area_padding sides={:?} insets=(t={},r={},b={},l={})",
            sides, insets.top, insets.right, insets.bottom, insets.left
        );
        let top = if sides.contains(runtime_shared::SafeAreaSides::TOP) {
            insets.top
        } else {
            0.0
        };
        let right = if sides.contains(runtime_shared::SafeAreaSides::RIGHT) {
            insets.right
        } else {
            0.0
        };
        let bottom = if sides.contains(runtime_shared::SafeAreaSides::BOTTOM) {
            insets.bottom
        } else {
            0.0
        };
        let left = if sides.contains(runtime_shared::SafeAreaSides::LEFT) {
            insets.left
        } else {
            0.0
        };
        let layout_node = self.layout_for_view(node);
        self.layout
            .set_safe_area_extra(layout_node, top, right, bottom, left);
        crate::imp::scheduler::schedule_layout_pass_retry(0);
    }

    pub(crate) fn apply_scroll_view_safe_area_inset_impl(
        &mut self,
        node: &GlobalRef,
        sides: runtime_shared::SafeAreaSides,
    ) {
        // For a ScrollView we apply the safe-area inset via Android's
        // native `setPadding(...)` + `setClipToPadding(false)` —
        // matches the documented behavior of `caps::SafeAreaOps::apply_scroll_view_safe_area_inset`
        // ("scroll surface bleeds edge-to-edge while content origin
        // is inset"). Going through `setPadding` rather than Taffy
        // padding here is intentional: the inner FrameLayout that
        // holds the children is `MATCH_PARENT`-sized to the parent's
        // *content area*, so when the ScrollView's content area
        // shrinks the inner shrinks with it and the last child (the
        // sidebar's theme toggle in the docs example) gets pushed up
        // out from under the gesture pill. The Taffy `set_safe_area_extra`
        // path used by `apply_safe_area_padding` reaches the outer's
        // padding fields but doesn't fall through to the inner's
        // `MATCH_PARENT` measurement, so the inner stays full-height
        // and the toggle still ends up clipped.
        let insets = self.platform_safe_area_insets();
        let top = if sides.contains(runtime_shared::SafeAreaSides::TOP) { insets.top } else { 0.0 };
        let right = if sides.contains(runtime_shared::SafeAreaSides::RIGHT) { insets.right } else { 0.0 };
        let bottom = if sides.contains(runtime_shared::SafeAreaSides::BOTTOM) { insets.bottom } else { 0.0 };
        let left = if sides.contains(runtime_shared::SafeAreaSides::LEFT) { insets.left } else { 0.0 };
        with_env(|env| {
            let view_obj = node.as_obj();
            let density = density_of(env, &view_obj).unwrap_or(1.0);
            let _ = jcall!(env, &view_obj, "android/view/View", "setPadding", "(IIII)V", [jni::objects::JValue::Int((left * density).round() as i32),
                    jni::objects::JValue::Int((top * density).round() as i32),
                    jni::objects::JValue::Int((right * density).round() as i32),
                    jni::objects::JValue::Int((bottom * density).round() as i32),]);
            // Children that scroll past the padded edge should still
            // render — matches iOS `UIScrollView`'s behavior with
            // `contentInsetAdjustmentBehavior = .always`. Without
            // this the scroll thumb and overscroll hint clip at the
            // padding boundary.
            let _ = env.call_method(
                &view_obj,
                "setClipToPadding",
                "(Z)V",
                &[jni::objects::JValue::Bool(0)],
            );
        });
        crate::imp::scheduler::schedule_layout_pass_retry(0);
    }

    pub(crate) fn create_scroll_view_impl(
        &mut self,
        axis: runtime_shared::ScrollAxis,
        on_scroll: Option<Rc<dyn Fn(f32, f32)>>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> GlobalRef {
        let node = primitives::scroll_view::create(self, axis);

        // Wire `on_scroll` via the shared Kotlin listener. The
        // `setOnScrollChangeListener` slot is also used by
        // `Position::Sticky` children; both subsystems install via
        // [`sticky::ensure_scroll_listener`] which is idempotent.
        // Scroll positions reported here are converted from device
        // pixels (Android's native unit on `View.getScrollX/Y()`) to
        // dp via the scroll view's display density, so author code
        // sees the same coordinate space across every backend. The
        // listener reports both offsets for every axis; a two-axis
        // scroller is the shape where both move.
        if let Some(cb) = on_scroll {
            let scroll_key = Self::node_key(&node);
            // Density read up front \u{2014} reading per-event would
            // hit JNI on every scroll tick.
            let density = with_env(|env| density_of(env, &node.as_obj()).unwrap_or(1.0));
            let density = if density <= 0.0 { 1.0 } else { density };
            let wrapped: Rc<dyn Fn(f32, f32)> = Rc::new(move |x_px, y_px| {
                cb(x_px / density, y_px / density);
            });
            self.scroll_observers.insert(scroll_key, wrapped);
            let node_clone = node.clone();
            with_env(|env| {
                sticky::ensure_scroll_listener(
                    env,
                    &mut self.scroll_listeners,
                    &node_clone,
                    scroll_key,
                );
            });
        }

        // ScrollView has no first-class role — Android handles scroll
        // chrome itself. apply() still writes author-set label / hint
        // / identifier when present.
        a11y::apply(&node, a11y, None);
        node
    }

    /// A scroll view's offset in dp (`getScrollX/Y` are device px, so
    /// divided by the view's density, as `on_scroll` reports them). Any
    /// other node reads `(0, 0)`, per the trait contract: `View.getScrollY`
    /// would answer for a plain view too.
    pub(crate) fn node_scroll_impl(&self, node: &GlobalRef) -> (f32, f32) {
        with_env(|env| {
            let view = node.as_obj();
            let classes = primitives::scroll_view::scroll_container_classes(env);
            if !primitives::scroll_view::is_scroll_container(env, view, &classes) {
                return (0.0, 0.0);
            }
            let d = density_of(env, view).filter(|d| *d > 0.0).unwrap_or(1.0);
            let x = env.call_method(view, "getScrollX", "()I", &[]).and_then(|v| v.i()).unwrap_or(0);
            let y = env.call_method(view, "getScrollY", "()I", &[]).and_then(|v| v.i()).unwrap_or(0);
            (x as f32 / d, y as f32 / d)
        })
    }

    /// Set a scroll view's offset in dp; a no-op on any other node, where
    /// `View.scrollTo` would shift a plain view's content instead.
    pub(crate) fn set_node_scroll_impl(&mut self, node: &GlobalRef, x: f32, y: f32) {
        let is_scroller = with_env(|env| {
            let classes = primitives::scroll_view::scroll_container_classes(env);
            primitives::scroll_view::is_scroll_container(env, node.as_obj(), &classes)
        });
        if is_scroller {
            use runtime_shared::primitives::scroll_view::ScrollViewOps;
            ANDROID_SCROLL_VIEW_OPS.scroll_to(node, x, y);
        }
    }

    pub(crate) fn create_slider_impl(
        &mut self,
        initial_value: f32,
        min: f32,
        max: f32,
        step: Option<f32>,
        on_change: Rc<dyn Fn(f32)>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> GlobalRef {
        let range = Rc::new(std::cell::Cell::new(crate::slider_policy::SliderRange::new(min, max, step)));
        let node = primitives::slider::create(self, initial_value, range.clone(), on_change);
        self.live.sliders.insert(Self::node_key(&node), range);
        // Same 0×0-leaf hazard as Button: a bare `SeekBar` needs its intrinsic
        // `measure()` hooked into Taffy or it collapses to zero height.
        primitives::measure::install_intrinsic_measure(self, &node);
        a11y::apply(&node, a11y, Some(runtime_shared::accessibility::Role::Slider));
        node
    }

    pub(crate) fn update_slider_value_impl(&mut self, node: &GlobalRef, value: f32) {
        if let Some(range) = self.live.sliders.get(&Self::node_key(node)) {
            primitives::slider::update_value(node, range.get().progress(value));
        }
    }

    pub(crate) fn create_virtualizer_impl(
        &mut self,
        callbacks: runtime_shared::VirtualizerCallbacks<GlobalRef>,
        overscan: f32,
        layout: runtime_shared::VirtualLayout,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> GlobalRef {
        let horizontal = layout.axis.is_horizontal();
        let node = primitives::virtualizer::create(self, callbacks, overscan, layout);
        // `layout_for_view` is lazy here, so until now this
        // `RecyclerView` only got a Taffy node when something else asked
        // for one — and then a bare one: no children, no measure_fn,
        // 0dp tall in a flex column, invisible unless the author sized
        // it by hand. Same seeding `scroll_view` gives its outer node
        // (`overflow: scroll` + `flex_basis: 0` / `flex_grow: 1`). An
        // author's own height still wins. Pinned by the viewport tests
        // in runtime-layout.
        let taffy = self.layout_for_view(&node);
        self.layout.set_overflow_scroll(taffy, horizontal);
        a11y::apply(&node, a11y, Some(runtime_shared::accessibility::Role::List));
        node
    }

    pub(crate) fn observe_scroll_end_impl(
        &mut self,
        node: &GlobalRef,
        horizontal: bool,
        threshold: f32,
        on_end: Rc<dyn Fn()>,
    ) {
        primitives::scroll_view::observe_end(self, node, horizontal, threshold, on_end)
    }

    pub(crate) fn release_virtualizer_impl(&mut self, node: &GlobalRef) {
        self.list_end_watchers.remove(&Self::node_key(node));
        primitives::virtualizer::release(node)
    }

    /// End anchoring and the edge observers; see `list_anchor_policy`.
    pub(crate) fn configure_virtualizer_anchor_impl(
        &mut self,
        node: &GlobalRef,
        anchor: runtime_shared::VirtualizerAnchor,
    ) {
        primitives::virtualizer::configure_anchor(node, anchor);
    }

    /// The list's content inset; see the virtualizer's `set_content_inset`.
    pub(crate) fn set_virtualizer_content_inset_impl(
        &mut self,
        node: &GlobalRef,
        inset: runtime_shared::primitives::virtualizer::ContentInset,
    ) {
        primitives::virtualizer::set_content_inset(node, inset);
    }

    pub(crate) fn virtualizer_data_changed_impl(&mut self, node: &GlobalRef) {
        primitives::virtualizer::data_changed(node)
    }

    pub(crate) fn create_activity_indicator_impl(
        &mut self,
        size: runtime_shared::primitives::activity_indicator::ActivityIndicatorSize,
        color: Option<&runtime_shared::Color>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> GlobalRef {
        let node = primitives::activity_indicator::create(self, size, color);
        self.glyph_tints.register(Self::node_key(&node), color);
        a11y::apply(&node, a11y, Some(runtime_shared::accessibility::Role::Spinner));
        node
    }

    pub(crate) fn update_activity_indicator_size_impl(
        &mut self,
        node: &GlobalRef,
        size: runtime_shared::primitives::activity_indicator::ActivityIndicatorSize,
    ) {
        primitives::activity_indicator::update_size(self, node, size);
    }

    pub(crate) fn create_graphics_impl(
        &mut self,
        on_ready: runtime_shared::primitives::graphics::OnReady,
        on_resize: runtime_shared::primitives::graphics::OnResize,
        on_lost: runtime_shared::primitives::graphics::OnLost,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> GlobalRef {
        let node = primitives::graphics::create(self, on_ready, on_resize, on_lost);
        // Graphics surfaces are GPU-rendered content with no inherent
        // a11y role; authors opt in via props.role / props.label.
        a11y::apply(&node, a11y, None);
        node
    }

    pub(crate) fn release_graphics_impl(&mut self, node: &GlobalRef) {
        primitives::graphics::release(self, node)
    }

    pub(crate) fn make_graphics_handle_impl(
        &self,
        node: &GlobalRef,
    ) -> runtime_shared::primitives::graphics::GraphicsHandle {
        primitives::graphics::make_handle(node)
    }

    pub(crate) fn create_portal_impl(
        &mut self,
        target: runtime_shared::primitives::portal::PortalTarget,
        on_dismiss: Option<Rc<dyn Fn()>>,
        trap_focus: bool,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> GlobalRef {
        let node = primitives::overlay::create(self, target, on_dismiss, trap_focus);
        // Portal container is transparent — author sets role
        // explicitly (Dialog / AlertDialog / Drawer / Popover) via
        // props.role; we don't infer one here.
        a11y::apply(&node, a11y, None);
        node
    }

    /// `PortalOps::portal_focus_release`: blur whatever holds focus inside
    /// the portal's container when the action runs.
    pub(crate) fn portal_focus_release_impl(&self, node: &GlobalRef) -> Box<dyn FnOnce()> {
        let container = node.clone();
        Box::new(move || primitives::text_input::blur_focus_within(&container))
    }

    /// Every portal's full-window container.
    pub(crate) fn portal_overlays(&self) -> Vec<GlobalRef> {
        self.portal_instances.values().map(|p| p.overlay().clone()).collect()
    }

    pub(crate) fn set_portal_on_back_impl(&mut self, node: &GlobalRef, on_back: Rc<dyn Fn()>) {
        primitives::overlay::set_on_back(self, node, on_back)
    }

    pub(crate) fn set_portal_hidden_impl(&mut self, node: &GlobalRef, hidden: bool) {
        primitives::overlay::set_hidden(self, node, hidden)
    }

    pub(crate) fn release_portal_impl(&mut self, node: &GlobalRef) {
        primitives::overlay::release(self, node)
    }

    pub(crate) fn create_external_impl(
        &mut self,
        _type_id: std::any::TypeId,
        type_name: &'static str,
        _payload: &Rc<dyn std::any::Any>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> GlobalRef {
        // Runtime v2: there is no backend-side External registry any more.
        // Third-party primitives register a payload handler on the scene
        // `Registry` (`runtime_scene::Registry::register`), which dispatches
        // BEFORE reaching a backend cap — so this method is only ever the
        // last-resort placeholder an SDK's own degradation handler asks for
        // on a host it has no leg for. Placeholder body unchanged.
        let node = external_placeholder_view(self, type_name);
        // External primitives carry no inherent role — third-party
        // SDK authors set the right one via props.role.
        a11y::apply(&node, a11y, None);
        // Install a Taffy measure_fn that asks the underlying Android
        // View for its preferred size via `View.measure(spec, spec)`.
        // Without this, every External view collapses to 0x0 in the
        // flex layout.
        install_external_measure_fn(self, &node);
        node
    }

    pub(crate) fn release_external_impl(&mut self, node: &GlobalRef) {
        // Detached window root (screen_recorder private layer):
        // `WindowManager.removeView` its overlay window so it stops
        // compositing when the layer unmounts.
        // `release_private_layer_window` returns early for any node that
        // isn't a registered detached root, so this is a cheap no-op for
        // every other external. Future SDK leaves that keep instance
        // state (cached callback pointers, GL contexts) would also clean
        // up here, keyed by `node_key` like animations/navigators do.
        if self
            .detached_window_roots
            .contains_key(&Self::node_key_of(node))
        {
            self.release_private_layer_window(node);
        }
    }

    pub(crate) fn make_button_handle_impl(&self, node: &GlobalRef) -> ButtonHandle {
        primitives::button::make_handle(node)
    }

    /// Override the framework default so the typed handle carries the
    /// underlying `GlobalRef`. Author-level animation drivers downcast
    /// `view_handle.as_any()` to `GlobalRef` and reach the backend
    /// through `set_animated_f32` / `set_animated_color`; without this
    /// override the handle stores `Rc<()>` and the downcast fails.
    /// Pressable handle carrying the `GlobalRef`, so a `Ref<PressableHandle>`
    /// can anchor a popover (the trait default stores `Rc<()>` and reports a
    /// zero rect) and `click()` works.
    pub(crate) fn make_pressable_handle_impl(&self, node: &GlobalRef) -> runtime_shared::PressableHandle {
        runtime_shared::PressableHandle::new(Rc::new(node.clone()), &ANDROID_PRESSABLE_OPS)
    }

    pub(crate) fn make_view_handle_impl(&self, node: &GlobalRef) -> runtime_shared::ViewHandle {
        runtime_shared::ViewHandle::new(Rc::new(node.clone()), &ANDROID_VIEW_OPS)
    }

    /// See [`Self::make_view_handle`]. Same plumbing for `TextHandle`
    /// so the welcome example's per-frame `setTextColor` write can
    /// reach a `TextView` (rather than `setTintColor`-equivalent on a
    /// generic wrapper) and animate `color` end-to-end.
    pub(crate) fn make_text_handle_impl(&self, node: &GlobalRef) -> runtime_shared::TextHandle {
        runtime_shared::TextHandle::new(Rc::new(node.clone()), &ANDROID_TEXT_OPS)
    }

    /// Same plumbing for programmatic scrolls — the author
    /// `scroll_view().bind(r)` → `scroll_to` path and the robot
    /// `set_scroll` action. The robot action routes through this handle
    /// so no backend borrow is held across the native write (Android's
    /// `scrollTo` fires `onScrollChanged` synchronously, a reentrancy
    /// hazard). Without this override both paths would be silent no-ops
    /// (the trait-default `NoopScrollViewOps`).
    pub(crate) fn make_scroll_view_handle_impl(
        &self,
        node: &GlobalRef,
    ) -> runtime_shared::primitives::scroll_view::ScrollViewHandle {
        runtime_shared::primitives::scroll_view::ScrollViewHandle::new(
            Rc::new(node.clone()),
            &ANDROID_SCROLL_VIEW_OPS,
        )
    }

    pub(crate) fn create_virtual_grid_impl(
        &mut self,
        callbacks: runtime_shared::primitives::virtual_grid::GridCallbacks<GlobalRef>,
        overscan: impl Into<runtime_shared::primitives::virtual_grid::GridOverscan>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> GlobalRef {
        // Split-borrow: `create` needs `&self` for the context and
        // `&mut` the registry, so the registry is taken out and put
        // back rather than borrowed through `self` twice.
        let mut registry = std::mem::take(&mut self.virtual_grid_registry);
        let node = primitives::virtual_grid::create(self, &mut registry, callbacks, overscan);
        self.virtual_grid_registry = registry;
        // Two-axis viewport with no Taffy children and no measure_fn:
        // seed both axes or it is 0dp in a flex column. See
        // `create_virtualizer_impl`.
        let taffy = self.layout_for_view(&node);
        self.layout
            .set_overflow_scroll_axis(taffy, runtime_shared::ScrollAxis::Both);
        // Report the grid's content size so an author can FIT it
        // (`flex_grow: 0` + `flex_basis: auto`) instead of pinning a
        // parent to `rows × row_height`. Gutter 0: Android scrollbars
        // draw inside-overlay and reserve no space. The seeding above
        // still makes an unstyled grid fill.
        let key = node.as_obj().as_raw() as usize;
        if let Some(state) = self.virtual_grid_registry.get(&key) {
            let metrics = state.metrics.clone();
            self.layout
                .set_measure_fn(taffy, runtime_layout::grid_intrinsic_measure(metrics, 0.0));
        }
        a11y::apply(&node, a11y, Some(runtime_shared::accessibility::Role::List));
        node
    }

    pub(crate) fn set_virtual_grid_recycling_impl(
        &mut self,
        node: &GlobalRef,
        recycling: runtime_shared::primitives::virtual_grid::GridRecycling,
    ) {
        primitives::virtual_grid::set_recycling(self, node, recycling)
    }

    pub(crate) fn set_virtual_grid_frozen_impl(
        &mut self,
        node: &GlobalRef,
        frozen: runtime_shared::primitives::virtual_grid::FrozenPanes,
    ) {
        primitives::virtual_grid::set_frozen(self, node, frozen)
    }

    pub(crate) fn virtual_grid_data_changed_impl(&mut self, node: &GlobalRef) {
        primitives::virtual_grid::data_changed(self, node)
    }

    pub(crate) fn release_virtual_grid_impl(&mut self, node: &GlobalRef) {
        primitives::virtual_grid::release(self, node)
    }

    pub(crate) fn make_virtual_grid_handle_impl(
        &self,
        node: &GlobalRef,
    ) -> runtime_shared::primitives::virtual_grid::VirtualGridHandle {
        runtime_shared::primitives::virtual_grid::VirtualGridHandle::new(
            Rc::new(node.clone()),
            &ANDROID_VIRTUAL_GRID_OPS,
        )
    }

    pub(crate) fn make_virtualizer_handle_impl(
        &self,
        node: &GlobalRef,
    ) -> runtime_shared::primitives::virtualizer::VirtualizerHandle {
        runtime_shared::primitives::virtualizer::VirtualizerHandle::new(
            Rc::new(node.clone()),
            &ANDROID_VIRTUALIZER_OPS,
        )
    }

    /// `Host::release_subtree`: the subtree under `node` is discarded for
    /// good. Queues it for [`Self::drain_released_subtrees`], which frees
    /// every view's `view_to_layout` entry (the `GlobalRef` that keeps the
    /// Java view alive) and Taffy node. Without this, every rebuild of a
    /// reactive branch left its whole old subtree registered: uncollectable,
    /// and laid out again on every pass.
    pub(crate) fn release_subtree_impl(&mut self, node: &GlobalRef) {
        let Some((_, layout_node)) = self.view_to_layout.get(&Self::node_key(node)) else {
            return;
        };
        self.released_subtrees.push(*layout_node);
        crate::imp::scheduler::schedule_layout_pass_retry(0);
    }

    /// Free everything under the queued [`Self::released_subtrees`] roots.
    ///
    /// Runs at the start of a layout pass, after the scene has finished
    /// detaching (a discarded subtree's own links are untouched until here,
    /// so the walk still finds every descendant). The plan is
    /// `subtree_release_policy::release_plan`; a portal or detached window
    /// root is left to its own ordered release.
    pub(crate) fn drain_released_subtrees(&mut self) {
        if self.released_subtrees.is_empty() {
            return;
        }
        let roots = std::mem::take(&mut self.released_subtrees);
        let key_of: HashMap<runtime_layout::LayoutNode, usize> =
            self.view_to_layout.iter().map(|(k, (_, n))| (*n, *k)).collect();
        let plan = crate::subtree_release_policy::release_plan(&self.layout, &roots, &key_of, |k| {
            self.portal_instances.contains_key(&k) || self.detached_window_roots.contains_key(&k)
        });
        for key in plan {
            if let Some((view, layout_node)) = self.view_to_layout.remove(&key) {
                self.layout.remove_node(layout_node);
                hit_slop::forget(&view);
                pointer_events::forget(&view);
            }
            self.forget_view_key(key);
        }
    }

    /// Drop the side-table entries keyed by a released view that hold a
    /// Java reference or outlive styling. The style-side tables
    /// (`anim_state`, sticky, scroll observers) are cleared by
    /// `on_node_unstyled_impl` when the node's style scope ends; these are
    /// the ones an unstyled view would otherwise keep: the scroll view's
    /// inner `GlobalRef`, an image's `ImageState` (which holds the view), a
    /// keyboard avoider's Kotlin listener. Clearing them also keeps a later
    /// view whose global reference lands at the same address from
    /// inheriting a dead view's entry.
    fn forget_view_key(&mut self, key: usize) {
        crate::callback_registry::release_view(key);
        self.live.forget(key);
        self.scroll_view_inner.remove(&key);
        self.image_states.remove(&key);
        self.external_scrollers.remove(&key);
        self.external_content_fonts.remove(&key);
        self.text_input_modes.remove(&key);
        self.natural_hint_colors.remove(&key);
        self.pending_sticky.remove(&key);
        soft_keyboard::unregister(self, key);
    }

    pub(crate) fn clear_children_impl(&mut self, node: &GlobalRef) {
        // Drop any sticky bookkeeping for the entire subtree we're
        // about to remove BEFORE the native `removeAllViews` call.
        // Walk recursively so a sticky child nested inside an
        // intermediate View also deregisters (otherwise its
        // registry entry survives the unmount and the scroll
        // listener keeps trying to apply translations to a
        // detached view). If any descendant IS a scroll view,
        // deregister it as a scroll-host so its descendants'
        // sticky bookkeeping is cleaned up too. Mirrors iOS's
        // `walk_and_deregister`.
        with_env(|env| {
            let scroll_classes = primitives::scroll_view::scroll_container_classes(env);
            walk_and_deregister_sticky(
                env,
                &node.as_obj(),
                &mut self.sticky_registry,
                &mut self.scroll_listeners,
                &mut self.scroll_observers,
                &mut self.pending_sticky,
                &scroll_classes,
            );
        });
        primitives::view::clear_children(self, node)
    }

    pub(crate) fn register_asset_impl(
        &mut self,
        id: runtime_shared::AssetId,
        kind: runtime_shared::AssetTag,
        source: &runtime_shared::AssetSource,
    ) {
        // Images decode once here (bitmap or parsed SVG) so every
        // `asset://{id}` view shares the result — same as iOS/macOS.
        if kind == runtime_shared::AssetTag::Image {
            primitives::image::register_asset(&mut self.image_cache, id, kind, source);
            return;
        }
        if kind != runtime_shared::AssetTag::Font {
            return;
        }
        let context = self.context.clone();
        let registry = &mut self.font_registry;
        with_env(|env| {
            registry.register_asset(env, &context, id, kind, source);
        });
    }

    pub(crate) fn unregister_asset_impl(
        &mut self,
        id: runtime_shared::AssetId,
        kind: runtime_shared::AssetTag,
    ) {
        if kind == runtime_shared::AssetTag::Image {
            self.image_cache.remove(&id);
        }
        self.font_registry.unregister_asset(id, kind);
    }

    pub(crate) fn register_typeface_impl(
        &mut self,
        id: runtime_shared::assets::TypefaceId,
        family_name: &str,
        faces: &[runtime_shared::assets::TypefaceFace],
        fallback: runtime_shared::assets::SystemFallback,
    ) {
        self.font_registry
            .register_typeface(id, family_name, faces, fallback);
        // A `font_metrics` signal for this family answered with the
        // fallback face until now. The backend is borrowed here, so the
        // re-ask lands on the next microtask.
        runtime_shared::backend::fonts_changed();
    }

    /// A label's unconstrained one-line size in dp
    /// (`primitives::text::unconstrained_size_dp`).
    pub(crate) fn label_unconstrained_size_dp(node: &GlobalRef) -> (f32, f32) {
        primitives::text::unconstrained_size_dp(node)
    }

    /// `TextOps::font_metrics`; see `primitives::text::font_metrics`.
    pub(crate) fn font_metrics_impl(
        &self,
        spec: &runtime_shared::FontSpec,
    ) -> Option<runtime_shared::FontMetrics> {
        primitives::text::font_metrics(self, spec)
    }

    pub(crate) fn unregister_typeface_impl(&mut self, id: runtime_shared::assets::TypefaceId) {
        self.font_registry.unregister_typeface(id);
        runtime_shared::backend::fonts_changed();
    }

    pub(crate) fn apply_style_impl(&mut self, node: &GlobalRef, style: &Rc<StyleRules>) {
        let key = Self::node_key(node);
        // Hit slop and `pointer_events` go to Kotlin as plain numbers here,
        // where reading a token is allowed; the touch path only reads them.
        hit_slop::sync_style(node, style);
        pointer_events::sync_style(node, style);
        // External content-measured scroller (SDK leaf like `codeblock`):
        // its `padding_*` goes to the view's own `setPadding` (widget sets
        // `clipToPadding = false`) instead of Taffy padding, so the padding
        // scrolls with the content and mid-scroll text reaches the node's
        // edge. Mirrors the iOS/macOS external-scroller divert.
        let is_external_scroller = self.external_scrollers.contains(&key);
        // `display: none`: layout zeroes the subtree (Taffy
        // `Display::None`); `INVISIBLE` takes it out of drawing, touch
        // dispatch (a ViewGroup only dispatches to `VISIBLE` children) and
        // TalkBack too, which a zero-size view is not. `INVISIBLE`, the
        // flag `overlay::set_hidden` uses, not `GONE`: Taffy owns the
        // frame, so what `GONE` adds (skipping Android's own layout) buys
        // nothing here.
        if let Some(hidden) = self.display_none.update(key, style) {
            const VISIBLE: i32 = 0; // View.VISIBLE
            const INVISIBLE: i32 = 4; // View.INVISIBLE
            with_env(|env| {
                let _ = env.call_method(
                    node,
                    "setVisibility",
                    "(I)V",
                    &[JValue::Int(if hidden { INVISIBLE } else { VISIBLE })],
                );
                let _ = env.exception_clear();
            });
        }
        // An icon's or spinner's tint from its own style's `color`, unless
        // its `color` prop owns it (`runtime_shared::glyph_tint`).
        if self.glyph_tints.contains(&key) {
            match &style.color {
                Some(c) => self.live.spinner_sheet_colors.insert(key, c.resolve()),
                None => self.live.spinner_sheet_colors.remove(&key),
            };
        }
        if let Some(change) = self.glyph_tints.update(&key, style) {
            let tint = match change {
                runtime_shared::TintChange::Paint(c) => Some(c),
                runtime_shared::TintChange::Default => None,
            };
            if primitives::activity_indicator::is_spinner(node) {
                primitives::activity_indicator::paint_tint(node, tint.as_ref());
            } else {
                primitives::icon::paint_tint(node, tint.as_ref());
            }
        }
        // Lazy-create per-node state on first apply.
        let image_state = self.image_states.get(&key).cloned();
        let state = self.anim_state.entry(key).or_default();
        let font_registry = &self.font_registry;
        // Whether this restyle moved anything a layout pass places: the
        // view's LayoutParams size hint here, its Taffy style below. A
        // paint-only restyle (a press tint, a theme colour) moves neither and
        // runs no pass.
        let mut layout_changed = with_env(|env| {
            let size_hint_written =
                style::apply_rules(env, node, state, style, font_registry, is_external_scroller);
            // Image content-fit and position. `object_fit` maps to the
            // ImageView's `ScaleType`; `None` ⇒ the framework default
            // `Contain`. An off-centre `object_position` places the bitmap
            // with a `ScaleType.MATRIX` matrix (`image_policy::placement`). A no-op
            // on non-image views (the helper guards). Kept out of `apply_rules`
            // because that runs on every View and this is image-only.
            primitives::image::apply_fit_and_position(
                env,
                image_state.as_deref(),
                &node.as_obj(),
                style.object_fit.unwrap_or(runtime_shared::ObjectFit::Contain),
                style.object_position.unwrap_or_default(),
            );
            size_hint_written
        });
        // Mirror the style into Taffy so flex direction, gaps,
        // `position: absolute`, percent widths, inset top/right/
        // bottom/left etc. all participate in the layout pass.
        // Native sizing on the view's `LayoutParams` (set inside
        // `apply_rules`) is preserved — the layout pass below
        // overwrites width/height/margins with the Taffy-computed
        // frame, which itself reads the style's width/height/
        // padding/etc., so the final frame matches author intent.
        let layout_node = self.layout_for_view(node);
        // An external scroller's content font: the author's facets over the
        // SDK's base, set on the content only when they change (a new face
        // re-measures the content).
        if let Some((base, last)) = self.external_content_fonts.get(&key) {
            let font = style.typography_over(base);
            if last.as_ref() != Some(&font) {
                with_env(|env| style::set_content_font(env, node, &font, &self.font_registry));
                if let Some(entry) = self.external_content_fonts.get_mut(&key) {
                    entry.1 = Some(font);
                }
                self.layout.mark_dirty(layout_node);
                crate::imp::scheduler::schedule_layout_pass_retry(0);
            }
        }
        // Strip padding from Text leaves: padding on a Text node has
        // no children to shift and the renderer (TextView) doesn't
        // honor it natively in a way that's portable. Authors wrap a
        // Text in a styled View when they want spacing around it.
        // Mirror logic in iOS backend for IosNode::Label.
        let is_text_view =
            with_env(|env| is_text_view(env, &node.as_obj()) || is_label(env, &node.as_obj()));
        // External scrollers strip for the same double-count reason: their
        // padding is realized as the view's own `setPadding` (see
        // `apply_rules`), and the generic `View.measure` measure_fn already
        // includes the view's padding in its measured size.
        // Border widths go with the padding: `apply_rules` insets by both.
        // A scroll view's go to the inner that holds its content (below).
        // `set_author_style` says whether the node's geometry or a measured
        // leaf's text-measure inputs changed (`LayoutTree::set_style`).
        layout_changed |= if is_text_view || is_external_scroller || self.scroll_view_inner.contains_key(&key) {
            self.layout.set_author_style(layout_node, &style.without_content_insets())
        } else if let Some(rules) = primitives::overlay::overlay_layout_style(self, node, style) {
            self.live.portal_styles.insert(key, style.clone());
            self.layout.set_author_style(layout_node, &rules)
        } else {
            self.layout.set_author_style(layout_node, style)
        };
        // A scroll view's content-arranging rules belong to the inner that
        // holds its children — see `scroll_axis_policy::inner_forwarded_rules`.
        if let Some(inner) = self.scroll_view_inner.get(&key).cloned() {
            let inner_layout = self.layout_for_view(&inner);
            layout_changed |= self
                .layout
                .set_author_style(inner_layout, &crate::scroll_axis_policy::inner_forwarded_rules(style));
        }

        // `overscroll_behavior` → `View.setOverScrollMode` and `scrollbar`
        // → `setHorizontal/VerticalScrollBarEnabled` (both axes: the
        // property names the surface, not a direction). Scroll-surface
        // properties, written on every pass so a reactive flip back to
        // `Auto` restores the default (`OVER_SCROLL_ALWAYS`, bars shown); a
        // view that does not scroll ignores them. `Contain` and `None` keep a
        // drag past this scroller's edge from the scroller around it
        // (`RustNestedScroll.kt`); `None` also removes the edge glow /
        // stretch. One JNI call for all of it
        // (`RustViewStyle.scrollSurface`).
        {
            // View.OVER_SCROLL_NEVER = 2, OVER_SCROLL_ALWAYS = 0.
            let mode: i32 = match style.overscroll_behavior {
                Some(runtime_shared::OverscrollBehavior::None) => 2,
                _ => 0,
            };
            let contains = matches!(
                style.overscroll_behavior,
                Some(runtime_shared::OverscrollBehavior::Contain | runtime_shared::OverscrollBehavior::None)
            );
            let shows = !matches!(
                style.scrollbar,
                Some(runtime_shared::ScrollbarVisibility::Hidden)
            );
            with_env(|env| {
                SCROLL_SURFACE.with(|slot| {
                    let Some(method) = StaticMethod::cached(
                        env,
                        slot,
                        "io/idealyst/runtime/RustViewStyle",
                        "scrollSurface",
                        "(Landroid/view/View;IZZ)V",
                    ) else {
                        return;
                    };
                    // SAFETY: the arguments match `(Landroid/view/View;IZZ)V`.
                    unsafe {
                        method.call_void(
                            env,
                            &[
                                JValue::Object(node.as_obj()).as_jni(),
                                JValue::Int(mode).as_jni(),
                                JValue::Bool(shows as u8).as_jni(),
                                JValue::Bool(contains as u8).as_jni(),
                            ],
                        )
                    }
                })
            });
        }

        // Position::Sticky → register against the enclosing
        // ScrollView so the per-scroll-event sticky listener pins
        // this view when scrolled past the threshold. Any other
        // Position value (or `None`) must first deregister so a
        // previous Sticky → Relative transition cleans up its
        // registry entry + clears the carried translationY. See
        // `sticky.rs`.
        //
        // Realize fires `apply_style` (via `attach_style`)
        // BEFORE the parent's `insert(parent, child)` call. At that
        // moment the child is still a floating View with no parent
        // chain, so `sticky::register`'s `getParent` walk can't
        // find the scroll ancestor yet. We try anyway (succeeds
        // for re-applies on already-mounted views — stylesheet
        // variant flips, theme changes) and fall back to recording
        // in `pending_sticky` for the first-mount case. `insert`
        // consults `pending_sticky` after attaching the subtree
        // and promotes any entries it can now resolve.
        match style.position {
            Some(runtime_shared::Position::Sticky) => {
                // Per-axis thresholds (`top` → vertical off
                // `getScrollY()`, `left` → horizontal off
                // `getScrollX()`), resolved by the shared helper so
                // every backend reads the same sides the same way.
                let insets = runtime_shared::sticky::StickyInsets::from_style(style);
                let registered = with_env(|env| {
                    sticky::register(
                        env,
                        &mut self.sticky_registry,
                        &mut self.scroll_listeners,
                        node,
                        insets,
                        &self.scroll_observers,
                    )
                });
                if !registered {
                    // No enclosing scroll view *yet*. Could be a
                    // first-mount (insert hasn't run) or genuinely
                    // not in a scroll view. Record either way;
                    // `insert` retries and `clear_children` /
                    // `on_node_unstyled` clear the entry.
                    self.pending_sticky.insert(key, insets);
                }
            }
            _ => {
                with_env(|env| {
                    sticky::deregister(
                        env,
                        &mut self.sticky_registry,
                        &mut self.scroll_listeners,
                        node,
                        &self.scroll_observers,
                    );
                });
                self.pending_sticky.remove(&key);
            }
        }

        // A reactive style change can alter layout-affecting properties
        // (width / height / position / inset / flex). We mirrored them into
        // Taffy via `set_style` above, but that only updates the cached style —
        // the frame isn't recomputed until a layout pass runs. For an
        // already-attached view the initial build's `finish()` pass is long
        // gone, so without kicking a pass the new geometry never reaches the
        // native `LayoutParams`: e.g. a reactive box that grows from 0×0 to its
        // real size when a signal flips stays invisible. Kick a coalesced pass,
        // when the restyle changed layout (`layout_policy::restyle_needs_layout_pass`).
        //
        // Gate on window-attachment exactly like `insert`
        // (`layout_policy::insert_needs_layout_pass`): a mid-build `apply_style`
        // on a floating view defers to the upcoming `finish()` pass; scheduling
        // then would compute against a partial tree. The coalescing flag
        // (LAYOUT_PASS_QUEUED) collapses the per-node `apply_style` storm of a
        // theme switch into a single pass.
        let attached = || {
            with_env(|env| {
                jcall!(env, node.as_obj(), "android/view/View", "isAttachedToWindow", "()Z", [])
                    .and_then(|v| v.z())
                    .unwrap_or(false)
            })
        };
        if crate::layout_policy::restyle_needs_layout_pass(layout_changed, attached) {
            crate::imp::scheduler::schedule_layout_pass_retry(0);
        }
    }

    pub(crate) fn set_animated_f32_impl(
        &mut self,
        node: &GlobalRef,
        prop: runtime_shared::animation::AnimProp,
        value: f32,
    ) {
        // Android View has separate native properties for each
        // transform component (translationX/Y, scaleX/Y, rotation)
        // plus alpha — no composition needed. Each AnimProp maps
        // directly to one setter via JNI.
        use runtime_shared::animation::AnimProp as P;
        {
            use crate::layout_policy as policy;
            let state = self.anim_state.entry(Self::node_key(node)).or_default();
            let axes = match prop {
                P::Opacity => {
                    state.anim_alpha_owned = true;
                    0
                }
                P::TranslateX => policy::AXIS_TRANSLATE_X,
                P::TranslateY => policy::AXIS_TRANSLATE_Y,
                P::Scale => policy::AXIS_SCALE_X | policy::AXIS_SCALE_Y,
                P::ScaleX => policy::AXIS_SCALE_X,
                P::ScaleY => policy::AXIS_SCALE_Y,
                P::RotateZ => policy::AXIS_ROTATE,
                _ => 0,
            };
            if let Some((owned, _)) = state.last_static_transform.as_mut() {
                *owned &= !axes;
            }
        }
        let (method, sig) = match prop {
            P::Opacity => ("setAlpha", "(F)V"),
            P::TranslateX => ("setTranslationX", "(F)V"),
            P::TranslateY => ("setTranslationY", "(F)V"),
            P::Scale | P::ScaleX => ("setScaleX", "(F)V"),
            P::ScaleY => ("setScaleY", "(F)V"),
            P::RotateZ => ("setRotation", "(F)V"),
            // `setTranslationZ` orders the view among its siblings for
            // drawing and touch dispatch — same channel and mapping as
            // the static `z_index` (`style::set_translation_z`), so an
            // animated `2.0` and a static `2` order identically. Not
            // dp → px: Z is also the elevation-shadow depth, so it maps
            // through `z_index_policy`'s tiny fixed step instead.
            P::ZIndex => {
                let z_px = crate::z_index_policy::translation_z_px(value);
                let state = self.anim_state.entry(Self::node_key(node)).or_default();
                with_env(|env| style::set_translation_z(env, &node.as_obj(), state, z_px));
                return;
            }
            // `MaxHeight` would need the LayoutParams height path +
            // a ValueAnimator to drive layout-affecting properties
            // smoothly. For now, snap-stub (no-op) — matches the
            // iOS/gpu MaxHeight TODO. Authors hitting this on Android
            // get a non-animated open/close until the native-animator
            // plumbing lands.
            P::MaxHeight => return,
            // Wrong family; silently ignored.
            P::BackgroundColor | P::ForegroundColor | P::GradientStopColor(_) => {
                return
            }
        };
        with_env(|env| {
            // `setTranslationX/Y` on Android takes DEVICE PIXELS,
            // but framework animation values come in dp (same unit
            // as Taffy frames). Convert via the view's density so
            // a translate of "100 dp" actually moves the view 100
            // dp on-screen regardless of display density. Mirrors
            // the dp→px conversion `sync_transform_translate_percent`
            // already does for static percent translates.
            let out_value = if matches!(prop, P::TranslateX | P::TranslateY) {
                // Translates land in device px (so the visual offset
                // matches what `style.transform: translate(<dp>px)`
                // would have produced on web).
                dp_to_px(env, &node.as_obj(), value)
                    as f32
            } else {
                value
            };
            let _ = env.call_method(
                node.as_obj(),
                method,
                sig,
                &[jni::objects::JValue::Float(out_value)],
            );
            // `Scale` is uniform — also write Y.
            if matches!(prop, P::Scale) {
                let _ = env.call_method(
                    node.as_obj(),
                    "setScaleY",
                    "(F)V",
                    &[jni::objects::JValue::Float(value)],
                );
            }
        });
    }

    pub(crate) fn set_animated_color_impl(
        &mut self,
        node: &GlobalRef,
        prop: runtime_shared::animation::AnimProp,
        value: [f32; 4],
    ) {
        use runtime_shared::animation::AnimProp as P;
        // Pack sRGB[r,g,b,a] (0..1 floats) into Android ARGB
        // (0xAARRGGBB) — the int Android's setBackgroundColor takes.
        let r = (value[0].clamp(0.0, 1.0) * 255.0).round() as u32;
        let g = (value[1].clamp(0.0, 1.0) * 255.0).round() as u32;
        let b = (value[2].clamp(0.0, 1.0) * 255.0).round() as u32;
        let a = (value[3].clamp(0.0, 1.0) * 255.0).round() as u32;
        let argb = ((a & 0xff) << 24) | ((r & 0xff) << 16) | ((g & 0xff) << 8) | (b & 0xff);
        let argb_i32 = argb as i32;

        let state = self.anim_state.entry(Self::node_key(node)).or_default();
        match prop {
            P::BackgroundColor => state.anim_background_owned = true,
            P::ForegroundColor => state.anim_text_color_owned = true,
            _ => {}
        }

        match prop {
            P::BackgroundColor => {
                with_env(|env| {
                    let _ = jcall!(env, node.as_obj(), "android/view/View", "setBackgroundColor", "(I)V", [jni::objects::JValue::Int(argb_i32)]);
                });
            }
            P::ForegroundColor => {
                // Android's "foreground color" is widget-specific —
                // `TextView.setTextColor`, `ImageView.setImageTintList`,
                // etc. There is no universal View setter (`setForeground`
                // exists on API 23+ but takes a Drawable, not a color).
                // For now we attempt `setTextColor(int)` which TextView
                // and its subclasses (Button, EditText) accept; on
                // other Views the call throws which we silently swallow.
                with_env(|env| {
                    let is_label = is_label(env, &node.as_obj());
                    let _ = text_call!(env, node.as_obj(), is_label, "setTextColor", "(I)V", [jni::objects::JValue::Int(argb_i32)]);
                });
            }
            P::GradientStopColor(idx) => {
                // Per-frame stop update on the node's
                // `GradientDrawable`. Reads/writes only this node's
                // animation state — `apply_gradient_to_drawable`
                // stashed the resolved stop colors when the style
                // was first applied.
                let key = Self::node_key(node);
                let Some(state) = self.anim_state.get_mut(&key) else {
                    return;
                };
                with_env(|env| {
                    style::set_animated_gradient_stop(env, state, idx as usize, value);
                });
            }
            P::Opacity
            | P::TranslateX
            | P::TranslateY
            | P::Scale
            | P::ScaleX
            | P::ScaleY
            | P::RotateZ
            | P::ZIndex
            | P::MaxHeight => {}
        }
    }

    /// `caps::PresenceOps::apply_presence` for Android.
    ///
    /// Maps a [`PresenceState`] (opacity + 2D translate + uniform
    /// scale) onto the node's `View`. Missing fields resolve to the
    /// resting identity (opacity 1.0, translate 0, scale 1.0) — the
    /// presence handler only ever supplies the enter/exit/rest states,
    /// so writing every property each call keeps the view consistent
    /// (a partial state leaves the unwritten props at identity, never
    /// at a stale value).
    ///
    /// Translates arrive in dp (the same unit as Taffy frames);
    /// Android's `setTranslationX/Y` and the ViewPropertyAnimator's
    /// `translationX/Y` take DEVICE PIXELS, so we convert via the
    /// view's density. Opacity and scale
    /// are unitless.
    ///
    /// `transition`:
    /// - `Some((ms, easing))` → drive a `ViewPropertyAnimator`
    ///   (`view.animate()…start()`) so Android interpolates from the
    ///   current value over `ms` with the mapped `Interpolator`. The
    ///   easing mapping reuses [`animation::build_interpolator`] so
    ///   presence and `AnimatedValue` agree on every curve.
    /// - `None` → call the per-property setters directly (instant
    ///   snap), matching the pre-paint enter setup and web's snap path.
    pub(crate) fn apply_presence_impl(
        &mut self,
        node: &GlobalRef,
        state: runtime_shared::PresenceState,
        transition: Option<(u32, runtime_shared::Easing)>,
    ) {
        // A state stating an opacity holds `alpha` against a restyle; with none it
        // rests on the static value. A presence writes these transform fields, so
        // they stop being the style's.
        let alpha = {
            use crate::layout_policy as policy;
            let anim = self.anim_state.entry(Self::node_key(node)).or_default();
            anim.presence_alpha_owned = state.opacity.is_some();
            if let Some((owned, _)) = anim.last_static_transform.as_mut() {
                *owned &= !(policy::AXIS_TRANSLATE_X
                    | policy::AXIS_TRANSLATE_Y
                    | policy::AXIS_SCALE_X
                    | policy::AXIS_SCALE_Y);
            }
            state.opacity.or(anim.last_alpha).unwrap_or(policy::ALPHA_OPAQUE)
        };
        let tx_dp = state.translate_x.unwrap_or(0.0);
        let ty_dp = state.translate_y.unwrap_or(0.0);
        let scale = state.scale.unwrap_or(1.0);

        with_env(|env| {
            let obj = node.as_obj();
            // dp → device px for the two translate axes.
            let tx_px = dp_to_px(env, obj, tx_dp) as f32;
            let ty_px = dp_to_px(env, obj, ty_dp) as f32;

            match transition {
                None => {
                    let mut f = |m: &str, v: f32| {
                        let _ = env.call_method(obj, m, "(F)V", &[JValue::Float(v)]);
                    };
                    f("setAlpha", alpha);
                    f("setTranslationX", tx_px);
                    f("setTranslationY", ty_px);
                    f("setScaleX", scale);
                    f("setScaleY", scale);
                }
                Some((duration_ms, easing)) => {
                    // ViewPropertyAnimator: `view.animate()` returns it,
                    // each property setter returns `this` so we chain,
                    // then `setDuration`/`setInterpolator`/`start`.
                    let animator = match env
                        .call_method(obj, "animate", "()Landroid/view/ViewPropertyAnimator;", &[])
                    {
                        Ok(v) => match v.l() {
                            Ok(o) => o,
                            Err(_) => return,
                        },
                        Err(_) => return,
                    };
                    // Each of these returns the same ViewPropertyAnimator;
                    // ignore the returned handle and keep using `animator`.
                    let vpa_sig = "(F)Landroid/view/ViewPropertyAnimator;";
                    let _ = env.call_method(&animator, "alpha", vpa_sig, &[JValue::Float(alpha)]);
                    let _ = env.call_method(
                        &animator,
                        "translationX",
                        vpa_sig,
                        &[JValue::Float(tx_px)],
                    );
                    let _ = env.call_method(
                        &animator,
                        "translationY",
                        vpa_sig,
                        &[JValue::Float(ty_px)],
                    );
                    let _ =
                        env.call_method(&animator, "scaleX", vpa_sig, &[JValue::Float(scale)]);
                    let _ =
                        env.call_method(&animator, "scaleY", vpa_sig, &[JValue::Float(scale)]);
                    let _ = env.call_method(
                        &animator,
                        "setDuration",
                        "(J)Landroid/view/ViewPropertyAnimator;",
                        &[JValue::Long(duration_ms as i64)],
                    );
                    if let Some(interp) = animation::build_interpolator(env, easing) {
                        // NB: `ViewPropertyAnimator.setInterpolator` returns
                        // `ViewPropertyAnimator` (not void, unlike
                        // `ValueAnimator.setInterpolator`). Using `()V`
                        // here is a NoSuchMethodError → JNI abort.
                        let _ = env.call_method(
                            &animator,
                            "setInterpolator",
                            "(Landroid/animation/TimeInterpolator;)Landroid/view/ViewPropertyAnimator;",
                            &[JValue::Object(&interp)],
                        );
                    }
                    let _ = env.call_method(&animator, "start", "()V", &[]);
                }
            }
        });
    }

    #[cfg(feature = "robot")]
    pub(crate) fn style_transition_active_impl(&self, node: &GlobalRef) -> bool {
        let Some(state) = self.anim_state.get(&Self::node_key(node)) else { return false };
        with_env(|env| {
            let mut animators = [&state.anim_bg, &state.anim_text_color, &state.anim_alpha,
                &state.anim_stroke_w, &state.anim_border].into_iter()
                .chain(state.anim_padding.iter()).chain(state.anim_radii.iter()).flatten();
            animators.any(|a| env.call_method(a.as_obj(), "isStarted", "()Z", &[])
                .and_then(|v| v.z()).unwrap_or(false))
                || env.call_static_method("io/idealyst/runtime/Animators", "transformActive",
                    "(Landroid/view/View;)Z", &[JValue::Object(node.as_obj())])
                    .and_then(|v| v.z()).unwrap_or(false)
        })
    }

    pub(crate) fn frame_impl(&self, node: &GlobalRef) -> Option<runtime_shared::primitives::portal::ViewportRect> {
        // Parent-relative rect in dp — matches iOS's `frame_impl`. Framework portal / anchoring code consults this; the
        // ViewHandle-side analog used by author code lives on
        // `AndroidViewOps::frame` (same body, different trait).
        <AndroidViewOps as runtime_shared::ViewOps>::frame(
            &ANDROID_VIEW_OPS,
            node as &dyn std::any::Any,
        )
    }

    pub(crate) fn device_frame_impl(
        &self,
        node: &GlobalRef,
    ) -> Option<runtime_shared::primitives::portal::ViewportRect> {
        // Physical screen-pixel rect for OS-level input injection
        // (`adb shell input tap`). `view_screen_rect` reuses the same
        // `getLocationOnScreen` path overlay anchoring already trusts —
        // origin = display top-left (status bar included), units = real
        // device pixels, which is *exactly* adb's tap coordinate space.
        // No dp→px conversion on the host: the density is applied here,
        // on-device, where it's authoritative.
        let rect = view_rect::view_screen_rect(node);
        // `view_screen_rect` returns a zero rect for not-yet-laid-out
        // views; report that as "no frame" so the driver doesn't tap
        // (0,0) blindly.
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return None;
        }
        Some(rect)
    }

    pub(crate) fn on_node_unstyled_impl(&mut self, node: &GlobalRef) {
        // Drop any sticky bookkeeping for this node. Covers both
        // "I'm a sticky child being detached" (deregister from
        // whatever scroll view owns me) and "I'm a scroll view
        // being detached" (deregister my whole entry).
        let node_key = Self::node_key(node);
        // Drop any user-supplied `on_scroll` callback for this node
        // BEFORE asking the sticky deregister path to release the
        // shared listener \u{2014} otherwise the listener slot stays
        // pinned by the on_scroll registry.
        self.scroll_observers.remove(&node_key);
        self.list_end_watchers.remove(&node_key);
        primitives::image::forget(self, node);
        with_env(|env| {
            sticky::deregister(
                env,
                &mut self.sticky_registry,
                &mut self.scroll_listeners,
                node,
                &self.scroll_observers,
            );
            sticky::deregister_scroll_view(
                env,
                &mut self.sticky_registry,
                &mut self.scroll_listeners,
                node,
                &self.scroll_observers,
            );
        });
        self.pending_sticky.remove(&node_key);
        self.text_input_modes.remove(&node_key);
        self.natural_hint_colors.remove(&node_key);
        self.display_none.forget(&node_key);
        self.glyph_tints.forget(&node_key);
        hit_slop::forget(node);
        pointer_events::forget(node);
        // If this node is a ScrollView outer, drop our held inner
        // GlobalRef so the JVM can GC the inner LinearLayout once
        // the outer is released.
        primitives::scroll_view::forget_inner(self, node);
        // Free per-node animator state + the state callback when the
        // node detaches. Drops the held `GlobalRef`s, which lets the JVM
        // GC the animator/listener objects. A late touch/focus dispatch
        // to the listener finds nothing and is dropped.
        if let Some(entry) = self.anim_state.remove(&Self::node_key(node)) {
            crate::callback_registry::release(entry.state_callback_ptr);
        }
    }

    pub(crate) fn set_disabled_impl(&mut self, node: &GlobalRef, disabled: bool) {
        // `setEnabled(false)` is the native inert state: a disabled EditText
        // takes no input, and a disabled view cannot take focus
        // (`View.canTakeFocus` requires ENABLED) — so a disabled
        // `text_input` / `text_area` / pressable leaves keyboard focus.
        let (focused, edit_text) = with_env(|env| {
            a11y::set_author_disabled(env, &node.as_obj(), disabled);
            if !disabled {
                return (false, false);
            }
            let focused = env
                .call_method(node.as_obj(), "isFocused", "()Z", &[])
                .and_then(|v| v.z())
                .unwrap_or(false);
            (focused, is_edit_text(env, node.as_obj()))
        });
        if disabled {
            // A focus requested before attach (`pending_focus`) must not land
            // on a field that has since gone inert.
            crate::imp::pending_focus::cancel(node);
            // Disabling does not reliably drop focus the view ALREADY holds
            // (AOSP releases differ), and never hides the soft keyboard an
            // EditText raised — a field disabled mid-edit would keep the
            // keyboard up over a field that ignores it. Blur explicitly.
            if focused {
                if edit_text {
                    primitives::text_input::blur_edit_text(node);
                } else {
                    with_env(|env| {
                        let _ = env.call_method(node.as_obj(), "clearFocus", "()V", &[]);
                    });
                }
            }
        }
    }

    pub(crate) fn attach_states_impl(
        &mut self,
        node: &GlobalRef,
        setter: Rc<dyn Fn(runtime_shared::StateBits, bool)>,
    ) {
        // Register the setter behind a handle the JVM hands back via JNI
        // on event firings, as RustClickListener does. The Kotlin side
        // holds the handle in a small wrapper class (RustStateListener)
        // whose listener methods call back into `nativeStateEvent` with
        // the bit (PRESSED/FOCUSED) and on/off boolean. The node owns
        // the setter; a new one frees the one the replaced listener held.
        //
        // Note: Android has no `hovered` for touch devices. We wire
        // only PRESSED + FOCUSED — HOVERED bit never flips on mobile,
        // which is the intended cross-platform no-op.
        let ptr = crate::callback_registry::register_named(
            Self::node_key(node),
            "states",
            StateCallback(setter),
        );

        with_env(|env| {
            let listener_class = match env.find_class("io/idealyst/runtime/RustStateListener") {
                Ok(c) => c,
                Err(_) => {
                    crate::callback_registry::release(ptr);
                    return;
                }
            };
            let Ok(listener) = env.new_object(&listener_class, "(J)V", &[JValue::Long(ptr)]) else {
                crate::callback_registry::release(ptr);
                return;
            };
            // Touch listener — drives PRESSED.
            let _ = env.call_method(
                node.as_obj(),
                "setOnTouchListener",
                "(Landroid/view/View$OnTouchListener;)V",
                &[JValue::Object(&listener)],
            );
            // Focus listener — drives FOCUSED. Chained behind a text
            // field's own focus listener (`text_focus`), never replacing
            // it: a view has one focus-listener slot.
            text_focus::set_other_focus_listener(env, node.as_obj(), &listener);
        });

        // Stash the handle in the per-node state so unstyle frees it.
        // The animation cache already keys by node; reuse it.
        let key = Self::node_key(node);
        let entry = self.anim_state.entry(key).or_default();
        entry.state_callback_ptr = ptr;
    }

    // =================================================================
    // Accessibility
    // =================================================================
    //
    // `dump_accessibility_tree` is intentionally left at its default
    // (returns `None`). TalkBack walks each `View`'s
    // `contentDescription` / `setAccessibilityLiveRegion` /
    // `AccessibilityNodeInfo` directly — there's no parallel
    // semantics tree to dump.

    pub(crate) fn update_accessibility_impl(
        &mut self,
        node: &GlobalRef,
        a11y_props: &runtime_shared::accessibility::AccessibilityProps,
        inferred_role: Option<runtime_shared::accessibility::Role>,
    ) {
        a11y::update(node, a11y_props, inferred_role);
    }

    pub(crate) fn announce_for_accessibility_impl(
        &mut self,
        msg: &str,
        priority: runtime_shared::accessibility::LiveRegionPriority,
    ) {
        // Routed through the backend's host root view —
        // `announceForAccessibility` exists on `View`, and the host
        // root is the most reliable target (always attached, always
        // visible to TalkBack). Polite vs Assertive both map to the
        // same call on Android; the priority is observed for
        // cross-backend parity but not first-class in the platform
        // API.
        let root = self.root.clone();
        with_env(|env| {
            a11y::announce(env, &root.as_obj(), msg, priority);
        });
    }

    pub(crate) fn finish_impl(&mut self, root: GlobalRef) {
        // An anchor root (several nodes, or a reactive region) is the
        // window's box.
        let root_layout = self.layout_for_view(&root);
        self.layout.blockify_root(root_layout);
        // Idempotent: in runtime-server mode, each reconnect / re-snapshot from
        // the dev-server replays the full command stream, which
        // includes the `Finish` that drives this method. The
        // `WireBackend` (in `dev-client`) is idempotent for tree
        // commands, so `root` here is the SAME native `UIView`-/
        // `View`-equivalent as the previous snapshot. Calling
        // `addView` on a child whose `getParent()` is non-null
        // throws `IllegalStateException`, which surfaces as a JNI
        // panic and crashes the process.
        //
        // The fix: check the current parent. If it's already
        // `self.root`, we're done. If it's some OTHER ViewGroup
        // (shouldn't normally happen, but defensively handled),
        // detach first. Then addView, and if even that throws,
        // log + clear — never let a JNI exception escape.
        with_env(|env| {
            let host = self.root.as_obj();
            let child_node = root.as_obj();
            let child: &jni::objects::JObject = &child_node;

            let current_parent: Option<jni::objects::JObject> = env
                .call_method(child, "getParent", "()Landroid/view/ViewParent;", &[])
                .ok()
                .and_then(|v| v.l().ok());

            if let Some(parent) = current_parent {
                if !parent.is_null() {
                    if env.is_same_object(&parent, host).unwrap_or(false) {
                        // Already attached to our host_root — no-op.
                        return;
                    }
                    // Attached to some other parent. Detach so the
                    // subsequent addView won't throw. Best-effort —
                    // some ViewParent implementations don't expose
                    // `removeView(View)`; we swallow errors and
                    // clear any exception so the addView still has
                    // a clean slate.
                    let _ = env.call_method(
                        &parent,
                        "removeView",
                        "(Landroid/view/View;)V",
                        &[JValue::Object(child)],
                    );
                    if env.exception_check().unwrap_or(false) {
                        let _ = env.exception_describe();
                        let _ = env.exception_clear();
                    }
                }
            }

            // Index 0, BELOW every sibling: a viewport overlay mounts
            // straight into this host (`overlay::make_overlay_view`'s
            // `addView`) and relies on FrameLayout's add-order painting
            // to sit above the app. Overlays declared in the FIRST build
            // (an always-mounted `ToastHost`, a click-through strip) are
            // added during that build — BEFORE this `finish` — so
            // appending the root put it on top, and an opaque root hid
            // every one of them (laid out and VISIBLE, just painted under
            // the app).
            if let Err(e) = jcall!(env, host, "android/view/ViewGroup", "addView", "(Landroid/view/View;I)V", [JValue::Object(child), JValue::Int(0)]) {
                log::error!("[backend-android] finish(): addView failed: {e:?}");
                if env.exception_check().unwrap_or(false) {
                    let _ = env.exception_describe();
                    let _ = env.exception_clear();
                }
            }
        });
        // The host hasn't been measured yet at `finish` time —
        // `getWidth()/getHeight()` both read back as 0. Posting via
        // the main Looper *alone* doesn't help: Handler.post just
        // schedules the runnable for the next looper turn, which is
        // typically before Android's layout pass for the host. The
        // layout machinery on the framework root + host hierarchy
        // runs on the next vsync frame.
        //
        // Schedule the layout pass with a tiny delay so it lands
        // AFTER Android's first layout cycle. If the host still
        // measures 0 we retry once more — covers the
        // resume-after-paused case where the activity is re-attached
        // and the very first frame is still 0×0.
        crate::imp::scheduler::schedule_layout_pass_retry(0);
    }

    /// `caps::LifecycleOps::run_layout` entry point the runtime-server shell uses to drive layout
    /// when the deferred `schedule_layout_pass_retry` path's
    /// `ANDROID_BACKEND_SELF.upgrade()` returns `None` (runtime-server mode
    /// owns the backend by-value inside `RuntimeServerClient`, so the global
    /// self-ref is never installed). Delegates to the existing
    /// public [`AndroidBackend::run_layout`] wrapper around
    /// `run_layout_pass`.
    pub(crate) fn run_layout_impl(&mut self) {
        AndroidBackend::run_layout(self);
    }
}

/// Build a placeholder TextView for an unregistered external primitive
/// — visible in dev so missing SDK bindings on Android are obvious.
fn external_placeholder_view(b: &mut AndroidBackend, type_name: &'static str) -> GlobalRef {
    use backend_android_core::helpers::{apply_default_layout_params, set_text};
    with_env(|env| {
        let class = env.find_class("android/widget/TextView").unwrap();
        let local = env
            .new_object(
                &class,
                "(Landroid/content/Context;)V",
                &[JValue::Object(&b.context.as_obj())],
            )
            .unwrap();
        set_text(
            env,
            &local,
            &format!("External \"{type_name}\" not supported on Android"),
        );
        // Red text on the system default background, matching the web
        // placeholder's intent (visible, clearly an error, not a
        // production-quality rendering).
        let _ = env.call_method(
            &local,
            "setTextColor",
            "(I)V",
            // 0xFF C0392B — same hex the web placeholder uses.
            &[JValue::Int(0xFFC0392Bu32 as i32)],
        );
        apply_default_layout_params(env, &local);
        env.new_global_ref(local).unwrap()
    })
}
