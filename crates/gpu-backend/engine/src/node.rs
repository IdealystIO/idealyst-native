//! The backend's `Node` type.
//!
//! Each node owns a `LayoutNode` (Taffy handle) and a kind tag with
//! per-kind state (text content, click handler, etc.). Children are
//! tracked here too — Taffy already stores the parent→children
//! relation, but the renderer walks via these direct `Rc` pointers
//! so we don't have to round-trip through Taffy on every frame.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use runtime_layout::LayoutNode;
use runtime_shared::accessibility::{AccessibilityProps, Role};
use runtime_shared::{StateBits, StyleRules, TouchHandler, WheelHandler};

use crate::style_convert::RenderStyle;
use crate::text_edit::EditState;
use runtime_shared::primitives::key::KeyDownHandler;

/// Default size for an unstyled `Toggle` (matches UISwitch /
/// `NSSwitch.controlSize = .regular`). Authors can override via
/// `width` / `height` in the stylesheet; this is what the Taffy
/// `set_intrinsic_size` call seeds.
pub const TOGGLE_WIDTH: f32 = 51.0;
pub const TOGGLE_HEIGHT: f32 = 31.0;

/// Distance the pointer must move from its press origin before a
/// tap-press is converted to a scroll pan. Matches iOS
/// `UIScrollView`'s default `panGestureRecognizer` slop.
pub const PAN_THRESHOLD: f32 = 10.0;

/// Width of the scrollbar track / thumb. Matches iOS's overlay
/// scrollbar style.
pub const SCROLLBAR_WIDTH: f32 = 3.0;
/// Inset from the scrollview's trailing edge. iOS-style: hugs
/// the edge with a hairline of breathing room so the thumb's
/// rounded cap isn't cropped at high DPI.
pub const SCROLLBAR_INSET: f32 = 1.0;
/// Minimum thumb length so a very long content extent still
/// shows a tappable / visible thumb.
pub const SCROLLBAR_MIN_THUMB: f32 = 24.0;

/// Momentum-scroll exponential decay rate (per second). Matches
/// the feel of `UIScrollView` between its "Normal" (k≈2) and
/// "Fast" (k≈10) deceleration constants. After one second of
/// coasting the velocity has dropped to `exp(-k) ≈ 8%`.
pub const SCROLL_MOMENTUM_DECAY_PER_SEC: f32 = 2.5;
/// Below this speed (px/sec) the momentum scroll is considered
/// settled and the tick loop ends. Also the threshold for
/// kicking off momentum on lift-off — a release at less than
/// this velocity stays put.
pub const SCROLL_MOMENTUM_MIN_VELOCITY: f32 = 30.0;
/// If the user holds the pointer still for longer than this
/// before releasing, the residual velocity is treated as zero
/// (their finger had settled). Without this guard a long
/// "stop, then lift" gesture would re-fire the velocity from
/// before the stop.
pub const SCROLL_MOMENTUM_STALE_MS: u128 = 80;
/// EMA mix used to smooth raw `delta/dt` samples into a stable
/// pan velocity. Higher = more weight on the latest move.
pub const SCROLL_VELOCITY_SMOOTHING: f32 = 0.6;

/// Rubber-band resistance constant. Smaller values make the
/// overshoot stiffer; larger values let the user drag further
/// past the edge before resistance kicks in. iOS uses a similar
/// `c/(c+d)` saturation curve where `c` is roughly half the
/// viewport — keeping our overshoot subtle.
pub const SCROLL_RUBBERBAND_RESISTANCE: f32 = 0.55;
/// Exponential approach rate (per second) used by the
/// rubber-band spring-back. After 1s the gap to the target has
/// dropped to `exp(-k) ≈ 1.8%` at k=4.
pub const SCROLL_SPRINGBACK_RATE_PER_SEC: f32 = 6.0;
/// Below this distance to target (in px), the spring-back tick
/// snaps to the bound and ends.
pub const SCROLL_SPRINGBACK_EPSILON: f32 = 0.5;

/// Total height of the simulator's on-screen keyboard, in
/// logical px. iOS portrait QWERTY is ~291pt; we round to a
/// clean number that leaves room for content above.
pub const KEYBOARD_HEIGHT: f32 = 280.0;
/// Horizontal margin between the keyboard's edge and the
/// first / last key in a row.
pub const KEYBOARD_SIDE_MARGIN: f32 = 4.0;
/// Vertical padding above the first row and below the last.
pub const KEYBOARD_VERT_MARGIN: f32 = 8.0;
/// Per-row vertical gap between keys.
pub const KEYBOARD_ROW_GAP: f32 = 8.0;
/// Per-row horizontal gap between keys.
pub const KEYBOARD_KEY_GAP: f32 = 6.0;
/// Corner radius on each key's rounded rect.
pub const KEYBOARD_KEY_RADIUS: f32 = 6.0;
/// Font size used for letter keys.
pub const KEYBOARD_KEY_FONT_SIZE: f32 = 18.0;

/// Caret blink period, full on→off→on cycle. Matches iOS's
/// ~1.06 sec UITextField caret rhythm.
pub const CARET_BLINK_PERIOD_SEC: f32 = 1.06;

/// Duration of the keyboard's slide-up / slide-down animation.
/// iOS uses ~250ms with an ease-out curve.
pub const KEYBOARD_ANIM_MS: u32 = 250;
/// Padding above the keyboard when auto-scrolling a focused
/// input into view. Gives the input a little breathing room
/// from the keyboard's top edge.
pub const KEYBOARD_INPUT_MARGIN: f32 = 16.0;
/// Padding between the track edge and the thumb at rest.
pub const TOGGLE_THUMB_INSET: f32 = 2.0;
/// Duration of the toggle's thumb-slide animation. Matches the
/// iOS UISwitch transition.
pub const TOGGLE_ANIM_MS: u32 = 200;

/// Default size for an unstyled `Slider`. Width is a sensible
/// minimum but the slider really wants to flex; authors should
/// set `flex_grow` or an explicit `width` on the slider node.
pub const SLIDER_DEFAULT_WIDTH: f32 = 200.0;
pub const SLIDER_HEIGHT: f32 = 28.0;
/// Thumb diameter. Matches the iOS / macOS slider thumb.
pub const SLIDER_THUMB_SIZE: f32 = 28.0;
/// Track thickness (the visible bar through the middle of the
/// slider's vertical extent).
pub const SLIDER_TRACK_HEIGHT: f32 = 4.0;

