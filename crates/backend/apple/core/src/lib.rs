//! Cross-Apple substrate (iOS + tvOS + macOS).
//!
//! Holds the pieces that don't care about the UI toolkit:
//!
//! - [`log`] — NSLog shim. Pure Foundation.
//! - [`scheduler`] — NSTimer + main-DispatchQueue scheduler, with a
//!   display-synced animation clock (`CADisplayLink`). No UIKit or AppKit
//!   link dependency: the macOS display link is vended by a view the
//!   backend hands over at runtime.
//! - [`font`] — CoreText/CoreGraphics font registration + face
//!   matching. Returns PostScript names; UIFont/NSFont construction
//!   stays in the leaf crates.
//! - [`color`] — `runtime_shared::Color` → `(CGFloat, CGFloat,
//!   CGFloat, CGFloat)` parsing wrapper. UIColor/NSColor adapters
//!   stay in the leaf crates.
//!
//! Toolkit-touching modules are gated on `cfg(any(target_os = "ios",
//! target_os = "tvos", target_os = "macos"))`; the pure-logic modules
//! marked "NOT OS-gated" build and unit-test on any host.

#[cfg(any(target_os = "ios", target_os = "tvos", target_os = "macos"))]
pub mod color;

#[cfg(any(target_os = "ios", target_os = "tvos", target_os = "macos"))]
pub mod font;

#[cfg(any(target_os = "ios", target_os = "tvos", target_os = "macos"))]
pub mod log;

/// Panic hook that writes panics through NSLog (stderr is invisible on a
/// device), plus the `abort_on_panic` firewall for Rust bodies called from
/// ObjC blocks / libdispatch / CFRunLoop. Installed by
/// [`scheduler::install_scheduler`].
#[cfg(any(target_os = "ios", target_os = "tvos", target_os = "macos"))]
pub mod crash;

#[cfg(any(target_os = "ios", target_os = "tvos", target_os = "macos"))]
pub mod scheduler;

/// The fan-out frame clock behind the macOS `raf_loop` /
/// `after_animation_frame`: one display-synced source shared by every
/// subscriber, started on demand and stopped when idle. NOT OS-gated (pure
/// logic, unit-tested with a fake source).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) mod frame_clock;

/// The macOS source for [`frame_clock`]: a view-vended `CADisplayLink`
/// (macOS 14+) with an NSTimer backstop / fallback. See the module docs for
/// why it is built this way.
#[cfg(target_os = "macos")]
pub(crate) mod mac_frame_clock;

/// Debug-only frame-pacing trace for diagnosing animation stutter. iOS/tvOS
/// use `CADisplayLink.displayLinkWithTarget:selector:` (UIKit); macOS uses
/// `NSScreen.displayLinkWithTarget:selector:` (AppKit, macOS 14+). Both give a
/// main-thread, common-mode vsync clock for measuring scroll-tracking stalls.
/// Self-installs from `install_scheduler`; compiled out of release builds.
#[cfg(all(any(target_os = "ios", target_os = "tvos", target_os = "macos"), debug_assertions))]
pub mod perf_trace;

/// Cooperative main-thread async executor — drives `spawn_detached` futures
/// on the main run loop instead of `runtime-core`'s blocking `pollster`
/// fallback, so long-running futures (SSE / WebSocket `recv` loops) don't
/// freeze the UI. Installed by [`scheduler::install_scheduler`]. Gated on
/// `async-driver` since it needs `runtime_shared::driver`.
#[cfg(all(
    any(target_os = "ios", target_os = "tvos", target_os = "macos"),
    feature = "async-driver"
))]
pub mod async_executor;

/// SVG path parser, gated on Apple targets only so the host-build
/// path stays empty. Pure-Rust logic — no platform dependencies —
/// but kept inside the cfg to match the rest of the crate's
/// posture (cross-host workspace builds shouldn't link any
/// platform-specific code from here).
#[cfg(any(target_os = "ios", target_os = "tvos", target_os = "macos"))]
pub mod icon_path;

// Convenience re-export — `apple_log!` macro callers don't need to
// path through the module. The iOS-core re-export
// (`backend_ios_core::ios_log`) stays a one-line `pub use`.
#[cfg(any(target_os = "ios", target_os = "tvos", target_os = "macos"))]
pub use log::apple_log;

