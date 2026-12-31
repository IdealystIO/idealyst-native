//! wgpu render backend — implements `runtime_scene::Host` + the
//! `runtime_vocabulary::caps` traits (see [`newcore`]) and the
//! [`render_api::EventSink`] contract.
//!
//! **No winit. No browser deps.** Any native shell that translates
//! its platform events into the `render_api` event vocabulary
//! and provides a wgpu surface can drive this backend.
//!
//! # Architecture
//!
//! - [`WgpuBackend`] — the backend mechanism. Builds and mutates the
//!   node tree + Taffy layout tree.
//!   Owns the animator and the shared text + font-system stores.
//! - [`Host`] — interaction state (focus, press, drag, momentum,
//!   keyboard slide) + the `EventSink` impl. The native shell
//!   talks to the render side only through this trait.
//! - [`Renderer`] — wgpu pipeline + frame walk. Render one frame
//!   into a `wgpu::TextureView`.
//! - [`animation::Animator`] — tween engine used by both widget
//!   animations (toggle thumb) and style-driven transitions
//!   (theme crossfade).
//! - [`Painter`] — the pluggable platform skin contract. Concrete
//!   skins (`ios-sim`, `android-sim`) live in their own
//!   crates; the renderer holds an `Rc<dyn Painter>` and dispatches
//!   every widget + keyboard paint call through it.
//! - [`scheduler::install_redraw_hook`] — the shell installs its
//!   redraw closure here; render-side state changes call
//!   `request_redraw()` to wake it.

#![allow(clippy::new_without_default)]

mod animation;
mod app_pointer;
mod backend_impl;
mod border_marks;
mod device_frame_pipeline;
mod device_limits;
/// Post-dispatch hook for the flush driver. `pub` because the fire
/// sites live in `host-winit`; the slot is a no-op `Cell` read until
/// `newcore::start` installs the flush driver.
pub mod dispatch_hook;
mod draw_plan;
mod handles;
mod host;
pub mod image_load;
mod image_pipeline;
mod introspect;
pub mod keyboard;
mod keyframes;
mod layout_subs;
mod live_setters;
mod native_skin;
mod native_views;
pub mod nav_anim;
mod node;
mod painter;
mod phase_timer;
mod placement;
pub mod pipeline;
mod renderer;
mod robot_reads;
mod scheduler;
mod scroll_end;
mod sticky;
mod style_convert;
pub mod text;
pub mod text_draw;
mod text_edit;
mod text_field;
mod text_select;
pub mod time;
mod touch_select;
mod typefaces;
mod virtual_grid;
mod virtualizer;
pub mod widgets;

/// Headless offscreen screenshot rendering (no window). Gated behind
/// the `headless` feature so windowed/native builds don't pull
/// `pollster` or the readback path.
#[cfg(feature = "headless")]
pub mod headless;

/// The OS clipboard for a shell to install (`Host::set_clipboard`).
#[cfg(feature = "system-clipboard")]
mod system_clipboard;
#[cfg(feature = "system-clipboard")]
pub use system_clipboard::SystemClipboard;

/// Offscreen render + readback, shared by the headless screenshotter
/// and a windowed host answering the Robot's `screenshot` verb.
#[cfg(not(target_arch = "wasm32"))]
pub mod capture;

/// `runtime_scene::Host` + the `runtime_vocabulary::caps` traits on
/// `WgpuBackend`, the `newcore::start` mount path, and the
/// dispatch-site flush driver. `host_winit::run` is the windowed entry
/// point.
pub mod newcore;

// Re-export the api vocabulary so consumers of this crate
// don't have to depend on `render-api` separately for
// the common types.
pub use render_api as api;
pub use render_api::{
    DeviceProfile, EventSink, Key, KeyEvent, KeyModifiers, PointerButton, PointerEvent, PointerId,
    ScrollEvent,
};

pub use app_pointer::{PointerControl, PointerControlHook};
pub use animation::{lerp_color, AnimProperty, Animator, TweenKey};
pub use backend_impl::{
    install_global_self, register_graphics_drawer, set_animated_color, set_animated_f32,
    OrientationHook, WgpuBackend, WindowResizeHook,
};
pub use host::{Host, SoftKeyboard};
pub use touch_select::{EditCommand, EditMenu, SelectionEnd};
pub use nav_anim::{
    clear_transition_override, default_transition, with_transition, InstantTransition,
    ScreenTransition, ScreenXform, SlideFromBottom, SlideFromRight, TransitionDirection,
    TransitionFrame,
};
pub use native_skin::NativeSkin;
pub use node::{
    GraphicsDrawer, GraphicsFrame, WgpuNode, KEYBOARD_KEY_FONT_SIZE, KEYBOARD_KEY_GAP,
    KEYBOARD_KEY_RADIUS, KEYBOARD_ROW_GAP, KEYBOARD_SIDE_MARGIN, KEYBOARD_VERT_MARGIN,
    NAV_HEADER_HEIGHT, SLIDER_THUMB_SIZE, SLIDER_TRACK_HEIGHT, TEXT_INPUT_CARET_WIDTH,
    TOGGLE_THUMB_INSET,
};
// Harness seam: structural assertions on the live node tree (the
// newcore integration tests + smoke self-test read `NodeData.kind` /
// `.children` the way the macOS suite reads NSView hierarchies).
pub use node::{NodeData, NodeKind};
pub use painter::{
    ButtonPressVisual, NavigatorHeaderAction, NavigatorHeaderChrome, NavigatorHeaderHit, Painter,
    TextFieldPaint,
};
pub use renderer::{lay_out, lay_out_if_stale, paint_icon, target_format, Renderer};
pub use scheduler::{install_redraw_hook, request_redraw};
pub use device_limits::{device_limits, meets_webgpu_defaults};