/// The least height of a `TextInput` on a skin that draws the field's
/// frame itself (`Painter::draws_widget_frames`): the platform's field
/// height. Elsewhere a field is as tall as its line plus its padding and
/// border.
pub const TEXT_INPUT_DEFAULT_HEIGHT: f32 = 36.0;
/// Width of the blinking caret. Half-pixel widths render fuzzy on
/// HiDPI; 1.5 splits the difference cleanly between thinness and
/// visibility.
pub const TEXT_INPUT_CARET_WIDTH: f32 = 1.5;

/// Pixel diameter of an `ActivityIndicatorSize::Small` spinner.
/// Matches `UIActivityIndicatorView.Style.medium` (20pt).
pub const ACTIVITY_INDICATOR_SMALL_SIZE: f32 = 20.0;
/// Pixel diameter of an `ActivityIndicatorSize::Large` spinner.
/// Matches `UIActivityIndicatorView.Style.large` (37pt rounded
/// down to keep dot-on-orbit math integer-clean).
pub const ACTIVITY_INDICATOR_LARGE_SIZE: f32 = 36.0;
/// One full rotation of the spinner's leading dot. Matches the
/// UIKit medium-size spinner — 12 ticks ≈ 1 Hz.
pub const ACTIVITY_INDICATOR_SPIN_PERIOD_SEC: f32 = 1.0;
/// How often a spinning activity indicator asks for a frame: 30 a
/// second, 12° of turn each. Smoother than UIKit's own, which steps its
/// 12 spokes about 12 times a second, and a quarter of the frames a
/// 120 Hz display would otherwise draw for one small spinner.
pub const ACTIVITY_INDICATOR_FRAME_MS: u32 = 33;

/// Size an unsized `Image` lays out at until its `src` loads (then its
/// natural size takes over) — and keeps if it fails, so the
/// missing-image placeholder has visible bulk.
pub const IMAGE_DEFAULT_SIZE: f32 = 96.0;
/// Default square size for an unstyled `Icon`. Authors usually
/// constrain it via styles; this is what an unstyled icon looks
/// like.
pub const ICON_DEFAULT_SIZE: f32 = 24.0;
/// Height of a tab navigator's tab bar (the strip along the
/// bottom of a tabs screen). Matches the iOS UITabBar default.
pub const TAB_BAR_HEIGHT: f32 = 49.0;
/// Height of a navigator's header bar.
pub const NAV_HEADER_HEIGHT: f32 = 44.0;
/// Width of the drawer sidebar when fully open, as a fraction of
/// the viewport width. iOS UIKit drawers use ~80%.
// Unreachable: no navigator handler on this backend mounts native
// drawer chrome (docs/runtime-v2-deletion-baseline.md §2.3). Kept — the
// geometry and animation work is the substrate a scene-registry
// navigator handler will drive — but nothing calls it today.
#[allow(dead_code)]
pub const DRAWER_WIDTH_RATIO: f32 = 0.78;
/// Drawer slide-in / slide-out duration in milliseconds.
pub const DRAWER_ANIM_MS: u32 = 250;
/// Maximum alpha of the scrim painted behind an open drawer.
/// Material guidelines call for 32% (`0x52`) under the scrim;
/// matches both iOS and Android drawer chrome closely.
pub const DRAWER_SCRIM_MAX_ALPHA: f32 = 0.32;
/// Duration of the visual flash applied to a tapped keyboard
/// key. Mirrors iOS's brief depress-then-release animation —
/// long enough to register at typing cadence, short enough to
/// not overlap consecutive keystrokes.
pub const KEY_PRESS_FLASH_MS: u32 = 120;

/// The backend's node type (`runtime_scene::Host::Node`).
pub type WgpuNode = Rc<RefCell<NodeData>>;

/// Per-frame overrides written by the framework's animation system
/// via `AnimationOps::set_animated_f32` / `set_animated_color`
/// (or the free [`crate::set_animated_f32`] /
/// [`crate::set_animated_color`] writers). The renderer
/// composes these with the static `RenderStyle` each frame so an
/// in-flight `AnimatedValue` always wins over the stylesheet's
/// resting value without invalidating the underlying style.
///
/// `None` on every field means "no animated override active." The
/// renderer interprets each `Some(_)` as the authoritative per-frame
/// value for that property (translates / scales / opacity compose
/// multiplicatively with ancestor transforms; colors replace the
/// stylesheet color entirely).
///
/// Boxed on `NodeData` so non-animated nodes pay one pointer of
/// overhead, not the full struct.
#[derive(Default, Debug, Clone)]
pub struct AnimatedOverrides {
    /// Compositing opacity. `1.0` = identity (no effect on rendering).
    pub opacity: Option<f32>,
    /// Translate in device-independent pixels. Applied AFTER local
    /// scale (CSS semantics) — i.e. translate is in the element's
    /// own untransformed coord system but expressed in screen px.
    pub translate_x: Option<f32>,
    pub translate_y: Option<f32>,
    /// Per-axis scale factor. The renderer composes with ancestor
    /// scale multiplicatively; the local scale pivots around the
    /// element's layout center.
    pub scale_x: Option<f32>,
    pub scale_y: Option<f32>,
    /// Z-rotation in degrees, clockwise. Added to the static
    /// `Transform::Rotate`, it turns the node's whole subtree around
    /// the node's centre (the renderer's `rotate_staged`, and
    /// `turn_texts` for its text).
    pub rotate_z: Option<f32>,
    /// Background fill color (sRGB `[r, g, b, a]`), overriding the
    /// stylesheet's `background`. Pre-empts any `BackgroundColor`
    /// transition the wgpu animator is running for the same node.
    pub background_color: Option<[f32; 4]>,
    /// Text / icon color, overriding the stylesheet's `color`.
    pub foreground_color: Option<[f32; 4]>,
    /// Per-stop overrides for `background_gradient`. Each entry is
    /// `(stop_index, rgba)`, straight-alpha sRGB. `stage_gradient`
    /// swaps each override in for the resolved stop before the
    /// shader samples the gradient.
    pub gradient_stops: Vec<(u8, [f32; 4])>,
    /// Animated sibling stacking value (`AnimProp::ZIndex`). When
    /// `Some`, wins over the style's static `stacking_z()` — see
    /// [`NodeData::effective_z`]. May be negative (welcome's planets
    /// sweep through negative values to pass behind the headline);
    /// only the static value is clamped.
    pub z_index: Option<f32>,
}

