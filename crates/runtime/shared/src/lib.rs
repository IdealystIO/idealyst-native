//! # runtime-shared — the shared runtime substrate
//!
//! The modules the kernel's consumers (`runtime-scene` /
//! `runtime-vocabulary` / `runtime-core`) and the style pipeline (`css`,
//! `runtime-layout`) all share, with no dependency on any of them.
//!
//! Authors reach these through `runtime_core::…` (`runtime_core::style`,
//! `runtime_core::primitives::icon::IconData`, …), re-exported via
//! `runtime_vocabulary::glue`.
//!
//! ## What lives here
//!
//! - the style engine + data model (`style`, `sources`, `premint`,
//!   `container_query`, `styled_text`, `text_defaults`), colors, and
//!   the cached-stylesheet registry (single TLS authority — see the
//!   Android TLS-key-limit note on `cached_stylesheet`),
//! - assets + fonts (`assets`, `typeface!` / `face!` /
//!   `__face_source!`),
//! - the animation system, touch/hover/focus/wheel/file-drop event types and
//!   gesture recognizers,
//! - the substrate's own reactive arena (`Signal` / `Effect` / `Ref` /
//!   `Reactive`), separate from the `runtime-world` kernel. The shared
//!   substrate is *built on it*: the viewport/breakpoint/safe-area
//!   signals, the style engine's reactive sources, the animation
//!   bindings, session timers, and the robot watch registry all create
//!   and own arena slots, so these modules cannot move without it (a
//!   second copy would fork every one of those TLS authorities). It can
//!   be dropped once its last consumer moves to `runtime-world`.
//! - scheduling / time / session, viewport + breakpoint + safe-area
//!   TLS state, logging, debug phase counters,
//! - the host-registry surface (`host`): `Platform`, `ColorScheme`,
//!   `Screenshot`, `open_url` / `open_url_in_place` / `set_fullscreen` /
//!   `announce` and the
//!   per-thread slots backends install into at mount,
//! - the robot automation registry + bridge, native introspection,
//! - the per-primitive prop/handle STRUCTS (`primitives::*`,
//!   `handles`): handles, Ops traits, payload/data types — NOT the
//!   builder fns, which live in `runtime-vocabulary`.
//!
//! ## What deliberately does NOT live here
//!
//! `Element` and realization (`runtime-scene`), the `Host` seam and the
//! capability traits, builtin handlers and builder authoring layer
//! (`runtime-scene` / `runtime-vocabulary`).
//!
//! ## TLS-authority rule
//!
//! Every thread-local in this crate has exactly ONE definition — this
//! crate's. Crates above re-export, never duplicate: a second copy of
//! (say) the viewport signal or the touch-claim slot would silently
//! split state.

/// Panic with an actionable diagnostic in dev builds and a terse stable
/// code in release builds. (Same-shaped sibling of runtime-world's
/// `diag_panic!` — each crate carries its own copy because the macro is
/// crate-internal by design; it expands to a plain `panic!`, so there
/// is no shared-state hazard in the duplication.)
macro_rules! diag_panic {
    ($code:literal, $fmt:literal $(, $arg:expr)* $(,)?) => {{
        #[cfg(debug_assertions)]
        { panic!(concat!("idealyst[", $code, "]: ", $fmt) $(, $arg)*) }
        #[cfg(not(debug_assertions))]
        { panic!(concat!("idealyst[", $code, "] (debug build has details)")) }
    }};
}
pub(crate) use diag_panic;

pub mod accessibility;
pub mod after_layout;
pub mod animation;
pub mod assets;
pub mod backend;
pub mod breakpoint;
pub mod by_identity;
pub mod container_query;
pub mod collections;
pub mod component_styles;
pub mod color;
pub mod gradient;
pub mod host;
pub mod introspect;
#[doc(hidden)]
pub mod batch;
#[doc(hidden)]
pub mod derive;
pub mod display_none;
pub use display_none::DisplayNoneTracker;
pub mod glyph_tint;
pub use glyph_tint::{GlyphTints, TintChange};
#[doc(hidden)]
pub mod handles;
#[doc(hidden)]
pub mod identity;
pub mod image_src;
pub mod logging;
/// Premint style-dump registry — only the CLI's ephemeral dump build
/// enables the feature; shipped builds never carry it.
#[cfg(feature = "style-dump")]
pub mod premint;
#[doc(hidden)]
pub mod reactive;
#[doc(hidden)]
pub mod reactive_value;
#[doc(hidden)]
pub mod safe_area;
pub mod keyboard;
pub mod held_press;
pub mod key_input;
pub mod pointer_input;
pub mod app_state;
pub mod user_activity;
pub mod system_back;
pub mod app_env;
pub mod num;
pub mod page_meta;
#[doc(hidden)]
pub mod viewport;
mod value_props;
pub mod scheduling;
pub mod session;
pub mod time;
#[doc(hidden)]
pub mod sources;
pub mod srgb8;
#[doc(hidden)]
pub mod sticky;
pub mod transform_transition;
pub mod border_dash;
pub mod style;
pub mod style_properties;
pub mod styled_text;
pub mod text_defaults;
pub mod text_scale;
pub mod unsupported;
#[doc(hidden)]
pub mod touch;
pub mod wheel;
pub mod hover;
pub mod focus;
pub mod font_metrics;
pub mod font_stack;
pub mod file_drop;
pub mod paste;
pub mod inbound_link;
pub mod primitives;