/// Shared attributed-string assembly for styled text runs — the
/// toolkit-agnostic half of `TextOps::create_styled_text` on Apple
/// (fragment appending + attribute dictionaries from finished
/// platform objects). OS-gated: it constructs Foundation objects.
#[cfg(any(target_os = "ios", target_os = "tvos", target_os = "macos"))]
pub mod styled_text;

/// Hit-testing a label's link runs with TextKit, for AppKit and UIKit.
#[cfg(any(target_os = "ios", target_os = "tvos", target_os = "macos"))]
pub mod text_links;

/// Dynamic Type's text styles and content size categories: which Apple
/// text style's curve a size follows, which category a held factor stands
/// for. NOT OS-gated: pure, host-tested. The `UIFontMetrics` half is
/// [`text_size`].
pub mod text_scale_policy;

/// Dynamic Type as a `runtime_shared::text_scale::TextScaler`, for every
/// UIKit host (the iOS backend and the iOS GPU shell): the one reader of
/// the OS text size on iOS (CLAUDE.md §7a).
#[cfg(any(target_os = "ios", target_os = "tvos"))]
pub mod text_size;

// The `accessibilityValue` a view's state flags announce (checked,
// expanded, pressed), shared by UIKit and AppKit. Pure and host-tested.
pub mod a11y_value;

/// A word too long for its line stays whole and overflows (CSS
/// `overflow-wrap: normal`): the widest unbreakable run a label lays its
/// text out at. OS-gated: it measures with CoreText.
#[cfg(any(target_os = "ios", target_os = "tvos", target_os = "macos"))]
pub mod word_overflow;

/// Pure style decisions for native editable text controls (UITextField /
/// UITextView, NSTextField / NSTextView). NOT OS-gated — it's `runtime_shared`
/// only, so it builds AND unit-tests on the host while iOS + macOS share one
/// source of truth for "what background/color does an editable control get".
pub mod text_control_style;

/// The `UITextInputTraits` (keyboard layout, AutoFill hint, return key) a
/// text field's soft keyboard shows, shared by the UIKit backend and the
/// iOS GPU shell. NOT OS-gated: raw enum values, host-tested; the
/// `UITextContentType` constants are iOS-only.
pub mod keyboard_traits;

/// Typed CoreGraphics pointer newtypes (`CGColorRef`, `CGPathRef`) whose
/// Objective-C type encodings are pinned by host-run tests. A bare
/// `*const c_void` encodes as `^v` and makes objc2 abort the process at calls
/// like `setShadowPath:` / `setShadowColor:`. NOT OS-gated on purpose — the
/// backends' UIKit/AppKit modules are, so a guard living inside one of them
/// would never run on the host.
pub mod cg;

/// CoreGraphics / Foundation glue for the iOS and macOS image views: wraps
/// a `backend_image_source::SvgRaster` in a `CGImage`, reads `NSData`
/// bytes, fetches URLs with `NSURLSession` and reads `asset!` files from the
/// app bundle. The decoding itself (`data:` URIs, SVG) is the platform-neutral
/// `backend-image-source` crate, shared with Android.
pub mod image_source;

/// The `image()` loading decisions shared by the iOS and macOS image views:
/// `src` routing through `runtime_shared::image_src`, bundled-asset paths,
/// what a finished fetch means (non-2xx is an error), and the per-view load
/// generation that drops a superseded fetch. NOT OS-gated: pure logic,
/// unit-tested on the host.
pub mod image_load_policy;

/// The uniform-vs-per-side border routing decision shared by the iOS and
/// macOS backends. NOT OS-gated — pure `runtime_shared` logic, host-testable,
/// so both backends collapse the four CSS sides identically (Rule #7).
pub mod border;

/// Child-clipping decision (`clipsToBounds` / `masksToBounds`) shared by the
/// iOS and macOS backends. Clipping follows `overflow` — NEVER `border_radius`,
/// which rounds the background + border on its own and needs no mask. Owning
/// the rule here keeps the two backends converged (Rule #7) and keeps the
/// offscreen-render pass off every rounded view. NOT OS-gated: pure
/// `runtime_shared` logic, unit-tested on the host.
pub mod clip;

/// The corner-radius clamp shared by the iOS and macOS backends: the radius
/// follows the size layout gives the view. NOT OS-gated: pure
/// `runtime_shared` logic, unit-tested on the host.
pub mod corner_radius;