/// One mounted route in a tab or drawer navigator. The
/// dispatcher uses `name` to match `NavCommand::Select`
/// targets; `scope_id` is the framework scope created when
/// the route was first mounted, so `release_screen(id)` can
/// fire on unmount.
#[derive(Clone, Debug)]
pub struct TabRoute {
    pub name: &'static str,
    pub scope_id: u64,
}

/// In-flight push/pop animation on a stack navigator. The
/// dispatcher seeds this when a Push or Pop command fires; the
/// renderer samples it each frame to translate the top two
/// screens; the host's tick advances it (and, on completion of
/// a Pop, fires the deferred `release_screen` + `drop_subtree`
/// that the synchronous Pop deferred so the popping subtree
/// could stay on-screen during the slide).
pub struct NavTransition {
    pub kind: NavTransitionKind,
    pub start: crate::time::Instant,
}

pub enum NavTransitionKind {
    /// New screen sliding in from the right. The screen is
    /// already mounted as the navigator's last child; the
    /// renderer translates it by `(1 - progress) * width`.
    Push,
    /// Top screen sliding out to the right. Still mounted as
    /// the navigator's last child for the duration of the
    /// animation; the under-screen (the new top after pop) is
    /// the second-to-last child. On completion the popping
    /// node is dropped + its scope released.
    Pop {
        popping_scope_id: u64,
        release_screen: Rc<dyn Fn(u64)>,
    },
}