// Cross-platform per-frame + async-driver primitives. Off by default;
// see the `async-driver` feature in Cargo.toml.
#[cfg(feature = "async-driver")]
pub mod driver;

// `resource()` / `mutation()` / `async_reducer()` / `NetworkState` —
// async data as reactive primitives, gated with the driver they spawn
// through.
#[cfg(feature = "async-driver")]
#[doc(hidden)]
pub mod resource;
#[cfg(feature = "async-driver")]
#[doc(hidden)]
pub mod mutation;
#[cfg(feature = "async-driver")]
#[doc(hidden)]
pub mod async_reducer;
#[cfg(feature = "async-driver")]
#[doc(hidden)]
pub mod network_state;

#[cfg(feature = "debug-stats")]
pub mod debug;

// No-op `debug` shim when `debug-stats` is off — the reactive arena
// calls these unconditionally, and macro-emitted code resolves them
// through `runtime_core::debug` (glue's re-export). Mirrors the real fns
// in `debug.rs`; each inlines to nothing.
#[cfg(not(feature = "debug-stats"))]
pub mod debug {
    /// No-op: component enter instrumentation is compiled out when
    /// `debug-stats` is off. Present so macro-emitted calls still
    /// resolve regardless of cross-crate feature unification.
    #[inline(always)]
    pub fn record_component_enter(_name: &'static str) {}
    /// No-op counterpart to [`record_component_enter`].
    #[inline(always)]
    pub fn record_component_exit(_name: &'static str) {}
    #[inline(always)]
    pub fn record_signal_created(_id: u32, _location: &'static std::panic::Location<'static>) {}
    #[inline(always)]
    pub fn record_effect_created(
        _id: u32,
        _location: &'static std::panic::Location<'static>,
        _component: Option<&'static str>,
    ) {
    }
    #[inline(always)]
    pub fn label_effect(_id: u32, _label: &str) {}
}

// Core-primitive usage recipes as static catalog data (see the module
// docs for why they are text + `include_str!` here rather than
// compiled `recipe!` fns). The compile gate for the snippet sources
// lives in `crates/dev/newcore-app`.
#[cfg(feature = "catalog")]
pub mod recipes;

#[cfg(feature = "robot")]
pub mod robot;

/// Stub `robot` surface compiled when the `robot` feature is OFF: the
/// names macro-emitted registrations reference must exist in every
/// build, as zero-work no-ops.
#[cfg(not(feature = "robot"))]
pub mod robot {
    use std::rc::Rc;

    /// Stub mirror of the real [`robot::Method`](crate::robot). Same
    /// field shape so the macro's struct literal type-checks.
    pub struct Method {
        pub name: &'static str,
        pub args: &'static [(&'static str, &'static str)],
        pub invoke: Rc<dyn Fn(&serde_json::Value) -> Result<(), String>>,
    }

    /// Stub mirror of the real `ComponentInstanceId` so the macro's
    /// `__component_root(.., registration.id())` call type-checks.
    #[derive(Copy, Clone)]
    pub struct ComponentInstanceId(pub u32);

    /// Inert registration guard — no registry entry exists to remove.
    pub struct ComponentRegistration;

    impl ComponentRegistration {
        /// Stub id — never used (the no-op `__component_root` ignores it).
        pub fn id(&self) -> ComponentInstanceId {
            ComponentInstanceId(0)
        }
    }

    /// No-op when the `robot` feature is off. The real implementation
    /// inserts into the thread-local component registry the bridge reads.
    pub fn register_component(
        _name: &'static str,
        _methods: Vec<Method>,
    ) -> ComponentRegistration {
        ComponentRegistration
    }
}

/// Re-export of `serde_json` for macro codegen (the `#[component]`
/// `#[method]` registration paths); reached as
/// `runtime_core::__serde_json`.
#[doc(hidden)]
pub use serde_json as __serde_json;

/// Re-export of `wasm-split` (published as `wasm-splitter`, aliased
/// back via `package =`) so the `#[component(lazy)]` glue can reach the
/// `#[wasm_split]` attribute without every author crate declaring the
/// dep; reached as `runtime_core::__wasm_split`.
#[doc(hidden)]
pub use wasm_split as __wasm_split;

/// Build-probe glue for the `#[component]` macro's untracked-build-read
/// diagnostic (see `reactive::maybe_warn_untracked_build_read`).
#[doc(hidden)]
pub use reactive::{__component_build_probe, ComponentBuildProbe};
#[cfg(debug_assertions)]
#[doc(hidden)]
pub use reactive::__take_untracked_build_read_warnings;

/// SipHash-free `HashMap`/`HashSet` for framework-internal collections,
/// re-exported so backends share one hasher choice without their own
/// `rustc-hash` dep line. std's default `RandomState` costs ~11 KB of
/// SipHash machinery in every wasm bundle for DoS resistance these maps
/// don't need: they're keyed by framework-minted ids, node pointers, and
/// author-authored strings — never attacker-controlled input — and on
/// `wasm32-unknown-unknown` the "random" seed has no OS entropy source
/// anyway. Maps in **public API signatures** (route params, debug-stats
/// summaries) deliberately stay `std::collections::HashMap` so author
/// code sees the ordinary type.
pub use rustc_hash::{FxHashMap, FxHashSet};

pub use assets::{
    Asset, AssetId, AssetKind, AssetSource, AssetTag, SystemFallback, Typeface, TypefaceFace,
    TypefaceId,
};
pub use host::{
    announce, color_scheme, force_color_scheme, forced_color_scheme, install_announcer, install_current_color_scheme,
    observe_color_scheme, report_color_scheme,
    can_open_urls, install_current_platform, install_fullscreen_setter, install_url_in_place_opener, install_url_opener, open_url, open_url_in_place, platform,
    set_fullscreen, ColorScheme, Platform, Screenshot, VirtualizerCallbacks,
};
pub use accessibility::{
    AccessibilityAction, AccessibilityProps, AccessibilityTraits, LiveRegionPriority, Role,
};
pub use batch::{BackendBatch, BatchOp};
pub use by_identity::{ByIdentity, ByIdentityArc};
pub use handles::{
    ButtonHandle, ButtonOps, LayoutSubscription, PressableHandle, PressableOps, RefFill, RefOps,
    StateBits, TextHandle, TextOps, ViewHandle, ViewOps,
};
pub use derive::{Action, Derived, IntoAction, IntoDerived};
pub use identity::{
    current_identity, hash_key, style_path_hash, use_id, use_id_keyed, with_current_identity,
    Identity,
};
pub use reactive_value::Reactive;
pub use sources::{
    signal_class, IntoStyleSource, IntoTextSource, JsBindingSpec, ReactiveTextSlot,
    SignalClassSpec, StaticTextSlot, StyleSource, TextSlot, TextSlotPart, TextSource,
    __idealyst_text_from_parts,
};
pub use touch::{
    active_touch_claim, pointer_button, pointer_modifiers, set_active_touch_claim,
    set_pointer_button, set_pointer_modifiers, PointerButton, PointerModifiers, TouchEvent,
    TouchHandler, TouchId, TouchPhase, TouchPoint, TouchResponse,
};
pub use wheel::{WheelEvent, WheelHandler, WheelKind};
pub use hover::HoverHandler;
pub use focus::{dismiss_keyboard, text_entry_focused, FocusWithinHandler, TextEntryFocus};
pub use file_drop::{DroppedFile, FileDropEvent, FileDropHandler, FileDropPhase};
pub use paste::{FileBytes, PasteEvent, PasteHandler};
pub use touch::recognizer::{
    AsyncNotifier, GestureState, Recognizer, RecognizerCtx, RecognizerKind, RecognizerUpdate,
};
pub use touch::recognizers::{
    long_press, pan, pinch, rotate, swipe, tap, tap_with_press, LongPress, LongPressRecognizer,
    Pan, PanEvent,
    PanRecognizer, Pinch, PinchEvent, PinchRecognizer, Rotate, RotateEvent, RotateRecognizer,
    Swipe, SwipeDirection, SwipeDirs, SwipeRecognizer, Tap, TapRecognizer,
};
pub use primitives::navigator::shared::{
    join_path, match_pattern, match_prefix, peek_initial_path, screen_query, screen_state,
    set_initial_path, take_initial_path, NavCommand, NavState, NavigatorControl, NavigatorHandle,
    NavigatorOps, Route, RouteParams, ScreenStateGuard,
};
pub use primitives::navigator::query::{
    split_query, strip_query, with_query, QueryParams, ScreenState,
};
pub use primitives::icon::{FillRule, IconData, IconHandle, IconOps, StrokeAnimation};
pub use primitives::image::{
    CandidateDescriptor, FetchPriority, ImageBytes, ImageCandidate, ImageErrorHandler, ImageHandle, ImageHints,
    ImageLoadEvent, ImageLoadHandler, ImageLoading, ImageOps, ImageSize, ImageSource, ImageSrcSet,
};
pub use primitives::key::{
    AppKeyEvent, KeyEvent, KeyOutcome, KeyPhase, KeyUpHandler, KeyboardSink, TextEvent, TextEventSource, TextHandler,
};
pub use key_input::set_app_key_handler;
pub use primitives::text_input::{TextInputHandle, TextInputOps};
pub use primitives::text_area::{SelectionChangeHandler, TextAreaHandle, TextAreaOps};
pub use primitives::toggle::{ToggleHandle, ToggleOps};
pub use primitives::overlay::BackdropMode;
pub use primitives::pressable::PressActivation;
pub use primitives::scroll_view::{ScrollAxis, ScrollViewHandle, ScrollViewOps};
pub use primitives::virtualizer::{
    Axis, ItemKey, ItemSize, Lanes, VirtualLayout, VirtualizerHandle,
};
pub use primitives::virtualizer_anchor::{ListAnchor, VirtualizerAnchor};
pub use primitives::link::NavKind;
pub use primitives::portal::{
    AnchorTarget, AnchorableHandle, ElementAlign, ElementSide, PortalHandle, PortalLayer, PortalOps,
    PortalTarget, ViewportPlacement, ViewportRect, TOPMOST_PORTAL_Z,
};
pub use primitives::presence::{PresenceAnim, PresenceHandle, PresenceOps, PresenceState};
pub use primitives::activity_indicator::{
    ActivityIndicatorHandle, ActivityIndicatorOps, ActivityIndicatorSize,
};
pub use reactive::{
    arena_stats, batch, cycle, inject, inject_or, install_drop_deferral, install_reactive_idle_hook,
    is_reactive_busy, memo, memo_with, on, on_cleanup, on_defer, provide, reducer,
    register_signal_js_notifier, signal_has_js_notifier, unregister_signal_js_notifier, untrack,
    watch, with_inject, ArenaStats, Effect, ReadSignal, Ref, RefLease, Signal, Subscription, Trackable,
    WriteSignal,
};
/// Internal re-export for the `#[component]` / `#[method]` codegen only —
/// hidden from the authoring surface. See `reactive::__component_keepalive_effect`.
#[doc(hidden)]
pub use reactive::__component_keepalive_effect;

/// Run `f` with the reactive scope-ownership stack emptied: signals and
/// effects created inside live until the thread exits instead of being
/// adopted by the surrounding scope. Use for global caches whose first
/// access might land in a transient scope.
pub fn unscope<R>(f: impl FnOnce() -> R) -> R {
    reactive::unscope(f)
}

/// Creates a signal in this crate's arena. (The author-facing
/// `signal()` is `runtime-world`'s.)
#[track_caller]
pub fn signal<T: Clone + 'static>(value: T) -> Signal<T> {
    Signal::new(value)
}

/// Leptos-parity alias: idealyst's unified [`Signal`] is what Leptos
/// calls `RwSignal`. See [`Signal::set`]'s equality-guard divergence
/// note before porting retrigger-style code.
pub type RwSignal<T> = Signal<T>;

#[cfg(feature = "async-driver")]
pub use resource::{resource, Resource, ResourceCancel, ResourceState};
#[cfg(feature = "async-driver")]
pub use mutation::{mutation, Mutation, MutationState};
#[cfg(feature = "async-driver")]
pub use async_reducer::{async_reducer, AsyncReducer, AsyncStatus};
#[cfg(feature = "async-driver")]
pub use network_state::NetworkState;
pub use safe_area::{safe_area_insets, set_safe_area_insets, EdgeInsets, SafeAreaSides};
pub use viewport::{display_scale, set_display_scale, set_viewport_size, viewport_size, ViewportSize};
pub use keyboard::{
    bottom_inset_under_keyboard, keyboard_overlap, KeyboardAvoid, KeyboardAvoidBehavior, KeyboardInset,
};
pub use breakpoint::{
    breakpoints, current_breakpoint, install_breakpoints, Breakpoint, Breakpoints,
};
pub use container_query::{
    container_axis_name, container_axis_threshold, CONTAINER_MIN_WIDTH_PREFIX,
};
// NOTE: `after_ms_scoped` is deliberately absent — this crate's arena-scoped
// helper is crate-internal (see its docs), and there is no arena-scoped rAF
// loop here; the author-facing `after_ms_scoped` / `raf_loop_scoped` are the
// vocabulary's World-anchored ones.
pub use scheduling::{
    after_animation_frame, after_ms, after_ms_detached, drain_buffered_microtasks,
    is_frame_active, raf_loop, schedule_microtask, set_frame_active, RafLoop, ScheduledTask,
};
pub use logging::{install_logger, is_logger_installed, log, LogLevel, Logger, StderrLogger};

pub use style::{
    cached_stylesheet, default_text_font, derived, install_token_read_hook, install_tokens, pregenerate,
    pregenerate_and_seed, reset_for_ssg_render,
    empty_absolute_sheet, install_minted_classes, minted_class_known, premint_class_name,
    scan_minted_classes,
    resolve as resolve_style, set_app_background,
    EMPTY_ABSOLUTE_CLASS,
    PREMINT_FONT_INHERIT_CLASS,
    set_default_text_font, set_scrollbar_theme, take_pending_token_updates, update_tokens,
    AlignContent, AlignItems, AlignSelf, BorderStyle, Color, Cursor, Derive, DisplayKind, Easing, FlexDirection, FlexWrap,
    FontFamily, FontStyle, FontWeight, Gradient, GradientKind, GradientStop, GridPlacement, TrackSize,
    IntoOverrideSource, IntoVariantSource, JustifyContent, Length, ObjectFit, ObjectPosition, RadialExtent, Overflow,
    FitRect, object_fit_rect, object_fit_source_rect,
    OverscrollBehavior,
    ScrollbarVisibility,
    PointerEvents, Position, Shadow, StyleApplication, StyleRules, StyleSheet, TextAlign,
    AxisTranslate, StaticTranslate, TextTransform, UserSelect,
    NoTokens, ThemePalette, TokenEntry, TokenValue, TokenVocabulary, Tokenized, Transform,
    Transition,
    VariantAxis, VariantEnum, VariantSet, VariantValue,
};

#[cfg(feature = "remote-serde")]
pub use style::{SheetPart, SheetShape};

pub use text_scale::{FontScale, TextScaler, TextScaling};

pub use text_defaults::{
    effective_text_color, THEME_TEXT_COLOR_FALLBACK, THEME_TEXT_COLOR_TOKEN,
};

pub use styled_text::{
    activate_link, LinkAction, LinkHandler, RunUnderline, TextRun, TextRunStyle, UnderlineStyle,
};

#[allow(deprecated)]
pub use page_meta::take_page_metadata;
pub use page_meta::{current_page_metadata, set_page_metadata, PageMetadata, TwitterCard};
pub use font_metrics::{font_metrics, FontMetrics, FontSpec};

/// Wraps an expression as a reactive prop value
/// ([`Reactive::Dynamic`](crate::Reactive)) in this crate's arena. (The
/// author-facing `runtime_core::rx!` is runtime-vocabulary's.)
#[macro_export]
macro_rules! rx {
    ($e:expr) => {
        $crate::Reactive::derive(move || $e)
    };
}

/// Creates a **scope-owned** reactive effect in this crate's arena —
/// expands to [`Effect::scoped`]. (The author-facing
/// `runtime_core::effect!` is runtime-vocabulary's.)
#[macro_export]
macro_rules! effect {
    ($body:expr) => {
        // Scope-owned: the active scope adopts the slot and frees it on
        // teardown. Debug-asserts a scope is active (see `Effect::scoped`).
        $crate::Effect::scoped(move || { $body });
    };
}

/// Constructs a `Ref<H>` — the typed handle a backend mount-time
/// callback fills, that user code reads via `.with(|h| ...)`.
///
/// Two shapes:
///
/// ```ignore
/// let view_ref = node_ref!(ViewHandle);   // explicit handle type
/// let view_ref: Ref<ViewHandle> = node_ref!();  // let-binding type drives inference
/// ```
///
/// Spelled `node_ref!` (not `ref!`) because `ref` is a strict Rust
/// keyword.
#[macro_export]
macro_rules! node_ref {
    () => {
        $crate::Ref::new()
    };
    ($t:ty) => {
        $crate::Ref::<$t>::new()
    };
}