/// Where a view's box shadow gets painted — its own layer, or a synthesized
/// sibling layer in the parent when the view's own layer is bounds-masked and
/// would clip the shadow away. NOT OS-gated: pure `runtime_shared` logic,
/// unit-tested on the host, shared so iOS and macOS branch identically
/// (Rule #7).
pub mod shadow;

/// The `CAMediaTimingFunction` name for a stylesheet `Easing`, shared by every
/// explicit `CABasicAnimation` the Apple backends attach. Cross-target and
/// host-tested.
pub mod ca_timing;

/// Suppresses CoreAnimation's implicit actions on layers the backend creates
/// itself (no view delegate), so sublayers track their box instead of easing
/// toward it.
#[cfg(any(target_os = "ios", target_os = "tvos", target_os = "macos"))]
pub mod implicit_animations;

/// The CALayer half of [`shadow`] — writing/clearing shadow properties, tracing
/// the `shadowPath`, and the whole lifecycle of the synthesized sibling layer.
/// CALayer is the same class under UIKit and AppKit, so both backends share
/// this file and contribute only the view→layer lookup.
pub mod shadow_layer;

/// The CALayer half of dashed / dotted borders: a `CAShapeLayer` host that
/// strokes the [`border`] module's dash plans (`CALayer.borderWidth` cannot
/// dash), its paint-order slot, and the per-layout re-trace. Shared by
/// iOS and macOS, like [`shadow_layer`].
#[cfg(any(target_os = "ios", target_os = "tvos", target_os = "macos"))]
pub mod border_dash_layer;

/// Two-phase removal of the backend's tagged sublayers (`idealyst_gradient`),
/// safe against `CALayer.sublayers` being a live array.
#[cfg(any(target_os = "ios", target_os = "tvos", target_os = "macos"))]
pub mod sublayers;

/// The Robot's `set_orientation` on iOS, shared by the UIKit backend and
/// the GPU shell: the app turns its own window scene. The choices are NOT
/// OS-gated and test on any host; the UIKit request is iOS-only.
pub mod scene_orientation;

/// CSS `pointer-events` hit-test verdict shared by the UIKit + AppKit
/// hit-test overrides. NOT OS-gated — pure `runtime_shared` logic,
/// host-testable, so both backends decline/allow hits identically
/// (Rule #7).
pub mod pointer_events_policy;

/// Sibling `z_index` hit-test order shared by the UIKit + AppKit
/// `hitTest:` overrides: `layer.zPosition` reorders paint but not the
/// platforms' index-ordered subview walk. NOT OS-gated — pure
/// `runtime_shared` logic, host-testable (Rule #7).
pub mod z_order;

/// Puts a CALayer tree into compositor paint order (`zPosition`, transform
/// layers folded) for one synchronous software rasterization —
/// `renderInContext:` ignores both — so snapshots match the screen.
#[cfg(any(target_os = "ios", target_os = "tvos", target_os = "macos"))]
pub mod layer_paint_order;

/// Post-dispatch hook for the backends' flush drivers: a thread-local
/// `fn()` slot the scheduler/executor fire after timer / frame /
/// future-poll callbacks that may run author code. No-op until a boot
/// installs it. NOT OS-gated: pure `std` state, host-testable, and the
/// flush glue in the leaf backends compiles it on the host for its own
/// unit tests.
pub mod dispatch_hook;

/// What a view goes back to when a style drops a prop. The decisions are NOT
/// OS-gated and test on any host; the native halves are Apple-only.
pub mod style_reset;

/// Per-view `on_layout` subscriber registry shared by the UIKit and
/// AppKit backends (the Apple `ResizeObserver` analog). [`layout_subs::fire`]
/// runs the callbacks then fires [`dispatch_hook`] so their staged
/// writes commit. NOT OS-gated: pure `std` state, host-testable.
pub mod layout_subs;

/// Pre-commit runloop hook: run deferred work at the end of the current
/// runloop turn but before CoreAnimation commits, so writes that must
/// be visible in the next paint aren't a frame late. The iOS backend
/// drains its coalesced layout pass here — see the module docs for the
/// "screen mounts collapsed into the top-left corner" bug it fixes.
/// NOT OS-gated: the slot itself is pure `std` and host-testable; only
/// the observer registration is Apple-only.
pub mod pre_commit;