/// Per-node kind discriminant + payload.
pub enum NodeKind {
    View,
    Text {
        content: String,
    },
    Pressable {
        on_click: Rc<dyn Fn()>,
        /// Which moment of a primary press fires `on_click`: on release
        /// over the node (`Release`, captured by `ActivePress::Click`)
        /// or as the pointer goes down (`Down`, fired in
        /// `Host::pointer_down` and then held by `ActivePress::HeldDown`
        /// so the rest of the press fires nothing).
        activation: runtime_shared::PressActivation,
    },
    /// A labelled press target. The icons are drawn either side of the
    /// label, sized and spaced from its font (`text::BUTTON_ICON_GAP_EM`)
    /// and tinted with its colour.
    Button {
        label: String,
        on_click: Rc<dyn Fn()>,
        leading_icon: Option<runtime_shared::primitives::icon::IconData>,
        trailing_icon: Option<runtime_shared::primitives::icon::IconData>,
    },
    /// Editable single-line text input. The field owns its text, as a
    /// native widget does: each edit is stored in `value`
    /// (`WgpuBackend::store_text_edit`), then reported through
    /// `on_change`. A controlled field's framework pushes its value back
    /// through `update_text_input_value`; an uncontrolled one keeps the
    /// edit. `placeholder` is shown when `value` is empty.
    TextInput {
        value: String,
        placeholder: Option<String>,
        /// The author's placeholder ink, resolved
        /// (`update_text_input_placeholder_color`); `None`: the skin's own.
        placeholder_color: Option<[f32; 4]>,
        /// Password masking: when true, the rendered glyph buffer
        /// shows `•` per character instead of the real `value`. The
        /// authoritative `value` is still stored in cleartext so
        /// `on_change` reports actual keystrokes.
        secure: bool,
        on_change: Rc<dyn Fn(String)>,
        /// The author's key handler: runs before the field edits, and
        /// `KeyOutcome::PreventDefault` stops the edit.
        on_key_down: Option<KeyDownHandler>,
        /// The author's `on_paste`: pasted images and files, handed over
        /// before the paste's text lands (`WgpuHost::run_edit`).
        on_paste: Option<runtime_shared::PasteHandler>,
        /// Caret, selection and undo history (`crate::text_edit`).
        edit: EditState,
        /// The soft keyboard a phone shell raises for it
        /// (`update_text_input_keyboard`; `Host::focused_soft_keyboard`).
        keyboard: runtime_shared::primitives::text_input::KeyboardKind,
        /// What that keyboard's return key says
        /// (`update_text_input_return_key`).
        return_key: runtime_shared::primitives::text_input::ReturnKey,
        /// Whether a screen share must not show it
        /// (`update_text_input_content_sensitivity`;
        /// `Host::shows_sensitive_text`).
        content_sensitivity: runtime_shared::primitives::text_input::ContentSensitivity,
    },
    /// Editable multi-line text area. Same controlled-component
    /// shape as `TextInput`, and the same editing (`crate::text_edit`),
    /// with Enter typing a line break and up and down moving between
    /// its lines. Its lines break only at hard line breaks: `wrap` is
    /// not honoured yet.
    TextArea {
        value: String,
        placeholder: Option<String>,
        /// As [`NodeKind::TextInput`]'s.
        placeholder_color: Option<[f32; 4]>,
        on_change: Rc<dyn Fn(String)>,
        on_key_down: Option<KeyDownHandler>,
        /// As [`NodeKind::TextInput`]'s.
        on_paste: Option<runtime_shared::PasteHandler>,
        edit: EditState,
        /// As [`NodeKind::TextInput`]'s. `Default` keeps the soft
        /// keyboard's newline key; any other value labels it as an action.
        return_key: runtime_shared::primitives::text_input::ReturnKey,
    },
    /// On/off switch. Same controlled-component pattern as `TextInput`.
    Toggle {
        value: bool,
        on_change: Rc<dyn Fn(bool)>,
    },
    /// Continuous slider with optional step. Step is enforced when
    /// the user drags by rounding the candidate value to
    /// `min + step * round((v - min) / step)`. `None` = freely
    /// continuous.
    Slider {
        value: f32,
        min: f32,
        max: f32,
        step: Option<f32>,
        on_change: Rc<dyn Fn(f32)>,
    },
    /// Scrolling container. `axis` selects which offsets move:
    /// `Vertical` → `offset_y`, `Horizontal` → `offset_x`, `Both` →
    /// each independently. The current scroll position lives here
    /// and is mutated by the host's scroll / pan / momentum
    /// dispatch, each offset clamped to `[0, content - viewport]` on
    /// its own axis. Children are laid out by Taffy at their natural
    /// sizes on every scrolling axis and the renderer translates
    /// them by `-offset` when painting.
    ScrollView {
        axis: runtime_shared::ScrollAxis,
        offset_x: f32,
        offset_y: f32,
        /// Optional user-supplied `Element::ScrollView::on_scroll`
        /// callback. The renderer / host's scroll-event dispatch
        /// invokes this whenever `offset_x` or `offset_y` is mutated
        /// \u{2014} pan, fling, springback, programmatic `scroll_to`
        /// \u{2014} via [`fire_on_scroll`](crate::node::fire_on_scroll).
        on_scroll: Option<Rc<dyn Fn(f32, f32)>>,
        /// A drag may pull the content past its edge and spring back
        /// (`ScrollOps::apply_scroll_view_bounces`; `true` unless the
        /// author set `bounces = false`). `false` hard-clamps the drag.
        bounces: bool,
        /// A drag on content that fits (nothing to scroll) still springs
        /// (`ScrollOps::apply_scroll_view_always_bounce`; `true` unless the
        /// author set `always_bounce = false`), as UIKit's `alwaysBounce*`.
        always_bounce: bool,
    },
    /// Stable parent for reactive `when`/`switch` branch swaps.
    /// Same shape as a View; named separately so the renderer can
    /// treat it as layout-transparent later if needed.
    ReactiveAnchor,
    /// Indeterminate loading spinner. `size` selects the diameter
    /// at construction (matches `UIActivityIndicatorView.Style`).
    /// `color` is the author's tint override — `None` means use
    /// the platform default (iOS systemGray, M3 primary).
    ActivityIndicator {
        size: runtime_shared::primitives::activity_indicator::ActivityIndicatorSize,
        color: Option<[f32; 4]>,
    },
    /// Navigable link — text + on-activate callback. Same
    /// interaction shape as a Pressable; held as its own kind
    /// so future enhancements (URL preview, etc.) can branch.
    Link {
        on_activate: Rc<dyn Fn()>,
    },
    /// Image. `load` tracks the current `src`'s load (see
    /// [`crate::image_load`]); the renderer draws the decoded bitmap
    /// once loaded and a missing-image placeholder on failure.
    Image {
        src: String,
        alt: Option<String>,
        load: crate::image_load::ImageLoadState,
    },
    /// Vector icon, painted by `renderer::paint_icon`. `color`
    /// defaults to `style.color` if unset.
    Icon {
        /// SVG path `d` strings. Lucide's icons are stroke-only;
        /// the renderer flattens each path into polylines and
        /// strokes each as one outline.
        paths: &'static [&'static str],
        /// viewBox `(width, height)` in design units. Path
        /// coords are in this space; the renderer scales them
        /// onto the icon's actual screen rect.
        view_box: (u16, u16),
        /// Author-set tint. `None` falls back to the node's
        /// text color so an icon inside a colored label gets
        /// the same hue.
        color: Option<[f32; 4]>,
        /// Stroke-reveal progress in `[0.0, 1.0]`. The renderer
        /// paints strokes whose accumulated length is below
        /// `progress * total_path_length`; segments past the
        /// threshold are skipped, with the boundary segment
        /// painted partially. Driven by `update_icon_stroke` /
        /// `animate_icon_stroke`. Default 1.0 = fully drawn.
        stroke_progress: std::cell::Cell<f32>,
        /// When true, the icon's closed subpaths are scanline-filled
        /// with the tint instead of stroked. Stroke-reveal progress is
        /// ignored for filled icons (a fill has no "draw-in" notion).
        filled: bool,
    },
    /// Top-of-stack portal. The renderer hoists Portal subtrees
    /// to a top z-layer after the main walk so they paint above
    /// regular content. Positioning is derived from `target`:
    /// [`PortalTarget::Viewport`] uses the embedded placement
    /// against the full window; [`PortalTarget::Anchor`] re-queries
    /// the anchor's rect each frame (cheap because we re-render
    /// every frame anyway); [`PortalTarget::Named`] is unsupported
    /// in this backend. Backdrop is not a backend concern —
    /// the composition layer (`runtime_shared::primitives::overlay`)
    /// emits a backdrop primitive as a child of the portal, so it
    /// just flows through the regular walk.
    Portal {
        target: runtime_shared::primitives::portal::PortalTarget,
        on_dismiss: Option<Rc<dyn Fn()>>,
        /// `Some` for an anchored portal: the shared flip / clamp placement,
        /// held for the node's life so the side stays settled across frames.
        placer: Option<std::cell::Cell<runtime_shared::primitives::portal::AnchoredPlacer>>,
        /// Where the overlay pass placed this portal's content last frame
        /// (screen-logical). Input reads it so a click lands on the content
        /// where it was painted, not at the portal's in-flow position.
        origin: std::cell::Cell<(f32, f32)>,
        /// Set by `PortalOps::set_portal_hidden` while the portal's screen
        /// is behind the one shown: the renderer skips the portal and
        /// input never reaches it ([`is_hidden_portal`]); it stays in the
        /// tree, so it shows again as it was.
        hidden: std::cell::Cell<bool>,
    },
    /// A virtualizer's content: the grid inside its `ScrollView` whose
    /// children are the mounted rows (`crate::virtualizer`).
    Virtualizer {
        horizontal: bool,
        state: Rc<RefCell<crate::virtualizer::VirtState>>,
    },
    /// A `virtual_grid`'s content: the grid-sized node inside its two-axis
    /// `ScrollView` whose children are the mounted cells' slots
    /// (`crate::virtual_grid`).
    VirtualGrid {
        state: Rc<RefCell<crate::virtual_grid::GridState>>,
    },
    /// Stack-based navigator. Not constructed by any current mount
    /// path (the navigator variants are dormant substrate — see
    /// `DRAWER_WIDTH_RATIO`). The renderer paints only the
    /// last child (top of stack); older screens stay mounted
    /// for back-navigation but are clipped out of the visible
    /// area. `scope_ids` records the framework scope id for
    /// each mounted screen so `release_screen` can be called
    /// with the right id on pop / replace / reset.
    /// `control` is the navigator's `NavigatorControl`, so the
    /// user-facing `NavigatorHandle` can be wired to the same
    /// control.
    Navigator {
        scope_ids: std::cell::RefCell<Vec<u64>>,
        control: Rc<runtime_shared::primitives::navigator::NavigatorControl>,
        /// Current in-flight push/pop animation, or `None` when
        /// the navigator is at rest. Sampled by the renderer's
        /// Navigator branch; advanced + cleared by the host's
        /// `tick_nav_transitions`.
        transition: std::cell::RefCell<Option<NavTransition>>,
        /// Animator deciding how a push/pop slides — under +
        /// top translates, duration, easing. Seeded with the
        /// crate-wide default ([`crate::nav_anim::default_transition`])
        /// at create time; future builder API can swap it per
        /// navigator (slide vs. modal-up vs. fade). The same
        /// `Rc` is sampled every frame, so cloning is cheap.
        transition_anim: Rc<dyn crate::nav_anim::ScreenTransition>,
        /// Navigator-level chrome styles set via
        /// `.header_style(...)` / `.title_style(...)` /
        /// `.button_style(...)` on the framework's `Navigator`
        /// builder. Each screen's own options (title color, header
        /// background, …) merge on top. The
        /// renderer reads these every frame so theme swaps
        /// repaint the header in lockstep with content.
        header_style: std::cell::RefCell<Option<Rc<runtime_shared::StyleRules>>>,
        title_style: std::cell::RefCell<Option<Rc<runtime_shared::StyleRules>>>,
        button_style: std::cell::RefCell<Option<Rc<runtime_shared::StyleRules>>>,
        /// Style for the body area below the header — shows
        /// through any transparent regions in the active
        /// screen's content. Currently stored but unread by the
        /// renderer (screens paint full-bleed by default); kept
        /// so the framework's `.body_style(...)` builder call
        /// doesn't silently drop the value.
        body_style: std::cell::RefCell<Option<Rc<runtime_shared::StyleRules>>>,
    },
    /// Tab navigator. The active tab index decides which child
    /// is painted; non-active tabs stay mounted (or get released
    /// per mount-policy — that's the framework's call). A
    /// platform-skinned tab bar is painted at the bottom of the
    /// navigator's rect. `routes` parallel-tracks each mounted
    /// tab's route name + scope id so `Select` can find / mount
    /// the right tab.
    TabNavigator {
        active_tab: std::cell::Cell<usize>,
        tab_count: std::cell::Cell<usize>,
        routes: std::cell::RefCell<Vec<TabRoute>>,
        /// The framework's `NavigatorControl` for this tab nav, so
        /// a user-facing handle dispatches to the same control.
        control: Rc<runtime_shared::primitives::navigator::NavigatorControl>,
        /// Tab-bar chrome styles. `bar_style` is read at paint
        /// time by the renderer's `paint_tab_bar`; the icon /
        /// label styles are stored for future use (the wgpu
        /// sim's tab bar paints abstract dots, not icons +
        /// labels, so those don't yet have visible effect).
        bar_style: std::cell::RefCell<Option<Rc<runtime_shared::StyleRules>>>,
        icon_style: std::cell::RefCell<Option<Rc<runtime_shared::StyleRules>>>,
        label_style: std::cell::RefCell<Option<Rc<runtime_shared::StyleRules>>>,
    },
    /// Drawer navigator. `is_open` controls the slide-in
    /// state; the renderer animates `sidebar_offset` via the
    /// host's animator just like the on-screen keyboard.
    /// `routes` tracks the body screens (one per drawer item)
    /// the same way `TabNavigator.routes` does.
    DrawerNavigator {
        is_open: Rc<std::cell::Cell<bool>>,
        active_screen: std::cell::Cell<usize>,
        routes: std::cell::RefCell<Vec<TabRoute>>,
        /// The sidebar subtree. `None` until attached.
        sidebar: std::cell::RefCell<Option<WgpuNode>>,
        /// `NavigatorControl` for this drawer. Same reason as
        /// the tab variant.
        control: Rc<runtime_shared::primitives::navigator::NavigatorControl>,
        /// Wall-clock at which the most recent open/close edge
        /// fired. Sampled by the renderer to interpolate the
        /// sidebar's slide-in / slide-out — the drawer's
        /// position is `lerp(closed, open, elapsed/duration)`
        /// where direction comes from `is_open`. `None` means no
        /// transition currently in flight; sidebar is resting at
        /// its current `is_open` extreme.
        anim_started_at: std::cell::Cell<Option<crate::time::Instant>>,
        /// Drawer chrome styles. `scrim_style.background` is
        /// read at paint time by `paint_drawer_overlay` to
        /// override the default 32%-black scrim. `sidebar_style`
        /// is stored for future use (the sidebar is a user-built
        /// subtree that styles itself; this hook would supply
        /// an outer wrap around it).
        scrim_style: std::cell::RefCell<Option<Rc<runtime_shared::StyleRules>>>,
        sidebar_style: std::cell::RefCell<Option<Rc<runtime_shared::StyleRules>>>,
    },
    /// An author-driven render-to-texture region. The wgpu
    /// backend allocates a per-node offscreen texture (created
    /// lazily in the renderer once we know the node's size) and
    /// hands the texture view to a user-supplied closure each
    /// frame; the main UI walk samples the texture and composites
    /// it as a textured quad through the existing image pipeline.
    ///
    /// The framework's cross-platform `Graphics` primitive ships
    /// a `GraphicsSurface` to authors via `OnReady`; that contract
    /// assumes a real OS-window handle which we can't satisfy for
    /// a sub-region. Authors targeting this backend register the
    /// drawer via [`crate::register_graphics_drawer`] after
    /// constructing the primitive instead.
    Graphics {
        /// User's per-frame draw closure. None until the author
        /// calls `register_graphics_drawer` on the node's handle.
        /// `RefCell` because the closure is invoked from the
        /// renderer (which only holds an immutable backend borrow)
        /// — the cell promotes that to a mutable closure call
        /// without cloning the closure each frame.
        drawer: std::cell::RefCell<Option<GraphicsDrawer>>,
        /// Wall-clock at which the node was created. The renderer
        /// hands `elapsed = now - created_at` to the drawer so
        /// animations keep a stable origin even if the user
        /// remounts the node (each remount gets its own zero).
        created_at: crate::time::Instant,
    },
    /// A platform view (a web view) an SDK placed over the GPU surface
    /// through [`render_api::native_view`]. Paints nothing itself: the
    /// walk records where it lands and the renderer places the view
    /// after the frame (`crate::native_views`).
    NativeView {
        view: Rc<dyn render_api::native_view::NativeView>,
    },
    /// Renders a "not supported in this simulator" panel for
    /// primitives we don't implement (Graphics).
    /// Keeps an app that uses them visibly intact instead of
    /// rendering a 0×0 invisible node.
    Unsupported {
        label: &'static str,
    },
}

/// A user-supplied draw closure for a Graphics node. Invoked
/// once per frame with the shared wgpu device + queue and the
/// node's offscreen render target view; the closure encodes
/// its own render pass(es) against `view`. See
/// [`crate::register_graphics_drawer`] for how authors wire
/// this onto a `GraphicsHandle`.
pub type GraphicsDrawer = Box<dyn FnMut(&mut GraphicsFrame)>;

/// Per-frame state handed to a [`GraphicsDrawer`]. Borrowed
/// fields point at GPU resources the host owns; the closure
/// reads them, encodes draw commands, and returns — no
/// `present()` call needed (the host composites the resulting
/// texture into the UI walk itself).
pub struct GraphicsFrame<'a> {
    /// Shared wgpu device (same one the host uses for UI
    /// rendering). Authors reuse it for their own pipelines,
    /// buffers, and shaders — no second adapter / device
    /// initialization required.
    pub device: &'a wgpu::Device,
    /// Shared command queue. Use `queue.write_buffer(...)` for
    /// uniform / per-frame data; don't `submit` directly — the
    /// host owns the submit and orders Graphics passes ahead of
    /// the main UI pass.
    pub queue: &'a wgpu::Queue,
    /// The Graphics node's offscreen render target view. Always
    /// a `Rgba8UnormSrgb` 2D texture sized to the node's current
    /// pixel-space frame: write linear color and the GPU encodes it.
    pub view: &'a wgpu::TextureView,
    /// The texture behind `view`, for a drawer that fills it by copy
    /// rather than a render pass: a compute renderer (vello) needs a
    /// storage target, which an sRGB format can't be, so it renders into
    /// its own `Rgba8Unorm` texture holding sRGB-encoded bytes and copies
    /// that here (`copy_texture_to_texture` allows formats that differ
    /// only in sRGB-ness). Usable as `COPY_DST`.
    pub texture: &'a wgpu::Texture,
    /// Same encoder the host uses for the rest of the frame.
    /// Authors call `encoder.begin_render_pass(...)` to draw.
    pub encoder: &'a mut wgpu::CommandEncoder,
    /// Drawable size in physical pixels. Matches `view`'s extent
    /// for the current frame; resizes happen at frame boundaries
    /// so this is always coherent with `view`.
    pub size: (u32, u32),
    /// Physical pixels per logical pixel: `size` divided by this is the
    /// node's laid-out size in the units the app's layout uses.
    pub scale: f32,
    /// Wall-clock duration since the Graphics node was created.
    /// Convenient driver for procedural animations.
    pub elapsed: std::time::Duration,
}

impl std::fmt::Debug for NodeKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NodeKind::View => f.write_str("View"),
            NodeKind::Text { content } => write!(f, "Text({content:?})"),
            NodeKind::Pressable { .. } => f.write_str("Pressable"),
            NodeKind::Button { label, .. } => write!(f, "Button({label:?})"),
            NodeKind::TextInput { value, .. } => write!(f, "TextInput({value:?})"),
            NodeKind::TextArea { value, .. } => write!(f, "TextArea({value:?})"),
            NodeKind::Toggle { value, .. } => write!(f, "Toggle({value})"),
            NodeKind::Slider {
                value, min, max, ..
            } => {
                write!(f, "Slider({value} in {min}..={max})")
            }
            NodeKind::ScrollView {
                axis,
                offset_x,
                offset_y,
                ..
            } => {
                write!(f, "ScrollView(axis={axis:?}, offset={offset_x},{offset_y})")
            }
            NodeKind::ReactiveAnchor => f.write_str("ReactiveAnchor"),
            NodeKind::ActivityIndicator { size, .. } => {
                write!(f, "ActivityIndicator({size:?})")
            }
            NodeKind::Link { .. } => f.write_str("Link"),
            NodeKind::Image { src, .. } => write!(f, "Image({src:?})"),
            NodeKind::Icon { .. } => f.write_str("Icon"),
            NodeKind::Portal { .. } => f.write_str("Portal"),
            NodeKind::Virtualizer { horizontal, .. } => {
                write!(f, "Virtualizer(horizontal={horizontal})")
            }
            NodeKind::VirtualGrid { .. } => f.write_str("VirtualGrid"),
            NodeKind::Navigator { scope_ids, .. } => {
                write!(f, "Navigator(depth={})", scope_ids.borrow().len())
            }
            NodeKind::TabNavigator {
                active_tab,
                tab_count,
                ..
            } => write!(
                f,
                "TabNavigator(active={}, count={})",
                active_tab.get(),
                tab_count.get()
            ),
            NodeKind::DrawerNavigator { is_open, .. } => {
                write!(f, "DrawerNavigator(open={})", is_open.get())
            }
            NodeKind::Graphics { drawer, .. } => write!(
                f,
                "Graphics(drawer={})",
                if drawer.borrow().is_some() {
                    "set"
                } else {
                    "unset"
                },
            ),
            NodeKind::NativeView { .. } => write!(f, "NativeView"),
            NodeKind::Unsupported { label } => write!(f, "Unsupported({label})"),
        }
    }
}

impl std::fmt::Debug for NodeData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeData")
            .field("kind", &self.kind)
            .field("layout", &self.layout)
            .field("children", &self.children.len())
            .field("has_style", &self.style.is_some())
            .finish()
    }
}

pub struct NodeData {
    pub kind: NodeKind,
    /// Taffy node handle. Always set — even text nodes get one,
    /// with a measure function installed.
    pub layout: LayoutNode,
    /// Direct child pointers, in insertion order. The renderer uses
    /// this to walk the tree front-to-back without going through
    /// Taffy. The Taffy tree mirrors this hierarchy.
    pub children: Vec<WgpuNode>,
    /// The framework's most recently applied style. Held so the
    /// renderer can re-read paint properties (background, borders,
    /// opacity, …) on every frame without re-deriving them.
    pub style: Option<Rc<StyleRules>>,
    /// Cached render-time projection of `style` — concrete colors,
    /// resolved border widths, etc. Rebuilt by `apply_style`.
    pub render: RenderStyle,
    /// State-bits setter installed by the framework's
    /// `attach_states` hook. Present only on nodes whose stylesheet
    /// declares one or more `state {hovered,pressed,focused,disabled}`
    /// overlays. The host calls
    /// `setter(StateBits::PRESSED, true|false)` from press tracking;
    /// the framework re-resolves the style and pushes the result
    /// through `apply_style`. Unused state bits are no-ops.
    pub state_setter: Option<Rc<dyn Fn(StateBits, bool)>>,
    /// Native-inert flag written by `StyleOps::set_disabled` — the
    /// framework's `disabled` prop on `text_input` / `text_area` /
    /// pressables / toggles / sliders. Distinct from the DISABLED
    /// *style* bit (which only re-resolves the look): this is what the
    /// host's input dispatch reads, so a disabled node is never picked
    /// as a press / toggle / slider / focus target and a focused input
    /// that goes disabled loses focus (see `Host::drop_inert_focus`).
    /// Without it the GPU backend was the one target where a disabled
    /// field still took focus and raised the on-screen keyboard.
    pub disabled: bool,
    /// Raw touch handler installed by
    /// `InputOps::install_touch_handler`. Present
    /// only on nodes whose primitive carries an `on_touch` slot. The
    /// host's pointer dispatch resolves the responder chain by
    /// collecting, during hit-test, every ancestor whose
    /// `touch_handler` is `Some` and invoking them deepest-first
    /// until one returns `consumed: true`.
    pub touch_handler: Option<TouchHandler>,
    /// Author `on_wheel`, installed by `InputOps::install_wheel_handler`.
    /// The host hands every wheel, ctrl+wheel zoom and trackpad
    /// pinch / rotation under the pointer to the handlers on the path,
    /// deepest first, until one consumes it (`Host::deliver_wheel`).
    pub wheel_handler: Option<WheelHandler>,
    /// Author `on_file_drop`, installed by
    /// `InputOps::install_file_drop_handler`. The shell reports a file drag
    /// from outside the app (`Host::file_drag_over`, `file_dropped`,
    /// `file_drag_left`); the deepest node under the pointer with one hears
    /// it.
    pub file_drop_handler: Option<runtime_shared::FileDropHandler>,
    /// Author `on_hover`: `true` when the mouse enters this node or a
    /// descendant, `false` when it leaves. Driven by the host's hover
    /// tracking (`Host::refresh_hover`).
    pub hover_handler: Option<runtime_shared::HoverHandler>,
    /// A text field's focus notifier (`TextInputOps::set_text_input_focus_handler`):
    /// `true` when it takes keyboard focus, `false` when it loses it. Every
    /// focus change goes through `backend_impl::move_focus`, which calls it.
    pub focus_handler: Option<Rc<dyn Fn(bool)>>,
    /// A text field's cancelable `on_blur`: asked before a dismiss (a
    /// press outside, Escape, the handle's `blur()`) drops focus to
    /// nothing; `BlurOutcome::Keep` leaves the field focused
    /// (`backend_impl::dismiss_focus`).
    pub blur_handler: Option<runtime_shared::primitives::text_input::BlurHandler>,
    /// Author focus-within `on_focus` (`InputOps::install_focus_handler`):
    /// `true` when keyboard focus lands on this node or a descendant,
    /// `false` when it leaves that subtree. `backend_impl::move_focus`
    /// calls it.
    pub focus_within_handler: Option<runtime_shared::FocusWithinHandler>,
    /// A press inside this subtree leaves the focused field focused
    /// (`InputOps::mark_preserves_focus`): a combobox's option menu and its
    /// chevron, whose presses must not close-on-blur the menu they belong to.
    pub preserves_focus: bool,
    /// `view(focusable = …)` (`InputOps::set_focusable`): the view takes
    /// keyboard focus in the slot a text field uses
    /// (`WgpuBackend::focused_input`), is a tab stop, and a press on it
    /// focuses it. Its own-focus handler is `focus_handler`. Turned off
    /// while focused, it loses focus (`Host::drop_inert_focus`).
    pub focusable: bool,
    /// A focusable view's key and text handlers, run by the host's key
    /// dispatch and input-method commit while it holds focus.
    pub view_input: ViewInput,
    /// Set when this node is the root of a screen mounted into a
    /// `Navigator`. Forces the node to fill its navigator's rect
    /// regardless of what styles the screen author set on the
    /// outer view — matches the iOS / Android contract where a
    /// pushed VC fills the navigation controller's bounds. The
    /// flag is sticky across `apply_style` re-applies (theme
    /// swap, reactive style flips) so the fill survives.
    pub navigator_screen: bool,
    /// Identifier of the stack `Navigator` this screen belongs
    /// to. Lets the renderer find the navigator's chrome styles
    /// (header_style etc.) when painting the screen's header and
    /// lets the host's pointer dispatch route header-bar taps to
    /// the right `NavigatorControl` for `pop()` or open-drawer.
    /// `None` for screens of tab / drawer navigators (header
    /// chrome of those kinds is owned by the navigator itself,
    /// not the per-screen options shipped through `attach_initial`).
    ///
    /// Held as `Weak` to avoid a parent↔child Rc cycle: the
    /// navigator's `children` Vec already strongly owns this
    /// screen, so a strong back-pointer here would keep both
    /// alive forever — leaking the navigator's per-screen `scopes`
    /// (and every `StyleHandle` / theme-cohort entry inside them)
    /// past `release_screen` + `drop_subtree`.
    pub owning_navigator: Option<Weak<RefCell<NodeData>>>,
    /// Free-standing Taffy node used as a key into `TextStore`
    /// for this screen's header title buffer. Allocated when the
    /// screen has `ScreenOptions.title = Some(_)`. Not a child
    /// of any Taffy parent — pure handle storage so the renderer
    /// can fetch the pre-shaped glyph buffer each frame without
    /// reshaping.
    pub screen_title_layout: Option<LayoutNode>,
    /// Animated overrides for the framework's
    /// [`AnimatedValue`](runtime_shared::animation::AnimatedValue)
    /// system. Allocated lazily on first write — `None` for the
    /// 99% of nodes that aren't animated. See [`AnimatedOverrides`]
    /// for the per-property semantics.
    pub animated: Option<Box<AnimatedOverrides>>,
    /// How far a `Translate` keyboard avoider is lifted, in points (up is
    /// positive). Separate from `animated` so it composes with the
    /// author's own transform animations; the renderer, the hit test and
    /// `absolute_origin` all subtract it, so the lifted view takes taps
    /// where it is drawn.
    pub keyboard_lift: f32,
    /// The framework's accessibility prop bag for this node. wgpu
    /// has no real platform widget to attach a11y to, so the prop
    /// bag is stashed here verbatim and surfaced via
    /// [`WgpuBackend::dump_accessibility_tree_impl`](crate::WgpuBackend::dump_accessibility_tree_impl)
    /// for the host shell to project into the platform AX layer.
    ///
    /// See `docs/accessibility-design.md` §5 for the full design.
    /// `Clone`d in from the `a11y` parameter on each `create_*`;
    /// replaced wholesale by `update_accessibility_impl`. The
    /// default value matches `AccessibilityProps::default()` so
    /// pre-a11y call sites and existing tests that don't supply
    /// props still produce a valid (empty-prop) node.
    pub accessibility: AccessibilityProps,
    /// Default role inferred from the originating primitive's
    /// [`PrimitiveKind`](runtime_shared::accessibility::PrimitiveKind).
    /// `None` means "no default role" (View, ScrollView, Portal, …
    /// — primitives whose `default_role` returns `None`).
    ///
    /// Resolved role exposed in the semantics tree is
    /// `accessibility.role.or(inferred_role)`; the host shell never
    /// has to repeat the inference. Captured at `create_*` time
    /// (the kind doesn't change after construction); future
    /// `update_accessibility` calls only replace `accessibility`,
    /// not `inferred_role`.
    pub inferred_role: Option<Role>,
    /// A styled text's link handler (`TextOps::set_text_link_handler`):
    /// called with a link run's target when the run is clicked or tapped.
    /// Which run is under the pointer comes from the text layout
    /// (`TextStore::link_at`).
    pub link_handler: Option<Rc<dyn Fn(&str)>>,
    /// A text the reader may select and copy (`text(selectable = true)`,
    /// `TextOps::create_selectable_text`). A `user_select` style on it or
    /// an ancestor overrides it either way (see `crate::text_select`).
    pub selectable: bool,
    /// The static transform a `transform_transition` is tweening from,
    /// toward the current one (`render`), by the node's
    /// `AnimProperty::Transform` progress. `None` when the transform
    /// last changed without a transition.
    pub(crate) transform_from: Option<runtime_shared::transform_transition::FoldedTransform>,
}

impl NodeData {
    /// The static transform to draw at `now`: the current one, or partway
    /// from where a `transform_transition` started.
    pub(crate) fn drawn_transform(
        &self,
        animator: &crate::animation::Animator,
        now: crate::time::Instant,
    ) -> runtime_shared::transform_transition::FoldedTransform {
        let to = crate::style_convert::folded_transform(&self.render);
        match self.transform_from {
            Some(from) => {
                let key = crate::animation::TweenKey::new(self.layout, crate::animation::AnimProperty::Transform);
                from.lerp(to, animator.sample(key, 1.0, now))
            }
            None => to,
        }
    }

    /// The z this node sorts by among its siblings: an animated
    /// `ZIndex` while one has been written, else the last applied
    /// style's `stacking_z()` (`z_index`, else `1` for sticky, else
    /// `0`). Read from the stored style rather than cached, so a
    /// re-apply that drops `z_index` restores `0` with nothing to
    /// keep in sync, and sticky's raise can't disagree with an
    /// explicit `z_index`.
    pub fn effective_z(&self) -> f32 {
        if let Some(z) = self.animated.as_ref().and_then(|a| a.z_index) {
            return z;
        }
        self.style.as_ref().map_or(0.0, |s| s.stacking_z() as f32)
    }
}

/// Reorder `items` — siblings in tree order — into paint order:
/// ascending [`NodeData::effective_z`], ties in tree order (the shared
/// [`runtime_shared::style::z_paint_order`] rule). The renderer paints
/// in this order and every pointer hit-walk (`host.rs`) iterates it in
/// REVERSE, so where siblings overlap the one painted on top receives
/// the pointer. `node` projects an item to its node.
pub(crate) fn sort_into_paint_order<T>(items: &mut Vec<T>, node: impl Fn(&T) -> &WgpuNode) {
    if items.len() < 2 {
        return;
    }
    let zs: Vec<f32> = items.iter().map(|t| node(t).borrow().effective_z()).collect();
    let order = runtime_shared::style::z_paint_order(&zs);
    if order.iter().enumerate().all(|(pos, &i)| pos == i) {
        return;
    }
    let mut slots: Vec<Option<T>> = items.drain(..).map(Some).collect();
    items.extend(order.into_iter().map(|i| slots[i].take().expect("z_paint_order is a permutation")));
}

pub fn new_node(kind: NodeKind, layout: LayoutNode) -> WgpuNode {
    Rc::new(RefCell::new(NodeData {
        kind,
        layout,
        children: Vec::new(),
        navigator_screen: false,
        owning_navigator: None,
        screen_title_layout: None,
        style: None,
        render: RenderStyle::default(),
        state_setter: None,
        disabled: false,
        touch_handler: None,
        wheel_handler: None,
        file_drop_handler: None,
        hover_handler: None,
        focus_handler: None,
        blur_handler: None,
        focus_within_handler: None,
        preserves_focus: false,
        focusable: false,
        view_input: ViewInput::default(),
        animated: None,
        keyboard_lift: 0.0,
        accessibility: AccessibilityProps::default(),
        inferred_role: None,
        link_handler: None,
        selectable: false,
        transform_from: None,
    }))
}

/// Invoke the `on_scroll` callback (if any) registered on a
/// `NodeKind::ScrollView`. Call this *after* mutating `offset_x` /
/// `offset_y` from any of the host's scroll-driving paths (pan,
/// fling tick, springback, programmatic `scroll_to`). The callback
/// receives the current `(offset_x, offset_y)` in CSS-pixel /
/// point units \u{2014} same as web / iOS / Android.
///
/// Clones the `Rc` so the borrow on the node ends before the
/// callback runs (the callback may write a signal whose
/// subscribers reach back into the node tree).
pub(crate) fn fire_on_scroll(node: &WgpuNode) {
    let (cb, x, y) = {
        let n = node.borrow();
        match &n.kind {
            NodeKind::ScrollView {
                on_scroll: Some(cb),
                offset_x,
                offset_y,
                ..
            } => (cb.clone(), *offset_x, *offset_y),
            _ => return,
        }
    };
    cb(x, y);
}

/// A portal hidden because its screen is behind the one shown
/// (`PortalOps::set_portal_hidden`): neither drawn nor hit-tested.
pub(crate) fn is_hidden_portal(node: &WgpuNode) -> bool {
    matches!(&node.borrow().kind, NodeKind::Portal { hidden, .. } if hidden.get())
}

/// A node whose style says `display: none`: out of layout (Taffy), and
/// neither drawn, hit-tested nor in the accessibility tree. The style the
/// engine keeps on the node is the source, so there is no flag to drift.
pub(crate) fn is_display_none(node: &WgpuNode) -> bool {
    node.borrow().style.as_ref().is_some_and(|s| s.is_display_none())
}

/// A focusable view's handlers (`InputOps::install_key_handlers`,
/// `install_text_handler`), already flush-wrapped.
#[derive(Clone, Default)]
pub struct ViewInput {
    pub down: Option<runtime_shared::primitives::key::KeyDownHandler>,
    pub up: Option<runtime_shared::KeyUpHandler>,
    pub text: Option<runtime_shared::TextHandler>,
}
