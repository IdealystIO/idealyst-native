//! Native GTK4 backend.
//!
//! Implements [`runtime_shared::Backend`] over real GTK4 widgets so a
//! backend-agnostic idealyst app tree renders as native Linux UI. The
//! design goal is idealyst's core thesis: one author tree, native
//! output — not a GPU surface emulating widgets.
//!
//! ## Rendering model
//!
//! - **`view` / `pressable`** → [`view::IdealystView`], a hand-written
//!   `GtkWidget` subclass that paints background / gradient / border /
//!   rounded-clip via GSK render nodes in its `snapshot()`, reports its
//!   own Taffy size from `measure`, and allocates its children at their
//!   computed transforms in `size_allocate` (see [`view`] for why a
//!   `GtkFixed` subclass doesn't work here). Children are positioned
//!   absolutely from the Taffy layout pass (see [`transform`]). This is
//!   what lets the welcome scene's gradients, opacity, and per-frame
//!   scale/translate/color animations render natively and smoothly,
//!   without per-frame CSS reparsing.
//! - **`text`** → real [`gtk4::Label`] styled with Pango attributes
//!   (see [`text`]).
//! - **`button` / `text_input` / `toggle` / `slider` / …** → the
//!   corresponding real GTK widgets (`gtk::Button`, `gtk::Entry`,
//!   `gtk::Switch`, `gtk::Scale`), so they look and behave native.
//!
//! Layout is a Taffy pass ([`runtime_layout`]): `apply_style` pushes
//! flex/size/position into the tree, and [`LinuxBackend::run_layout`]
//! computes frames and writes each node's position + size into GTK. It
//! runs inside the root widget's `size_allocate` (installed as a
//! callback in [`LinuxBackend::finish`]) so the external layout engine
//! stays in step with GTK's own allocation cycle.
//!
//! ## Scope
//!
//! `view`, `text`, `icon`, layout, styling, and the animation fast-path
//! are fully implemented — enough to run the animated welcome app. `icon`
//! strokes/fills real Lucide glyph paths via GSK (see [`icon`]); its
//! stroke draw-on animation is the one gap (renders fully drawn).
//! `image` ([`image`]) renders a `gtk::Picture` with `object_fit` →
//! `content-fit` (local path / `data:` URI / `http(s)` via GIO).
//! `text_area` is a `GtkTextView` in a `GtkScrolledWindow` with an overlay
//! placeholder and a `min_rows`/`max_rows` autosize measure (see
//! [`text_area`]); author colours and font land on the inner view.
//! `portal` ([`portal`]) mounts a full-viewport flex container into a
//! window-level `gtk::Overlay`; viewport placements are fully placed,
//! anchored placement is a documented gap (no per-frame scheduler on the
//! GTK host). `virtualizer` ([`virtualizer`]) is a windowed
//! `gtk::ScrolledWindow` list — only viewport+overscan cells are realized
//! and recycled; an `ItemSize::Measured` row is measured on mount and
//! respaced to its rendered size (see the virtualizer module docs). `navigator` /
//! `external` remain placeholders (they render a labeled placeholder
//! rather than panicking); fleshing those out is follow-on work for a
//! general-purpose GTK backend, not needed by the welcome scene.
//!
//! ## App-level input and situation
//!
//! The app-wide keyboard (`app_keys.rs`) and pointer (`app_pointer.rs` —
//! buttons, movement, wheel, cursor hiding) are capture-phase controllers
//! on the host window, so they hear input whichever widget has focus or
//! sits under the pointer. Pointer lock works on GDK's X11 backend only
//! (`x11_lock.rs`: confined grab + warp-to-centre); on Wayland GTK4
//! exposes no way to lock, so a request is reported refused. Focus,
//! visibility, reduce motion and the pointer kind are observed by
//! [`app_situation`]. The `user_activity()` heartbeat is one more
//! capture-phase controller on the host window ([`user_activity`]),
//! observe-only and always installed. The pure translation rules live in
//! `keymap.rs` / `pointer_policy.rs`, testable on any host.
//!
//! ## Debugging layout
//!
//! Set `IDEALYST_GTK_DUMP_LAYOUT=1` to have every
//! [`LinuxBackend::run_layout`] pass print one line per node: the Taffy
//! frame, GTK's *actual* allocation, whether the widget is mapped, and
//! its GTK parent. The Taffy frame and the GTK allocation are separate
//! facts, and nearly every rendering bug found so far has been a
//! disagreement between them — a node laid out at 1024x2886 but showing
//! `ALLOC=0x0 map=false par_gtk=None` was never parented; one showing a
//! correct frame with `ALLOC=0x0` was allocated from a stale cached
//! measure or a zero minimum. That single view is what turned "the page
//! is blank" into a specific line of code, twice.
//!
//! ## Threading
//!
//! GTK4 is single-threaded — every method here runs on the GTK main
//! thread (the host mounts + drives the tree there). The scheduler in
//! the companion `host-gtk` crate dispatches all framework callbacks on
//! that same thread, so no cross-thread synchronization is needed.
//!
//! ## Build gating
//!
//! The lib body is gated on `cfg(target_os = "linux")`. On macOS /
//! Windows hosts the crate compiles to an empty rlib so workspace
//! builds don't pull `gtk4` into the dep graph.

#![cfg(target_os = "linux")]

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;

use gtk4::pango::prelude::*;
use gtk4::prelude::*;

use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::animation::AnimProp;
use runtime_shared::assets::{
    AssetId, AssetSource, AssetTag, SystemFallback, TypefaceFace, TypefaceId,
};
use runtime_shared::{Length, Overflow, Tokenized};
use runtime_shared::{Action, Color, ColorScheme, Platform, PointerEvents, StyleRules};
use runtime_layout::{AvailableSpace, LayoutNode, LayoutTree, Size};

mod app_keys;
mod app_pointer;
pub mod app_situation;
mod border_stroke;
mod button;
mod color;
mod cursor;
mod file_drop;
#[doc(hidden)]
pub mod focus_view;
mod fonts;
mod gl_loader;
mod graphics;
mod gradient;
mod handles;
mod image;
mod image_load;
// Diagnostic surfaces, reachable ONLY through the Robot bridge — which release
// builds never start. Gated so they are not compiled into one either: the
// render-node walk, the PNG encode path and their `NativeNode` machinery are
// pure dev weight in a shipped app. The `caps` methods that expose them fall
// back to the trait defaults (`supports_* -> false`) when the feature is off,
// which is the honest answer for a build that cannot serve them.
#[cfg(feature = "robot")]
mod introspect;
mod portal;
#[cfg(feature = "robot")]
mod screenshot;
mod states;
mod sticky;
mod touch;
mod virtualizer;
mod icon;
mod keymap;
mod live;
mod pointer_policy;
mod x11_lock;
mod text;
mod text_area;
mod transform;
pub mod user_activity;
mod view;

use transform::NodeTransform;
pub use view::IdealystView;
/// The `icon` primitive's widget, for tests that read its paint colour back
/// (`tests/glyph_tint.rs`).
#[doc(hidden)]
pub use icon::IdealystIcon;
use view::{BorderPaint, PaintModel};

/// Re-exported so downstream crates (`host-gtk`, integration tests) can
/// name GTK types without pinning their own, necessarily-identical,
/// `gtk4` version — two `gtk4` majors in one binary would be two sets of
/// incompatible GObject wrappers over the same C library.
pub use gtk4;

/// Build the `graphics` primitive's `GtkGLArea` in isolation, for tests
/// that need a live `GlTarget` without standing up a whole render tree.
/// Exercises the real `on_ready` wiring — same function the backend's
/// `create_graphics` calls.
#[doc(hidden)]
pub fn build_gl_area_for_test(
    on_ready: runtime_shared::primitives::graphics::OnReady,
    on_resize: runtime_shared::primitives::graphics::OnResize,
    on_lost: runtime_shared::primitives::graphics::OnLost,
) -> gtk4::Widget {
    graphics::build_gl_area(on_ready, on_resize, on_lost)
}



// Post-dispatch flush-hook slot (the flush driver). `pub` — the fire
// sites live in the host shell's scheduler; no-op default.
pub mod dispatch_hook;

/// `runtime_scene::Host` + the capability traits on [`LinuxBackend`],
/// plus the boot entry and flush driver.
pub mod newcore;

// =========================================================================
// Node
// =========================================================================

/// Backend handle for a mounted GTK widget. Holds a strong ref to the
/// widget; cloning shares the underlying GObject reference, matching
/// framework `Clone` semantics.
#[derive(Clone)]
pub struct LinuxNode {
    pub(crate) id: u64,
    pub(crate) widget: gtk4::Widget,
}

/// A pressable's author a11y on its GTK accessible — the same contract as
/// web (`aria-label` / `title`), UIKit and AppKit: `label` is the
/// accessible name Orca announces (a glyph-only button's `"⌫"` read as
/// "Backspace"), `hint` the description. A field that was never set is left
/// alone and one that is cleared goes back to GTK's own value (see
/// [`clear_authored`]).
///
/// The checked state and expanded state are written or reset on every call,
/// since `A11yOps::update_accessibility` delivers their changes.
///
/// Not `hidden`: GTK owns `GTK_ACCESSIBLE_STATE_HIDDEN` and rewrites it
/// from widget visibility on every map/unmap, so a value written here
/// would not survive the first show.
pub(crate) fn apply_pressable_a11y(widget: &gtk4::Widget, a11y: &AccessibilityProps) {
    use gtk4::accessible::{Property, State};
    use runtime_shared::accessibility::{AccessibilityTraits, CheckedState};
    match a11y.label.as_deref() {
        Some(label) => {
            widget.update_property(&[Property::Label(label)]);
            mark_authored(widget, AUTHORED_LABEL_KEY);
        }
        None => clear_authored(widget, AUTHORED_LABEL_KEY),
    }
    match a11y.hint.as_deref() {
        Some(hint) => {
            widget.update_property(&[Property::Description(hint)]);
            mark_authored(widget, AUTHORED_HINT_KEY);
        }
        None => clear_authored(widget, AUTHORED_HINT_KEY),
    }
    let checked = match a11y.checked_state() {
        Some(CheckedState::Unchecked) => Some(gtk4::AccessibleTristate::False),
        Some(CheckedState::Checked) => Some(gtk4::AccessibleTristate::True),
        Some(CheckedState::Mixed) => Some(gtk4::AccessibleTristate::Mixed),
        None => None,
    };
    match checked {
        Some(checked) => widget.update_state(&[State::Checked(checked)]),
        None => widget.reset_state(gtk4::AccessibleState::Checked),
    }
    let expanded = if a11y.traits.contains(AccessibilityTraits::EXPANDED) {
        Some(true)
    } else if a11y.traits.contains(AccessibilityTraits::COLLAPSED) {
        Some(false)
    } else {
        None
    };
    widget.update_state(&[State::Expanded(expanded)]);
    // A toggle button's on / off (web `aria-pressed`).
    if a11y.traits.contains(AccessibilityTraits::PRESSED) {
        widget.update_state(&[State::Pressed(gtk4::AccessibleTristate::True)]);
    } else if a11y.traits.contains(AccessibilityTraits::UNPRESSED) {
        widget.update_state(&[State::Pressed(gtk4::AccessibleTristate::False)]);
    } else {
        widget.reset_state(gtk4::AccessibleState::Pressed);
    }
}

/// Widget-data keys recording that the author's `label` / `hint` is on the
/// accessible.
const AUTHORED_LABEL_KEY: &str = "idealyst-a11y-label";
const AUTHORED_HINT_KEY: &str = "idealyst-a11y-hint";

fn mark_authored(widget: &gtk4::Widget, key: &str) {
    // SAFETY: each key is only ever stored and taken as `()`.
    unsafe { widget.set_data(key, ()) };
}

/// Undo an authored label or hint, if there is one. Resetting is not enough
/// where GTK writes the same property from the widget's content: a `GtkLabel`
/// names itself after its text and a `GtkPicture` describes itself with its
/// alternative text, both only when that content changes, so it is written
/// back here.
fn clear_authored(widget: &gtk4::Widget, key: &str) {
    use gtk4::accessible::Property;
    // SAFETY: see `mark_authored`.
    if unsafe { widget.steal_data::<()>(key) }.is_none() {
        return;
    }
    if key == AUTHORED_LABEL_KEY {
        widget.reset_property(gtk4::AccessibleProperty::Label);
        if let Some(label) = widget.downcast_ref::<gtk4::Label>() {
            widget.update_property(&[Property::Label(&label.text())]);
        }
    } else {
        widget.reset_property(gtk4::AccessibleProperty::Description);
        if let Some(alt) = widget.downcast_ref::<gtk4::Picture>().and_then(|p| p.alternative_text()) {
            widget.update_property(&[Property::Description(&alt)]);
        }
    }
}

/// Name of a pressable's activation `GestureClick`, so the press-state
/// gesture `states::attach` adds beside it can find it and join its group.
pub(crate) const PRESS_GESTURE_NAME: &str = "idealyst-press";

/// The GTK role for a pressable, where it differs from the generic one. GTK
/// reads `accessible-role` once at construction, so this is decided before
/// the widget exists.
pub(crate) fn pressable_gtk_role(a11y: &AccessibilityProps) -> gtk4::AccessibleRole {
    use runtime_shared::accessibility::{AccessibilityTraits, Role};
    match a11y.role {
        Some(Role::Checkbox) => gtk4::AccessibleRole::Checkbox,
        Some(Role::RadioButton) => gtk4::AccessibleRole::Radio,
        Some(Role::Switch) => gtk4::AccessibleRole::Switch,
        _ if a11y.traits.intersects(AccessibilityTraits::PRESSED | AccessibilityTraits::UNPRESSED) => {
            gtk4::AccessibleRole::ToggleButton
        }
        _ => gtk4::AccessibleRole::Button,
    }
}


impl std::fmt::Debug for LinuxNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinuxNode")
            .field("id", &self.id)
            .field("widget_type", &self.widget.type_().name())
            .finish()
    }
}

impl LinuxNode {
    /// Stable per-node id. SDK scene-`Registry` leaves that keep an
    /// imperative-ops table (video play/pause/seek, etc.) key it on this.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The wrapped GTK widget. SDK leaves reach their native widget
    /// (the `gtk::Video`, `gtk::Picture`, …) back through this to run
    /// imperative ops or read intrinsic size.
    pub fn widget(&self) -> &gtk4::Widget {
        &self.widget
    }
}

/// Per-image-node load state — see [`LinuxBackend::image_nodes`].
#[derive(Default)]
struct ImageNodeState {
    /// Last resolved outcome, replayed when a handler installs late.
    outcome: Option<image::ImageOutcome>,
    /// The node's current `src` + load generation: skips the vocabulary's
    /// redundant same-`src` write and discards superseded remote loads.
    slot: image_load::LoadSlot,
    on_load: Option<runtime_shared::primitives::image::ImageLoadHandler>,
    on_error: Option<runtime_shared::primitives::image::ImageErrorHandler>,
}

/// Which handler `settle_image` decided to call, lifted out of the
/// backend borrow so the call itself happens with no borrow held.
enum ImageFire {
    Load(runtime_shared::primitives::image::ImageLoadHandler, f32, f32),
    Error(runtime_shared::primitives::image::ImageErrorHandler),
}

/// What framework primitive a node is — drives per-kind styling
/// (paint model for views, Pango attrs for text) + animation dispatch.
#[derive(Clone, Copy, PartialEq, Eq)]
enum NodeKind {
    View,
    Pressable,
    Text,
    Other,
    /// A reactive anchor (`Host::create_anchor`) or presence placeholder:
    /// an `IdealystView` on a `runtime_layout` contents node. See
    /// [`LinuxBackend::create_anchor_impl`].
    Anchor,
}

/// Per-node backend state. Transform is split static/animated so a
/// restyle can't clobber an in-flight animation (see [`transform`]).
/// What a node DECLARES for each inheritable text property. `None` means "says
/// nothing", which is what lets a descendant look further up the chain.
#[derive(Clone, Debug, Default, PartialEq)]
struct OwnText {
    color: Option<[f32; 4]>,
    family: Option<String>,
    size_px: Option<f32>,
    weight: Option<runtime_shared::FontWeight>,
    italic: Option<bool>,
}

impl OwnText {
    /// Whether this node declares nothing at all — the common case, and the
    /// cheap early-out when walking the chain.
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

struct NodeState {
    widget: gtk4::Widget,
    layout: LayoutNode,
    kind: NodeKind,
    /// Taffy frame `(x, y, w, h)` in parent-local px, filled by `finish`.
    frame: (f32, f32, f32, f32),
    /// Offset added to this node's Taffy origin whenever `frame` is written.
    /// Non-zero only on a detached subtree root that a container places
    /// itself (a virtualizer row's slot, see [`LinuxBackend::place_detached_root`]):
    /// Taffy frames such a root at `(0, 0)`, and since a `GtkFixed` parent
    /// takes its child's position from the child transform `frame` feeds,
    /// every layout pass would otherwise move the row back to the origin.
    detached_origin: (f32, f32),
    transform: NodeTransform,
    static_opacity: f32,
    anim_opacity: Option<f32>,
    /// Sibling stacking value: `StyleRules::stacking_z()` on every style
    /// application, animated `ZIndex` in the same units. Siblings stack in
    /// `z_paint_order` — see [`LinuxBackend::reorder_siblings`].
    z: f32,
    /// The highest `z` among this node's children as of the last restack
    /// or append (an upper bound once a child leaves): a child appended at
    /// or above it already belongs last, so `insert` restacks only below it.
    child_z_max: f32,
    /// Resolved text style (text nodes only).
    text: text::TextPaint,
    /// The inheritable properties this node DECLARES — the cascade source for
    /// descendants that declare none. Recorded for every kind, because a plain
    /// `view` is the usual place an author sets the colour and font that its
    /// text and icons are meant to pick up.
    own_text: OwnText,
    /// Box paint for a text leaf — background / gradient / border / radius.
    ///
    /// Held on the node because the PARENT paints it (a `GtkLabel` is final in
    /// GTK4 and a leaf has no `IdealystView` of its own), and `apply_style`
    /// runs BEFORE `insert` — so at style time there is usually no parent to
    /// push it to yet. Recorded here and pushed whenever the parent becomes
    /// known.
    text_box: view::PaintModel,
}

// =========================================================================
// Style → paint-model helpers (free fns; the unit-testable pieces live
// in the `view` / `gradient` / `color` / `transform` modules).
// =========================================================================

/// Whether a widget event is a real user interaction rather than teardown
/// noise.
///
/// GTK moves focus out of a subtree it is destroying, which fires
/// `EventControllerFocus::leave` on the way down. Delivering that to the
/// author is not just redundant — it is a CRASH: the component's reactive
/// scope is already dropped, so the handler touches a freed signal and the
/// world aborts with `stale-signal-handle` (and because the callback runs in
/// a non-unwinding GTK trampoline, it aborts rather than unwinds).
///
/// A widget with no root is not in a window, so it has no focus to lose and
/// no user could have typed in it. That is the distinction: a real blur
/// happens to a widget that is still on screen.
fn is_live_interaction(widget: &impl IsA<gtk4::Widget>) -> bool {
    widget.as_ref().root().is_some()
}

/// Stands for a node's class while `apply_native_widget_css` writes its
/// rules; replaced by the class that carries the rules' hash. Not a valid
/// CSS identifier start, so it can't collide with anything in the rules.
const CSS_CLASS_HOLE: &str = "\u{1}class\u{1}";

/// `[f32; 4]` straight-sRGB → a CSS `rgba()` GTK's parser accepts.
fn css_rgba(c: [f32; 4]) -> String {
    format!(
        "rgba({},{},{},{})",
        (c[0] * 255.0).round() as u8,
        (c[1] * 255.0).round() as u8,
        (c[2] * 255.0).round() as u8,
        c[3]
    )
}

fn len_px(t: &Option<Tokenized<Length>>) -> f32 {
    match t.as_ref().map(|x| x.resolve()) {
        Some(Length::Px(v)) => v,
        _ => 0.0,
    }
}

/// A corner radius for [`PaintModel`], where `Full` stays unbounded.
///
/// The paint model is built at style time, before the widget has a size, but
/// `view::clamp_radius` re-clamps to half the shorter side on EVERY snapshot.
/// Handing it infinity therefore yields a true pill at whatever size the box
/// turns out to be, and keeps following it across resizes — which the old
/// `999` sentinel silently stopped doing above a 1998px box.
fn radius_px(t: &Option<Tokenized<Length>>) -> f32 {
    match t.as_ref().map(|x| x.resolve()) {
        Some(Length::Px(v)) => v,
        Some(Length::Full) => f32::INFINITY,
        _ => 0.0,
    }
}

fn f32_of(t: &Option<Tokenized<f32>>) -> f32 {
    t.as_ref().map(|x| x.resolve()).unwrap_or(0.0)
}

fn color_of(t: &Option<Tokenized<Color>>) -> [f32; 4] {
    t.as_ref()
        .map(|x| color::to_srgb(&x.resolve()))
        .unwrap_or([0.0, 0.0, 0.0, 0.0])
}

fn build_border(s: &StyleRules) -> Option<BorderPaint> {
    let widths = [
        f32_of(&s.border_top_width),
        f32_of(&s.border_right_width),
        f32_of(&s.border_bottom_width),
        f32_of(&s.border_left_width),
    ];
    if widths.iter().all(|w| *w <= 0.0) {
        return None;
    }
    Some(BorderPaint {
        widths,
        colors: [
            color_of(&s.border_top_color),
            color_of(&s.border_right_color),
            color_of(&s.border_bottom_color),
            color_of(&s.border_left_color),
        ],
        style: s.border_style.unwrap_or_default(),
    })
}

/// Give the app window a deterministic canvas instead of letting the
/// user's desktop GTK theme show through.
///
/// A `GtkWindow` paints the *system theme's* background by default, so
/// on a dark desktop every region the app doesn't paint itself came out
/// dark — under a light-themed app that meant dark text on a dark band
/// (the website's mid-page sections). The same author tree looked
/// different on two Linux machines purely because their GTK themes
/// differed, which is exactly what the framework's one-tree/every-
/// backend thesis rules out.
///
/// White is only the value before a theme speaks — it matches the canvas
/// every other backend effectively provides for an app that sets no root
/// background: the browser's default `<body>` on web and SSR. Once the
/// app installs a theme, `idea-theme` routes the host-surface token
/// through `AppEnvOps::set_app_background`, and
/// [`LinuxBackend::set_app_background_impl`] re-points the provider
/// returned here. That call is what keeps the canvas in step with a
/// Light/Dark swap; without it a dark app rendered light-on-dark text
/// over a white page.
///
/// Deliberately NOT keyed to `caps::AppEnvOps::color_scheme`: that reports the
/// *system* preference, apps are free to ignore it (the website hard-
/// codes its light theme), and keying the canvas to the desktop would
/// reintroduce the very "same app, different machine" divergence this
/// removes. The app's own theme is the authority, not the desktop's.
/// Scoped to a CSS class on the window so the provider can't leak into
/// unrelated widgets.
fn install_canvas_background(window: &gtk4::Window) -> gtk4::CssProvider {
    const CANVAS_CLASS: &str = "idealyst-canvas";
    let provider = gtk4::CssProvider::new();
    provider.load_from_data(&canvas_css(CANVAS_DEFAULT));
    gtk4::style_context_add_provider_for_display(
        &gtk4::prelude::WidgetExt::display(window),
        &provider,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    if !window.has_css_class(CANVAS_CLASS) {
        window.add_css_class(CANVAS_CLASS);
    }
    provider
}

/// The native control sizes macOS uses (`NSControlSize::Small` / `Regular`): 16
/// and 32 px. GTK's spinner is 16 px natively; the size request raises the
/// measured size for `Large`.
fn activity_indicator_side(size: runtime_shared::primitives::activity_indicator::ActivityIndicatorSize) -> i32 {
    match size {
        runtime_shared::primitives::activity_indicator::ActivityIndicatorSize::Small => 16,
        runtime_shared::primitives::activity_indicator::ActivityIndicatorSize::Large => 32,
    }
}

impl LinuxBackend {
    /// Re-point the app canvas at the theme's host-surface colour.
    ///
    /// Every other windowing backend (macOS, Windows, web, SSR) implements
    /// `AppEnvOps::set_app_background`; GTK did not, so it silently kept the
    /// hardcoded white [`CANVAS_DEFAULT`] forever. `idea-theme` calls this on
    /// EVERY theme install and swap precisely so native backends repaint, and
    /// the miss was invisible in a light theme — white canvas under a light
    /// app looks right. Switch the app to a dark theme and every region the
    /// author does not paint (the whole page background, the gutters) stayed
    /// white behind light-on-dark text, which is unreadable.
    ///
    /// The token's resolved value is applied directly: unlike web there is no
    /// `var(--…)` indirection to re-resolve, which is exactly why the caller
    /// re-invokes this on each swap.
    /// The app canvas's current stylesheet, for tests and parity tooling.
    ///
    /// Robot-gated with the rest of the diagnostic surface: the canvas colour
    /// is not something a release app needs to read back.
    #[cfg(feature = "robot")]
    pub fn canvas_css_for_test(&self) -> Option<String> {
        self.canvas_provider.as_ref().map(|p| p.to_str().to_string())
    }

    pub(crate) fn set_app_background_impl(
        &mut self,
        color: &runtime_shared::Tokenized<runtime_shared::Color>,
    ) {
        let rgba = color::to_srgb(&color.resolve());
        if let Some(provider) = &self.canvas_provider {
            provider.load_from_data(&canvas_css(rgba));
        }
    }
}

/// The canvas colour before any theme has spoken: white, matching the
/// browser's default `<body>` — see [`install_canvas_background`].
const CANVAS_DEFAULT: [f32; 4] = [1.0, 1.0, 1.0, 1.0];

/// The one-rule stylesheet backing the app canvas.
pub(crate) fn canvas_css(rgba: [f32; 4]) -> String {
    let [r, g, b, a] = rgba;
    format!(
        ".idealyst-canvas {{ background-color: rgba({}, {}, {}, {a}); }}",
        (r * 255.0).round() as u8,
        (g * 255.0).round() as u8,
        (b * 255.0).round() as u8,
    )
}

/// The `GtkFixed` document inside a `scroll_view`'s `GtkScrolledWindow`
/// — where its framework children are parented.
///
/// **Not** simply `scrolled.child()`: `GtkScrolledWindow` auto-wraps a
/// child that doesn't implement `GtkScrollable` (a `GtkFixed` doesn't)
/// in a `GtkViewport`, so `child()` hands back the viewport and a direct
/// `downcast::<GtkFixed>()` fails silently — every child inserted into a
/// `scroll_view` would be **dropped from the widget tree**: laid out
/// correctly by Taffy, never parented, never allocated (0×0), never
/// mapped. Handles both shapes so it can't regress if GTK stops
/// wrapping (or we later use a scrollable document widget).
fn scroll_document(scrolled: &gtk4::ScrolledWindow) -> Option<gtk4::Fixed> {
    let child = scrolled.child()?;
    if let Ok(fixed) = child.clone().downcast::<gtk4::Fixed>() {
        return Some(fixed);
    }
    child
        .downcast::<gtk4::Viewport>()
        .ok()?
        .child()?
        .downcast::<gtk4::Fixed>()
        .ok()
}

/// Size to allocate a leaf child: the Taffy frame the layout pass
/// recorded for it, else the widget's own intrinsic measure.
///
/// Exists because a leaf's *natural* measure is the wrong answer once
/// Taffy has framed it. A wrapping `GtkLabel` reports its whole paragraph
/// on one line as its natural width, so allocating that ignores the width
/// Taffy assigned and defeats wrapping entirely. `None` means Taffy never
/// framed this widget (e.g. it hangs off a `ScrolledWindow` rather than
/// an [`IdealystView`]) — then its own measure is the best available
/// answer.
pub(crate) fn leaf_alloc_size(
    framed: Option<(i32, i32)>,
    intrinsic: impl FnOnce() -> (i32, i32),
) -> (i32, i32) {
    framed.unwrap_or_else(intrinsic)
}

/// Taffy measure function for an arbitrary wrapped GTK widget — the
/// intrinsic size a scene-`Registry` leaf reports to layout. Same
/// shape as [`text::measure`] but for any `gtk::Widget` (Picture, Video,
/// Label, …): natural width unconstrained, then height for that width.
/// GDK keyval → the framework's spec key name.
///
/// The vocabulary is the DOM's `KeyboardEvent.key` (see
/// `runtime_shared::primitives::key`), so author code that checks
/// `"Enter"` or `"ArrowDown"` reads identically on every backend. Named
/// keys are mapped explicitly; anything else falls back to the character
/// the keyval produces, which is what the DOM reports for printable keys.
/// Warn once per portal, on the layout beat.
///
/// These fire from the layout pass, which runs every frame while a popover is
/// open — an unguarded `eprintln!` here emitted 1623 lines in a few seconds of
/// one open menu. Once per portal is enough to diagnose and cheap enough to
/// leave in dev builds.
#[cfg(debug_assertions)]
fn warn_once_portal(portal_id: u64, msg: std::fmt::Arguments<'_>) {
    use std::cell::RefCell;
    use std::collections::HashSet;
    thread_local! {
        static WARNED: RefCell<HashSet<u64>> = RefCell::new(HashSet::new());
    }
    WARNED.with(|w| {
        if w.borrow_mut().insert(portal_id) {
            eprintln!("[backend-linux] anchored portal {portal_id}: {msg}");
        }
    });
}

fn key_name(keyval: gtk4::gdk::Key) -> String {
    // Named (non-printing) keys come from the pure keysym table shared
    // with the app-level keyboard sink (`keymap::named_key`), so a focused
    // input's `on_key_down` and an app key listener name a key the same way.
    if let Some(named) = keymap::named_key(gtk4::glib::translate::IntoGlib::into_glib(keyval)) {
        return named.to_string();
    }
    keyval
        .to_unicode()
        .map(|c| c.to_string())
        // No character and no name: report the GDK name rather than an empty
        // string, so an unhandled key is diagnosable instead of invisible.
        .unwrap_or_else(|| keyval.name().map(|n| n.to_string()).unwrap_or_default())
}

/// The `GtkTextView` inside a `text_area` node (its widget is the
/// `GtkScrolledWindow` around it). `None` for any other node — a
/// `scroll_view` is also a `GtkScrolledWindow`, but around a `GtkFixed`.
pub(crate) fn text_area_view(widget: &gtk4::Widget) -> Option<gtk4::TextView> {
    widget
        .downcast_ref::<gtk4::ScrolledWindow>()?
        .child()?
        .downcast::<gtk4::TextView>()
        .ok()
}

fn widget_measure(
    widget: &gtk4::Widget,
    known: Size<Option<f32>>,
    available: Size<AvailableSpace>,
) -> Size<f32> {
    // Margins carry this leaf's padding and GTK reports them as part of
    // the measured size; Taffy wants content and re-adds padding itself.
    // See the note in `text::measure` — same double-count either way.
    let (mx, my) = widget_margins(widget);
    let (wmin, wnat, _, _) = widget.measure(gtk4::Orientation::Horizontal, -1);
    let (wmin, wnat) = ((wmin - mx).max(0), (wnat - mx).max(0));
    let width = known.width.unwrap_or_else(|| match available.width {
        AvailableSpace::Definite(aw) => (wnat as f32).min(aw),
        _ => wnat as f32,
    });
    // Height must be measured at a width the widget can actually take —
    // GTK warns ("Trying to measure GtkLabel for width of 0, but it
    // needs at least N") and returns junk when asked for less than its
    // minimum, and Taffy legitimately probes with a 0 width while
    // resolving flex minimums. Same clamp as `text::measure`.
    // `+ mx` puts the value back into GTK's margin-inclusive terms.
    let for_size = if width >= 1.0 {
        (width.round() as i32).max(wmin) + mx
    } else {
        -1
    };
    let (_hmin, hnat, _, _) = widget.measure(gtk4::Orientation::Vertical, for_size);
    Size {
        width,
        height: known.height.unwrap_or((hnat - my).max(0) as f32),
    }
}

/// Total horizontal and vertical margin on a widget, as `(mx, my)`.
///
/// A leaf's author padding lives in its GTK margins (`apply_style` step
/// 1a), and `gtk_widget_measure` folds margins into every size it
/// reports. Any code converting between GTK's margin-inclusive sizes and
/// Taffy's content-box sizes has to go through this.
pub(crate) fn widget_margins(widget: &gtk4::Widget) -> (i32, i32) {
    (
        widget.margin_start() + widget.margin_end(),
        widget.margin_top() + widget.margin_bottom(),
    )
}

fn build_paint_model(s: &StyleRules) -> PaintModel {
    PaintModel {
        background: s.background.as_ref().map(|c| color::to_srgb(&c.resolve())),
        gradient: s.background_gradient.as_ref().map(gradient::resolve),
        // GSK corner order: top-left, top-right, bottom-right, bottom-left.
        radius: [
            radius_px(&s.border_top_left_radius),
            radius_px(&s.border_top_right_radius),
            radius_px(&s.border_bottom_right_radius),
            radius_px(&s.border_bottom_left_radius),
        ],
        border: build_border(s),
        overflow_hidden: matches!(s.overflow, Some(Overflow::Hidden)),
    }
}

// =========================================================================
// Backend
// =========================================================================

/// A registered `position: sticky` node.
#[derive(Clone, Copy, Debug, PartialEq)]
struct StickyEntry {
    /// The enclosing `scroll_view` it pins inside — `None` until
    /// resolved. Deliberately NOT resolved at registration time:
    /// realize applies a node's style BEFORE inserting it into its
    /// parent, so at `apply_style` the node has no ancestry at all
    /// (observed: `node 247 is Sticky, enclosing_scroll=None
    /// parent=None`). Resolved on the first
    /// [`LinuxBackend::update_sticky`] after the tree is assembled.
    scroll: Option<u64>,
    /// Per-edge pin thresholds in px (`top` / `left` / `bottom` /
    /// `right`); an unset edge doesn't pin. Resolved once per restyle
    /// by the shared `StickyInsets::from_style`.
    insets: runtime_shared::sticky::StickyInsets,
}

pub struct LinuxBackend {
    pub(crate) host_window: gtk4::Window,
    /// The CSS provider backing the app canvas, kept so the theme can
    /// re-point it. See [`install_canvas_background`] / `set_app_background`.
    canvas_provider: Option<gtk4::CssProvider>,
    next_id: u64,
    pub(crate) layout: LayoutTree,
    nodes: HashMap<u64, NodeState>,
    /// parent id → child ids in tree (append) order — the tie order for
    /// z restacking.
    children: HashMap<u64, Vec<u64>>,
    /// child id → parent id (for locating siblings on z change).
    parent_of: HashMap<u64, u64>,
    /// Event controllers the `text_input` path attaches (focus / key), kept so
    /// teardown can unhook them.
    ///
    /// Same hazard `states::StateControllers` documents: GTK emits focus-leave
    /// while the framework unparents a focused widget, i.e. AFTER the author's
    /// scope may be gone, and the resulting write through a freed signal slot
    /// aborts inside a non-unwinding GObject trampoline. Removing the
    /// controller stops delivery at the source.
    input_controllers: HashMap<u64, Vec<gtk4::EventController>>,
    /// Per-node CSS providers for widgets GTK paints ITSELF (`GtkEntry`,
    /// `GtkTextView`) and `button`s. See `apply_native_widget_css`.
    native_css: HashMap<u64, gtk4::CssProvider>,
    /// Spinners by node id: whether each one's tint is its `color` prop or
    /// its own style's `color` (`runtime_shared::glyph_tint`), painted by
    /// `set_spinner_tint`. Icons keep the same rule through
    /// `IdealystIcon::has_explicit_color` and `own_text.color`, because
    /// their default is the ambient text colour, which changes without a
    /// style apply of their own.
    glyph_tints: runtime_shared::GlyphTints<u64>,
    /// What live setters write through (`live.rs`).
    live: live::LiveState,
    /// Per-control re-entrancy guards (`text_input`, `text_area`, `toggle`,
    /// `slider`): set while the backend writes the widget's value, so the
    /// widget's change signal does not call the author back with the value
    /// they just set (see `update_text_input_value`). GTK fires `changed` /
    /// `notify::state` / `value-changed` for programmatic writes too; web
    /// (`input.value = …`), AppKit and UIKit do not — the guard is what makes
    /// this backend report USER edits only, like the others.
    echo_guards: HashMap<u64, Rc<std::cell::Cell<bool>>>,
    /// The last `StyleRules` applied to each natively-painted control
    /// (`text_input`, `text_area`), so `apply_native_widget_css` can be
    /// re-run once the node has ancestors to inherit colour and font from.
    /// The vocabulary styles a node BEFORE inserting it, so the first pass
    /// always resolves the cascade against an empty ancestor chain.
    native_styles: HashMap<u64, Rc<StyleRules>>,
    /// Per-`text_area` measure state (declared font + content-dirty flag).
    /// See `text_area.rs`.
    text_areas: HashMap<u64, text_area::TextAreaState>,
    /// Temp font files kept alive for the process (Pango reads lazily).
    _font_files: Vec<PathBuf>,
    /// The framework root node id, captured on first `finish`. Lets the
    /// host re-run the layout pass ([`LinuxBackend::relayout`]) after the
    /// window is actually sized — `mount`'s single `finish` runs while
    /// the window allocation is still 0.
    root_id: Option<u64>,
    /// Weak self-reference, set by the host after wrapping the backend in
    /// `Rc<RefCell<..>>`. Node handles (see [`handles`]) carry a clone so
    /// per-frame animation writes can reach back into the backend.
    self_ref: std::rc::Weak<std::cell::RefCell<LinuxBackend>>,
    /// `position: sticky` nodes → the scroll node they pin inside and
    /// their `top` threshold. Populated by `apply_style`; consumed by
    /// [`LinuxBackend::update_sticky`] on scroll and after each layout.
    sticky_nodes: HashMap<u64, StickyEntry>,
    /// Last window size handed to `runtime_shared::set_viewport_size`, so
    /// [`run_layout`](Self::run_layout) only schedules a publish when the
    /// size actually changed. See there for why it's deferred.
    published_viewport: (f32, f32),
    /// Node ids of portal containers, which are NOT real children of the
    /// element that declared them: they mount themselves into the window
    /// overlay and are their own detached Taffy roots. [`insert`] consults
    /// this to SKIP them — see there for the bug that made it necessary.
    ///
    /// No matching guard is needed in `clear_children` / `remove_child`:
    /// because the insert was skipped, a portal never lands in `children`
    /// or in the parent's GTK child list, so those paths already miss it.
    /// Teardown runs through `release_portal` instead.
    ///
    /// [`insert`]: LinuxBackend::insert
    portal_roots: HashSet<u64>,
    /// Each portal container's target-derived layout rules
    /// (`portal::placement_style`). `apply_style` lays the portal prim's own
    /// `style` OVER them rather than replacing them: `LayoutTree::set_style`
    /// resets an unset `justify_content` to `FlexStart` (and drops the 100%
    /// size), so a click-through overlay's pointer-events-only style used to
    /// wipe a `Bottom` placement and pull the content to the top.
    portal_placements: HashMap<u64, StyleRules>,
    /// Per-image-node load state: the last resolved outcome plus the
    /// author's `on_load` / `on_error` handlers.
    ///
    /// The outcome has to be REMEMBERED, not just dispatched: the vocabulary
    /// installs handlers AFTER `create_image` returns, and the capability
    /// contract says `on_load` MUST fire immediately for an image that has
    /// already decoded. A `data:` URI decodes inside `create_image`, so
    /// without this the handler would arrive after the only event.
    image_nodes: HashMap<u64, ImageNodeState>,
    /// Widgets hidden for `display: none`, by node id. See
    /// `runtime_shared::display_none`: only these are ever shown again, so
    /// a portal hidden behind another screen stays hidden.
    display_none: runtime_shared::DisplayNoneTracker<u64>,
    /// Image assets by id (`register_asset(.., AssetTag::Image, ..)`), read
    /// when an `image()` `src` is `asset://<id>` (what `image_asset` sets).
    /// Fonts are consumed at registration and not kept here.
    image_assets: HashMap<u64, AssetSource>,
    /// Anchored portals → the trigger + placement intent they track.
    /// Only `PortalTarget::Anchor` portals get an entry; viewport-placed
    /// ones are fully positioned by their container's flex.
    portal_anchors: HashMap<u64, portal::AnchorSpec>,
    /// Nodes whose `transform_transition` is tweening, stepped by
    /// [`Self::pump`] each frame ([`Self::step_transform_tweens`]). A
    /// `RefCell`: `pump` runs on `&self`.
    transform_tweens: std::cell::RefCell<HashSet<u64>>,
    /// Per-node hover/press/focus controllers installed by
    /// `attach_states`, kept so `on_node_unstyled` can detach them when
    /// the node's style scope dies. See `states.rs` for why leaking them
    /// aborts the process rather than merely leaking.
    state_controllers: HashMap<u64, states::StateControllers>,
    /// Anchored portal → the child whose frame is re-pinned to the
    /// trigger. LATEST inserted child wins: an overlay lowers to
    /// `[backdrop, content]` when it has a backdrop and `[content]` when
    /// it doesn't, and content is always inserted last, so tracking the
    /// latest pins the content in both shapes. (Pinning the FIRST would
    /// move the backdrop and leave the popover at the container's
    /// top-left — the exact bug macOS's `portal_policy` documents.)
    portal_anchor_child: HashMap<u64, u64>,
    /// The app-level keyboard source (capture-phase key controller + the
    /// window's `is-active` watcher), present only while the framework has
    /// a keyboard sink installed. See `app_keys.rs`.
    app_keys: Option<app_keys::AppKeySource>,
    /// The app-level pointer source (capture-phase legacy controller +
    /// `is-active` watcher, plus the X11 lock and cursor hiding), present
    /// only while the framework has a pointer sink installed. See
    /// `app_pointer.rs`.
    app_pointer: Option<app_pointer::AppPointerSource>,
    /// A `set_cursor_hidden(true)` that arrived while no pointer source
    /// was installed; applied when one is.
    cursor_hidden: bool,
    /// Focus / visibility / reduce-motion / pointer-kind observers,
    /// installed at boot (`newcore::start`). See `app_situation.rs`.
    pub(crate) app_situation: Option<app_situation::AppSituation>,
    /// The `user_activity()` observer (capture-phase legacy controller),
    /// installed at boot (`newcore::start_with`) and raised above each app
    /// key / pointer source as it is installed. See `user_activity.rs`.
    pub(crate) user_activity: Option<user_activity::UserActivitySource>,
}

impl LinuxBackend {
    /// Construct a backend rooted at `host_window`. The window must be
    /// realized by the host before widget operations happen.
    pub fn new(host_window: gtk4::Window) -> Self {
        // The framework root becomes the window's child in `finish`;
        // GtkWindow then stretches it to fill the content area (unlike a
        // GtkFixed, which would give it only its natural size).
        Self {
            host_window,
            canvas_provider: None,
            next_id: 1,
            layout: LayoutTree::new(),
            nodes: HashMap::new(),
            children: HashMap::new(),
            parent_of: HashMap::new(),
            input_controllers: HashMap::new(),
            native_css: HashMap::new(),
            glyph_tints: runtime_shared::GlyphTints::new(),
            live: live::LiveState::default(),
            echo_guards: HashMap::new(),
            native_styles: HashMap::new(),
            text_areas: HashMap::new(),
            _font_files: Vec::new(),
            root_id: None,
            image_nodes: HashMap::new(),
            display_none: runtime_shared::DisplayNoneTracker::new(),
            image_assets: HashMap::new(),
            self_ref: std::rc::Weak::new(),
            sticky_nodes: HashMap::new(),
            published_viewport: (0.0, 0.0),
            portal_roots: HashSet::new(),
            portal_placements: HashMap::new(),
            state_controllers: HashMap::new(),
            portal_anchors: HashMap::new(),
            transform_tweens: std::cell::RefCell::new(HashSet::new()),
            portal_anchor_child: HashMap::new(),
            app_keys: None,
            app_pointer: None,
            cursor_hidden: false,
            app_situation: None,
            user_activity: None,
        }
    }

    /// Install (or with `None` remove) the app-level pointer source on the
    /// host window. Removal releases a held lock and restores the cursor.
    pub(crate) fn set_pointer_sink_impl(
        &mut self,
        sink: Option<runtime_shared::pointer_input::PointerSink>,
    ) {
        if let Some(old) = self.app_pointer.take() {
            self.cursor_hidden = old.cursor_hidden();
            old.remove(&self.host_window);
        }
        if let Some(sink) = sink {
            self.app_pointer =
                Some(app_pointer::AppPointerSource::install(&self.host_window, sink, self.cursor_hidden));
            // The new source `Stop`s claimed presses; keep the activity
            // observer ahead of it. See `user_activity.rs`.
            if let Some(activity) = &self.user_activity {
                activity.raise();
            }
        }
    }

    /// Request / release pointer lock (X11 only — see `x11_lock.rs`). With
    /// no source installed there is no sink to report to; the dispatcher
    /// always installs one before asking.
    pub(crate) fn set_pointer_lock_impl(&mut self, locked: bool) {
        if let Some(src) = &self.app_pointer {
            src.set_pointer_lock(locked);
        }
    }

    /// Hide / show the cursor over the window.
    pub(crate) fn set_cursor_hidden_impl(&mut self, hidden: bool) {
        self.cursor_hidden = hidden;
        if let Some(src) = &self.app_pointer {
            src.set_cursor_hidden(hidden);
        }
    }

    /// Install (or with `None` remove) the app-level keyboard source on the
    /// host window. A replacement tears the previous source down first, so
    /// there is never more than one controller delivering into a sink.
    pub(crate) fn set_keyboard_sink_impl(
        &mut self,
        sink: Option<runtime_shared::primitives::key::KeyboardSink>,
    ) {
        focus_view::set_app_sink(sink.clone());
        if let Some(old) = self.app_keys.take() {
            old.remove(&self.host_window);
        }
        if let Some(sink) = sink {
            self.app_keys = Some(app_keys::AppKeySource::install(&self.host_window, sink));
            // The new source `Stop`s claimed keys; keep the activity
            // observer ahead of it. See `user_activity.rs`.
            if let Some(activity) = &self.user_activity {
                activity.raise();
            }
        }
    }

    pub fn host_window(&self) -> &gtk4::Window {
        &self.host_window
    }

    /// Install the backend's weak self-reference. The host calls this
    /// immediately after wrapping the backend in `Rc<RefCell<..>>`, so
    /// node handles built during mount can reach back into it.
    pub fn set_self_ref(&mut self, me: std::rc::Weak<std::cell::RefCell<LinuxBackend>>) {
        self.self_ref = me;
    }

    /// Clone of the weak self-reference, for [`handles`].
    pub(crate) fn self_ref(&self) -> std::rc::Weak<std::cell::RefCell<LinuxBackend>> {
        self.self_ref.clone()
    }

    /// Drive one animation frame: re-allocate + repaint the root, and step
    /// any `transform_transition` tweens. The host calls this ~60 Hz. Per-frame `set_animated_*` writes update
    /// node state (transform slots, opacity, paint colors) but GTK's
    /// frame clock goes idle on Wayland and `queue_draw` alone doesn't
    /// reliably wake it; explicitly queueing an allocate (re-applies the
    /// animated transforms via the root's `size_allocate` → `run_layout`)
    /// and a draw here keeps the scene advancing. No-op until mounted.
    pub fn pump(&self) {
        if let Some(root) = self.root_id.and_then(|id| self.nodes.get(&id)) {
            root.widget.queue_allocate();
            root.widget.queue_draw();
        }
        // Portal containers are DETACHED roots: they hang off the window
        // overlay, not off the framework root, so re-allocating the root
        // above does not reach them. Pump them too — that re-runs
        // `layout_detached_root`, which is where an anchored portal
        // re-resolves its placement. Without this a popover pins once at
        // open and then stays put while its trigger scrolls away.
        //
        // Only anchored portals actually need the beat, so only they pay
        // for it; a modal / sheet is fully placed by its container's flex
        // and re-allocates on window resize like any other widget.
        for id in self.portal_anchors.keys() {
            if let Some(st) = self.nodes.get(id) {
                st.widget.queue_allocate();
            }
        }
        self.step_transform_tweens();
    }

    /// One frame of the running `transform_transition` tweens: each node
    /// is rebuilt with its tween's current transform, and one that has
    /// finished is rebuilt at rest and dropped from the set.
    pub fn step_transform_tweens(&self) {
        let now = runtime_shared::time::now_micros();
        let ids: Vec<u64> = self.transform_tweens.borrow().iter().copied().collect();
        for id in ids {
            let running = self.nodes.get(&id).is_some_and(|st| st.transform.transition.running(now));
            self.rebuild_transform(id, false);
            if !running {
                self.transform_tweens.borrow_mut().remove(&id);
            }
        }
    }

    /// The node id backing `widget`, if this backend created it.
    ///
    /// Linear scan: the reverse map would have to be maintained on every
    /// create/teardown to serve diagnostics and tests, which is not worth
    /// the invariant. Not on any hot path.
    pub fn node_id_of_widget(&self, widget: &gtk4::Widget) -> Option<u64> {
        self.nodes
            .iter()
            .find(|(_, st)| st.widget.as_ptr() == widget.as_ptr())
            .map(|(id, _)| *id)
    }

    /// A node's sibling stacking value (`NodeState::z`); `0` for an
    /// unknown node. The virtualizer reads a freshly mounted row's z here.
    pub(crate) fn node_z(&self, id: u64) -> f32 {
        self.nodes.get(&id).map_or(0.0, |s| s.z)
    }

    /// A node's current Taffy frame `(x, y, w, h)`, for handle `frame()`
    /// reads (welcome's orbit math reads the page's viewport size).
    pub fn node_frame(&self, id: u64) -> Option<(f32, f32, f32, f32)> {
        self.nodes.get(&id).map(|s| s.frame)
    }

    /// A node's frame in **window** coordinates: its parent-relative
    /// Taffy frame accumulated up to the root, with every intervening
    /// scroll container's current offset subtracted so the result is
    /// where the node actually sits on screen right now.
    ///
    /// This is what `ViewHandle::absolute_frame()` reports, and author
    /// code does real geometry with it — the website's table of contents
    /// compares each section's absolute frame against the scroll
    /// viewport's to decide which entry is active. Returning the
    /// parent-relative frame instead silently yields a
    /// section's offset *within its column*, so the scroll-spy compared
    /// unrelated numbers and never tracked.
    pub(crate) fn node_absolute_frame(&self, id: u64) -> Option<(f32, f32, f32, f32)> {
        let (_, _, w, h) = self.node_frame(id)?;
        let (mut x, mut y) = (0.0, 0.0);
        let mut cur = id;
        loop {
            let st = self.nodes.get(&cur)?;
            x += st.frame.0;
            y += st.frame.1;
            // A scroll container's children are displaced by however far
            // it's scrolled.
            if let Some(sw) = st.widget.downcast_ref::<gtk4::ScrolledWindow>() {
                x -= sw.hadjustment().value() as f32;
                y -= sw.vadjustment().value() as f32;
            }
            match self.parent_of.get(&cur) {
                Some(parent) => cur = *parent,
                None => return Some((x, y, w, h)),
            }
        }
    }

    /// Resolve an image node's outcome and fire the matching author
    /// handler, if one is installed.
    ///
    /// Takes the handler OUT of the map and drops the borrow before
    /// calling it: author handlers write signals, signal writes run
    /// effects synchronously, and effects re-enter the backend — firing
    /// one under a live `RefCell` borrow aborts with `RefCell already
    /// borrowed`. Same rule as `set_viewport_size` and `on_scroll`.
    ///
    /// When the backend IS borrowed (a GLib callback that ran while
    /// realize or a layout pass held it), the settle is re-queued on an idle
    /// rather than dropped: dropping it loses the outcome for good, so
    /// `on_load`/`on_error` never fire and a late-installed handler has
    /// nothing to replay. `generation` is the load the outcome belongs to; a
    /// settle for a superseded load is discarded.
    pub(crate) fn settle_image(
        backend: &std::rc::Weak<std::cell::RefCell<LinuxBackend>>,
        id: u64,
        generation: u64,
        outcome: image::ImageOutcome,
    ) {
        let Some(rc) = backend.upgrade() else { return };
        let fired = {
            let Ok(mut b) = rc.try_borrow_mut() else {
                let weak = backend.clone();
                gtk4::glib::idle_add_local_once(move || {
                    LinuxBackend::settle_image(&weak, id, generation, outcome);
                });
                return;
            };
            let Some(st) = b.image_nodes.get_mut(&id) else { return };
            if !st.slot.is_current(generation) {
                return;
            }
            st.outcome = Some(outcome);
            match outcome {
                image::ImageOutcome::Loaded { width, height } => st
                    .on_load
                    .clone()
                    .map(|h| ImageFire::Load(h, width, height)),
                image::ImageOutcome::Failed => st.on_error.clone().map(ImageFire::Error),
                image::ImageOutcome::Pending => None,
            }
        };
        match fired {
            Some(ImageFire::Load(h, w, hgt)) => {
                h(&runtime_shared::primitives::image::ImageLoadEvent {
                    width: w,
                    height: hgt,
                })
            }
            Some(ImageFire::Error(h)) => h(),
            None => {}
        }
    }

    /// Start loading `src` into image node `id` (see `docs/image-src.md`).
    /// Returns `None` when `src` is what the node already shows (the vocabulary
    /// writes the mount-time `src` back once; reloading it re-fired the
    /// handlers), else the load's generation and its outcome — `Pending`
    /// for a remote fetch, which settles through [`Self::finish_remote_image`].
    fn load_image(
        &mut self,
        id: u64,
        pic: &gtk4::Picture,
        src: &str,
    ) -> Option<(u64, image::ImageOutcome)> {
        let st = self.image_nodes.entry(id).or_default();
        let generation = st.slot.begin(src)?;
        st.outcome = None;
        let outcome = match image_load::route(src, &self.image_assets) {
            image_load::Route::Fail(why) => {
                why.warn(src);
                image::clear(pic)
            }
            image_load::Route::Bytes(bytes) => match image_load::decode(&bytes) {
                Some(decoded) => image::show(pic, decoded),
                None => image::clear(pic),
            },
            image_load::Route::Remote(url) => {
                // Fetch + raster decode on GIO's worker pool; the result is
                // applied back on the main context. The picture keeps its
                // previous bitmap until then (no blank flash on a `src`
                // swap); a failure clears it.
                let url = url.into_owned();
                let weak = self.self_ref();
                gtk4::glib::MainContext::default().spawn_local(async move {
                    let prepared =
                        gtk4::gio::spawn_blocking(move || image_load::fetch_and_prepare(&url))
                            .await
                            .ok()
                            .flatten();
                    LinuxBackend::finish_remote_image(&weak, id, generation, prepared);
                });
                image::ImageOutcome::Pending
            }
        };
        Some((generation, outcome))
    }

    /// Apply a finished remote fetch to node `id` — unless a newer `src`
    /// superseded it (`generation` no longer current), in which case the
    /// bytes are discarded and the newer image stays. Deferred, never
    /// dropped, when the backend is borrowed (see [`Self::settle_image`]).
    fn finish_remote_image(
        backend: &std::rc::Weak<std::cell::RefCell<LinuxBackend>>,
        id: u64,
        generation: u64,
        prepared: Option<image_load::Prepared>,
    ) {
        let Some(rc) = backend.upgrade() else { return };
        let outcome = {
            let Ok(mut b) = rc.try_borrow_mut() else {
                let weak = backend.clone();
                gtk4::glib::idle_add_local_once(move || {
                    LinuxBackend::finish_remote_image(&weak, id, generation, prepared);
                });
                return;
            };
            let current = b.image_nodes.get(&id).is_some_and(|st| st.slot.is_current(generation));
            let Some(node) = b.nodes.get(&id).filter(|_| current) else { return };
            let Some(pic) = node.widget.downcast_ref::<gtk4::Picture>().cloned() else { return };
            let layout = node.layout;
            let outcome = match prepared.and_then(image_load::Prepared::finish) {
                Some(decoded) => image::show(&pic, decoded),
                None => image::clear(&pic),
            };
            // The bitmap's intrinsic size just changed; Taffy caches the
            // measure, so an unpinned image would keep its pre-load size.
            b.layout.mark_dirty(layout);
            pic.queue_resize();
            outcome
        };
        LinuxBackend::settle_image(backend, id, generation, outcome);
    }

    /// Introspect by raw element id — the seam the integration tests drive.
    ///
    /// The `caps` method takes a `&LinuxNode`, which a test in another crate
    /// cannot mint from an id; this exposes the same read by id. Behind the
    /// `robot` feature with everything else diagnostic.
    #[cfg(feature = "robot")]
    pub fn introspect_native_for_test(
        &self,
        id: u64,
    ) -> Option<runtime_shared::introspect::NativeNode> {
        self.introspect_native_impl(id)
    }

    /// The framework root widget, once mounted. The subtree the app
    /// actually renders — what a screenshot or an introspection walk means
    /// by "the app screen".
    pub(crate) fn root_widget(&self) -> Option<gtk4::Widget> {
        self.root_id
            .and_then(|id| self.nodes.get(&id))
            .map(|s| s.widget.clone())
    }

    #[cfg(feature = "robot")]
    /// Whether [`capture_screenshot_impl`](Self::capture_screenshot_impl)
    /// can produce a picture right now: it needs a mounted root inside a
    /// realized toplevel (the `GskRenderer` lives on the toplevel).
    pub(crate) fn supports_screenshot_impl(&self) -> bool {
        self.root_widget()
            .and_then(|w| w.native())
            .and_then(|n| n.renderer())
            .is_some()
    }

    #[cfg(feature = "robot")]
    /// Capture the app content as PNG. **Frame-deferred**: `done` usually
    /// fires a main-loop turn or two later, because a GTK widget's render
    /// node only exists once GTK has drawn a frame for it — see
    /// [`crate::screenshot`] for the measurements behind that. Callers must
    /// let the main loop run; a caller that blocks waiting for `done`
    /// deadlocks.
    pub(crate) fn capture_screenshot_impl(
        &self,
        done: Box<dyn FnOnce(Result<runtime_shared::Screenshot, String>)>,
    ) {
        match self.root_widget() {
            Some(w) => crate::screenshot::capture(&w, done),
            None => done(Err("no framework root mounted yet".to_string())),
        }
    }

    /// Run the Taffy layout pass against `width` × `height` and write
    /// every node's size + child transform into GTK. Called from the
    /// root widget's `size_allocate` (see [`view::IdealystView`]'s
    /// layout callback, installed in `finish`) — i.e. inside GTK's own
    /// allocation cycle, on first map and every resize. Uses the "quiet"
    /// widget setters (no `queue_resize`/`queue_allocate`, illegal
    /// during allocation) since the results are consumed by the very
    /// allocation pass that invoked us.
    pub fn run_layout(&mut self, width: f32, height: f32) {
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        let Some(root_layout) = self
            .root_id
            .and_then(|id| self.nodes.get(&id))
            .map(|s| s.layout)
        else {
            return;
        };
        // Publish the window size to the framework's reactive viewport
        // signal so responsive author code (breakpoints, `viewport_size()`
        // derivations) sees the size it's laying out against. Without it
        // the signal stays at `ViewportSize::ZERO` and every breakpoint
        // resolves to its smallest bucket — the website rendered its
        // MOBILE layout in a 1024px window, sidebar collapsed away.
        //
        // Deferred to an idle, NOT called inline: signal writes run their
        // dependent effects SYNCHRONOUSLY, and those re-enter the backend
        // to restyle/rebuild the tree. `run_layout` is called from inside
        // the root's `size_allocate` with the backend already mutably
        // borrowed, so an inline publish panics with "RefCell already
        // borrowed". At idle the allocation cycle is over and the
        // borrow is released. Gated on an actual change so a steady
        // window schedules nothing.
        if self.published_viewport != (width, height) {
            self.published_viewport = (width, height);
            gtk4::glib::source::idle_add_local_once(move || {
                let size = runtime_shared::ViewportSize { width, height };
                // Process-wide thread-local signal (seeds a new world's
                // viewport ctx)...
                runtime_shared::set_viewport_size(size);
                // ...AND the mounted world's viewport ctx, which is what
                // author reactivity actually subscribes to. Writing only the
                // former leaves every `current_breakpoint()` reader frozen at
                // the ctx's seed. See `newcore::forward_viewport`.
                crate::newcore::forward_viewport(size);
                // ...and COMMIT it. `set_viewport_size` only stages a signal
                // write; a staged write reaches its dependent effects/memos
                // on the next flush, and GTK has no periodic flush — the only
                // ones come from the dispatch-site wrappers around author
                // callbacks. Without this every `current_breakpoint()` reader
                // keeps its stale value and responsive layout freezes at the
                // bucket it booted in, resizes included.
                //
                // This is the same discipline as `flushing0`/`flushing1`: a
                // platform-originated write must queue exactly one flush.
                crate::newcore::schedule_flush();
            });
        }

        self.flush_text_area_dirty();
        self.layout.compute(root_layout, width, height);
        // Virtualizer rows are detached Taffy roots this compute never
        // reaches: re-lay out the ones a change inside them dirtied, before
        // the frame write below reads their layouts.
        virtualizer::relayout_dirty_rows(self);

        if std::env::var_os("IDEALYST_GTK_DUMP_LAYOUT").is_some() {
            eprintln!(
                "[layout] === run_layout {width}x{height} root={:?} sticky={}",
                self.root_id,
                self.sticky_nodes.len(),
            );
            for (id, st) in self.nodes.iter() {
                if let Some(sw) = st.widget.downcast_ref::<gtk4::ScrolledWindow>() {
                    let v = sw.vadjustment();
                    eprintln!(
                        "[layout]   scroll id={id}: vadj value={:.0} page={:.0} upper={:.0} (scrollable={})",
                        v.value(),
                        v.page_size(),
                        v.upper(),
                        v.upper() > v.page_size(),
                    );
                }
            }
            let mut dump: Vec<u64> = self.nodes.keys().copied().collect();
            dump.sort();
            for id in dump {
                if let Some(st) = self.nodes.get(&id) {
                    let f = self.layout.frame_of(st.layout);
                    eprintln!(
                        "[layout] id={id:<4} {:<20} frame=({:>7.1},{:>7.1}) {:>7.1}x{:<7.1} parent={:?} ALLOC={}x{} map={} vis={} target={} bg={:?} par_gtk={:?}",
                        st.widget.type_().name(),
                        f.x,
                        f.y,
                        f.width,
                        f.height,
                        self.parent_of.get(&id),
                        st.widget.allocated_width(),
                        st.widget.allocated_height(),
                        st.widget.is_mapped(),
                        st.widget.is_visible(),
                        st.widget.can_target(),
                        st.widget
                            .downcast_ref::<IdealystView>()
                            .and_then(|v| v.paint_background())
                            .map(|c| [(c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8, (c[3] * 255.0) as u8]),
                        st.widget.parent().map(|p| p.type_().name().to_string()),
                    );
                    // Opacity is the usual reason a correctly-framed,
                    // mapped, visible node still paints nothing.
                    eprintln!(
                        "[layout]      opacity: static={:.2} anim={:?} gtk={:.2}  z={:.1}",
                        st.static_opacity,
                        st.anim_opacity,
                        st.widget.opacity(),
                        st.z,
                    );
                }
            }
        }

        // Write each node's Taffy frame into GTK: pin the size, then
        // recompose the child transform (position ∘ author ∘ animated).
        let ids: Vec<u64> = self.nodes.keys().copied().collect();
        for id in &ids {
            let (frame, widget) = {
                let Some(st) = self.nodes.get(id) else {
                    continue;
                };
                (self.layout.frame_of(st.layout), st.widget.clone())
            };
            if let Some(st) = self.nodes.get_mut(id) {
                let (ox, oy) = st.detached_origin;
                st.frame = (frame.x + ox, frame.y + oy, frame.width, frame.height);
            }
            self.fit_placeholder(*id);
            // Clamp at 0: Taffy can hand back a negative box when padding
            // or borders exceed a definite size, and GTK rejects negative
            // sizes outright. A negative size has no meaning as a widget
            // allocation; zero is the honest floor. (Note: this is NOT
            // the source of GTK's startup "GtkGizmo (slider) reported min
            // width -2" notices — those persist with this clamp in place,
            // so they come from inside GTK's own scrollbar parts.)
            let (w, h) = (
                (frame.width.round() as i32).max(0),
                (frame.height.round() as i32).max(0),
            );
            // IdealystView containers report their size via `layout_size`
            // (read directly by the parent's `size_allocate`); leaf
            // widgets (Label/Button/…) have their frame recorded on the
            // parent's child record. `set_size_request` is the fallback
            // ONLY for a leaf whose parent isn't an IdealystView (e.g.
            // under a ScrolledWindow) — it's a *minimum*, so using it on
            // a wrapping label would floor the label's height and stop it
            // shrinking when the window widens and it needs fewer lines.
            if let Some(v) = widget.downcast_ref::<IdealystView>() {
                v.set_layout_size(w, h);
            } else {
                let recorded = widget
                    .parent()
                    .and_then(|p| p.downcast::<IdealystView>().ok())
                    .is_some_and(|p| p.set_child_layout_size(&widget, w, h));
                if !recorded {
                    widget.set_size_request(w, h);
                }
            }
        }
        self.size_anchors(&ids);
        for id in &ids {
            self.rebuild_transform(*id, true);
        }

        // Reflow moved every node's natural position, so the pins are
        // stale — recompute them against the new geometry. Quiet: the
        // allocation this pass is part of consumes the transforms.
        self.update_sticky(None, true);
    }

    /// Place a detached subtree root at `(x, y)` in its parent's space and
    /// rewrite its child transform (position composed with the node's own
    /// transform). Taffy frames a detached root at `(0, 0)`, its own
    /// origin; for a `GtkFixed` parent (a virtualizer's document) the child
    /// transform IS the position, so the slot is recorded as the node's
    /// `detached_origin`, which every later frame write — this backend's
    /// `run_layout` walks all nodes, detached ones included — adds back.
    pub(crate) fn place_detached_root(&mut self, id: u64, x: f32, y: f32) {
        if let Some(st) = self.nodes.get_mut(&id) {
            let (ox, oy) = st.detached_origin;
            st.detached_origin = (x, y);
            st.frame.0 += x - ox;
            st.frame.1 += y - oy;
        }
        self.rebuild_transform(id, false);
    }

    /// Lay out a DETACHED subtree rooted at `id` against `width` ×
    /// `height`. Portal containers and virtualizer cells are Taffy
    /// orphans — the main [`run_layout`](Self::run_layout) pass is scoped
    /// to nodes reachable from the framework root, so it never frames
    /// them, and without this every widget inside a portal/cell stays
    /// 0×0. Mirrors `run_layout` but (a) computes from `id`'s layout node
    /// as a sub-root and (b) walks only `id` + its tracked descendants.
    /// Uses "quiet" transforms (no `queue_allocate`): callers invoke this
    /// from inside the subtree root's own `size_allocate` (portal) or
    /// immediately after placing a cell (virtualizer), where the result
    /// is consumed by the same/next allocation.
    pub fn layout_detached_root(
        &mut self,
        id: u64,
        width: f32,
        height: f32,
        trigger: Option<runtime_shared::primitives::portal::ViewportRect>,
    ) {
        if width <= 0.0 || height <= 0.0 {
            // An anchored portal that never lays out never gets pinned, and
            // ends up at its container's origin looking like broken anchoring.
            #[cfg(debug_assertions)]
            if self.portal_anchors.contains_key(&id) {
                warn_once_portal(id, format_args!(
                    "container allocated {width}x{height}, layout skipped — the \
                     popover cannot be positioned"
                ));
            }
            return;
        }

        let Some(root_layout) = self.nodes.get(&id).map(|s| s.layout) else {
            return;
        };
        self.flush_text_area_dirty();
        self.layout.compute(root_layout, width, height);

        // Anchored portal: re-pin the content child to its trigger. Read
        // AFTER `compute` so the content's MEASURED size is available —
        // the shared resolver needs it to center-align, to decide whether
        // the requested side actually fits, and to clamp the overlay
        // inside the viewport.
        let anchor_override = self.anchor_override(id, width, height, trigger);

        // Collect `id` + every tracked descendant (self.children is the
        // parent→children linkage `insert` populates).
        let mut ids = Vec::new();
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            ids.push(n);
            if let Some(ch) = self.children.get(&n) {
                stack.extend(ch.iter().copied());
            }
        }

        for nid in &ids {
            let (frame, widget) = {
                let Some(st) = self.nodes.get(nid) else {
                    continue;
                };
                (self.layout.frame_of(st.layout), st.widget.clone())
            };
            // The anchored content child ignores its flex-computed
            // origin and takes the resolved placement instead. Its size
            // is untouched (the overlay still sizes to its content), and
            // descendants are positioned relative to it, so overriding
            // the one frame moves the whole popover subtree.
            let (fx, fy) = match anchor_override {
                Some((cid, x, y)) if cid == *nid => (x, y),
                _ => (frame.x, frame.y),
            };
            if let Some(st) = self.nodes.get_mut(nid) {
                let (ox, oy) = st.detached_origin;
                st.frame = (fx + ox, fy + oy, frame.width, frame.height);
            }
            self.fit_placeholder(*nid);
            let (w, h) = (
                (frame.width.round() as i32).max(0),
                (frame.height.round() as i32).max(0),
            );
            // Same frame-vs-intrinsic rule as `run_layout` — see there.
            // Portal/virtualizer content is real app content (wrapping
            // text included), so it needs the identical treatment.
            if let Some(v) = widget.downcast_ref::<IdealystView>() {
                v.set_layout_size(w, h);
            } else {
                let recorded = widget
                    .parent()
                    .and_then(|p| p.downcast::<IdealystView>().ok())
                    .is_some_and(|p| p.set_child_layout_size(&widget, w, h));
                if !recorded {
                    widget.set_size_request(w, h);
                }
            }
        }
        self.size_anchors(&ids);
        for nid in &ids {
            self.rebuild_transform(*nid, true);
        }
    }



    /// Where an anchored portal's content child should sit this frame:
    /// `(child_id, x, y)` in the container's coordinate space, or `None`
    /// when `portal_id` isn't anchored / the trigger isn't measurable yet.
    ///
    /// The container spans the whole overlay from its top-left, so its
    /// coordinate space IS viewport space — the same space
    /// `AnchorTarget::rect()` reports in. That equivalence is what lets
    /// the resolved placement be used as a frame origin directly.
    ///
    /// The geometry itself is deliberately NOT computed here: it comes
    /// from `AnchoredPlacer`, the placement algorithm shared
    /// by every backend (collision flip + edge clamp included). Web, iOS
    /// and Android each carried their own copy once and they drifted —
    /// the same author intent placing differently per platform. This
    /// backend supplies measured rects and applies the answer; it does
    /// not get its own opinion about geometry (CLAUDE.md §7).
    /// The trigger's viewport rect for an anchored portal.
    ///
    /// Deliberately separate from [`Self::anchor_override`] and called with
    /// only an IMMUTABLE borrow held: resolving it goes back out through the
    /// author's handle, whose ops re-enter this backend's `RefCell`. Called
    /// from inside the layout pass — which runs under `try_borrow_mut` — that
    /// re-entrant `try_borrow` fails, and the handle's contract is to return
    /// the ZERO rect when it cannot read. The placement algorithm then happily
    /// pinned every popover to a 0x0 target at the window origin.
    pub(crate) fn anchor_trigger_rect(
        &self,
        portal_id: u64,
    ) -> Option<runtime_shared::primitives::portal::ViewportRect> {
        self.portal_anchors.get(&portal_id)?.target.rect()
    }

    fn anchor_override(
        &self,
        portal_id: u64,
        vw: f32,
        vh: f32,
        trigger: Option<runtime_shared::primitives::portal::ViewportRect>,
    ) -> Option<(u64, f32, f32)> {
        let spec = self.portal_anchors.get(&portal_id)?;
        // Each of the three ways this can bail leaves the popover sitting at
        // its container's flex origin — the top-left corner — which looks
        // exactly like "anchoring is not implemented". Say which one it was.
        let Some(child_id) = self.portal_anchor_child.get(&portal_id).copied() else {
            #[cfg(debug_assertions)]
            warn_once_portal(portal_id, format_args!(
                "no content child registered — it will render at the container's \
                 origin, not at its trigger"
            ));
            return None;
        };
        let child_layout = self.nodes.get(&child_id)?.layout;
        // Trigger not mounted / not yet measured: leave the flex origin
        // alone rather than pinning to a bogus rect. The next pass picks
        // it up once the trigger has a frame.
        // Pre-resolved by the caller (see `anchor_trigger_rect`) precisely
        // because reading it here would re-enter the backend's borrow.
        let Some(rect) = trigger else {
            #[cfg(debug_assertions)]
            warn_once_portal(portal_id, format_args!(
                "trigger rect unresolved (handle unbound, or the trigger has no frame \
                 yet) — rendering at the container's origin"
            ));
            return None;
        };
        let content = self.layout.frame_of(child_layout);
        // Re-resolved with the CURRENT content size every pass, so a
        // content resize re-places; the placer's sticky side keeps a
        // flipped overlay on the side it is on (see `portal::AnchorSpec`).
        let mut placer = spec.placer.get();
        let placed = placer.place(rect, (content.width, content.height), (vw, vh));
        spec.placer.set(placer);
        Some((child_id, placed.x, placed.y))
    }

    /// SDK extension helper: register an existing widget with the
    /// backend's layout tree so flex parents can size + position it.
    /// Returns the wrapped LinuxNode. Mirrors
    /// `IosBackend::register_external_view` /
    /// `WindowsBackend::register_external_view`.
    pub fn register_external_view(&mut self, widget: gtk4::Widget) -> LinuxNode {
        let node = self.wrap(widget.clone(), NodeKind::Other);
        // Give Taffy the widget's intrinsic size so SDK leaf
        // content (svg `Picture`, `Video`, codeblock/markdown `Label`)
        // sizes to its content when the author doesn't pin explicit
        // width/height — the same measure-fn treatment `create_text`
        // gives a plain label. Author `width`/`height` still win (they
        // land in Taffy's `size` via `apply_style`, which overrides the
        // measured intrinsic).
        if let Some(layout) = self.nodes.get(&node.id).map(|s| s.layout) {
            let w = widget.clone();
            self.layout
                .set_measure_fn(layout, Rc::new(move |known, available| {
                    widget_measure(&w, known, available)
                }));
        }
        node
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn wrap(&mut self, widget: gtk4::Widget, kind: NodeKind) -> LinuxNode {
        let layout = self.layout.new_node();
        self.wrap_with_layout(widget, kind, layout)
    }

    /// [`wrap`](Self::wrap) a native control and give Taffy its intrinsic
    /// size through [`widget_measure`].
    ///
    /// A wrapped widget with no measure fn has NO size source: Taffy's
    /// default measure is zero, so a `button` laid out 0×0 (its label still
    /// drew, overflowing the empty box) and a `slider` / `toggle` got its
    /// cross-axis stretch width but zero height. Every native control that
    /// sizes to its content goes through here.
    fn wrap_measured(&mut self, widget: gtk4::Widget, kind: NodeKind) -> LinuxNode {
        let node = self.wrap(widget.clone(), kind);
        if let Some(layout) = self.nodes.get(&node.id).map(|s| s.layout) {
            self.layout.set_measure_fn(
                layout,
                Rc::new(move |known, available| widget_measure(&widget, known, available)),
            );
        }
        node
    }

    fn wrap_with_layout(&mut self, widget: gtk4::Widget, kind: NodeKind, layout: LayoutNode) -> LinuxNode {
        let id = self.alloc_id();
        self.nodes.insert(
            id,
            NodeState {
                widget: widget.clone(),
                layout,
                kind,
                frame: (0.0, 0.0, 0.0, 0.0),
                detached_origin: (0.0, 0.0),
                transform: NodeTransform::default(),
                static_opacity: 1.0,
                anim_opacity: None,
                text_box: view::PaintModel::default(),
                own_text: OwnText::default(),
                z: 0.0,
                child_z_max: 0.0,
                text: text::TextPaint::default(),
            },
        );
        LinuxNode { id, widget }
    }

    /// A reactive anchor (`Host::create_anchor`): the node the scene swaps
    /// an `if` / `for` region's subtree under. The author never wrote it, so
    /// it must not exist for layout or hit-testing — web renders it
    /// `display: contents`. A plain view in its place is a flex item: a
    /// `height: 100%` child resolved against its content height, and a
    /// `position: absolute; top: 0; bottom: 0` child against its ZERO height
    /// (absolute children contribute no size), so a panel under
    /// `if open { … }` collapsed while the same panel without the `if` filled
    /// its layer.
    ///
    /// So the layout node is a `runtime_layout` contents node — its children
    /// link into the real ancestor, and its own `frame_of` is that ancestor's
    /// box at the origin, so their frames apply unchanged under this widget —
    /// and the widget is input-transparent: its empty area never claims a
    /// click, its children pick as usual. It paints nothing (it is never
    /// styled). Its GTK box is grown to cover its children in
    /// [`size_anchors`](Self::size_anchors).
    pub(crate) fn create_anchor_impl(&mut self) -> LinuxNode {
        let widget = IdealystView::new();
        widget.set_input_transparent(true);
        let layout = self.layout.new_contents_node();
        self.wrap_with_layout(widget.upcast::<gtk4::Widget>(), NodeKind::Anchor, layout)
    }

    /// Size each anchor among `ids` to its ancestor's box grown to cover its
    /// children's frames. Runs after a frame pass has written every frame.
    ///
    /// Not the bare contents-node frame: a `GtkFixed` scroll document sizes
    /// itself from its children's boxes, so an anchor directly under a
    /// `scroll_view` — framed to the scroll VIEWPORT, its real ancestor —
    /// would cap the document at one viewport and the page could not scroll.
    /// The larger box is harmless: the anchor paints nothing and is
    /// input-transparent. `st.frame` keeps the contents-node frame, which is
    /// what handles and the robot report.
    fn size_anchors(&self, ids: &[u64]) {
        for id in ids {
            let Some(st) = self.nodes.get(id) else { continue };
            if st.kind != NodeKind::Anchor {
                continue;
            }
            let (w, h) = self.anchor_extent(*id);
            if let Some(v) = st.widget.downcast_ref::<IdealystView>() {
                v.set_layout_size((w.round() as i32).max(0), (h.round() as i32).max(0));
            }
        }
    }

    /// `(width, height)` an anchor's widget must span: its own frame, unioned
    /// with every child's far edge (a nested anchor sits at the origin and
    /// contributes its own extent).
    fn anchor_extent(&self, id: u64) -> (f32, f32) {
        let Some(st) = self.nodes.get(&id) else { return (0.0, 0.0) };
        let (mut w, mut h) = (st.frame.2, st.frame.3);
        for c in self.children.get(&id).into_iter().flatten() {
            let Some(cs) = self.nodes.get(c) else { continue };
            let (cw, ch) = if cs.kind == NodeKind::Anchor {
                self.anchor_extent(*c)
            } else {
                (cs.frame.0 + cs.frame.2, cs.frame.1 + cs.frame.3)
            };
            w = w.max(cw);
            h = h.max(ch);
        }
        (w, h)
    }

    fn placeholder(&mut self, message: &str) -> LinuxNode {
        let label = gtk4::Label::new(Some(message));
        label.add_css_class("idealyst-placeholder");
        self.wrap(label.upcast::<gtk4::Widget>(), NodeKind::Other)
    }

    /// Recompose a node's `GskTransform` (layout position ∘ static ∘
    /// animated) and write it onto the parent. `quiet` avoids queueing a
    /// re-allocation — set it when called from within the layout pass
    /// (already inside `size_allocate`); leave it off for animation
    /// writes, which must queue a fresh allocation.
    /// Nearest ancestor of `id` that is a `scroll_view`, or `None` when
    /// the node isn't inside one (a sticky node then stays relative).
    fn enclosing_scroll(&self, id: u64) -> Option<u64> {
        let mut cur = *self.parent_of.get(&id)?;
        loop {
            let st = self.nodes.get(&cur)?;
            if st.widget.is::<gtk4::ScrolledWindow>() {
                return Some(cur);
            }
            cur = *self.parent_of.get(&cur)?;
        }
    }

    /// A node's `(x, y)` in its scroll container's *content* coordinate
    /// space — the sum of the Taffy frame offsets from the node up to (but
    /// not including) `scroll`. This is the position the pin is measured
    /// against, and it's why the pin has to be recomputed after every
    /// layout pass as well as on scroll: reflow moves it. Taffy frames,
    /// never the live transforms: the pin itself moves those.
    fn content_pos_within(&self, id: u64, scroll: u64) -> Option<(f32, f32)> {
        let (mut x, mut y) = (0.0, 0.0);
        let mut cur = id;
        loop {
            let st = self.nodes.get(&cur)?;
            x += st.frame.0;
            y += st.frame.1;
            cur = *self.parent_of.get(&cur)?;
            if cur == scroll {
                return Some((x, y));
            }
        }
    }

    /// Recompute every sticky pin (optionally only those inside `only`)
    /// and push the resulting offsets into the nodes' transforms.
    ///
    /// `quiet` mirrors [`Self::rebuild_transform`]: quiet from inside the
    /// layout pass (the allocation that follows consumes it), loud from a
    /// scroll callback, where nothing else will re-allocate.
    pub fn update_sticky(&mut self, only: Option<u64>, quiet: bool) {
        // Resolve any entry still waiting for its scroll ancestor. By the
        // time this runs (end of a layout pass, or a scroll event) the
        // node is inserted, so the walk succeeds. An entry with no
        // enclosing scroll_view stays unresolved forever and is simply
        // never pinned — CSS falls back to `relative` the same way.
        let pending: Vec<u64> = self
            .sticky_nodes
            .iter()
            .filter(|(_, e)| e.scroll.is_none())
            .map(|(id, _)| *id)
            .collect();
        for id in pending {
            if let Some(scroll) = self.enclosing_scroll(id) {
                if let Some(e) = self.sticky_nodes.get_mut(&id) {
                    e.scroll = Some(scroll);
                }
            }
        }

        let entries: Vec<(u64, u64, runtime_shared::sticky::StickyInsets)> = self
            .sticky_nodes
            .iter()
            .filter_map(|(id, e)| e.scroll.map(|s| (*id, s, e.insets)))
            .filter(|(_, scroll, _)| only.is_none_or(|want| *scroll == want))
            .collect();

        for (id, scroll, insets) in entries {
            // The scrollport is the scroll node's own Taffy box (what
            // trailing pins measure against); the offsets are the live
            // adjustment values on both axes.
            let Some((offset, viewport)) = self.nodes.get(&scroll).and_then(|s| {
                let sw = s.widget.downcast_ref::<gtk4::ScrolledWindow>()?;
                Some((
                    (sw.hadjustment().value() as f32, sw.vadjustment().value() as f32),
                    (s.frame.2, s.frame.3),
                ))
            }) else {
                continue;
            };
            let Some(natural) = self.content_pos_within(id, scroll) else {
                continue;
            };
            let Some(size) = self.nodes.get(&id).map(|st| (st.frame.2, st.frame.3)) else {
                continue;
            };
            let pin = runtime_shared::sticky::translate(insets, natural, size, offset, viewport);
            let changed = match self.nodes.get_mut(&id) {
                Some(st) if st.transform.sticky != pin => {
                    st.transform.sticky = pin;
                    true
                }
                _ => false,
            };
            if changed {
                self.rebuild_transform(id, quiet);
            }
        }
    }

    /// Unhook the `text_input` controllers for a node being torn down.
    ///
    /// Called from `on_node_unstyled` alongside the state controllers — see
    /// [`Self::input_controllers`] for the abort this prevents.
    pub(crate) fn detach_input_controllers(&mut self, id: u64, widget: &gtk4::Widget) {
        if let Some(cs) = self.input_controllers.remove(&id) {
            for c in cs {
                // A `text_area`'s controllers sit on the inner `GtkTextView`,
                // not on the node's `GtkScrolledWindow`: detach from the
                // widget each one is actually attached to (removing a
                // controller from the wrong widget is a GTK critical).
                match c.widget() {
                    Some(owner) => owner.remove_controller(&c),
                    None => widget.remove_controller(&c),
                }
            }
        }
    }

    /// A subtree the framework has DISCARDED (`Host::release_subtree`): free
    /// everything this backend keeps for it and take it out of its parent.
    ///
    /// Before this existed the trait's no-op default ran, and nothing on
    /// this backend ever freed per-node state. `clear_children` only
    /// detaches (it must: a `LazyPersistent` screen is detached and later
    /// re-inserted on the SAME nodes — see the trait docs), so every
    /// discarded `when` branch, keyed row and navigator screen left its
    /// `nodes` entry (holding a strong ref to the widget, so the whole
    /// GTK subtree stayed alive too), its Taffy node, and its entries in
    /// every side table below — growing without bound for the life of the
    /// app. A `text_areas` entry outliving its Taffy node is worse than a
    /// leak: `flush_text_area_dirty` marks it dirty every pass.
    ///
    /// A LIVE portal container is skipped: it is a detached Taffy root
    /// whose ordered teardown is [`Self::release_portal`]'s (the spliced
    /// dispose order calls `release_portal` first and then this on the
    /// same node, which then finds nothing left — `forget_node` frees each
    /// Taffy slot at most once, because the slot is reached only through
    /// the `nodes` entry it removes).
    ///
    /// Detaching the root from its parent here (rather than leaving it to
    /// a following `clear_children`) is what keeps the hot-patch overlay
    /// path correct: it releases then calls `remove_child`, which is a
    /// no-op on this anchored host, so without it the discarded widget
    /// stayed parented — and painted — with its backing state gone.
    pub(crate) fn release_subtree_impl(&mut self, node: &LinuxNode) {
        if self.portal_roots.contains(&node.id) {
            return;
        }
        // Parent widget + layout, read BEFORE freeing (the parent is not
        // part of the subtree, so it survives the free either way).
        let parent = self.parent_of.get(&node.id).copied();
        let parent_widget = parent.and_then(|p| self.nodes.get(&p)).map(|s| (s.widget.clone(), s.layout));
        if let Some(p) = parent {
            if let Some(kids) = self.children.get_mut(&p) {
                kids.retain(|k| *k != node.id);
                if kids.is_empty() {
                    self.children.remove(&p);
                }
            }
        }
        // Free first, unparent second: unparenting a focused entry makes
        // GTK emit focus-leave, and by then the subtree's controllers are
        // detached (the navigator releases BEFORE the screen's scope drops,
        // so `on_node_unstyled` has not run yet on that path).
        self.free_subtree(node.id);
        if let Some((pw, playout)) = parent_widget {
            if let Some(iv) = pw.downcast_ref::<IdealystView>() {
                iv.remove_child(&node.widget);
            } else if let Some(scrolled) = pw.downcast_ref::<gtk4::ScrolledWindow>() {
                if let Some(inner) = scroll_document(scrolled) {
                    if node.widget.parent().as_ref() == Some(inner.upcast_ref::<gtk4::Widget>()) {
                        inner.remove(&node.widget);
                    }
                }
            }
            // Taffy caches the parent's size against its old child set.
            self.layout.mark_dirty(playout);
        }
    }

    /// Free `root` and every descendant reachable through `children`.
    ///
    /// Portal containers never appear here as descendants: `insert` skips
    /// them, so they are not in their declaration parent's `children`.
    /// Virtualizer cells don't either (they are parented into the list's
    /// document directly); [`Self::release_virtualizer`] frees those.
    pub(crate) fn free_subtree(&mut self, root: u64) {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if let Some(kids) = self.children.get(&id) {
                stack.extend(kids.iter().copied());
            }
            self.forget_node(id);
        }
    }

    /// Drop EVERY per-node table entry for `id` — the one place that knows
    /// the full list, so a table added later is cleared on every teardown
    /// path ([`Self::release_subtree_impl`], [`Self::release_portal`],
    /// virtualizer cell recycling) or on none. Idempotent: a second call
    /// finds nothing, and the Taffy slot is freed only by the call that
    /// removes the `nodes` entry (`remove_node` on a freed slot panics in
    /// Taffy).
    ///
    /// NOT cleared here: the virtualizer's own state (`virtualizer::STATES`).
    /// Its `release` drops row scopes, whose teardown re-borrows the backend
    /// — calling it from under this `&mut self` would panic. It has its own
    /// ordered teardown (`release_virtualizer`, run when the list's scope
    /// drops), exactly as iOS leaves `virtualizer_instances` to
    /// `release_virtualizer_impl`.
    fn forget_node(&mut self, id: u64) {
        self.display_none.forget(&id);
        let widget = self.nodes.remove(&id).map(|st| {
            self.layout.remove_node(st.layout);
            st.widget
        });
        // Controllers first: they hold author closures that write through
        // signals of a scope that may already be gone — see
        // `input_controllers` / `states.rs` for the abort that prevents.
        if let Some(installed) = self.state_controllers.remove(&id) {
            if let Some(w) = &widget {
                installed.detach(w);
            }
        }
        match &widget {
            Some(w) => self.detach_input_controllers(id, w),
            None => {
                self.input_controllers.remove(&id);
            }
        }
        self.children.remove(&id);
        self.parent_of.remove(&id);
        self.native_css.remove(&id);
        self.glyph_tints.forget(&id);
        self.live.forget(id);
        self.echo_guards.remove(&id);
        self.native_styles.remove(&id);
        // Its `layout` is the slot just freed; `flush_text_area_dirty`
        // would mark a dead node dirty every pass.
        self.text_areas.remove(&id);
        self.sticky_nodes.remove(&id);
        // A remote load still in flight settles through `finish_remote_image`
        // / `settle_image`, which find no entry and drop the result.
        self.image_nodes.remove(&id);
        self.portal_roots.remove(&id);
        self.portal_placements.remove(&id);
        self.portal_anchors.remove(&id);
        self.portal_anchor_child.remove(&id);
        self.portal_anchor_child.retain(|_, child| *child != id);
        if self.root_id == Some(id) {
            self.root_id = None;
        }
    }

    /// Sizes of every per-node table, plus the live Taffy node count.
    /// Test seam for the teardown regression
    /// (`tests/released_subtree_frees_per_node_state.rs`): a mount/release
    /// cycle must return each to its baseline.
    #[doc(hidden)]
    pub fn per_node_state_counts_for_test(&self) -> Vec<(&'static str, usize)> {
        vec![
            ("nodes", self.nodes.len()),
            ("layout_nodes", self.layout.live_node_count()),
            ("children", self.children.len()),
            ("parent_of", self.parent_of.len()),
            ("input_controllers", self.input_controllers.len()),
            ("native_css", self.native_css.len()),
            ("echo_guards", self.echo_guards.len()),
            ("native_styles", self.native_styles.len()),
            ("text_areas", self.text_areas.len()),
            ("live", self.live.len()),
            ("sticky_nodes", self.sticky_nodes.len()),
            ("image_nodes", self.image_nodes.len()),
            ("state_controllers", self.state_controllers.len()),
            ("portal_roots", self.portal_roots.len()),
            ("portal_anchors", self.portal_anchors.len()),
            ("portal_anchor_child", self.portal_anchor_child.len()),
            ("virtualizers", virtualizer::live_count()),
        ]
    }

    /// Run `write` with the node's echo guard up, so the widget's change
    /// signal (which GTK fires for programmatic writes) does not call the
    /// author back. See [`Self::echo_guards`].
    fn guarded_write(&self, id: u64, write: impl FnOnce()) {
        let guard = self.echo_guards.get(&id).cloned();
        if let Some(g) = &guard {
            g.set(true);
        }
        write();
        if let Some(g) = &guard {
            g.set(false);
        }
    }

    /// Re-mark every text area whose content changed since the last pass, so
    /// Taffy re-runs its measure instead of serving the cached size. Called at
    /// the top of every layout pass. See `text_area::TextAreaState::dirty`.
    /// Wrap a text area's placeholder at the width its text wraps at: the
    /// node's laid-out content box less the view's margins (the width the
    /// measure lays the text out at).
    fn fit_placeholder(&self, id: u64) {
        let Some(ta) = self.text_areas.get(&id) else { return };
        if !ta.wrap.get() {
            return;
        }
        let Some((label, view)) = ta.placeholder.as_ref() else { return };
        let content = self.layout.content_box_of(ta.layout);
        let w = (content.width - (view.left_margin() + view.right_margin()) as f32).round().max(0.0) as i32;
        if label.width_request() != w {
            label.set_size_request(w, -1);
        }
    }

    fn flush_text_area_dirty(&mut self) {
        for st in self.text_areas.values() {
            if st.dirty.replace(false) {
                self.layout.mark_dirty(st.layout);
            }
        }
    }

    /// The font properties node `id` declares under `style`, each falling
    /// back independently to the nearest ancestor that declares it — the
    /// same cascade `ambient_text` resolves, but keeping "nobody declared
    /// it" distinct from the framework's text defaults. See
    /// `text_area::DeclaredFont`.
    fn declared_font(&self, id: u64, style: &StyleRules) -> text_area::DeclaredFont {
        let mut f = text_area::DeclaredFont {
            family: style.font_family.as_ref().and_then(text::family_name),
            size_px: match style.font_size.as_ref().map(|t| t.resolve()) {
                Some(Length::Px(v)) => Some(v),
                _ => None,
            },
            weight: style.font_weight,
            italic: style
                .font_style
                .map(|s| matches!(s, runtime_shared::FontStyle::Italic)),
        };
        let mut cur = self.parent_of.get(&id).copied();
        while let Some(node_id) = cur {
            let Some(st) = self.nodes.get(&node_id) else { break };
            let o = &st.own_text;
            if f.family.is_none() {
                f.family = o.family.clone();
            }
            if f.size_px.is_none() {
                f.size_px = o.size_px;
            }
            if f.weight.is_none() {
                f.weight = o.weight;
            }
            if f.italic.is_none() {
                f.italic = o.italic;
            }
            cur = self.parent_of.get(&node_id).copied();
        }
        f
    }

    /// Push the app's resolved style into a widget GTK paints for us.
    ///
    /// `GtkEntry` and `GtkTextView` draw their own background, border and text
    /// colour from the DESKTOP's GTK theme — so on a `prefer-dark` desktop a
    /// light-themed app rendered black input boxes, and on a light desktop a
    /// dark-themed app would render white ones. Same failure the window canvas
    /// had (see `install_canvas_background`): the system theme showing through
    /// a surface the app believes it controls, and the same "same app,
    /// different machine" divergence the framework exists to remove.
    ///
    /// Scoped to a per-node CSS class, so one entry's colours can never leak
    /// onto another's.
    ///
    /// For a `text_area` the node widget is the `GtkScrolledWindow`; the
    /// `GtkTextView` inside it is what paints text, caret and its own `text`
    /// fill, so the stylesheet has to land on the VIEW. Matching only the node
    /// widget (as this did) styled nothing at all for a text area: the desktop
    /// theme's background, text colour and font showed through every author
    /// style. Both get the class — the scrolled window so its own theme chrome
    /// is cleared too; the box itself is painted by the parent (below).
    fn apply_native_widget_css(&mut self, id: u64, style: &StyleRules) {
        let Some(st) = self.nodes.get(&id) else { return };
        let node_widget = st.widget.clone();
        if node_widget.is::<gtk4::Button>() {
            self.apply_button_css(id, &node_widget);
            return;
        }
        let area_view = text_area_view(&node_widget);
        let widget: gtk4::Widget = if node_widget.is::<gtk4::Entry>() {
            node_widget.clone()
        } else if let Some(v) = &area_view {
            v.clone().upcast()
        } else {
            return;
        };

        // The rules are written against this placeholder; the real class
        // name (below) carries a hash of them.
        let class = CSS_CLASS_HOLE;
        let bg = style
            .background
            .as_ref()
            .map(|c| color::to_srgb(&c.resolve()))
            // No author background: transparent, so whatever the framework
            // paints behind shows — never the desktop theme's own fill.
            .unwrap_or([0.0, 0.0, 0.0, 0.0]);
        // Text follows the author's colour, else the ambient cascade — the
        // same rule text nodes use, so an input's text matches the copy around
        // it instead of the desktop theme's foreground.
        let fg = style
            .color
            .as_ref()
            .map(|c| color::to_srgb(&c.resolve()))
            .unwrap_or_else(|| self.ambient_text(id).color);
        let border = build_border(style);
        let radius = len_px(&style.border_top_left_radius);

        // `outline: none` + `box-shadow: none` strip GTK's OWN focus
        // decoration.
        //
        // The framework already owns focus appearance: idea-ui's Field paints a
        // `__state_focused` variant that recolours the border with the
        // `color-focus-ring` token, and the backend flips `StateBits::FOCUSED`
        // through `set_text_input_focus_handler`. Leaving the desktop theme's
        // ring on top gives a second ring the author cannot style, move or
        // remove — appearance the framework cannot control, which is exactly
        // what the one-tree/every-backend contract rules out. Suppressed here
        // so the app's ring is the only one, and an app that wants NO ring gets
        // none.
        //
        // Known gap: author shadows are not translated onto native-painted
        // widgets, so `box-shadow: none` currently drops nothing of the
        // author's — when `shadow_*` reaches this path it must be emitted here
        // rather than blanket-cleared.
        // Text colour and the suppression of the desktop theme's own chrome.
        //
        // The BOX — background, border, radius — is deliberately NOT here. GTK
        // draws widget CSS on the WIDGET, and a text input's widget is smaller
        // than its Taffy frame (its padding becomes GTK margins, then the entry
        // sizes to content): measured 438x30 inside a 480x48 frame. A border
        // drawn there lands ~9px inside the shell's border, so the two read as
        // two concentric rings — the "double ring" on the docs Field page. Web
        // draws the input's box at the input's own border box, so the two
        // coincide and read as one. The box is painted by the parent at the
        // node's Taffy frame instead (see the `set_child_model` call in
        // `apply_style`), which is that same border box.
        //
        // Font: only what the author (or an ancestor) DECLARES — see
        // `text_area::DeclaredFont`. On the class itself, so it reaches the
        // `text` node and the placeholder by inheritance.
        //
        // Placeholder: the text colour at `PLACEHOLDER_ALPHA`, on BOTH the
        // entry's built-in `placeholder` node and a text area's overlay label,
        // so the two controls dim identically and the desktop theme's own
        // placeholder dimming (an `opacity`, reset here) never stacks on top.
        //
        // `textview` padding: zeroed so the text starts exactly at the view's
        // content corner — where the placeholder overlay is pinned and what
        // the autosize measure assumes. Author padding lives on the scrolled
        // window's margins (`apply_style` step 1a), like every leaf.
        let font = self.declared_font(id, style);
        let mut ph = fg;
        ph[3] *= text_area::PLACEHOLDER_ALPHA;
        let css = format!(
            ".{class}, .{class} > text {{ background-image: none; \
             background-color: rgba(0,0,0,0); color: {fg}; caret-color: {fg}; \
             border: 0px solid rgba(0,0,0,0); \
             min-height: 0; min-width: 0; \
             outline: none; outline-width: 0; outline-style: none; \
             box-shadow: none; }} \
             .{class} {{ {font_css}}} \
             textview.{class} {{ padding: 0; }} \
             .{class} > text > placeholder, .{class} .{ph_class} {{ \
             color: {ph}; opacity: 1; }} \
             .{class}:focus, .{class}:focus-visible, .{class}:focus-within, \
             .{class} > text:focus, .{class} > text:focus-visible {{ \
             outline: none; outline-width: 0; outline-style: none; \
             box-shadow: none; }}",
            fg = css_rgba(fg),
            ph = css_rgba(ph),
            font_css = font.css(),
            ph_class = text_area::PLACEHOLDER_CLASS,
        );
        let _ = (bg, border, radius);

        // A text area's measure needs the same font, and a font change
        // changes its height.
        if let Some(ta) = self.text_areas.get(&id) {
            if *ta.font.borrow() != font {
                *ta.font.borrow_mut() = font;
                self.layout.mark_dirty(ta.layout);
            }
        }

        let mut targets = vec![widget];
        if area_view.is_some() {
            targets.push(node_widget);
        }
        self.load_node_css(id, &css, &targets);
    }

    /// A button's `color` and typography: CSS on the `GtkButton`, which its
    /// label and its `leading_icon` / `trailing_icon` inherit, as web applies
    /// them. Only what the button's own style declares, so an unstyled one
    /// keeps the desktop theme's.
    fn apply_button_css(&mut self, id: u64, button: &gtk4::Widget) {
        let Some(st) = self.nodes.get(&id) else { return };
        let (own, layout) = (&st.own_text, st.layout);
        let mut rules = text_area::DeclaredFont {
            family: own.family.clone(),
            size_px: own.size_px,
            weight: own.weight,
            italic: own.italic,
        }
        .css();
        if let Some(color) = own.color {
            rules.push_str(&format!("color: {}; ", css_rgba(color)));
        }
        if rules.is_empty() && !self.native_css.contains_key(&id) {
            return;
        }
        let css = format!(".{CSS_CLASS_HOLE} {{ {rules}}}");
        if self.load_node_css(id, &css, std::slice::from_ref(button)) {
            // The font sizes the label and the 1em icons.
            self.layout.mark_dirty(layout);
            button.queue_resize();
        }
    }

    /// Put `css`, written against [`CSS_CLASS_HOLE`], on `targets` through
    /// node `id`'s own provider. Returns whether the rules changed.
    fn load_node_css(&mut self, id: u64, css: &str, targets: &[gtk4::Widget]) -> bool {
        let Some(first) = targets.first() else { return false };
        let provider = self.native_css.entry(id).or_insert_with(|| {
            let p = gtk4::CssProvider::new();
            gtk4::style_context_add_provider_for_display(
                &gtk4::prelude::WidgetExt::display(first),
                &p,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
            p
        });
        // The class name carries a hash of the rules
        // (`idealyst-native-<id>-css-<hash>`), so every change to them is a
        // class change, and a class never changes meaning. Reloading the
        // provider under an unchanged class is not enough: GTK reuses the
        // node's cached style for an unchanged class set until its window's
        // frame clock runs a full restyle. Before the window's first present
        // there is no frame clock, and the reload is lost even after it is
        // presented. Hosts style nodes before they present, so an input whose
        // colour or font changed during mount kept its first paint
        // (`tests/text_input_retint.rs`, measured on GTK 4.18; the spinner's
        // tint had the same bug, see `set_spinner_tint`). An unchanged style
        // keeps its class, so a re-apply costs no restyle.
        let prefix = format!("idealyst-native-{id}-css-");
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        std::hash::Hash::hash(css, &mut hasher);
        let class = format!("{prefix}{:016x}", std::hash::Hasher::finish(&hasher));
        let changed = !first.has_css_class(&class);
        provider.load_from_data(&css.replace(CSS_CLASS_HOLE, &class));
        for w in targets {
            for old in w.css_classes() {
                if old.starts_with(&prefix) && old != class {
                    w.remove_css_class(&old);
                }
            }
            w.add_css_class(&class);
        }
        changed
    }

    /// Tint a `GtkSpinner`, or with `None` give it back the theme's colour.
    /// GTK draws the spinner as a symbolic icon recoloured by CSS `color`, so
    /// the tint is a per-node class on the node's own provider (the one
    /// `apply_native_widget_css` keeps for self-painted widgets).
    ///
    /// The class name carries the colour (`idealyst-native-<id>-tint-<rrggbbaa>`),
    /// so every tint change is a class change and a class never changes
    /// meaning. Reloading the provider under an unchanged class is not
    /// enough: GTK reuses the node's cached style for an unchanged class
    /// set until its window's frame clock runs a full restyle. Before the
    /// window's first present there is no frame clock, and the reload is
    /// lost even after it is presented. Hosts style nodes before they
    /// present, so a tint that changed during mount stayed in the first
    /// colour, and clearing it never brought the theme's colour back
    /// (`tests/glyph_tint.rs`, measured on GTK 4.18).
    fn set_spinner_tint(&mut self, id: u64, color: Option<&Color>) {
        let Some(widget) = self.nodes.get(&id).map(|st| st.widget.clone()) else { return };
        let prefix = format!("idealyst-native-{id}-tint-");
        for old in widget.css_classes() {
            if old.starts_with(&prefix) {
                widget.remove_css_class(&old);
            }
        }
        // `None`: without the class the spinner resolves to the theme's
        // colour. The provider's stale rule names a class nothing carries.
        let Some(c) = color else { return };
        let rgba = color::to_srgb(c);
        let hex: String = rgba.iter().map(|v| format!("{:02x}", (v * 255.0).round() as u8)).collect();
        let class = format!("{prefix}{hex}");
        let css = format!(".{class} {{ color: {}; }}", css_rgba(rgba));
        let provider = self.native_css.entry(id).or_insert_with(|| {
            let p = gtk4::CssProvider::new();
            gtk4::style_context_add_provider_for_display(
                &gtk4::prelude::WidgetExt::display(&widget),
                &p,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
            p
        });
        provider.load_from_data(&css);
        widget.add_css_class(&class);
    }

    /// Re-run [`Self::apply_native_widget_css`] with the node's last style —
    /// after it gains ancestors (`insert`) or an ancestor's inheritable text
    /// properties change (`refresh_inherited_text`).
    fn reapply_native_widget_css(&mut self, id: u64) {
        if let Some(style) = self.native_styles.get(&id).cloned() {
            self.apply_native_widget_css(id, &style);
        }
    }

    /// What a node INHERITS: for each property, the nearest ancestor that
    /// declares it.
    ///
    /// This is the CSS cascade, which native backends otherwise lack. Web
    /// resolves it for free — an unstyled `<span>` inherits `color` and the
    /// font, an icon's `currentColor` resolves the same way — so without this a
    /// text node fell back to `TextPaint::default()`: opaque black at 16px in
    /// the system font. Correct-looking under a light theme, invisible under a
    /// dark one, and the wrong size and face everywhere.
    ///
    /// Properties resolve INDEPENDENTLY: an ancestor that sets only a colour
    /// does not stop the search for a font, exactly as in CSS.
    fn ambient_text(&self, id: u64) -> text::Inherited {
        let mut out = text::Inherited::default();
        let (mut have_color, mut have_family) = (false, false);
        let (mut have_size, mut have_weight, mut have_italic) = (false, false, false);
        let mut cur = self.parent_of.get(&id).copied();
        while let Some(node_id) = cur {
            let Some(st) = self.nodes.get(&node_id) else { break };
            if !st.own_text.is_empty() {
                let o = &st.own_text;
                if !have_color {
                    if let Some(c) = o.color {
                        out.color = c;
                        have_color = true;
                    }
                }
                if !have_family {
                    if let Some(f) = &o.family {
                        out.family = Some(f.clone());
                        have_family = true;
                    }
                }
                if !have_size {
                    if let Some(v) = o.size_px {
                        out.size_px = v;
                        have_size = true;
                    }
                }
                if !have_weight {
                    if let Some(w) = o.weight {
                        out.weight = w;
                        have_weight = true;
                    }
                }
                if !have_italic {
                    if let Some(i) = o.italic {
                        out.italic = i;
                        have_italic = true;
                    }
                }
                if have_color && have_family && have_size && have_weight && have_italic {
                    break;
                }
            }
            cur = self.parent_of.get(&node_id).copied();
        }
        out
    }

    /// Re-apply inherited text properties through a subtree.
    ///
    /// Needed because inheritance is resolved at style time: when an ancestor
    /// changes (a theme swap re-runs the app's stylesheets), every descendant
    /// that inherits has already resolved against the OLD values. A descendant
    /// that declares the property itself terminates that property's walk — it
    /// and its subtree are unaffected, exactly as in CSS.
    fn refresh_inherited_text(&mut self, id: u64) {
        let kids = self.children.get(&id).cloned().unwrap_or_default();
        for kid in kids {
            let Some(st) = self.nodes.get(&kid) else { continue };
            let declares_all = !st.own_text.color.is_none()
                && st.own_text.family.is_some()
                && st.own_text.size_px.is_some();
            if declares_all {
                continue; // nothing inheritable left to change beneath it
            }
            let inherited = self.ambient_text(kid);
            let kind = st.kind;
            let widget = st.widget.clone();
            match kind {
                NodeKind::Text => {
                    if let Some(st) = self.nodes.get_mut(&kid) {
                        let own = st.own_text.clone();
                        // Own declarations still win over the refreshed values.
                        st.text.color = own.color.unwrap_or(inherited.color);
                        st.text.family = own.family.clone().or(inherited.family.clone());
                        st.text.size_px = own.size_px.unwrap_or(inherited.size_px);
                        st.text.weight = own.weight.unwrap_or(inherited.weight);
                        st.text.italic = own.italic.unwrap_or(inherited.italic);
                        let paint = st.text.clone();
                        if let Some(label) = widget.downcast_ref::<gtk4::Label>() {
                            text::apply(label, &paint);
                        }
                    }
                }
                _ => {
                    if let Some(ic) = widget.downcast_ref::<icon::IdealystIcon>() {
                        if !ic.has_explicit_color() {
                            let own = self.nodes.get(&kid).and_then(|st| st.own_text.color);
                            ic.set_color(own.unwrap_or(inherited.color));
                        }
                    }
                    self.reapply_native_widget_css(kid);
                }
            }
            self.refresh_inherited_text(kid);
        }
    }

    fn rebuild_transform(&self, id: u64, quiet: bool) {
        let Some(st) = self.nodes.get(&id) else {
            return;
        };
        let (x, y, w, h) = st.frame;
        let shown = st.transform.at(runtime_shared::time::now_micros());
        let xf = transform::build_child_transform(&shown, (x, y), (w, h));
        let widget = st.widget.clone();
        // The root's parent is the window (no transform slot — it fills
        // the window); every other node's parent is an IdealystView, or
        // a ScrolledWindow's inner Fixed.
        if let Some(parent) = widget.parent() {
            if let Some(iv) = parent.downcast_ref::<IdealystView>() {
                if quiet {
                    iv.set_child_transform_quiet(&widget, Some(xf));
                } else {
                    iv.set_child_transform(&widget, Some(xf));
                }
            } else if let Some(fixed) = parent.downcast_ref::<gtk4::Fixed>() {
                fixed.set_child_transform(&widget, Some(&xf));
            }
        }
    }

    /// Restack a parent's children in `runtime_shared::style::z_paint_order`
    /// (ascending `z`, ties in tree order): the GTK sibling list AND, for an
    /// `IdealystView`, its paint Vec. Moving the widgets themselves is what
    /// keeps hit-testing on paint order — GTK picks children
    /// last-sibling-first, so reordering only the paint Vec would draw a
    /// raised sibling on top while the later sibling under it still took
    /// the click. A scroll view's children live in its `GtkFixed`
    /// document, which paints and picks in sibling order.
    fn reorder_siblings(&mut self, parent_id: u64) {
        let Some(ids) = self.children.get(&parent_id) else {
            return;
        };
        let zs: Vec<f32> = ids.iter().map(|id| self.nodes.get(id).map_or(0.0, |s| s.z)).collect();
        let max = zs.iter().copied().filter(|z| !z.is_nan()).fold(0.0, f32::max);
        let order: Vec<gtk4::Widget> = runtime_shared::style::z_paint_order(&zs)
            .into_iter()
            .filter_map(|i| self.nodes.get(&ids[i]).map(|s| s.widget.clone()))
            .collect();
        let Some(parent) = self.nodes.get_mut(&parent_id) else {
            return;
        };
        parent.child_z_max = max;
        let parent_w = parent.widget.clone();
        if let Some(iv) = parent_w.downcast_ref::<IdealystView>() {
            iv.reorder_children(&order);
        } else if let Some(scrolled) = parent_w.downcast_ref::<gtk4::ScrolledWindow>() {
            if let Some(inner) = scroll_document(scrolled) {
                view::restack_widgets(inner.upcast_ref(), &order);
            }
        }
    }

    /// The Pango font map GTK resolves text through (for registering
    /// embedded `face!` fonts). Read from the host window's context.
    fn font_map(&self) -> Option<gtk4::pango::FontMap> {
        self.host_window.pango_context().font_map()
    }
}

// =========================================================================
// GTK mechanism, as inherent methods. `newcore.rs` implements
// `runtime_scene::Host` + the caps traits on top by delegating here.
// =========================================================================

impl LinuxBackend {

    fn color_scheme(&self) -> ColorScheme {
        // The desktop portal's setting; followed through its
        // `SettingChanged` signal (`app_situation`).
        crate::app_situation::read_color_scheme()
    }

    fn platform(&self) -> Platform {
        Platform::Custom("linux")
    }

    fn create_view(&mut self, _a11y: &AccessibilityProps) -> LinuxNode {
        let widget = IdealystView::new();
        self.wrap(widget.upcast::<gtk4::Widget>(), NodeKind::View)
    }

    fn create_text(&mut self, content: &str, _a11y: &AccessibilityProps) -> LinuxNode {
        let label = gtk4::Label::new(Some(content));
        label.set_wrap(true);
        label.set_xalign(0.0);
        let node = self.wrap(label.clone().upcast::<gtk4::Widget>(), NodeKind::Text);
        // Push the framework's DEFAULT text paint immediately, rather than
        // waiting for an `apply_style` that may never come.
        //
        // A GtkLabel with no Pango attributes renders in the user's SYSTEM
        // GTK theme font and colour. Text whose author style mentions no
        // colour therefore painted near-WHITE on a dark desktop theme and
        // near-black on a light one — the same tree looking different on two
        // Linux machines, and on a dark desktop simply invisible against the
        // app canvas (which `install_canvas_background` pins to #ffffff for
        // exactly this reason). Found on the `idea-ui-docs` Calendar page:
        // every day number was styled for size/weight only, so the cells
        // rendered blank.
        //
        // `NodeState.text` is already seeded with `TextPaint::default()`, so
        // this just makes the widget agree with the state the backend
        // believes it is in; a later `apply_style` resolves over the same
        // default and nothing else changes.
        text::apply(&label, &text::TextPaint::default());
        // Give Taffy the label's intrinsic size so flex layout can size
        // + center text. The closure reads the label live at compute
        // time, so it reflects the font `apply_style` sets afterward.
        if let Some(layout) = self.nodes.get(&node.id).map(|s| s.layout) {
            let label_for_measure = label.clone();
            self.layout.set_measure_fn(
                layout,
                Rc::new(move |known, available| {
                    text::measure(&label_for_measure, known, available)
                }),
            );
        }
        node
    }

    fn create_button(
        &mut self,
        label: &str,
        on_click: &Action,
        leading_icon: Option<&runtime_shared::primitives::icon::IconData>,
        trailing_icon: Option<&runtime_shared::primitives::icon::IconData>,
        _a11y: &AccessibilityProps,
    ) -> LinuxNode {
        let button = gtk4::Button::with_label(label);
        button::set_icons(&button, leading_icon, trailing_icon);
        let fire = on_click.fire.clone();
        button.connect_clicked(move |_| (fire)());
        self.wrap_measured(button.upcast::<gtk4::Widget>(), NodeKind::Other)
    }

    fn create_pressable(
        &mut self,
        on_click: Rc<dyn Fn()>,
        a11y: &AccessibilityProps,
    ) -> LinuxNode {
        self.pressable_with(on_click, runtime_shared::PressActivation::Release, a11y)
    }

    /// [`Self::create_pressable`] whose `on_press` fires as the primary
    /// button goes DOWN (`PressActivation::Down`), for a menu button whose
    /// menu is open before the release.
    ///
    /// The gesture CLAIMS the sequence at the press. GTK then cancels the
    /// sequence for every other widget on the event's path, so the press
    /// and its release never reach an ancestor's gestures (a release-mode
    /// pressable around this one does not also fire), and nothing is
    /// connected to `released`, so the rest of the press fires nothing.
    /// Like the release-mode gesture it only sees the primary button.
    fn create_pressable_on_down(
        &mut self,
        on_press: Rc<dyn Fn()>,
        a11y: &AccessibilityProps,
    ) -> LinuxNode {
        self.pressable_with(on_press, runtime_shared::PressActivation::Down, a11y)
    }

    /// The pressable container both activation modes share: a styled
    /// `IdealystView` with one click gesture. The mode is read per press, so
    /// a live `activation` only writes the cell.
    ///
    /// `GestureClick` listens to the primary button only (its `button`
    /// defaults to `GDK_BUTTON_PRIMARY`), so a right-click fires nothing.
    fn pressable_with(
        &mut self,
        on_press: Rc<dyn Fn()>,
        activation: runtime_shared::PressActivation,
        a11y: &AccessibilityProps,
    ) -> LinuxNode {
        use runtime_shared::PressActivation;
        let mode = Rc::new(std::cell::Cell::new(activation));
        let gesture = gtk4::GestureClick::new();
        // Named so `states::attach` can group its press-state gesture with
        // it (see there).
        gesture.set_name(Some(PRESS_GESTURE_NAME));
        // One gesture keeps the mode it began with: a press whose handler
        // switches `activation` must not fire again on its release.
        let pressed_as = Rc::new(std::cell::Cell::new(activation));
        let (now, at_press, fire) = (mode.clone(), pressed_as.clone(), on_press.clone());
        gesture.connect_pressed(move |g, _, _, _| {
            at_press.set(now.get());
            if at_press.get() == PressActivation::Down {
                g.set_state(gtk4::EventSequenceState::Claimed);
                (fire)();
            }
        });
        gesture.connect_released(move |_, _, _, _| {
            if pressed_as.get() == PressActivation::Release {
                (on_press)();
            }
        });
        let widget: IdealystView = gtk4::glib::Object::builder()
            .property("accessible-role", pressable_gtk_role(a11y))
            .build();
        widget.add_controller(gesture);
        apply_pressable_a11y(widget.upcast_ref(), a11y);
        let node = self.wrap(widget.upcast::<gtk4::Widget>(), NodeKind::Pressable);
        self.live.pressable_modes.insert(node.id, mode);
        node
    }

    fn install_touch_handler(
        &mut self,
        node: &LinuxNode,
        handler: runtime_shared::TouchHandler,
    ) {
        // The trait's default body is a NO-OP, so leaving this
        // unimplemented is invisible: `.on_touch()` views render fine
        // and simply never fire. See `touch.rs`.
        touch::install(&node.widget, handler);
    }

    fn install_file_drop_handler(
        &mut self,
        node: &LinuxNode,
        handler: runtime_shared::FileDropHandler,
    ) {
        // Like `install_touch_handler`, the trait default is a NO-OP — which
        // is exactly what left the file-picker SDK's `FileDropZone` inert on
        // Linux. Attach a GTK `DropTarget` so an OS file drag reaches the
        // handler (and thence `picked_from_dropped`). See `file_drop.rs`.
        file_drop::install(&node.widget, handler);
    }

    fn insert(&mut self, parent: &mut LinuxNode, child: LinuxNode) {
        // Portal containers are NOT children of the element that declared
        // them. `create_portal` mounts the container into the window-level
        // `gtk::Overlay` and gives it its own detached Taffy root (laid out
        // from the container's own `size_allocate` — see `portal.rs`). The
        // scene still calls `insert(declaration_parent, portal_node)` for
        // it, exactly as it does for any other returned node, so the
        // BACKEND has to skip it — macOS/iOS do this via `portal_roots`
        // too.
        //
        // Without the skip a portal is doubly broken. GTK-side,
        // `iv.add_child` reparents the container into the declaration
        // site, so `attach_to_overlay`'s idle then finds `parent().is_some()`
        // and bails — the overlay never happens and the content renders
        // INLINE where it was declared. Taffy-side, the container becomes a
        // real flex child of that parent while still carrying its
        // full-viewport `100% x 100%` placement style, which blows out the
        // parent's layout. That pair is the "popover renders inline and is
        // really funky" bug.
        //
        // Realize inserts a portal node into its declaration parent; keeping
        // it out of that parent is the backend's job.
        if self.portal_roots.contains(&child.id) {
            return;
        }

        // Inserting INTO an anchored portal: this child becomes the one
        // re-pinned to the trigger. Latest wins — see `portal_anchor_child`.
        if self.portal_anchors.contains_key(&parent.id) {
            self.portal_anchor_child.insert(parent.id, child.id);
        }

        let (Some(parent_layout), Some(child_layout)) = (
            self.nodes.get(&parent.id).map(|s| s.layout),
            self.nodes.get(&child.id).map(|s| s.layout),
        ) else {
            return;
        };
        self.layout.add_child(parent_layout, child_layout);

        // Track tree order + parent linkage for z restacking.
        self.children.entry(parent.id).or_default().push(child.id);
        self.parent_of.insert(child.id, parent.id);
        // A native control styled before it had ancestors resolved its
        // inherited colour / font against nothing; resolve again now.
        self.reapply_native_widget_css(child.id);

        // GTK attach. `finish`/`relayout` writes the real transform.
        // Most parents are IdealystView; ScrolledWindow routes to its
        // inner Fixed document.
        if let Some(iv) = parent.widget.downcast_ref::<IdealystView>() {
            iv.add_child(&child.widget);
            // A text leaf's box is painted by this parent, and `apply_style`
            // ran before the child had one — so hand it over now. Without
            // this the recorded model never reaches a painter and the box
            // silently never draws (a pill drawn as one styled `text` node
            // is an invisible pill).
            if let Some(cs) = self.nodes.get(&child.id) {
                if cs.text_box.paints() {
                    iv.set_child_model(&child.widget, cs.text_box.clone());
                }
            }
        } else if let Some(scrolled) = parent.widget.downcast_ref::<gtk4::ScrolledWindow>() {
            if let Some(inner) = scroll_document(scrolled) {
                inner.put(&child.widget, 0.0, 0.0);
            } else {
                // Never silently drop a child: an unparented widget is
                // laid out but invisible, which reads as "the backend
                // rendered nothing" and is near-impossible to spot.
                eprintln!(
                    "[backend-linux] scroll_view has no Fixed document; \
                     dropping child {} (this is a bug)",
                    child.id,
                );
            }
        }

        // Appended last = stacked last, which is right unless an earlier
        // sibling's z is above this child's (`z_paint_order` puts a later
        // sibling on top only at equal or higher z). `apply_style` usually
        // runs before `insert`, so a raised child's z is already set here.
        let child_z = self.nodes.get(&child.id).map_or(0.0, |s| s.z);
        let mut restack = false;
        if let Some(ps) = self.nodes.get_mut(&parent.id) {
            if child_z < ps.child_z_max {
                restack = true;
            } else {
                ps.child_z_max = child_z;
            }
        }
        if restack {
            self.reorder_siblings(parent.id);
        }
    }

    fn clear_children(&mut self, node: &LinuxNode) {
        if let Some(st) = self.nodes.get_mut(&node.id) {
            st.child_z_max = 0.0;
        }
        if let Some(iv) = node.widget.downcast_ref::<IdealystView>() {
            iv.remove_all_children();
        } else if let Some(scrolled) = node.widget.downcast_ref::<gtk4::ScrolledWindow>() {
            if let Some(inner) = scroll_document(scrolled) {
                let mut child = inner.first_child();
                while let Some(c) = child {
                    let next = c.next_sibling();
                    inner.remove(&c);
                    child = next;
                }
            }
        }
        // Detach from the LAYOUT tree too, not just GTK and the tracking
        // maps. Taffy is a separate tree: unparenting a widget doesn't
        // remove its layout node, so a cleared subtree keeps reserving
        // its old space forever. The website's `lazy!`-loaded Simulator
        // showed this exactly — its pre-load placeholder was cleared and
        // unparented, but its 681px-tall layout node stayed a child, so
        // the real phone rendered pushed 681px down the column from where
        // every other backend puts it.
        let parent_layout = self.nodes.get(&node.id).map(|s| s.layout);
        if let Some(ids) = self.children.remove(&node.id) {
            for id in ids {
                self.parent_of.remove(&id);
                if let (Some(parent_layout), Some(child_layout)) =
                    (parent_layout, self.nodes.get(&id).map(|s| s.layout))
                {
                    self.layout.remove_child(parent_layout, child_layout);
                }
            }
        }
    }

    fn update_text(&mut self, node: &LinuxNode, content: &str) {
        if let Some(label) = node.widget.downcast_ref::<gtk4::Label>() {
            label.set_text(content);
        }
    }

    fn update_button_label(&mut self, node: &LinuxNode, label: &str) {
        if let Some(btn) = node.widget.downcast_ref::<gtk4::Button>() {
            button::set_label(btn, label);
        }
    }

    /// Set or swap a button's icons; its size follows.
    fn update_button_icons(
        &mut self,
        node: &LinuxNode,
        leading_icon: Option<&runtime_shared::primitives::icon::IconData>,
        trailing_icon: Option<&runtime_shared::primitives::icon::IconData>,
    ) {
        let Some(btn) = node.widget.downcast_ref::<gtk4::Button>() else { return };
        button::set_icons(btn, leading_icon, trailing_icon);
        if let Some(layout) = self.nodes.get(&node.id).map(|s| s.layout) {
            self.layout.mark_dirty(layout);
        }
        btn.queue_resize();
    }

    fn apply_style(&mut self, node: &LinuxNode, style: &Rc<StyleRules>) {
        let id = node.id;
        let Some((layout, kind)) = self.nodes.get(&id).map(|s| (s.layout, s.kind)) else {
            return;
        };

        // 1. Layout — push flex/size/position/padding/margin into Taffy. A
        // portal container keeps its placement as the base (see
        // `portal_placements`).
        match self.portal_placements.get(&id) {
            Some(placement) => {
                let layered = placement.clone().merge(style);
                self.layout.set_author_style(layout, &layered);
                self.live.portal_styles.insert(id, style.clone());
            }
            None => {
                self.layout.set_author_style(layout, style);
            }
        }

        // `display: none`: layout zeroes the subtree (Taffy
        // `Display::None`); an unmapped GTK widget also stops drawing,
        // picking and appearing to AT-SPI, which a zero-size one does not.
        if let Some(hidden) = self.display_none.update(id, style) {
            node.widget.set_visible(!hidden);
        }

        // 1-. Record what this node DECLARES for each inheritable property, so
        // descendants that declare none can inherit it (the cascade, which this
        // backend has to resolve itself — see `ambient_text`).
        let declared = OwnText {
            color: style.color.as_ref().map(|c| color::to_srgb(&c.resolve())),
            family: style.font_family.as_ref().and_then(text::family_name),
            size_px: match style.font_size.as_ref().map(|t| t.resolve()) {
                Some(Length::Px(v)) => Some(v),
                _ => None,
            },
            weight: style.font_weight,
            italic: style
                .font_style
                .map(|s| matches!(s, runtime_shared::FontStyle::Italic)),
        };
        let inheritable_changed = self
            .nodes
            .get(&id)
            .map(|st| st.own_text != declared)
            .unwrap_or(false);
        if let Some(st) = self.nodes.get_mut(&id) {
            st.own_text = declared;
        }

        // 1a. Padding on a LEAF widget → GTK margins.
        //
        // Taffy sizes a node's box to INCLUDE its padding and insets any
        // children accordingly — which is the whole story for an
        // `IdealystView`, since its children are separate widgets we
        // position ourselves. A leaf paints its own content across its
        // entire allocation instead, so a `GtkLabel` (plain text, and the
        // `codeblock` SDK's rendered source) ignored padding completely
        // and sat flush against its background edge, unlike every other
        // backend.
        //
        // GTK margins are the right target: `gtk_widget_allocate` takes
        // the full box and the widget subtracts its margins to get the
        // content area, so allocating the Taffy frame (padding included)
        // and setting margins equal to the padding insets the content by
        // exactly the padding — no double-counting. The border takes layout
        // space too, so the margin is border plus padding
        // (`StyleRules::content_insets`).
        if let Some(st) = self.nodes.get(&id) {
            if !st.widget.is::<IdealystView>() {
                let w = st.widget.clone();
                let i = style.content_insets();
                w.set_margin_top(i.top.round() as i32);
                w.set_margin_bottom(i.bottom.round() as i32);
                w.set_margin_start(i.left.round() as i32);
                w.set_margin_end(i.right.round() as i32);
            }
        }

        // 1b. `position: sticky` — register (or drop) the pin. Taffy
        // treats sticky as relative and places the node normally; the pin
        // is a purely visual offset applied on scroll, so the flow around
        // it never reflows. Re-registering on every restyle keeps the
        // threshold live and drops the entry when a node stops being
        // sticky.
        self.sticky_nodes.remove(&id);
        if matches!(style.position, Some(runtime_shared::Position::Sticky)) {
            // Record the intent only — the scroll container is resolved
            // lazily (see `StickyEntry::scroll`). Re-inserting on every
            // restyle keeps the threshold live and re-resolves the
            // ancestor in case the node was reparented.
            self.sticky_nodes.insert(
                id,
                StickyEntry {
                    scroll: None,
                    insets: runtime_shared::sticky::StickyInsets::from_style(style),
                },
            );
        }

        // 1c. Sibling stacking. Written on every application so a style
        // without `z_index` restores the default; sticky's raise comes from
        // the same `stacking_z()`. A node not inserted yet is placed by
        // `insert`. A virtualizer row root has no tracked parent; its rows
        // restack inside the virtualizer (see `virtualizer.rs`).
        let z = style.stacking_z() as f32;
        let mut restack = None;
        let mut z_changed = false;
        if let Some(st) = self.nodes.get_mut(&id) {
            if st.z != z {
                st.z = z;
                z_changed = true;
                restack = self.parent_of.get(&id).copied();
            }
        }
        if let Some(pid) = restack {
            self.reorder_siblings(pid);
        } else if z_changed && self.portal_roots.contains(&id) {
            // A portal container has no tracked parent: it stacks among the
            // window overlay's portals.
            if let Some(st) = self.nodes.get(&id) {
                portal::set_z(&st.widget, z);
            }
        } else if z_changed {
            virtualizer::cell_z_changed(id, z);
        }

        // 2. Opacity (all kinds) + static transform (all kinds).
        if let Some(st) = self.nodes.get_mut(&id) {
            st.static_opacity = style.opacity.as_ref().map(|t| t.resolve()).unwrap_or(1.0);
            let eff = st.anim_opacity.unwrap_or(st.static_opacity);
            st.widget.set_opacity(eff as f64);

            // `pointer_events: None` → the widget must be transparent to
            // input. GTK hit-tests purely on geometry; opacity 0 still
            // swallows events, so an "invisible" overlay stays a wall.
            // `AppShell`'s scrim is exactly this: a full-window Pressable
            // painted OVER the content and marked `PointerEvents::None`
            // while the sidebar is pinned (see its
            // `pinned_overlay_shows_panel_and_inerts_scrim` test). Until
            // this was honored the scrim ate every scroll and click over
            // the main content — the page couldn't scroll and no link in
            // it could be followed, while the sidebar (painted ABOVE the
            // scrim) worked fine and made it look like a scroll bug.
            //
            // CSS `pointer-events` inherits and a descendant can opt back
            // in with `Auto` — the click-through overlay (`ToastHost`) is
            // built on exactly that. A view container models it in its own
            // `contains` (see `IdealystView::set_pointer_events`), which
            // keeps `Auto` descendants pickable; `can-target` would drop
            // the whole subtree. A leaf widget (a `GtkLabel` is final, so
            // it has no `contains` of ours) has no framework children to
            // keep, so `can-target` is exact for its OWN explicit value.
            // The remaining divergence: a leaf with no value of its own
            // under a `none` view still picks. The Apple backends walk the
            // full chain in `backend-apple-core`'s `pointer_events_policy`.
            match st.widget.downcast_ref::<IdealystView>() {
                Some(view) => {
                    view.set_pointer_events(style.pointer_events);
                    st.widget.set_can_target(true);
                }
                None => st
                    .widget
                    .set_can_target(!matches!(style.pointer_events, Some(PointerEvents::None))),
            }
            st.transform.statik = style
                .transform
                .as_ref()
                .map(|v| transform::fold_static(v))
                .unwrap_or_default();
            // A changed transform tweens over `transform_transition` from
            // where it stands, or jumps without one; `pump` steps it.
            let now = runtime_shared::time::now_micros();
            if st.transform.transition.restyle(st.transform.statik, style.transform_transition.as_ref(), now) {
                self.transform_tweens.borrow_mut().insert(id);
            }
        }
        self.rebuild_transform(id, false);

        // 2a. Pointer affordance. Kind-independent, like opacity above:
        // `cursor` is a plain visual property that applies to any widget
        // the pointer can be over, not just interactive ones (a `Text`
        // node can carry `Cursor::Text`).
        //
        // This was simply UNIMPLEMENTED — `apply_style` never read
        // `style.cursor`, so every clickable on Linux kept the plain
        // arrow while the identical tree showed a hand on web and macOS.
        // The framework sets no default cursor anywhere; idea-ui opts its
        // clickables into `Cursor::Pointer` through this property and
        // that is the only source of truth, so dropping it here is the
        // entire symptom.
        //
        // Always write, including the `None` (unset) case: styles
        // re-apply reactively, and leaving a stale cursor installed when
        // a restyle drops the property would strand the old affordance
        // on the widget.
        if let Some(st) = self.nodes.get(&id) {
            match style.cursor.and_then(cursor::cursor_name) {
                Some(name) => st.widget.set_cursor_from_name(Some(name)),
                None => st.widget.set_cursor(None),
            }
        }

        // 3. Per-kind visuals.
        match kind {
            NodeKind::View | NodeKind::Pressable | NodeKind::Anchor => {
                let pm = build_paint_model(style);
                if let Some(st) = self.nodes.get(&id) {
                    if let Some(v) = st.widget.downcast_ref::<IdealystView>() {
                        v.set_model(pm);
                    }
                }
            }
            NodeKind::Text => {
                let inherited = self.ambient_text(id);
                if let Some(st) = self.nodes.get_mut(&id) {
                    st.text = text::resolve(style, &st.text, &inherited);
                    if let Some(label) = st.widget.downcast_ref::<gtk4::Label>() {
                        text::apply(label, &st.text);
                    }
                }
                // A text primitive's BOX — background / gradient / border /
                // corner radius — is honoured too.
                //
                // This arm used to resolve typography and colour only, so
                // anything else a stylesheet put on a `text` node was dropped
                // on this backend while web handed the same `StyleRules` to a
                // `<span>` and CSS painted all of it. A pill drawn as one styled
                // `text` is exactly that shape (white text on a coloured fill), so on
                // GTK it rendered white text on the page background — nothing
                // visible at all in the light theme.
                //
                // The parent does the painting: `GtkLabel` is final in GTK4 so
                // a text leaf can't subclass its way to a box, and it has no
                // `IdealystView` of its own. The parent already paints boxes
                // and already tracks this child's frame and transform.
                let pm = build_paint_model(style);
                if let Some(st) = self.nodes.get_mut(&id) {
                    st.text_box = pm.clone();
                }
                // Push it now if the parent already exists; `insert` pushes it
                // for the (usual) case where the style landed first.
                if let Some(st) = self.nodes.get(&id) {
                    let widget = st.widget.clone();
                    if let Some(parent) =
                        widget.parent().and_then(|p| p.downcast::<IdealystView>().ok())
                    {
                        parent.set_child_model(&widget, pm);
                    }
                }
            }
            NodeKind::Other => {
                // Widgets GTK paints itself (`GtkEntry`, a `text_area`'s
                // `GtkTextView`) take the app's colours rather than the
                // desktop theme's.
                let is_native_painted = self.nodes.get(&id).is_some_and(|st| {
                    st.widget.is::<gtk4::Entry>() || text_area_view(&st.widget).is_some()
                });
                if is_native_painted {
                    self.native_styles.insert(id, style.clone());
                }
                if let Some(entry) = self.nodes.get(&id).and_then(|st| st.widget.downcast_ref::<gtk4::Entry>()) {
                    gtk4::prelude::EditableExt::set_alignment(entry, text::entry_xalign(style.text_align));
                }
                if let Some(view) = self.nodes.get(&id).and_then(|st| text_area_view(&st.widget)) {
                    view.set_justification(text::text_area_justification(style.text_align));
                }
                self.apply_native_widget_css(id, style);
                // …and their BOX is painted by the parent at this node's Taffy
                // frame, so it lands on the same border box web draws on rather
                // than inset by the widget's margins. Same mechanism a text
                // leaf uses; see `IdealystView::set_child_model`. For a text
                // area that frame is the scrolled window's, and the view, its
                // `text` node and the scrolled window are all transparent
                // (above), so this paint IS the visible box.
                if let Some(st) = self.nodes.get(&id) {
                    if is_native_painted {
                        let pm = build_paint_model(style);
                        let widget = st.widget.clone();
                        if let Some(stm) = self.nodes.get_mut(&id) {
                            stm.text_box = pm.clone();
                        }
                        if let Some(parent) = widget
                            .parent()
                            .and_then(|p| p.downcast::<IdealystView>().ok())
                        {
                            parent.set_child_model(&widget, pm);
                        }
                    }
                }
                // An icon's tint (`runtime_shared::glyph_tint`): its `color`
                // prop, else its OWN style's `color`, else the ambient text
                // colour, which is what web's `currentColor` gives for free.
                // Without the ambient fallback it painted the hardcoded
                // `DEFAULT_ICON_COLOR` (opaque black), invisible under a dark
                // theme; without its own colour first, a sheet could not tint
                // its icon at all.
                if let Some(st) = self.nodes.get(&id) {
                    if let Some(ic) = st.widget.downcast_ref::<icon::IdealystIcon>() {
                        if !ic.has_explicit_color() {
                            let color = st.own_text.color.unwrap_or_else(|| self.ambient_text(id).color);
                            ic.set_color(color);
                        }
                    }
                }
                // A spinner's tint from its own style's `color`, unless its
                // prop owns it.
                if self.glyph_tints.contains(&id) {
                    match &style.color {
                        Some(c) => self.live.spinner_sheet_colors.insert(id, c.resolve()),
                        None => self.live.spinner_sheet_colors.remove(&id),
                    };
                }
                if let Some(change) = self.glyph_tints.update(&id, style) {
                    let tint = match change {
                        runtime_shared::TintChange::Paint(c) => Some(c),
                        runtime_shared::TintChange::Default => None,
                    };
                    self.set_spinner_tint(id, tint.as_ref());
                }
                // Image nodes are `gtk::Picture` (NodeKind::Other). Honor
                // `object_fit` → `content-fit` here — the framework calls
                // `apply_style` separately from `create_image`, so this is
                // where a reactive or static `object_fit` lands (default
                // `Contain`, matching the framework-wide default).
                if let Some(st) = self.nodes.get(&id) {
                    if let Some(pic) = st.widget.downcast_ref::<gtk4::Picture>() {
                        let fit = style.object_fit.unwrap_or_default();
                        let position = style.object_position.unwrap_or_default();
                        image::apply_fit_and_position(pic, fit, position);
                    }
                }
            }
        }

        // 4. A changed declaration re-flows through the subtree.
        //
        // Inheritance is resolved at style time, so descendants that inherit
        // have already resolved against the OLD colour — a theme swap would
        // leave them on it. Descendants that declare their own colour stop the
        // walk, exactly as in CSS.
        if inheritable_changed {
            self.refresh_inherited_text(id);
        }
    }

    fn set_animated_f32(&mut self, node: &LinuxNode, prop: AnimProp, value: f32) {
        let id = node.id;
        let mut reorder_parent: Option<u64> = None;
        let mut row_z: Option<f32> = None;
        if let Some(st) = self.nodes.get_mut(&id) {
            match prop {
                AnimProp::Opacity => {
                    st.anim_opacity = Some(value);
                    st.widget.set_opacity(value as f64);
                    return;
                }
                AnimProp::TranslateX => st.transform.animated.translate_x = value,
                AnimProp::TranslateY => st.transform.animated.translate_y = value,
                AnimProp::Scale => st.transform.animated.scale = value,
                AnimProp::ScaleX => st.transform.animated.scale_x = value,
                AnimProp::ScaleY => st.transform.animated.scale_y = value,
                AnimProp::RotateZ => st.transform.animated.rotate_deg = value,
                AnimProp::ZIndex => {
                    if st.z != value {
                        st.z = value;
                        reorder_parent = self.parent_of.get(&id).copied();
                        // A virtualizer row root has no tracked parent; its
                        // rows restack inside the virtualizer.
                        if reorder_parent.is_none() {
                            row_z = Some(value);
                        }
                    }
                }
                // MaxHeight would drive a Taffy reflow; welcome doesn't
                // use it, so it's a no-op here rather than a wrong write.
                _ => return,
            }
        }
        if let Some(z) = row_z {
            virtualizer::cell_z_changed(id, z);
        } else if let Some(pid) = reorder_parent {
            self.reorder_siblings(pid);
        } else {
            self.rebuild_transform(id, false);
        }
    }

    fn set_animated_color(&mut self, node: &LinuxNode, prop: AnimProp, value: [f32; 4]) {
        let id = node.id;
        let Some(st) = self.nodes.get_mut(&id) else {
            return;
        };
        match prop {
            AnimProp::BackgroundColor => {
                if let Some(v) = st.widget.downcast_ref::<IdealystView>() {
                    v.update_model(|m| m.background = Some(value));
                }
            }
            AnimProp::ForegroundColor => {
                st.text.color = value;
                if let Some(label) = st.widget.downcast_ref::<gtk4::Label>() {
                    text::apply(label, &st.text);
                }
            }
            AnimProp::GradientStopColor(idx) => {
                if let Some(v) = st.widget.downcast_ref::<IdealystView>() {
                    v.update_model(|m| {
                        if let Some(g) = &mut m.gradient {
                            if let Some(stop) = g.stops.get_mut(idx as usize) {
                                stop.1 = value;
                            }
                        }
                    });
                }
            }
            _ => {}
        }
    }

    fn make_view_handle(&self, node: &LinuxNode) -> runtime_shared::ViewHandle {
        handles::make_view_handle(self, node)
    }

    fn make_scroll_view_handle(
        &self,
        node: &LinuxNode,
    ) -> runtime_shared::primitives::scroll_view::ScrollViewHandle {
        handles::make_scroll_view_handle(self, node)
    }

    fn make_text_handle(&self, node: &LinuxNode) -> runtime_shared::TextHandle {
        handles::make_text_handle(self, node)
    }

    fn finish(&mut self, root: LinuxNode) {
        self.root_id = Some(root.id);

        // An anchor root (several nodes, or a reactive region) is the
        // window's box, sized by the window like any root rather than grown
        // over its children (`size_anchors`).
        if let Some(st) = self.nodes.get_mut(&root.id) {
            self.layout.blockify_root(st.layout);
            if st.kind == NodeKind::Anchor {
                st.kind = NodeKind::View;
            }
        }

        // First mount: make the framework root the window's child so
        // GtkWindow stretches it to fill the content area, and install
        // the layout callback so the Taffy pass runs inside the root's
        // `size_allocate` (GTK's own layout cycle — fires on first map +
        // every resize). This is what keeps the external layout engine in
        // step with GTK allocation without fighting the frame clock.
        if root.widget.parent().is_none() {
            self.canvas_provider = Some(install_canvas_background(&self.host_window));
            self.host_window.set_child(Some(&root.widget));
            if let Some(iv) = root.widget.downcast_ref::<IdealystView>() {
                let me = self.self_ref();
                iv.set_layout_callback(Rc::new(move |w, h| {
                    if let Some(b) = me.upgrade() {
                        if let Ok(mut b) = b.try_borrow_mut() {
                            b.run_layout(w as f32, h as f32);
                        }
                    }
                }));
            }
        }
    }

    // ---------------------------------------------------------------------
    // Fonts / assets.
    // ---------------------------------------------------------------------

    fn register_asset(&mut self, id: AssetId, kind: AssetTag, source: &AssetSource) {
        if kind == AssetTag::Image {
            // Resolved when an `image()` names it (`asset://<id>`): bytes
            // for `embed_asset!`, `<exe dir>/assets/<path>` for `asset!`,
            // a URL for a remote asset. See `image_load::route`.
            self.image_assets.insert(id.0, *source);
            return;
        }
        if kind != AssetTag::Font {
            return;
        }
        let Some((bytes, ext)) = fonts::embedded_bytes(source) else {
            return;
        };
        let Some(font_map) = self.font_map() else {
            eprintln!("[backend-linux] no Pango font map; font {id:?} not registered");
            return;
        };
        match fonts::add_font(&font_map, id.0, bytes, ext) {
            Ok(path) => {
                self._font_files.push(path);
                // A `font_metrics` signal naming this family answered with
                // fontconfig's fallback until now.
                runtime_shared::backend::fonts_changed();
            }
            Err(e) => eprintln!("[backend-linux] failed to register font {id:?}: {e}"),
        }
    }

    fn register_typeface(
        &mut self,
        _id: TypefaceId,
        _family_name: &str,
        _faces: &[TypefaceFace],
        _fallback: SystemFallback,
    ) {
        // No-op: the faces are already added to the Pango font map by
        // `register_asset`, and Pango resolves by the family name baked
        // into each TTF (e.g. "Inter"), which matches the author's
        // `font_family`. Nothing more to record here.
    }

    // ---------------------------------------------------------------------
    // Placeholders / native leaf widgets not yet fully styled. See the
    // crate-level "Scope" note — these render rather than panic.
    // ---------------------------------------------------------------------

    fn create_image(
        &mut self,
        src: &str,
        alt: Option<&str>,
        _a11y: &AccessibilityProps,
    ) -> LinuxNode {
        // `gtk::Picture` with a `content-fit` for `object_fit` (see
        // `image.rs`). `register_external_view` installs the intrinsic-
        // size measure fn so an unpinned image sizes to its bitmap;
        // author `width`/`height` still win via Taffy. The load starts
        // once the node has an id (a remote completion settles by id).
        let pic = image::build_picture(alt);
        let node = self.register_external_view(pic.clone().upcast::<gtk4::Widget>());
        if let Some((_, outcome)) = self.load_image(node.id, &pic, src) {
            // A synchronous outcome is recorded for the handlers the vocabulary
            // installs next (they replay it); a `Pending` fetch records its
            // own when it settles.
            if outcome != image::ImageOutcome::Pending {
                if let Some(st) = self.image_nodes.get_mut(&node.id) {
                    st.outcome = Some(outcome);
                }
            }
        }
        node
    }

    fn update_image_src(&mut self, node: &LinuxNode, src: &str) {
        let Some(pic) = node.widget.downcast_ref::<gtk4::Picture>().cloned() else { return };
        let id = node.id;
        // `None`: same `src` as now — nothing to reload or re-fire.
        let Some((generation, outcome)) = self.load_image(id, &pic, src) else { return };
        // A reactive `src` swap must re-fire the handlers. `load_image`
        // cleared the remembered outcome; settle on the new one from an
        // idle: this runs inside the vocabulary's update pass, and firing an
        // author handler here would re-enter the backend borrow.
        if outcome != image::ImageOutcome::Pending {
            let weak = self.self_ref();
            gtk4::glib::idle_add_local_once(move || {
                LinuxBackend::settle_image(&weak, id, generation, outcome);
            });
        }
    }

    fn install_image_load_handler(
        &mut self,
        node: &LinuxNode,
        handler: runtime_shared::primitives::image::ImageLoadHandler,
    ) {
        let st = self.image_nodes.entry(node.id).or_default();
        st.on_load = Some(handler.clone());
        let generation = st.slot.generation();
        // Replay: the contract says `on_load` MUST fire immediately for an
        // image that already decoded, and a `data:`/local source decodes
        // inside `create_image` — before this install.
        if let Some(image::ImageOutcome::Loaded { width, height }) = st.outcome {
            let weak = self.self_ref();
            let id = node.id;
            gtk4::glib::idle_add_local_once(move || {
                LinuxBackend::settle_image(
                    &weak,
                    id,
                    generation,
                    image::ImageOutcome::Loaded { width, height },
                );
            });
        }
    }

    fn install_image_error_handler(
        &mut self,
        node: &LinuxNode,
        handler: runtime_shared::primitives::image::ImageErrorHandler,
    ) {
        let st = self.image_nodes.entry(node.id).or_default();
        st.on_error = Some(handler);
        let generation = st.slot.generation();
        if let Some(image::ImageOutcome::Failed) = st.outcome {
            let weak = self.self_ref();
            let id = node.id;
            gtk4::glib::idle_add_local_once(move || {
                LinuxBackend::settle_image(&weak, id, generation, image::ImageOutcome::Failed);
            });
        }
    }

    fn update_image_alt(&mut self, node: &LinuxNode, alt: Option<&str>) {
        if let Some(pic) = node.widget.downcast_ref::<gtk4::Picture>() {
            pic.set_alternative_text(alt);
        }
    }

    fn create_icon(
        &mut self,
        data: &runtime_shared::primitives::icon::IconData,
        color: Option<&Color>,
        _a11y: &AccessibilityProps,
    ) -> LinuxNode {
        // Default color = opaque black (the text-node default / Linux
        // analogue of web `currentColor`); a set color parses through the
        // shared sRGB parser. The custom widget scales + strokes/fills the
        // glyph in its own `snapshot` — see `icon.rs`.
        let rgba = color
            .map(color::to_srgb)
            .unwrap_or(icon::DEFAULT_ICON_COLOR);
        let widget = icon::IdealystIcon::new_from_data(data, rgba);
        // An author colour is sticky; no colour means "follow the ambient text
        // colour", resolved in `apply_style` once the node has a parent.
        if color.is_some() {
            widget.set_explicit_color(rgba);
        }
        let node = self.wrap(widget.upcast::<gtk4::Widget>(), NodeKind::Other);

        // Pin a 24x24 default intrinsic size, matching iOS/macOS
        // (`backend-macos`'s `create_icon` sets the same constant).
        //
        // Without a measure fn an icon's Taffy node has NO size source at
        // all — `IdealystIcon` is a bare GTK widget with no natural size,
        // and the icon primitive carries its dimensions in a viewBox
        // rather than in style. So every icon laid out at 0x0 and simply
        // did not appear: the whiteboard demo's entire toolbar rendered
        // as blank buttons.
        //
        // Style-driven `width`/`height` still win, because Taffy passes
        // them as `known` and the closure short-circuits to them.
        const ICON_SIZE: f32 = 24.0;
        if let Some(layout) = self.nodes.get(&node.id).map(|s| s.layout) {
            self.layout.set_measure_fn(
                layout,
                Rc::new(move |known: Size<Option<f32>>, _available| Size {
                    width: known.width.unwrap_or(ICON_SIZE),
                    height: known.height.unwrap_or(ICON_SIZE),
                }),
            );
        }
        node
    }

    fn update_icon_color(&mut self, node: &LinuxNode, color: &Color) {
        if let Some(w) = node.widget.downcast_ref::<icon::IdealystIcon>() {
            // Author-driven (a reactive `tone`/`color`), so it must survive an
            // ambient refresh.
            w.set_explicit_color(color::to_srgb(color));
        }
    }

    fn update_icon_data(
        &mut self,
        node: &LinuxNode,
        data: &runtime_shared::primitives::icon::IconData,
    ) {
        if let Some(w) = node.widget.downcast_ref::<icon::IdealystIcon>() {
            w.set_data(data);
        }
    }

    // Stroke draw-on animation (dash-offset trim) is not yet wired on the
    // GTK backend. GSK can express it — `gsk::Stroke::set_dash` +
    // `set_dash_offset` with the total path length from `gsk::PathMeasure`,
    // ticked by a `gtk::TickCallback` — but the length/dash bookkeeping and
    // an easing clock are non-trivial and out of scope for the initial
    // primitive. The icon renders fully drawn (the documented fallback for
    // backends without stroke animation), so `draw_in` / reactive `stroke`
    // degrade gracefully rather than break.
    // TODO(icon-stroke-anim): implement update_icon_stroke / animate_icon_stroke
    // via PathMeasure-driven dash trimming + a tick-callback easing clock.

    /// A `text_input`, wired to the author's handlers and given an
    /// intrinsic size.
    ///
    /// This used to create a bare `GtkEntry`, set its text, and drop
    /// everything else on the floor — placeholder, `on_change`,
    /// `on_key_down`, `on_blur` — with no measure fn. The result was an
    /// input that was **invisible and inert**: Taffy had no height source
    /// for the entry so it laid out 426x0 (the same failure the icon
    /// primitive documents), it showed no placeholder, and typing never
    /// reached the app because nothing was connected to `changed`.
    fn create_text_input(
        &mut self,
        initial_value: &str,
        placeholder: Option<&str>,
        on_change: Rc<dyn Fn(String)>,
        on_key_down: Option<runtime_shared::primitives::key::KeyDownHandler>,
        on_blur: Option<runtime_shared::primitives::text_input::BlurHandler>,
        secure: bool,
        _a11y: &AccessibilityProps,
    ) -> LinuxNode {
        use runtime_shared::primitives::key::{KeyEvent, KeyOutcome, KeySource};
        use runtime_shared::primitives::text_input::BlurOutcome;

        let entry = gtk4::Entry::new();
        entry.set_text(initial_value);
        if let Some(p) = placeholder {
            entry.set_placeholder_text(Some(p));
        }
        if secure {
            entry.set_visibility(false);
        }

        // Author `on_change`, guarded against the echo from our OWN writes:
        // `update_text_input_value` calls `set_text`, which fires `changed`,
        // which would call the author back with the value they just set — a
        // controlled input then fights itself every keystroke.
        let mut pending_controllers: Vec<gtk4::EventController> = Vec::new();
        let echo_guard = Rc::new(std::cell::Cell::new(false));
        let guard = echo_guard.clone();
        entry.connect_changed(move |e| {
            // NOT guarded on `is_live_interaction`: GTK does not reset an
            // entry's text on teardown, so `changed` has no teardown-fire
            // path — unlike the focus controller, which demonstrably does.
            if guard.get() {
                return;
            }
            (on_change)(e.text().to_string());
        });

        if let Some(handler) = on_key_down {
            let keys = gtk4::EventControllerKey::new();
            // CAPTURE, not the default bubble phase: the key reaches the
            // entry's inner `GtkText` first otherwise, and it consumes Enter
            // as its `activate` action — the author never saw Enter, so a
            // submit-on-Enter field did nothing. Capture runs from the
            // toplevel down, before any handler on the text itself, which is
            // also what lets `PreventDefault` stop the key.
            keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
            let entry_for_keys = entry.clone();
            let composing = text_area::track_preedit_of_entry(&entry);
            keys.connect_key_pressed(move |_, keyval, _code, state| {
                let (start, end) = entry_for_keys
                    .selection_bounds()
                    .map(|(s, e)| (s as usize, e as usize))
                    .unwrap_or_else(|| {
                        let p = entry_for_keys.position().max(0) as usize;
                        (p, p)
                    });
                let ev = KeyEvent {
                    key: key_name(keyval),
                    shift: state.contains(gtk4::gdk::ModifierType::SHIFT_MASK),
                    ctrl: state.contains(gtk4::gdk::ModifierType::CONTROL_MASK),
                    alt: state.contains(gtk4::gdk::ModifierType::ALT_MASK),
                    meta: state.contains(gtk4::gdk::ModifierType::SUPER_MASK),
                    selection_start: start,
                    selection_end: end,
                    composing: composing.get(),
                    source: KeySource::Keyboard,
                };
                match (handler)(&ev) {
                    KeyOutcome::PreventDefault => gtk4::glib::Propagation::Stop,
                    KeyOutcome::Default => gtk4::glib::Propagation::Proceed,
                }
            });
            entry.add_controller(keys.clone());
            pending_controllers.push(keys.upcast());
        }

        if let Some(handler) = on_blur {
            let focus = gtk4::EventControllerFocus::new();
            let entry_for_blur = entry.clone();
            focus.connect_leave(move |_| {
                // Teardown also fires `leave`; delivering it would call the
                // author after their scope is gone (see `is_live_interaction`).
                if !is_live_interaction(&entry_for_blur) {
                    return;
                }
                // `Keep` vetoes the blur: take focus straight back. GTK has
                // already moved it, so this is a re-grab rather than a
                // suppression — the closest this toolkit gets to the veto.
                if matches!((handler)(), BlurOutcome::Keep) {
                    entry_for_blur.grab_focus();
                }
            });
            entry.add_controller(focus.clone());
            pending_controllers.push(focus.upcast());
        }

        let node = self.wrap(entry.clone().upcast::<gtk4::Widget>(), NodeKind::Other);
        if !pending_controllers.is_empty() {
            self.input_controllers.insert(node.id, pending_controllers);
        }
        self.echo_guards.insert(node.id, echo_guard);

        // Give Taffy the entry's intrinsic size. Without this the node has
        // NO height source and the field lays out at zero height — present
        // in the tree, findable by the robot, and invisible on screen.
        if let Some(layout) = self.nodes.get(&node.id).map(|s| s.layout) {
            let w = entry.upcast::<gtk4::Widget>();
            self.layout.set_measure_fn(
                layout,
                Rc::new(move |known, available| widget_measure(&w, known, available)),
            );
        }
        node
    }

    /// Drive a controlled input from its signal.
    ///
    /// Was the trait's no-op default, so a `value`-bound input never
    /// reflected programmatic changes — the author's signal and the widget
    /// diverged the moment anything but typing set it.
    fn update_text_input_value(&mut self, node: &LinuxNode, value: &str) {
        if let Some(entry) = node.widget.downcast_ref::<gtk4::Entry>() {
            if entry.text() == value {
                return; // no-op writes would still fire `changed`
            }
            let guard = self.echo_guards.get(&node.id).cloned();
            if let Some(g) = &guard {
                g.set(true);
            }
            // Preserve the caret: `set_text` moves it to the end, which makes
            // editing mid-string jump on every keystroke of a controlled input.
            let caret = entry.position();
            entry.set_text(value);
            entry.set_position(caret.min(value.chars().count() as i32));
            if let Some(g) = &guard {
                g.set(false);
            }
        }
    }

    fn update_text_input_placeholder(&mut self, node: &LinuxNode, placeholder: Option<&str>) {
        if let Some(entry) = node.widget.downcast_ref::<gtk4::Entry>() {
            entry.set_placeholder_text(placeholder);
        }
    }

    fn set_text_input_focus_handler(&mut self, node: &LinuxNode, handler: Rc<dyn Fn(bool)>) {
        if let Some(entry) = node.widget.downcast_ref::<gtk4::Entry>() {
            let focus = gtk4::EventControllerFocus::new();
            let enter = handler.clone();
            let on_enter = entry.clone();
            focus.connect_enter(move |_| {
                if is_live_interaction(&on_enter) {
                    (enter)(true);
                }
            });
            // THE crash: navigating away from a page with a mounted input made
            // GTK move focus out of the dying subtree, firing `leave` into
            // `Field`'s handler after its scope was dropped —
            // `stale-signal-handle`, then abort (non-unwinding trampoline).
            let on_leave = entry.clone();
            focus.connect_leave(move |_| {
                if is_live_interaction(&on_leave) {
                    (handler)(false);
                }
            });
            entry.add_controller(focus);
        }
    }

    /// Make a node natively inert (`StyleOps::set_disabled`) — the
    /// framework's `disabled` prop on `text_input` / `text_area` /
    /// `button` / `toggle` / `slider` / `pressable`.
    ///
    /// The vocabulary already drops a disabled field's edits and blocks a
    /// disabled pressable's callback on every backend; what only the
    /// backend can do is the NATIVE half: the control must stop taking
    /// focus, editing and input. Without this (it was the trait's no-op
    /// default here) a disabled `Field` was still a Tab stop you could
    /// type into, the caret blinked, and the keystrokes were silently
    /// thrown away by the gate.
    ///
    /// - Native GTK controls (`GtkEntry`, the `GtkScrolledWindow` around a
    ///   `text_area`'s `GtkTextView`, `GtkButton`, `GtkSwitch`, `GtkScale`):
    ///   `set_sensitive(false)` — GTK's own disabled state, the equivalent
    ///   of AppKit `setEnabled:NO` / HTML `disabled`. An insensitive widget
    ///   (and its whole subtree, so the text view inside the scroller too)
    ///   takes no pointer or key input, refuses `grab_focus`, is skipped
    ///   by Tab traversal, and reports disabled to AT-SPI.
    /// - `IdealystView` (`pressable` / `link` / plain views): left
    ///   sensitive on purpose. It is never a focus target on this backend
    ///   (GtkWidget's `focusable` defaults to false and nothing turns it
    ///   on), and the vocabulary's press block already gates its click.
    ///   Making it insensitive would cascade GTK's `:disabled` theming to
    ///   every descendant label and kill the hover controllers — a visual
    ///   no other backend produces (rule: backends converge in output).
    ///
    /// Focus the node held is released by GTK itself: making a widget
    /// insensitive clears the window's focus when it sits on that widget or
    /// inside it (the `GtkText` in an entry, the `GtkTextView` in the
    /// scroller) — `tests/disabled_controls.rs` pins this, since a field
    /// left focused while inert keeps its FOCUSED style lit. The widget is
    /// already insensitive when that `focus-leave` fires, so a `text_input`
    /// `on_blur` returning `Keep` (which re-grabs from inside the signal)
    /// cannot pull focus back onto it.
    fn set_disabled(&mut self, node: &LinuxNode, disabled: bool) {
        let widget = &node.widget;
        if widget.is::<IdealystView>() {
            return;
        }
        widget.set_sensitive(!disabled);
    }

    fn update_text_input_secure(&mut self, node: &LinuxNode, secure: bool) {
        if let Some(entry) = node.widget.downcast_ref::<gtk4::Entry>() {
            entry.set_visibility(!secure);
        }
    }

    /// A `text_area`: a `GtkTextView` inside a `GtkScrolledWindow` (the
    /// node's widget), wired to the author's handlers.
    ///
    /// Used to build the view, set its text, and connect nothing — so the
    /// buffer's `changed` signal never reached the author: `on_change` never
    /// fired, a controlled `value` never saw what was typed (and the trait's
    /// no-op `update_text_area_value` meant it never followed its signal
    /// either), `on_key_down` was dropped, and `wrap` was ignored (GTK's
    /// default is no wrapping, the primitive's default is wrapping).
    /// Same wiring as `create_text_input`: `changed` behind the echo guard,
    /// a key controller that reports the caret / selection in characters.
    ///
    /// It also dropped `placeholder`, `min_rows` and `max_rows` and had no
    /// measure fn — an empty field showed no hint and an unsized one laid out
    /// at zero height. The placeholder overlay and the rows-bounded autosize
    /// measure live in `text_area.rs`.
    fn create_text_area(
        &mut self,
        initial_value: &str,
        placeholder: Option<&str>,
        wrap: bool,
        min_rows: Option<u32>,
        max_rows: Option<u32>,
        on_change: Rc<dyn Fn(String)>,
        on_key_down: Option<runtime_shared::primitives::key::KeyDownHandler>,
        _a11y: &AccessibilityProps,
    ) -> LinuxNode {
        use runtime_shared::primitives::key::{KeyEvent, KeyOutcome, KeySource};

        let view = gtk4::TextView::new();
        let buffer = view.buffer();
        buffer.set_text(initial_value);
        view.set_wrap_mode(if wrap { gtk4::WrapMode::WordChar } else { gtk4::WrapMode::None });
        let scrolled = gtk4::ScrolledWindow::new();
        if wrap {
            // Wrapped lines never overflow sideways; a horizontal scrollbar
            // would only steal height.
            scrolled.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        }
        scrolled.set_child(Some(&view));

        // Author `on_change`, behind the echo guard: `update_text_area_value`
        // calls `set_text`, which fires `changed` (twice — delete, then
        // insert). Not gated on `is_live_interaction` for the same reason as
        // the entry: GTK never rewrites the buffer on teardown.
        let echo_guard = Rc::new(std::cell::Cell::new(false));
        let guard = echo_guard.clone();
        buffer.connect_changed(move |b| {
            if guard.get() {
                return;
            }
            let (start, end) = b.bounds();
            // `slice` keeps each child anchor as its U+FFFC (see the
            // text area handle's `value`).
            (on_change)(b.slice(&start, &end, true).to_string());
        });

        let mut pending_controllers: Vec<gtk4::EventController> = Vec::new();
        if let Some(handler) = on_key_down {
            let keys = gtk4::EventControllerKey::new();
            // CAPTURE, for the same reason as the entry's: in the bubble
            // phase the text view's own key handling (installed first)
            // inserts Enter's newline before this controller runs.
            keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
            let buffer_for_keys = buffer.clone();
            let composing = text_area::track_preedit_of_view(&view);
            keys.connect_key_pressed(move |_, keyval, _code, state| {
                // Character offsets, like the entry's `selection_bounds`.
                let (start, end) = buffer_for_keys
                    .selection_bounds()
                    .map(|(s, e)| (s.offset() as usize, e.offset() as usize))
                    .unwrap_or_else(|| {
                        let p = buffer_for_keys.cursor_position().max(0) as usize;
                        (p, p)
                    });
                let ev = KeyEvent {
                    key: key_name(keyval),
                    shift: state.contains(gtk4::gdk::ModifierType::SHIFT_MASK),
                    ctrl: state.contains(gtk4::gdk::ModifierType::CONTROL_MASK),
                    alt: state.contains(gtk4::gdk::ModifierType::ALT_MASK),
                    meta: state.contains(gtk4::gdk::ModifierType::SUPER_MASK),
                    selection_start: start,
                    selection_end: end,
                    composing: composing.get(),
                    source: KeySource::Keyboard,
                };
                // `PreventDefault` stops the key before the text view's own
                // handling (this controller runs in capture) — an Enter that
                // submits inserts no newline.
                match (handler)(&ev) {
                    KeyOutcome::PreventDefault => gtk4::glib::Propagation::Stop,
                    KeyOutcome::Default => gtk4::glib::Propagation::Proceed,
                }
            });
            view.add_controller(keys.clone());
            pending_controllers.push(keys.upcast());
        }

        let placeholder_label = placeholder.map(|p| text_area::install_placeholder(&view, p));

        let node = self.wrap(scrolled.clone().upcast::<gtk4::Widget>(), NodeKind::Other);
        if !pending_controllers.is_empty() {
            self.input_controllers.insert(node.id, pending_controllers);
        }
        self.echo_guards.insert(node.id, echo_guard);

        // Autosize the soft-wrap (prose) shape only, like web / macOS / iOS:
        // `wrap == false` is the code-editor shape, sized by its style. The
        // state is kept either way, for a live `wrap`.
        if let Some(layout) = self.nodes.get(&node.id).map(|s| s.layout) {
            let font = Rc::new(std::cell::RefCell::new(text_area::DeclaredFont::default()));
            let dirty = Rc::new(std::cell::Cell::new(false));
            let wraps = Rc::new(std::cell::Cell::new(wrap));
            // Every content change — typing OR a programmatic write —
            // re-measures. Not echo-guarded: the box must follow the signal
            // too. `queue_resize` makes GTK re-allocate up to the root, whose
            // allocation runs the layout pass that consumes the flag
            // (`flush_text_area_dirty`).
            let flag = dirty.clone();
            let weak = scrolled.downgrade();
            let measured = wraps.clone();
            buffer.connect_changed(move |_| {
                if !measured.get() {
                    return;
                }
                flag.set(true);
                if let Some(sw) = weak.upgrade() {
                    sw.queue_resize();
                }
            });
            self.text_areas.insert(
                node.id,
                text_area::TextAreaState {
                    layout,
                    font,
                    dirty,
                    placeholder: placeholder_label.map(|l| (l, view.clone())),
                    view: view.clone(),
                    wrap: wraps,
                    rows: Rc::new(std::cell::Cell::new((min_rows, max_rows))),
                    hint: Rc::new(std::cell::RefCell::new(placeholder.map(str::to_string))),
                },
            );
            if wrap {
                self.install_area_measure(node.id);
            }
        }
        node
    }

    /// Drive a controlled `text_area` from its signal — the multi-line twin
    /// of [`Self::update_text_input_value`]: skip same-value writes, write
    /// behind the echo guard, and keep the caret where it was (clamped).
    pub(crate) fn update_text_area_value(&mut self, node: &LinuxNode, value: &str) {
        let Some(view) = text_area_view(&node.widget) else { return };
        let buffer = view.buffer();
        let (start, end) = buffer.bounds();
        if buffer.slice(&start, &end, true) == value {
            return; // no-op writes would still fire `changed`
        }
        let caret = buffer.cursor_position();
        self.guarded_write(node.id, || {
            buffer.set_text(value);
            let clamped = caret.min(value.chars().count() as i32).max(0);
            buffer.place_cursor(&buffer.iter_at_offset(clamped));
        });
    }

    /// Drive a controlled `toggle` from its signal. Was the trait's no-op
    /// default, so a `value`-bound switch never followed programmatic
    /// changes. Behind the echo guard: `set_active` fires `notify::state`,
    /// which would report the write back as a user flip.
    pub(crate) fn update_toggle_value(&mut self, node: &LinuxNode, value: bool) {
        let Some(switch) = node.widget.downcast_ref::<gtk4::Switch>() else { return };
        if switch.is_active() == value {
            return;
        }
        self.guarded_write(node.id, || switch.set_active(value));
    }

    /// Drive a controlled `slider` from its signal — same reasons as
    /// [`Self::update_toggle_value`] (`set_value` fires `value-changed`).
    pub(crate) fn update_slider_value(&mut self, node: &LinuxNode, value: f32) {
        let Some(scale) = node.widget.downcast_ref::<gtk4::Scale>() else { return };
        if scale.value() as f32 == value {
            return;
        }
        self.guarded_write(node.id, || scale.set_value(value as f64));
    }

    fn create_toggle(
        &mut self,
        initial_value: bool,
        on_change: Rc<dyn Fn(bool)>,
        _a11y: &AccessibilityProps,
    ) -> LinuxNode {
        let switch = gtk4::Switch::new();
        switch.set_active(initial_value);
        let echo_guard = Rc::new(std::cell::Cell::new(false));
        let guard = echo_guard.clone();
        let fire = on_change.clone();
        switch.connect_state_notify(move |s| {
            if !guard.get() {
                (fire)(s.is_active());
            }
        });
        let node = self.wrap_measured(switch.upcast::<gtk4::Widget>(), NodeKind::Other);
        self.echo_guards.insert(node.id, echo_guard);
        node
    }

    fn create_slider(
        &mut self,
        initial_value: f32,
        min: f32,
        max: f32,
        step: Option<f32>,
        on_change: Rc<dyn Fn(f32)>,
        _a11y: &AccessibilityProps,
    ) -> LinuxNode {
        // The keyboard step (`step_increment`, what an arrow key moves). The
        // vocabulary snaps reported values to `step` itself, identically on
        // every backend.
        let increment = live::slider_increment(min, max, step);
        let scale =
            gtk4::Scale::with_range(gtk4::Orientation::Horizontal, min as f64, max as f64, increment);
        scale.set_value(initial_value as f64);
        let echo_guard = Rc::new(std::cell::Cell::new(false));
        let guard = echo_guard.clone();
        let fire = on_change.clone();
        scale.connect_value_changed(move |s| {
            if !guard.get() {
                (fire)(s.value() as f32);
            }
        });
        let node = self.wrap_measured(scale.upcast::<gtk4::Widget>(), NodeKind::Other);
        self.echo_guards.insert(node.id, echo_guard);
        node
    }

    fn create_scroll_view(
        &mut self,
        axis: runtime_shared::ScrollAxis,
        on_scroll: Option<Rc<dyn Fn(f32, f32)>>,
        _a11y: &AccessibilityProps,
    ) -> LinuxNode {
        let scrolled = gtk4::ScrolledWindow::new();
        // `Automatic` on each axis that scrolls (a scrollbar only once the
        // content overflows), `Never` on a fixed one — `Both` pans freely.
        let policy = |scrolls: bool| {
            if scrolls {
                gtk4::PolicyType::Automatic
            } else {
                gtk4::PolicyType::Never
            }
        };
        scrolled.set_policy(policy(axis.scrolls_x()), policy(axis.scrolls_y()));
        let inner = gtk4::Fixed::new();
        scrolled.set_child(Some(&inner));

        if let Some(cb) = on_scroll {
            // Deferred to an idle, NOT called inline. Author `on_scroll`
            // handlers write signals (the website's scroll-spy does
            // `scroll_y.set(y)`), and a signal write runs its dependent
            // effects synchronously. GTK emits `value-changed` from
            // inside allocation too — `upper`/`page_size` shift whenever
            // the viewport resizes — so an inline call re-enters the
            // reactive runtime mid-update and aborts with "RefCell
            // already borrowed" (`reactive.rs`). Verified by crashing the
            // app on exactly this once the TOC's scroll-spy started
            // reading real frames. Same deferral as the viewport publish
            // in `run_layout`.
            // The idle can outlive the node's reactive scope (a route
            // change tears the screen down while a queued `value-changed`
            // idle is still pending). That is handled at the framework
            // seam now — `runtime_vocabulary::callback_guard` hands every
            // backend an `on_scroll` that is already inert past its scope
            // — so there is deliberately no liveness bookkeeping here.
            let fire = move |x: f32, y: f32| {
                let cb = cb.clone();
                gtk4::glib::source::idle_add_local_once(move || cb(x, y));
            };
            let fire_for_h = fire.clone();
            let scrolled_for_h = scrolled.clone();
            scrolled.hadjustment().connect_value_changed(move |adj| {
                let x = adj.value() as f32;
                let y = scrolled_for_h.vadjustment().value() as f32;
                fire_for_h(x, y);
            });
            let scrolled_for_v = scrolled.clone();
            scrolled.vadjustment().connect_value_changed(move |adj| {
                let x = scrolled_for_v.hadjustment().value() as f32;
                let y = adj.value() as f32;
                fire(x, y);
            });
        }

        let node = self.wrap(scrolled.clone().upcast::<gtk4::Widget>(), NodeKind::Other);

        // Drive `position: sticky` from this container's own scroll
        // offsets — BOTH adjustments, since a sticky child pins on either
        // axis (a frozen column rides `hadjustment`). Separate from the
        // `on_scroll` prop wiring above because sticky must work whether
        // or not the author asked for scroll callbacks. `value-changed`
        // fires only when the offset actually moves, so this costs nothing
        // while the view is still — the same event-driven model as the
        // macOS/Android backends (no vsync polling).
        for adj in [scrolled.hadjustment(), scrolled.vadjustment()] {
            let me = self.self_ref();
            let sticky_id = node.id;
            adj.connect_value_changed(move |_| {
                if let Some(b) = me.upgrade() {
                    if let Ok(mut b) = b.try_borrow_mut() {
                        b.update_sticky(Some(sticky_id), false);
                    }
                }
            });
        }

        // Mark the node `overflow: scroll` in Taffy so it's sized by its
        // PARENT, not by its content. The content is parented under this
        // node, so its size feeds the scroll node's automatic minimum —
        // without this the scroll view grows to its full content height
        // and has nothing left to scroll. The website's page was a
        // 3437px-tall `GtkScrolledWindow` inside a 712px slot: clipped,
        // and completely unscrollable. Every native backend makes this
        // call (see `LayoutTree::set_overflow_scroll_axis`). `set_style`
        // clones the existing Taffy style and never touches `overflow`,
        // so later restyles preserve it.
        if let Some(l) = self.nodes.get(&node.id).map(|s| s.layout) {
            self.layout.set_overflow_scroll_axis(l, axis);
        }
        node
    }

    /// `ScrollOps::observe_scroll_end`: fire `on_end` once each time the
    /// scroller arrives within `threshold` px of the end of the axis it is
    /// told to watch (`horizontal` — the framework passes
    /// `ScrollAxis::end_axis_is_horizontal`, so a `Both` scroller's end is
    /// its bottom). The arm / re-arm rule is the shared `EndReach`.
    ///
    /// Sampled on `value-changed` (the reader scrolled) AND `changed` (the
    /// range moved: a page appended grows `upper`, which is what re-arms
    /// the watcher for the next arrival). The callback is deferred to an
    /// idle for the same reason `on_scroll` is: GTK emits both signals from
    /// inside allocation, and an author handler that writes a signal there
    /// re-enters the reactive runtime mid-update.
    fn observe_scroll_end(&mut self, node: &LinuxNode, horizontal: bool, threshold: f32, on_end: Rc<dyn Fn()>) {
        let Some(sw) = node.widget.downcast_ref::<gtk4::ScrolledWindow>() else {
            return;
        };
        let adj = if horizontal { sw.hadjustment() } else { sw.vadjustment() };
        let reach = Rc::new(std::cell::RefCell::new(runtime_shared::primitives::scroll_view::EndReach::new(threshold)));
        self.live.scroll_ends.insert(node.id, reach.clone());
        let sample = move |adj: &gtk4::Adjustment| {
            let arrived = reach.borrow_mut().update(
                (adj.value() - adj.lower()) as f32,
                adj.page_size() as f32,
                (adj.upper() - adj.lower()) as f32,
            );
            if arrived {
                let f = on_end.clone();
                gtk4::glib::source::idle_add_local_once(move || f());
            }
        };
        let on_changed = sample.clone();
        adj.connect_value_changed(sample);
        adj.connect_changed(on_changed);
    }

    fn create_link(
        &mut self,
        config: runtime_shared::primitives::link::LinkConfig,
        _a11y: &AccessibilityProps,
    ) -> LinuxNode {
        // A Link is "a Pressable that navigates". The trait default
        // collapses to `create_view` and DROPS `on_activate`, so every
        // link rendered as inert text and nothing in the app could be
        // navigated to — the same bug the terminal backend fixed (see
        // its `create_link`). `config.url` is deliberately ignored
        // (documented as web-only); `on_activate` already wraps in-app
        // push/replace dispatch, and `open_url` for `external` links.
        // Identical gesture wiring to `create_pressable` so both behave
        // the same under hit-testing.
        let widget = IdealystView::new();
        let gesture = gtk4::GestureClick::new();
        let fire = config.on_activate.clone();
        gesture.connect_released(move |_, _, _, _| (fire)());
        widget.add_controller(gesture);
        self.wrap(widget.upcast::<gtk4::Widget>(), NodeKind::Pressable)
    }

    fn create_activity_indicator(
        &mut self,
        size: runtime_shared::primitives::activity_indicator::ActivityIndicatorSize,
        color: Option<&Color>,
        _a11y: &AccessibilityProps,
    ) -> LinuxNode {
        let spinner = gtk4::Spinner::new();
        let side = activity_indicator_side(size);
        spinner.set_size_request(side, side);
        spinner.start();
        let node = self.wrap_measured(spinner.upcast::<gtk4::Widget>(), NodeKind::Other);
        self.glyph_tints.register(node.id, color);
        if color.is_some() {
            self.set_spinner_tint(node.id, color);
        }
        node
    }

    /// The measurer asks the widget, so a new request is all it needs to see;
    /// Taffy caches the old answer until the node is marked dirty.
    fn update_activity_indicator_size(
        &mut self,
        node: &LinuxNode,
        size: runtime_shared::primitives::activity_indicator::ActivityIndicatorSize,
    ) {
        let side = activity_indicator_side(size);
        node.widget.set_size_request(side, side);
        if let Some(layout) = self.nodes.get(&node.id).map(|s| s.layout) {
            self.layout.mark_dirty(layout);
        }
        node.widget.queue_resize();
    }

    fn create_virtualizer(
        &mut self,
        callbacks: runtime_shared::VirtualizerCallbacks<LinuxNode>,
        overscan: f32,
        layout: runtime_shared::VirtualLayout,
        _a11y: &AccessibilityProps,
    ) -> LinuxNode {
        // ScrolledWindow over a Fixed "document"; `virtualizer.rs` drives
        // windowed realization + recycling from the scroll adjustments.
        let horizontal = layout.axis.is_horizontal();
        let scrolled = gtk4::ScrolledWindow::new();
        if horizontal {
            scrolled.set_policy(gtk4::PolicyType::Automatic, gtk4::PolicyType::Never);
        } else {
            scrolled.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        }
        let fixed = gtk4::Fixed::new();
        scrolled.set_child(Some(&fixed));
        let node = self.wrap(scrolled.clone().upcast::<gtk4::Widget>(), NodeKind::Other);
        virtualizer::create(
            node.id,
            scrolled,
            fixed,
            callbacks,
            overscan,
            layout,
            self.self_ref(),
        );
        node
    }

    fn configure_virtualizer_anchor(
        &mut self,
        node: &LinuxNode,
        anchor: runtime_shared::VirtualizerAnchor,
    ) {
        virtualizer::configure_anchor(node.id, anchor);
    }

    fn make_virtualizer_handle(
        &self,
        node: &LinuxNode,
    ) -> runtime_shared::primitives::virtualizer::VirtualizerHandle {
        runtime_shared::primitives::virtualizer::VirtualizerHandle::new(
            Rc::new(node.id),
            &virtualizer::LINUX_VIRTUALIZER_OPS,
        )
    }

    fn virtualizer_data_changed(&mut self, node: &LinuxNode) {
        // Deferred: the reload re-borrows the backend (row teardown + row
        // realize), and the caller holds it — see `virtualizer::data_changed`.
        // The deferred pass frees the recycled cells itself.
        virtualizer::data_changed(node.id);
    }

    fn release_virtualizer(&mut self, node: &LinuxNode) {
        // The recycled cells' subtrees are gone for good: free their
        // per-node state (each cell root is a detached Taffy root).
        for cell in virtualizer::release(node.id) {
            self.free_subtree(cell);
        }
    }

    fn create_graphics(
        &mut self,
        on_ready: runtime_shared::primitives::graphics::OnReady,
        on_resize: runtime_shared::primitives::graphics::OnResize,
        on_lost: runtime_shared::primitives::graphics::OnLost,
        _a11y: &AccessibilityProps,
    ) -> LinuxNode {
        // A `GtkGLArea` render surface. See [`graphics`] for why this can't
        // yet satisfy the raw-window-handle `on_ready` contract on GTK4 — the
        // widget acquires a live GL context + FBO (proven by clearing to a
        // color) but exposes no `HasWindowHandle` for wgpu's `create_surface`.
        let widget = graphics::build_gl_area(on_ready, on_resize, on_lost);
        self.wrap(widget, NodeKind::Other)
    }


    fn create_portal(
        &mut self,
        target: runtime_shared::primitives::portal::PortalTarget,
        on_dismiss: Option<Rc<dyn Fn()>>,
        trap_focus: bool,
        _a11y: &AccessibilityProps,
    ) -> LinuxNode {
        // A full-viewport flex container (see `portal.rs`) mounted into a
        // window-level `gtk::Overlay`. NodeKind::View so its background /
        // flex style apply through the normal `apply_style` path.
        let view = IdealystView::new();
        let node = self.wrap(view.clone().upcast::<gtk4::Widget>(), NodeKind::View);
        // Mark it a portal root BEFORE returning, so the `insert` the scene
        // makes against the declaration parent is skipped (see `insert`).
        self.portal_roots.insert(node.id);
        // Anchored portals track their trigger every layout pass; record
        // the intent so `anchor_override` can resolve it. The container's
        // own flex stays neutral (top-left) — it only supplies the
        // viewport coordinate space the resolved placement lives in.
        if let runtime_shared::primitives::portal::PortalTarget::Anchor {
            target,
            side,
            align,
            offset,
            collision_insets,
        } = &target
        {

            self.portal_anchors.insert(
                node.id,
                portal::AnchorSpec::new(target.clone(), *side, *align, *offset, *collision_insets),
            );
        }
        // Base placement flex from the target (author/composition style
        // overrides via a later `apply_style`).
        if let Some(layout) = self.nodes.get(&node.id).map(|s| s.layout) {
            let placement = portal::placement_style(&target);
            self.layout.set_style(layout, &placement);
            self.portal_placements.insert(node.id, placement);
        }
        let trap = Rc::new(std::cell::Cell::new(trap_focus));
        self.live.portal_traps.insert(node.id, trap.clone());
        portal::configure(
            &view,
            node.id,
            self.portal_anchors.contains_key(&node.id),
            self.self_ref(),
            self.host_window.clone(),
            on_dismiss,
            trap,
        );
        node
    }

    fn release_portal(&mut self, node: &LinuxNode) {
        if let Some(v) = node.widget.downcast_ref::<IdealystView>() {
            portal::release(v);
        }
        // Free the container and its whole content subtree — the same
        // teardown `release_subtree` does, and iOS's `release_portal_impl`.
        // The container is never reachable from a released ancestor (insert
        // skips it), so this is the ONLY point its state can be freed —
        // dropping just the portal maps would leave the container's
        // detached Taffy root and every content node registered forever.
        // `forget_node` also clears `portal_roots` / `portal_anchors` /
        // `portal_anchor_child` for it.
        self.free_subtree(node.id);
    }

    fn set_portal_hidden(&mut self, node: &LinuxNode, hidden: bool) {
        // Hide without teardown (navigation off the portal's screen).
        node.widget.set_visible(!hidden);
    }

    /// `PortalOps::portal_focus_release`: when the window's focus widget is
    /// inside the portal, focus moves to the window root (GTK's way of
    /// dropping it, as the text-input blur does). A hidden GTK widget keeps
    /// its window's focus, so keys typed after the hide would still go in.
    fn portal_focus_release(&self, node: &LinuxNode) -> Box<dyn FnOnce()> {
        let portal = node.widget.clone();
        Box::new(move || {
            let Some(root) = portal.root() else { return };
            let Some(focus) = root.focus() else { return };
            if focus == portal || focus.is_ancestor(&portal) {
                root.set_focus(None::<&gtk4::Widget>);
            }
        })
    }





}

#[cfg(test)]
mod layout_tests {
    use super::{
        install_canvas_background, is_live_interaction, leaf_alloc_size, scroll_document,
        IdealystView, LinuxBackend, StyleRules,
    };
    use gtk4::prelude::*;
    use runtime_shared::{Color, Length, Tokenized};

    // The website's entire page was invisible: every child inserted into
    // a `scroll_view` was silently dropped from the widget tree. GTK
    // auto-wraps a non-scrollable child (our `GtkFixed` document) in a
    // `GtkViewport`, so `scrolled.child()` returns the VIEWPORT and the
    // old `downcast::<GtkFixed>()` failed — the `if let` just didn't
    // fire. Symptom was maximally confusing: Taffy framed the content
    // correctly (1024x2886) while GTK reported ALLOC=0x0, map=false,
    // parent=None for it.
    //
    // Needs a display (GObject construction requires an initialized
    // GTK); headless CI skips rather than fails.
    // ===================================================================
    // GTK-dependent regressions — ONE test on purpose.
    //
    // GTK4 requires every call to happen on the thread that ran
    // `gtk::init`, and cargo runs each `#[test]` on its own thread. Split
    // across several tests these segfault (verified). So all the checks
    // that need a live GTK live in this single function; headless CI
    // skips the lot. Each section names the bug it guards.
    // ===================================================================
    /// Counts of `on_load` / `on_error` deliveries for one image node, plus
    /// the last natural size.
    #[derive(Default)]
    struct ImageEvents {
        loads: std::cell::Cell<u32>,
        errors: std::cell::Cell<u32>,
        size: std::cell::Cell<Option<(f32, f32)>>,
    }

    /// Install counting handlers on `node`.
    fn watch_image(
        rc: &std::rc::Rc<std::cell::RefCell<LinuxBackend>>,
        node: &super::LinuxNode,
    ) -> std::rc::Rc<ImageEvents> {
        let ev = std::rc::Rc::new(ImageEvents::default());
        let (l, e) = (ev.clone(), ev.clone());
        rc.borrow_mut().install_image_load_handler(
            node,
            std::rc::Rc::new(move |x: &runtime_shared::primitives::image::ImageLoadEvent| {
                l.loads.set(l.loads.get() + 1);
                l.size.set(Some((x.width, x.height)));
            }),
        );
        rc.borrow_mut()
            .install_image_error_handler(node, std::rc::Rc::new(move || e.errors.set(e.errors.get() + 1)));
        ev
    }

    /// Pump the main loop until `done()` or a deadline (remote loads finish
    /// on a GIO worker thread, so a fixed iteration count is not enough).
    fn pump_until(done: impl Fn() -> bool) -> bool {
        let ctx = gtk4::glib::MainContext::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            while ctx.iteration(false) {}
            if done() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        done()
    }

    /// Serve one HTTP response on loopback after `release` fires (or at once
    /// when `release` is `None`). Returns the URL.
    fn serve_image(
        status_line: &'static str,
        body: Vec<u8>,
        release: Option<std::sync::mpsc::Receiver<()>>,
    ) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 4096];
            let _ = s.read(&mut req);
            if let Some(r) = release {
                let _ = r.recv();
            }
            let head = format!(
                "HTTP/1.1 {status_line}\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = s.write_all(head.as_bytes());
            let _ = s.write_all(&body);
        });
        format!("http://{addr}/img.png")
    }

    /// The `image()` src sections of `regression_gtk_layout_behaviors` (one
    /// GTK test per binary — see there).
    fn image_src_contract_sections(
        rc: &std::rc::Rc<std::cell::RefCell<LinuxBackend>>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
        pump: &dyn Fn(),
    ) {
        use runtime_shared::image_src::{parse_data_uri, vectors};
        let png = parse_data_uri(vectors::PNG_1X1_BASE64).unwrap().bytes;

        // (a) Every synchronous conformance vector, end to end.
        for (src, expect) in vectors::SYNC {
            let node = rc.borrow_mut().create_image(src, None, a11y);
            let ev = watch_image(rc, &node);
            pump();
            match expect {
                vectors::Expect::Loads { width, height } => {
                    assert_eq!(
                        (ev.loads.get(), ev.errors.get(), ev.size.get()),
                        (1, 0, Some((*width as f32, *height as f32))),
                        "{src:?} must load once",
                    );
                }
                vectors::Expect::Errors => {
                    assert_eq!((ev.loads.get(), ev.errors.get()), (0, 1), "{src:?} must error once")
                }
            }
        }

        // (b) regression_percent_encoded_svg_data_uri_loads: the old path
        // decoded base64 only. The SVG must also be DRAWN at its displayed
        // size (resvg, not a 2x1 bitmap stretched).
        let svg_node = rc.borrow_mut().create_image(vectors::SVG_2X1_PERCENT, None, a11y);
        let pic = svg_node.widget().downcast_ref::<gtk4::Picture>().unwrap().clone();
        let paintable = pic
            .paintable()
            .and_downcast::<crate::image::SvgPaintable>()
            .expect("an SVG src must be drawn by the resvg paintable");
        assert_eq!((paintable.intrinsic_width(), paintable.intrinsic_height()), (2, 1));
        let snap = gtk4::Snapshot::new();
        paintable.snapshot(&snap, 40.0, 20.0);
        let scale = pic.scale_factor().max(1) as u32;
        assert_eq!(
            paintable.last_raster_px(),
            Some((40 * scale, 20 * scale)),
            "an SVG drawn at 40x20 must be rasterized at 40x20 (x screen scale)",
        );

        // (c) regression_image_outcome_not_dropped_when_backend_borrowed: a
        // settle that ran while the backend was borrowed used to `return`,
        // losing on_load for good.
        let node = rc.borrow_mut().create_image(vectors::PNG_1X1_BASE64, None, a11y);
        let ev = watch_image(rc, &node);
        pump();
        assert_eq!(ev.loads.get(), 1);
        let generation = rc.borrow().image_nodes[&node.id].slot.generation();
        {
            let _held = rc.borrow_mut();
            LinuxBackend::settle_image(
                &std::rc::Rc::downgrade(rc),
                node.id,
                generation,
                crate::image::ImageOutcome::Loaded { width: 1.0, height: 1.0 },
            );
        }
        pump();
        assert_eq!(
            ev.loads.get(),
            2,
            "an outcome settled while the backend was borrowed must be deferred, not dropped",
        );

        // (d) regression_redundant_same_src_update_does_not_refire: the
        // vocabulary writes the mount-time src back once; Linux reloaded it and
        // fired on_load a second time.
        let node = rc.borrow_mut().create_image(vectors::PNG_1X1_BASE64, None, a11y);
        let ev = watch_image(rc, &node);
        pump();
        rc.borrow_mut().update_image_src(&node, vectors::PNG_1X1_BASE64);
        pump();
        assert_eq!((ev.loads.get(), ev.errors.get()), (1, 0), "same-src update must not reload");
        // A real change still reloads and re-fires.
        rc.borrow_mut().update_image_src(&node, vectors::SVG_2X1_PERCENT);
        pump();
        assert_eq!((ev.loads.get(), ev.size.get()), (2, Some((2.0, 1.0))));
        // Failing srcs: on_error once per DISTINCT failing src; repeating
        // the same failing src is a no-op like any same-src write.
        let node = rc.borrow_mut().create_image("logo.png", None, a11y);
        let ev = watch_image(rc, &node);
        pump();
        rc.borrow_mut().update_image_src(&node, "logo.png");
        pump();
        assert_eq!(ev.errors.get(), 1, "same failing src must not re-fire on_error");
        rc.borrow_mut().update_image_src(&node, "file:///x.png");
        pump();
        assert_eq!((ev.loads.get(), ev.errors.get()), (0, 2), "a new failing src fires on_error again");

        // (e) regression_bundled_image_asset_loads + embedded: register_asset
        // dropped every non-font asset, so image_asset(..) never loaded.
        let png_static: &'static [u8] = Box::leak(png.clone().into_boxed_slice());
        let rel = format!("idealyst-gtk-bundled-{}/logo.png", std::process::id());
        let exe_dir = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
        let file = exe_dir.join("assets").join(&rel);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, &png).unwrap();
        let rel: &'static str = Box::leak(rel.into_boxed_str());
        rc.borrow_mut().register_asset(
            runtime_shared::assets::AssetId(9_000_001),
            runtime_shared::assets::AssetTag::Image,
            &runtime_shared::assets::AssetSource::Embedded { bytes: png_static, extension: "png" },
        );
        rc.borrow_mut().register_asset(
            runtime_shared::assets::AssetId(9_000_002),
            runtime_shared::assets::AssetTag::Image,
            &runtime_shared::assets::AssetSource::Bundled { path: rel },
        );
        for src in ["asset://9000001", "asset://9000002"] {
            let node = rc.borrow_mut().create_image(src, None, a11y);
            let ev = watch_image(rc, &node);
            pump();
            assert_eq!((ev.loads.get(), ev.errors.get()), (1, 0), "{src} must load");
        }
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();

        // (f) Remote: a 2xx loads; a 404 is an error even when its body is a
        // decodable PNG (gio's loader exposed no status).
        let ok_url = serve_image("200 OK", png.clone(), None);
        let node = rc.borrow_mut().create_image(&ok_url, None, a11y);
        let ev = watch_image(rc, &node);
        assert!(pump_until(|| ev.loads.get() + ev.errors.get() > 0), "remote load never settled");
        assert_eq!((ev.loads.get(), ev.errors.get(), ev.size.get()), (1, 0, Some((1.0, 1.0))));

        let err_url = serve_image("404 Not Found", png.clone(), None);
        let node = rc.borrow_mut().create_image(&err_url, None, a11y);
        let ev = watch_image(rc, &node);
        assert!(pump_until(|| ev.loads.get() + ev.errors.get() > 0), "404 never settled");
        assert_eq!((ev.loads.get(), ev.errors.get()), (0, 1), "a 404 must be on_error");

        // (g) regression_slow_remote_response_does_not_replace_newer_src: the
        // old GIO callback set the paintable unconditionally.
        let (release, gate) = std::sync::mpsc::channel();
        let slow_url = serve_image("200 OK", png.clone(), Some(gate));
        let node = rc.borrow_mut().create_image(&slow_url, None, a11y);
        let ev = watch_image(rc, &node);
        pump();
        rc.borrow_mut().update_image_src(&node, vectors::SVG_2X1_PERCENT);
        assert!(pump_until(|| ev.loads.get() == 1));
        release.send(()).unwrap();
        // Give the stale response every chance to land.
        let landed = pump_until(|| ev.loads.get() > 1);
        assert!(!landed, "the superseded remote response must not fire on_load");
        assert_eq!(ev.size.get(), Some((2.0, 1.0)));
        let pic = node.widget().downcast_ref::<gtk4::Picture>().unwrap().clone();
        assert!(
            pic.paintable().and_downcast::<crate::image::SvgPaintable>().is_some(),
            "the newer src's image must stay on screen",
        );
    }

    #[test]
    fn regression_gtk_layout_behaviors() {
        if gtk4::init().is_err() {
            eprintln!("skipping: no display available to initialize GTK");
            return;
        }
        use runtime_shared::accessibility::AccessibilityProps;
        use runtime_shared::{PointerEvents, StyleRules};

        // --- Checkable pressable: GTK fixes `accessible-role` at construction
        // (a later write is ignored), so the role must be chosen before the
        // widget exists. Orca reads the checked state only off a checkable role.
        {
            use gtk4::prelude::AccessibleExt;
            use runtime_shared::accessibility::{AccessibilityTraits, Role};
            let bag = AccessibilityProps {
                role: Some(Role::Checkbox),
                label: Some("Include archived".into()),
                ..Default::default()
            };
            let widget: crate::IdealystView = gtk4::glib::Object::builder()
                .property("accessible-role", crate::pressable_gtk_role(&bag))
                .build();
            let as_widget: &gtk4::Widget = widget.upcast_ref();
            assert_eq!(as_widget.accessible_role(), gtk4::AccessibleRole::Checkbox);
            crate::apply_pressable_a11y(as_widget, &bag);
            crate::apply_pressable_a11y(
                as_widget,
                &AccessibilityProps { traits: AccessibilityTraits::CHECKED, ..bag.clone() },
            );
            crate::apply_pressable_a11y(
                as_widget,
                &AccessibilityProps { traits: AccessibilityTraits::MIXED, ..bag },
            );
            assert_eq!(
                crate::pressable_gtk_role(&AccessibilityProps::default()),
                gtk4::AccessibleRole::Button,
                "a pressable with no authored role is a button",
            );
            // #2788: a toggle button is one to Orca, and says off as well as on.
            let off = AccessibilityProps { traits: AccessibilityTraits::UNPRESSED, ..Default::default() };
            assert_eq!(crate::pressable_gtk_role(&off), gtk4::AccessibleRole::ToggleButton);
            let toggle: crate::IdealystView = gtk4::glib::Object::builder()
                .property("accessible-role", crate::pressable_gtk_role(&off))
                .build();
            let toggle: &gtk4::Widget = toggle.upcast_ref();
            crate::apply_pressable_a11y(toggle, &off);
            crate::apply_pressable_a11y(
                toggle,
                &AccessibilityProps { traits: AccessibilityTraits::PRESSED, ..Default::default() },
            );
        }

        // --- 1. Non-root nodes must report their Taffy size as the
        // MINIMUM. `GtkFixedLayout` (the GtkFixed document inside a
        // scroll_view) allocates children at their minimum, so the old
        // blanket `min = 0` allocated the whole scrollable page 0x0 and
        // nothing painted. Only the root needs 0, so the WINDOW can still
        // be resized smaller than its content.
        let child = crate::IdealystView::new();
        child.set_layout_size(1024, 2886);
        assert_eq!(
            child.measure(gtk4::Orientation::Horizontal, -1),
            (1024, 1024, -1, -1),
            "non-root must report Taffy width as min AND natural",
        );
        let root = crate::IdealystView::new();
        root.set_layout_callback(std::rc::Rc::new(|_, _| {}));
        root.set_layout_size(1024, 768);
        let (min_w, nat_w, _, _) = root.measure(gtk4::Orientation::Horizontal, -1);
        assert_eq!((min_w, nat_w), (0, 1024), "root keeps min 0 so the window can shrink");

        // --- 2. A changed layout size must invalidate GTK's cached
        // `measure()`. Parents we implement read `layout_size` directly,
        // but GTK-managed ones (GtkFixed/GtkViewport/GtkOverlay) allocate
        // from the cache, which only `queue_resize` clears.
        let cached = crate::IdealystView::new();
        cached.set_layout_size(100, 50);
        assert_eq!(cached.measure(gtk4::Orientation::Horizontal, -1).1, 100);
        cached.set_layout_size(200, 50);
        assert_eq!(
            cached.measure(gtk4::Orientation::Horizontal, -1).1,
            200,
            "stale cached measure - queue_resize missing from set_layout_size",
        );

        // --- 3. `scroll_document` must find the GtkFixed THROUGH the
        // GtkViewport GTK wraps it in. A direct downcast fails silently,
        // so every child inserted into a scroll_view is never parented:
        // laid out correctly, allocated 0x0, never mapped.
        let scrolled = gtk4::ScrolledWindow::new();
        let fixed = gtk4::Fixed::new();
        scrolled.set_child(Some(&fixed));
        assert!(
            scrolled.child().unwrap().downcast_ref::<gtk4::Fixed>().is_none(),
            "GTK stopped wrapping the child - re-check scroll_document",
        );
        assert_eq!(
            scroll_document(&scrolled).expect("must find the Fixed through the viewport"),
            fixed,
        );

        // --- 4. `clear_children` must detach LAYOUT nodes, not just
        // widgets. Taffy is a separate tree: leaving the layout node
        // attached kept a cleared subtree reserving its old space. The
        // website's lazy-loaded Simulator placeholder did exactly that
        // and pushed the phone 681px down its column.
        let mut backend = crate::LinuxBackend::new(gtk4::Window::new());
        let a11y = AccessibilityProps::default();
        let mut parent = backend.create_view(&a11y);
        let kid = backend.create_view(&a11y);
        let parent_layout = backend.nodes.get(&parent.id).unwrap().layout;
        backend.insert(&mut parent, kid.clone());
        assert_eq!(backend.layout.children_of(parent_layout).len(), 1);
        backend.clear_children(&parent);
        assert!(
            backend.layout.children_of(parent_layout).is_empty(),
            "cleared subtree still reserves layout space and displaces siblings",
        );
        assert!(kid.widget.parent().is_none(), "and must still unparent the widget");

        // --- 5. `pointer_events: None` must make a widget transparent to
        // input. GTK hit-tests on geometry alone, so `AppShell`'s scrim —
        // a full-window Pressable painted over the content and inerted
        // while the sidebar is pinned — swallowed every scroll and click
        // over the main content until this was honored.
        let scrim = backend.create_pressable(std::rc::Rc::new(|| {}), &a11y);
        let inert = std::rc::Rc::new(StyleRules {
            pointer_events: Some(PointerEvents::None),
            ..StyleRules::default()
        });
        // A view models it in `contains` (so `Auto` descendants stay
        // pickable — see `IdealystView::set_pointer_events`), not via
        // `can-target`, which would drop its whole subtree; section 22
        // proves the pick behavior on a mapped window.
        backend.apply_style(&scrim, &inert);
        assert!(
            crate::view::inherited_pointer_events_none(&scrim.widget),
            "pointer_events:None must make the view decline its own area, or an \
             invisible overlay keeps eating input meant for the content beneath it",
        );
        assert!(
            scrim.widget.can_target(),
            "a `none` view stays targetable so an `Auto` child can still be picked",
        );

        let interactive = std::rc::Rc::new(StyleRules {
            pointer_events: Some(PointerEvents::Auto),
            ..StyleRules::default()
        });
        backend.apply_style(&scrim, &interactive);
        assert!(
            !crate::view::inherited_pointer_events_none(&scrim.widget),
            "Auto must restore hit-testing"
        );

        // A LEAF widget has no framework children to keep, so its own
        // `none` still clears `can-target`.
        let leaf = backend.create_text("label", &a11y);
        backend.apply_style(&leaf, &inert);
        assert!(!leaf.widget.can_target(), "a `none` leaf must not be pickable");
        backend.apply_style(&leaf, &interactive);
        assert!(leaf.widget.can_target(), "Auto must restore a leaf's hit-testing");

        // Unset is Auto: the overwhelmingly common case must stay
        // clickable, so this can't regress into "nothing is interactive".
        let plain = backend.create_pressable(std::rc::Rc::new(|| {}), &a11y);
        backend.apply_style(&plain, &std::rc::Rc::new(StyleRules::default()));
        assert!(plain.widget.can_target(), "unset pointer_events must hit-test");

        // --- 6. `position: sticky` must find its enclosing scroll_view
        // and register a pin. Nothing in the GTK backend handled
        // `Position` at all, so a sticky table-of-contents just scrolled
        // away with the content.
        let mut scroll = backend.create_scroll_view(runtime_shared::ScrollAxis::Vertical, None, &a11y);
        let mut row = backend.create_view(&a11y);
        let toc = backend.create_view(&a11y);
        backend.insert(&mut scroll, row.clone());
        backend.insert(&mut row, toc.clone());

        let sticky_style = std::rc::Rc::new(StyleRules {
            position: Some(runtime_shared::Position::Sticky),
            top: Some(runtime_shared::Tokenized::Literal(runtime_shared::Length::Px(16.0))),
            ..StyleRules::default()
        });
        backend.apply_style(&toc, &sticky_style);
        let entry = backend
            .sticky_nodes
            .get(&toc.id)
            .copied()
            .expect("a sticky node must register");
        assert_eq!(entry.insets.top, Some(16.0), "must carry the `top` threshold");
        // Resolution is deliberately deferred: the vocabulary styles a node
        // BEFORE inserting it, so at apply_style time it has no ancestry
        // (this is why the TOC never pinned — it registered against
        // nothing and was dropped).
        assert_eq!(entry.scroll, None, "ancestor is resolved lazily, not at apply_style");

        backend.update_sticky(None, true);
        assert_eq!(
            backend.sticky_nodes.get(&toc.id).unwrap().scroll,
            Some(scroll.id),
            "must resolve to the scroll ANCESTOR, not the direct parent",
        );

        // Ceasing to be sticky must drop the entry, or a stale pin keeps
        // dragging the node around on every scroll.
        backend.apply_style(&toc, &std::rc::Rc::new(StyleRules::default()));
        assert!(!backend.sticky_nodes.contains_key(&toc.id), "unregister on restyle");

        // Re-register (the unregister check above dropped it) and give
        // the nodes real frames.
        //
        // End-to-end: a pinned node's transform must actually move once
        // the container scrolls past it. Frames are set directly here
        // because a real Taffy pass needs a mapped window; everything
        // downstream of the frame (ancestor resolution, content-space y,
        // pin math, transform write) is the production path.
        backend.apply_style(&toc, &sticky_style);
        backend.nodes.get_mut(&row.id).unwrap().frame = (0.0, 100.0, 200.0, 400.0);
        backend.nodes.get_mut(&toc.id).unwrap().frame = (0.0, 50.0, 200.0, 300.0);
        let adj = backend
            .nodes
            .get(&scroll.id)
            .unwrap()
            .widget
            .downcast_ref::<gtk4::ScrolledWindow>()
            .unwrap()
            .vadjustment();

        // content_y = 50 (toc) + 100 (row) = 150. Not scrolled → no pin.
        adj.set_upper(5000.0);
        adj.set_value(0.0);
        backend.update_sticky(None, true);
        assert_eq!(
            backend.nodes.get(&toc.id).unwrap().transform.sticky,
            (0.0, 0.0),
            "unscrolled: the node must ride the content",
        );

        // Scrolled 400px: the node is 250px above the pin line (150 - 400
        // = -250), plus a 16px threshold → pushed back down 266px.
        adj.set_value(400.0);
        backend.update_sticky(None, true);
        assert_eq!(
            backend.nodes.get(&toc.id).unwrap().transform.sticky,
            (0.0, 266.0),
            "scrolled past: the node must pin, not scroll away",
        );

        // --- 6c. Two-axis scrolling and four-edge sticky. A `Both`
        // scroller must pan on both axes and report both offsets; a
        // `top`+`left` sticky child pins on BOTH axes inside it; a `left`
        // sticky pins in a horizontal scroller and a `right` one parks at
        // the scrollport's far edge. The pin used to read `top` alone and
        // listen to the vadjustment alone, so a frozen table column
        // scrolled away with the content. Driven through
        // `ScrollOps::set_node_scroll`, which must re-pin itself: its
        // `value-changed` hook can't re-borrow the backend the caller holds.
        {
            use runtime_vocabulary::caps::ScrollOps;
            let px = |v: f32| Some(runtime_shared::Tokenized::Literal(runtime_shared::Length::Px(v)));
            let sw_of = |b: &crate::LinuxBackend, id: u64| {
                b.nodes.get(&id).unwrap().widget.downcast_ref::<gtk4::ScrolledWindow>().unwrap().clone()
            };
            let pump = || while gtk4::glib::MainContext::default().iteration(false) {};

            let seen = std::rc::Rc::new(std::cell::Cell::new((-1.0_f32, -1.0_f32)));
            let seen_w = seen.clone();
            let mut both = backend.create_scroll_view(
                runtime_shared::ScrollAxis::Both,
                Some(std::rc::Rc::new(move |x, y| seen_w.set((x, y)))),
                &a11y,
            );
            let sw = sw_of(&backend, both.id);
            assert_eq!(
                sw.policy(),
                (gtk4::PolicyType::Automatic, gtk4::PolicyType::Automatic),
                "a Both scroller must scroll on both axes",
            );
            let mut grid = backend.create_view(&a11y);
            let cell = backend.create_view(&a11y);
            backend.insert(&mut both, grid.clone());
            backend.insert(&mut grid, cell.clone());
            backend.apply_style(
                &cell,
                &std::rc::Rc::new(StyleRules {
                    position: Some(runtime_shared::Position::Sticky),
                    top: px(8.0),
                    left: px(4.0),
                    ..StyleRules::default()
                }),
            );
            backend.nodes.get_mut(&both.id).unwrap().frame = (0.0, 0.0, 600.0, 800.0);
            backend.nodes.get_mut(&grid.id).unwrap().frame = (0.0, 0.0, 2000.0, 3000.0);
            backend.nodes.get_mut(&cell.id).unwrap().frame = (50.0, 60.0, 100.0, 40.0);
            for adj in [sw.hadjustment(), sw.vadjustment()] {
                adj.set_upper(5000.0);
            }
            backend.update_sticky(None, true);
            assert_eq!(backend.nodes.get(&cell.id).unwrap().transform.sticky, (0.0, 0.0));

            ScrollOps::set_node_scroll(&mut backend, &both, 300.0, 500.0);
            assert_eq!(ScrollOps::node_scroll(&backend, &both), (300.0, 500.0), "both offsets must move");
            // Natural (50, 60) pinned at (300 + 4, 500 + 8).
            assert_eq!(
                backend.nodes.get(&cell.id).unwrap().transform.sticky,
                (254.0, 448.0),
                "a top+left sticky must pin on both axes inside a Both scroller",
            );
            pump();
            assert_eq!(seen.get(), (300.0, 500.0), "on_scroll must report both offsets");

            ScrollOps::set_node_scroll(&mut backend, &both, 0.0, 0.0);
            assert_eq!(
                backend.nodes.get(&cell.id).unwrap().transform.sticky,
                (0.0, 0.0),
                "scrolling back un-pins on both axes",
            );

            // `on_end_reached` on a Both scroller watches the axis it is
            // told (the bottom): reaching the right edge must not fire it.
            let ends = std::rc::Rc::new(std::cell::Cell::new(0));
            let ends_w = ends.clone();
            backend.observe_scroll_end(
                &both,
                runtime_shared::ScrollAxis::Both.end_axis_is_horizontal(),
                20.0,
                std::rc::Rc::new(move || ends_w.set(ends_w.get() + 1)),
            );
            sw.hadjustment().set_page_size(600.0);
            sw.vadjustment().set_page_size(800.0);
            ScrollOps::set_node_scroll(&mut backend, &both, 4400.0, 0.0);
            pump();
            assert_eq!(ends.get(), 0, "the X end is not the end a Both scroller reports");
            ScrollOps::set_node_scroll(&mut backend, &both, 4400.0, 4190.0);
            pump();
            assert_eq!(ends.get(), 1, "arriving within the threshold of the bottom fires once");

            // A frozen column in a horizontal scroller: `left` pins, the
            // vertical axis stays free (no `top` default once an edge is
            // set), and a `right` column parks at the scrollport's far edge
            // until the content scrolls it into natural view.
            let mut h = backend.create_scroll_view(runtime_shared::ScrollAxis::Horizontal, None, &a11y);
            let hsw = sw_of(&backend, h.id);
            assert_eq!(hsw.policy(), (gtk4::PolicyType::Automatic, gtk4::PolicyType::Never));
            let mut row = backend.create_view(&a11y);
            let lead = backend.create_view(&a11y);
            let trail = backend.create_view(&a11y);
            backend.insert(&mut h, row.clone());
            backend.insert(&mut row, lead.clone());
            backend.insert(&mut row, trail.clone());
            let sticky_on = |left, right| {
                std::rc::Rc::new(StyleRules {
                    position: Some(runtime_shared::Position::Sticky),
                    left,
                    right,
                    ..StyleRules::default()
                })
            };
            backend.apply_style(&lead, &sticky_on(px(0.0), None));
            backend.apply_style(&trail, &sticky_on(None, px(0.0)));
            backend.nodes.get_mut(&h.id).unwrap().frame = (0.0, 0.0, 600.0, 200.0);
            backend.nodes.get_mut(&row.id).unwrap().frame = (0.0, 0.0, 2000.0, 200.0);
            backend.nodes.get_mut(&lead.id).unwrap().frame = (120.0, 0.0, 80.0, 200.0);
            backend.nodes.get_mut(&trail.id).unwrap().frame = (900.0, 0.0, 100.0, 200.0);
            hsw.hadjustment().set_upper(5000.0);
            backend.update_sticky(None, true);
            assert_eq!(backend.nodes.get(&lead.id).unwrap().transform.sticky, (0.0, 0.0));
            // Far edge 1000 vs visible 600: parked at x = 600 - 100 = 500.
            assert_eq!(backend.nodes.get(&trail.id).unwrap().transform.sticky, (-400.0, 0.0));

            ScrollOps::set_node_scroll(&mut backend, &h, 400.0, 0.0);
            assert_eq!(
                backend.nodes.get(&lead.id).unwrap().transform.sticky,
                (280.0, 0.0),
                "a left sticky must pin at the scrollport's left edge",
            );
            assert_eq!(
                backend.nodes.get(&trail.id).unwrap().transform.sticky,
                (0.0, 0.0),
                "once naturally visible the right column rides the content",
            );
        }

        // --- 6b. Padding on a LEAF must inset its content. Taffy puts
        // padding in the node's box, but a GtkLabel paints across its
        // whole allocation — so the `codeblock` SDK's source text sat
        // flush against its background edge with no padding at all,
        // unlike every other backend. Mapped to GTK margins.
        let leaf = backend.create_text("fn main() {}", &a11y);
        let padded = std::rc::Rc::new(StyleRules {
            padding_top: Some(runtime_shared::Tokenized::Literal(runtime_shared::Length::Px(16.0))),
            padding_bottom: Some(runtime_shared::Tokenized::Literal(runtime_shared::Length::Px(16.0))),
            padding_left: Some(runtime_shared::Tokenized::Literal(runtime_shared::Length::Px(12.0))),
            padding_right: Some(runtime_shared::Tokenized::Literal(runtime_shared::Length::Px(12.0))),
            ..StyleRules::default()
        });
        backend.apply_style(&leaf, &padded);
        assert_eq!(leaf.widget.margin_top(), 16, "top padding must inset the text");
        assert_eq!(leaf.widget.margin_bottom(), 16);
        assert_eq!(leaf.widget.margin_start(), 12, "left padding → start margin");
        assert_eq!(leaf.widget.margin_end(), 12);

        // GTK's own `measure()` INCLUDES the widget's margins. So once
        // padding became margins, the Taffy measure fn started reporting
        // content+padding, and Taffy — which adds padding to a leaf's
        // measured content size itself — added it a second time. Result:
        // every padded leaf on Linux was inset by twice its padding.
        // `text::measure` must report the CONTENT size.
        let raw = leaf.widget.measure(gtk4::Orientation::Horizontal, -1).1;
        let label = leaf.widget.clone().downcast::<gtk4::Label>().unwrap();
        let measured = crate::text::measure(
            &label,
            runtime_layout::Size { width: None, height: None },
            runtime_layout::Size {
                width: runtime_layout::AvailableSpace::MaxContent,
                height: runtime_layout::AvailableSpace::MaxContent,
            },
        );
        assert_eq!(
            measured.width.round() as i32,
            raw - 24,
            "measure must subtract the 12+12 horizontal margins — GTK includes \
             them, and Taffy re-adds padding on top of whatever we report",
        );

        // Removing the padding must remove the inset (same unset-reverts
        // rule as the text-style props).
        backend.apply_style(&leaf, &std::rc::Rc::new(StyleRules::default()));
        assert_eq!(leaf.widget.margin_top(), 0, "dropping padding must un-inset");

        // --- 6c. End-to-end: a padded leaf's Taffy FRAME must be
        // content + padding ONCE. This is the shape the website's TOC
        // links use (`TocLink`: padding_vertical 6, padding_left 12 on
        // the `text` itself), and it is what the measure fix above
        // exists to protect: with GTK's margin-inclusive measure feeding
        // Taffy, the frame came out content + 2x padding and every OTP
        // entry looked twice as padded on Linux as on web.
        let mut toc_root = backend.create_view(&a11y);
        let toc_text = backend.create_text("Getting started", &a11y);
        backend.insert(&mut toc_root, toc_text.clone());
        let toc_style = std::rc::Rc::new(StyleRules {
            padding_top: Some(runtime_shared::Tokenized::Literal(runtime_shared::Length::Px(6.0))),
            padding_bottom: Some(runtime_shared::Tokenized::Literal(runtime_shared::Length::Px(6.0))),
            padding_left: Some(runtime_shared::Tokenized::Literal(runtime_shared::Length::Px(12.0))),
            ..StyleRules::default()
        });
        backend.apply_style(&toc_text, &toc_style);

        // Content size the label reports with the padding applied.
        let toc_label = toc_text.widget.clone().downcast::<gtk4::Label>().unwrap();
        let content = crate::text::measure(
            &toc_label,
            runtime_layout::Size { width: None, height: None },
            runtime_layout::Size {
                width: runtime_layout::AvailableSpace::MaxContent,
                height: runtime_layout::AvailableSpace::MaxContent,
            },
        );

        let toc_root_layout = backend.nodes.get(&toc_root.id).unwrap().layout;
        backend.layout.compute(toc_root_layout, 220.0, 400.0);
        let frame = backend
            .layout
            .frame_of(backend.nodes.get(&toc_text.id).unwrap().layout);
        assert_eq!(
            frame.height.round(),
            (content.height + 12.0).round(),
            "leaf frame height must be content + padding ONCE (content \
             {:.0} + 6 + 6), got {:.0}",
            content.height,
            frame.height,
        );
        // Width is NOT asserted against content: a column flex parent
        // stretches its children cross-axis, so the frame is the
        // container's 220 regardless of the text. That's correct (web
        // does the same); height is where the double-count showed.
        assert!(
            frame.width >= content.width,
            "stretched frame must still fit its content",
        );

        // A container's padding stays Taffy's job — margins there would
        // double-count against the child frames Taffy already inset.
        let container = backend.create_view(&a11y);
        backend.apply_style(&container, &padded);
        assert_eq!(
            container.widget.margin_top(),
            0,
            "IdealystView padding is handled by Taffy, not GTK margins",
        );

        // --- 6d. An icon must have a default intrinsic size. `IdealystIcon`
        // is a bare GTK widget with no natural size, and the icon
        // primitive carries its dimensions in a viewBox rather than in
        // style — so with no measure fn Taffy laid EVERY icon out at
        // 0x0 and none of them appeared (the whiteboard demo's toolbar
        // was a row of blank buttons). 24x24 matches iOS/macOS.
        // Minimal valid glyph: a single closed path in a 24-unit viewBox.
        const ICON_FIXTURE: runtime_shared::primitives::icon::IconData =
            runtime_shared::primitives::icon::IconData {
                view_box: (24, 24),
                paths: &["M4 4 L20 4 L20 20 L4 20 Z"],
                fill_rule: runtime_shared::primitives::icon::FillRule::NonZero,
                filled: false,
            };
        let mut icon_root = backend.create_view(&a11y);
        let plain_icon = backend.create_icon(&ICON_FIXTURE, None, &a11y);
        backend.insert(&mut icon_root, plain_icon.clone());
        let icon_root_layout = backend.nodes.get(&icon_root.id).unwrap().layout;
        backend.layout.compute(icon_root_layout, 200.0, 200.0);
        let icon_frame = backend
            .layout
            .frame_of(backend.nodes.get(&plain_icon.id).unwrap().layout);
        // Height only: the column-flex parent stretches children on the
        // cross axis, so width is the container's, exactly as on web.
        // Height is where the 0x0 collapse showed.
        assert_eq!(
            icon_frame.height, 24.0,
            "an unstyled icon must fall back to a 24px intrinsic height, \
             not collapse to 0",
        );

        // An explicit size still wins — Taffy passes it as `known` and the
        // measure fn short-circuits to it.
        let sized_icon = backend.create_icon(&ICON_FIXTURE, None, &a11y);
        backend.insert(&mut icon_root, sized_icon.clone());
        backend.apply_style(
            &sized_icon,
            &std::rc::Rc::new(StyleRules {
                width: Some(runtime_shared::Tokenized::Literal(runtime_shared::Length::Px(16.0))),
                height: Some(runtime_shared::Tokenized::Literal(runtime_shared::Length::Px(16.0))),
                ..StyleRules::default()
            }),
        );
        backend.layout.compute(icon_root_layout, 200.0, 200.0);
        let sized_frame = backend
            .layout
            .frame_of(backend.nodes.get(&sized_icon.id).unwrap().layout);
        assert_eq!(
            (sized_frame.width, sized_frame.height),
            (16.0, 16.0),
            "an explicit width/height must override the 24x24 default",
        );

        // --- 7. `absolute_frame` must be WINDOW-relative, accumulating
        // ancestor offsets and subtracting scroll offsets — not the
        // parent-relative frame, or a TOC scroll-spy compares a section's
        // offset-within-its-column against the viewport and never tracks.
        // (`row` is at y=100 inside `scroll`, `toc` at y=50 inside
        // `row`; the container is scrolled 400.)
        let abs = backend
            .node_absolute_frame(toc.id)
            .expect("absolute frame must resolve");
        assert_eq!(
            abs.1, -250.0,
            "absolute y = 50 + 100 - 400 scrolled; parent-relative (50) is the bug",
        );
        let parent_rel = backend.node_frame(toc.id).unwrap();
        assert_ne!(
            abs.1, parent_rel.1,
            "absolute_frame must not just echo the parent-relative frame",
        );

        // --- 8. `scroll_to` must actually move the container. The
        // framework installs `NoopScrollViewOps` unless the backend
        // provides a handle, so clicking a TOC entry silently did
        // nothing.
        use runtime_shared::primitives::scroll_view::ScrollViewOps;
        let sv_handle = backend.make_scroll_view_handle(&scroll);
        let _ = &sv_handle;
        let ops = crate::handles::scroll_view_ops_for_test();
        let state = crate::handles::handle_state_for_test(&backend, &scroll);
        ops.scroll_to(&state, 0.0, 250.0);
        assert_eq!(adj.value(), 250.0, "scroll_to must move the adjustment");

        // Beyond the end clamps to the last scrollable offset rather
        // than leaving the adjustment in an impossible state.
        adj.set_page_size(500.0);
        ops.scroll_to(&state, 0.0, 99_999.0);
        assert_eq!(adj.value(), 4500.0, "clamped to upper - page_size");

        // Sticky OUTSIDE any scroll container falls back to relative
        // (what CSS does) rather than registering a pin that can never
        // resolve.
        let orphan = backend.create_view(&a11y);
        backend.apply_style(&orphan, &sticky_style);
        backend.update_sticky(None, true);
        assert_eq!(
            backend.sticky_nodes.get(&orphan.id).unwrap().scroll,
            None,
            "no enclosing scroll_view - stays unresolved and is never pinned",
        );

        // --- 9. A portal must NOT become a child of the element that
        // declared it. Realize calls `insert(declaration_parent,
        // portal_node)` for portals just like any other node and expects
        // the BACKEND to skip it (macOS/iOS do, via their own
        // `portal_roots`). Without the guard the popover/menu/tooltip
        // content was reparented INLINE into the
        // declaration site — and because `attach_to_overlay` bails when
        // the container already has a parent, the window overlay never
        // happened at all.
        use runtime_shared::primitives::portal::{PortalTarget, ViewportPlacement};
        let mut declarer = backend.create_view(&a11y);
        let portal =
            backend.create_portal(PortalTarget::Viewport(ViewportPlacement::Center), None, false, &a11y);
        let portal_widget = portal.widget.clone();
        backend.insert(&mut declarer, portal.clone());

        assert!(
            !backend
                .children
                .get(&declarer.id)
                .is_some_and(|kids| kids.contains(&portal.id)),
            "the portal must not be tracked as a child of its declarer",
        );
        let declarer_layout = backend.nodes.get(&declarer.id).unwrap().layout;
        assert_eq!(
            backend.layout.children_of(declarer_layout).len(),
            0,
            "the portal must stay a DETACHED Taffy root: as a real flex child it \
             still carries its full-viewport 100%x100% placement style and blows \
             out the declarer's layout",
        );
        assert!(
            portal_widget.parent().is_none(),
            "the portal widget must stay unparented until the idle attaches it to \
             the window overlay - a GTK parent here means it rendered inline AND \
             made `attach_to_overlay` bail",
        );

        // Teardown drops the marker, so the id can't leak into a later
        // node's insert (ids are monotonic, but the set must not grow
        // unboundedly across open/close cycles either).
        backend.release_portal(&portal);
        assert!(
            !backend.portal_roots.contains(&portal.id),
            "release_portal must un-mark the node",
        );

        // --- 9b. REGRESSION: a click-through overlay's portal style (`pointer_events: None` only, what
        // `mount_portal` applies after the children) REPLACED the
        // container's placement layout. `set_style` resets an unset
        // `justify_content` to `FlexStart` and drops the 100% size, so a
        // `Bottom` ToastHost strip landed at the TOP of the window.
        {
            const VIEW_W: f32 = 400.0;
            const VIEW_H: f32 = 300.0;
            const BAND_H: f32 = 56.0;
            let mut bottom = backend.create_portal(
                PortalTarget::Viewport(ViewportPlacement::Bottom),
                None,
                false,
                &a11y,
            );
            let strip = backend.create_view(&a11y);
            backend.apply_style(
                &strip,
                &std::rc::Rc::new(StyleRules {
                    height: Some(runtime_shared::Length::Px(BAND_H).into()),
                    ..Default::default()
                }),
            );
            backend.insert(&mut bottom, strip.clone());
            backend.apply_style(
                &bottom,
                &std::rc::Rc::new(StyleRules {
                    pointer_events: Some(PointerEvents::None),
                    ..Default::default()
                }),
            );
            let root_layout = backend.nodes.get(&bottom.id).unwrap().layout;
            backend.layout.compute(root_layout, VIEW_W, VIEW_H);
            let strip_frame =
                backend.layout.frame_of(backend.nodes.get(&strip.id).unwrap().layout);
            assert_eq!(
                strip_frame.y,
                VIEW_H - BAND_H,
                "the Bottom placement must survive the portal's click-through style \
                 (strip frame {strip_frame:?})",
            );
            backend.release_portal(&bottom);
        }

        // --- 9a. An ANCHORED portal must pin its content beside the
        // trigger, not at the container's top-left. Placement comes from
        // the shared `resolve_anchored_placement` and rides the `pump`
        // beat (the host's raf_loop driver).
        #[derive(Clone)]
        struct FixedAnchor;
        impl runtime_shared::primitives::portal::AnchorableHandle for FixedAnchor {
            fn rect(&self) -> runtime_shared::ViewportRect {
                runtime_shared::ViewportRect { x: 100.0, y: 200.0, width: 80.0, height: 20.0 }
            }
        }
        let anchor_ref: runtime_shared::Ref<FixedAnchor> = runtime_shared::Ref::new();
        anchor_ref.fill(FixedAnchor);

        let mut anchored = backend.create_portal(
            PortalTarget::Anchor {
                target: runtime_shared::primitives::portal::AnchorTarget::from(anchor_ref),
                side: runtime_shared::primitives::portal::ElementSide::Below,
                align: runtime_shared::primitives::portal::ElementAlign::Start,
                offset: 4.0,
                collision_insets: runtime_shared::EdgeInsets::ZERO,
            },
            None,
            false,
            &a11y,
        );
        // `[backdrop, content]` — the shape a popover lowers to. The
        // tracker must land on CONTENT (inserted last), not the backdrop.
        let backdrop = backend.create_view(&a11y);
        backend.insert(&mut anchored, backdrop.clone());
        let content = backend.create_view(&a11y);
        backend.insert(&mut anchored, content.clone());
        assert_eq!(
            backend.portal_anchor_child.get(&anchored.id),
            Some(&content.id),
            "the LAST inserted child must be the tracked one - pinning the backdrop \
             would move the wrong node and strand the popover at the top-left",
        );

        // Give the content a size so the resolver has something to place.
        backend.apply_style(
            &content,
            &std::rc::Rc::new(StyleRules {
                width: Some(runtime_shared::Length::Px(120.0).into()),
                height: Some(runtime_shared::Length::Px(60.0).into()),
                ..Default::default()
            }),
        );
        let trigger = backend.anchor_trigger_rect(anchored.id);
        backend.layout_detached_root(anchored.id, 1000.0, 800.0, trigger);

        let placed = backend.node_frame(content.id).unwrap();
        // Below + Start: y = 200 + 20 + 4 = 224, x = trigger.x = 100.
        assert_eq!(
            (placed.0, placed.1),
            (100.0, 224.0),
            "anchored content must sit directly under its trigger; (0,0) means the \
             flex origin won and the popover is parked at the container's top-left",
        );
        // The override must move the origin only — the overlay still sizes
        // to its own content.
        assert_eq!((placed.2, placed.3), (120.0, 60.0), "size must be untouched");

        // The backdrop is NOT the tracked child, so it keeps its flex origin.
        assert_eq!(
            backend.node_frame(backdrop.id).map(|f| (f.0, f.1)),
            Some((0.0, 0.0)),
            "only the tracked child is re-pinned",
        );

        // --- 9b. Regression (idea-ui `Menu` with a header search): an
        // overlay that flipped ABOVE because its content was too tall for
        // the room below must, when the content shrinks, re-place on the
        // side it is on with its bottom still on the trigger. A stateless
        // re-resolve each pass re-picked `Below` once the shrunk content
        // fit there and jumped the panel across the trigger.
        // 300px viewport: 80px below the trigger (220..300), 200px above.
        let size_content = |backend: &mut crate::LinuxBackend, h: f32| {
            backend.apply_style(
                &content,
                &std::rc::Rc::new(StyleRules {
                    width: Some(runtime_shared::Length::Px(120.0).into()),
                    height: Some(runtime_shared::Length::Px(h).into()),
                    ..Default::default()
                }),
            );
            let trigger = backend.anchor_trigger_rect(anchored.id);
            backend.layout_detached_root(anchored.id, 1000.0, 300.0, trigger);
            backend.node_frame(content.id).unwrap()
        };
        let tall = size_content(&mut backend, 150.0);
        assert_eq!(tall.1 + tall.3, 200.0 - 4.0, "150px doesn't fit the 80px below → flipped above");
        let short = size_content(&mut backend, 40.0);
        assert_eq!(
            (short.1, short.1 + short.3),
            (156.0, 196.0),
            "the shrunk overlay must keep its bottom on the trigger (top 156), \
             not jump below it (224)",
        );

        backend.release_portal(&anchored);
        assert!(
            !backend.portal_anchors.contains_key(&anchored.id)
                && !backend.portal_anchor_child.contains_key(&anchored.id),
            "release must drop the anchor tracking too, or `pump` keeps \
             queue-allocating a dead container every frame",
        );

        // --- 10. `cursor` must reach the widget. It was never read from
        // `StyleRules`, so every clickable kept the arrow on Linux while
        // the same tree showed a hand on web and macOS.
        let hand = backend.create_view(&a11y);
        backend.apply_style(
            &hand,
            &std::rc::Rc::new(StyleRules {
                cursor: Some(runtime_shared::Cursor::Pointer),
                ..Default::default()
            }),
        );
        assert_eq!(
            hand.widget.cursor().map(|c| c.name()).flatten().map(|n| n.to_string()),
            Some("pointer".to_string()),
            "Cursor::Pointer must install the GDK `pointer` cursor",
        );

        // Re-styling without a cursor must CLEAR it, not strand the old
        // affordance on the widget.
        backend.apply_style(&hand, &std::rc::Rc::new(StyleRules::default()));
        assert!(
            hand.widget.cursor().is_none(),
            "dropping the property must clear the widget cursor",
        );

        // --- 11. A text leaf must carry the FRAMEWORK's default paint from
        // creation, not the user's system GTK theme.
        //
        // A GtkLabel with no Pango attributes renders in the desktop
        // theme's font and colour, so text whose author style mentions no
        // colour painted near-white on a dark desktop and near-black on a
        // light one — the same app looking different on two Linux machines,
        // and invisible against the #ffffff canvas
        // `install_canvas_background` pins. Found on the `idea-ui-docs`
        // Calendar page: day numbers are styled for size/weight only, so
        // every cell rendered blank on a dark-themed desktop.
        let plain = backend.create_text("31", &a11y);
        let plain_label = plain
            .widget
            .downcast_ref::<gtk4::Label>()
            .expect("text leaf is a GtkLabel");
        let attrs = plain_label
            .attributes()
            .expect("an unstyled text leaf must still carry attributes —                      without them GTK paints it in the SYSTEM theme colour");
        // The default paint is opaque black; assert the colour attribute is
        // actually present rather than just "some attribute list".
        let mut iter = attrs.iterator();
        let mut saw_foreground = false;
        loop {
            if iter
                .get(gtk4::pango::AttrType::Foreground)
                .is_some()
            {
                saw_foreground = true;
            }
            if !iter.next_style_change() {
                break;
            }
        }
        assert!(
            saw_foreground,
            "the default text paint must set an explicit foreground colour,              or the label falls back to the desktop theme's text colour",
        );

        // A style that mentions only typography must not drop the colour
        // back to the theme default either.
        backend.apply_style(
            &plain,
            &std::rc::Rc::new(StyleRules {
                font_size: Some(runtime_shared::Tokenized::Literal(
                    runtime_shared::Length::Px(13.0),
                )),
                ..Default::default()
            }),
        );
        let attrs = plain_label
            .attributes()
            .expect("attributes must survive a typography-only restyle");
        let mut iter = attrs.iterator();
        let mut saw_foreground = false;
        loop {
            if iter.get(gtk4::pango::AttrType::Foreground).is_some() {
                saw_foreground = true;
            }
            if !iter.next_style_change() {
                break;
            }
        }
        assert!(
            saw_foreground,
            "a size-only restyle must keep an explicit foreground colour",
        );

        // --- 12. `install_image_load_handler` / `install_image_error_handler`
        // are DEFAULTED no-ops on the capability trait. Inheriting them meant
        // an author's `Image(on_error = …)` fallback never ran on Linux while
        // it did on web and Apple — the `idea-ui-docs` Image page promises
        // "Falls back to a placeholder if the source can't load" and rendered
        // an empty box, because the fetch failed and nothing told the app.
        //
        // Handlers install AFTER `create_image`, so a source that resolves
        // synchronously must have its outcome REMEMBERED and replayed; both
        // replays are deferred to a GLib idle (firing an author handler under
        // the backend borrow aborts with `RefCell already borrowed`), so the
        // assertions pump the main loop.
        let rc = std::rc::Rc::new(std::cell::RefCell::new(backend));
        rc.borrow_mut().set_self_ref(std::rc::Rc::downgrade(&rc));
        let pump = || {
            let ctx = gtk4::glib::MainContext::default();
            for _ in 0..50 {
                ctx.iteration(false);
            }
        };

        // A 1x1 PNG as a `data:` URI decodes inside `create_image`.
        // A valid 2x2 RGB PNG, generated rather than hand-copied — the first
        // attempt at this fixture had a corrupt IDAT CRC, and the backend
        // correctly reported it as a load FAILURE, which is a good sign for
        // the error path and a bad one for a load-path fixture.
        const PNG_2X2: &str = "data:image/png;base64,\
            iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR4nGP4\
            z8AARAwQCgAf7gP9i18U1AAAAABJRU5ErkJggg==";
        let ok_node = rc.borrow_mut().create_image(PNG_2X2, None, &a11y);
        let loaded: std::rc::Rc<std::cell::Cell<Option<(f32, f32)>>> =
            std::rc::Rc::new(std::cell::Cell::new(None));
        {
            let sink = loaded.clone();
            rc.borrow_mut().install_image_load_handler(
                &ok_node,
                std::rc::Rc::new(move |ev: &runtime_shared::primitives::image::ImageLoadEvent| {
                    sink.set(Some((ev.width, ev.height)));
                }),
            );
        }
        pump();
        assert_eq!(
            loaded.get(),
            Some((2.0, 2.0)),
            "on_load must fire (with the bitmap's natural size) for a source \
             that had already decoded before the handler was installed",
        );

        // A relative path is rejected by the contract (docs/image-src.md):
        // it errors synchronously, before any filesystem access.
        let bad_node = rc.borrow_mut().create_image(
            "/nonexistent/idealyst-test-image-that-cannot-load.png",
            None,
            &a11y,
        );
        let errored = std::rc::Rc::new(std::cell::Cell::new(false));
        {
            let sink = errored.clone();
            rc.borrow_mut()
                .install_image_error_handler(&bad_node, std::rc::Rc::new(move || sink.set(true)));
        }
        pump();
        assert!(
            errored.get(),
            "on_error must fire for a source that cannot be decoded — without \
             it an app's load-failure fallback never renders on Linux",
        );

        // --- 12-img. The `image()` src contract (docs/image-src.md), through
        // the real create_image → handler path. `image_load` covers the same
        // policy without GTK; these prove the backend wires it.
        image_src_contract_sections(&rc, &a11y, &pump);

        // --- 12b. The author's `line_height` must reach the text box.
        //
        // GTK dropped it entirely: `TextPaint` had no field and `resolve` never
        // read `style.line_height`, while web resolves CSS `line-height` and
        // macOS feeds the same property into its layout policy. Every text box
        // was therefore SHORTER on Linux — the cross-platform parity sweep
        // measured a wrapped paragraph at 39px against web's 50 and a badge row
        // at 23 against 32, and since a column's height is the sum of its
        // children's, the error accumulated to a 74px difference on the docs
        // app's Color page. No visual prop moved, so only a geometry diff could
        // have caught it.
        //
        // Asserted as a RELATION (taller with a large line-height, shorter with
        // a small one) rather than exact pixels, so the test does not depend on
        // the host's font metrics.
        let lh_text = "line height probe";
        let measure_at = |line_height: Option<f32>| -> f32 {
            let node = rc.borrow_mut().create_text(lh_text, &a11y);
            let mut rules = StyleRules {
                font_size: Some(runtime_shared::Tokenized::Literal(
                    runtime_shared::Length::Px(14.0),
                )),
                ..StyleRules::default()
            };
            rules.line_height = line_height.map(runtime_shared::Tokenized::Literal);
            rc.borrow_mut().apply_style(&node, &std::rc::Rc::new(rules));
            let label = node
                .widget
                .downcast_ref::<gtk4::Label>()
                .expect("text leaf is a GtkLabel")
                .clone();
            crate::text::measure(
                &label,
                runtime_layout::Size { width: None, height: None },
                runtime_layout::Size {
                    width: runtime_layout::AvailableSpace::MaxContent,
                    height: runtime_layout::AvailableSpace::MaxContent,
                },
            )
            .height
        };
        let natural = measure_at(None);
        let tall = measure_at(Some(40.0));
        let short = measure_at(Some(8.0));
        assert!(
            tall > natural,
            "a 40px line_height must make the box TALLER than the font's own \
             spacing (natural {natural}, with line_height {tall}) — an ignored \
             line_height is what made every Linux text box shorter than web's",
        );
        assert!(
            short < tall,
            "an 8px line_height must produce a shorter box than a 40px one \
             (got {short} vs {tall}) — the value has to be read, not just the \
             presence of the property",
        );

        // --- 13. `text::measure` must return a SELF-CONSISTENT box: the height
        // it reports has to be the height GTK produces at the width it reports.
        //
        // `gtk_widget_measure(Horizontal, -1)` computes the natural width from
        // the unwrapped layout's logical extents (rounded up to whole px); the
        // height-for-width path re-runs Pango's line breaker at that pixel
        // width. `letter_spacing` makes the two disagree — the per-glyph spacing
        // accumulates a fractional total the width report rounds away and the
        // breaker does not — so GTK names a width and then refuses to render in
        // it. Trusting it sized the docs app's `Tag(label = "✓ Verified")` 67px
        // wide when GTK needed 68, and the label wrapped inside its own box:
        // the glyph rendered ABOVE the word on Linux while web drew one line.
        // Reported by a user as "Tag with icon positions the icon above the
        // text".
        //
        // Swept across font sizes because WHICH sizes disagree depends on the
        // host's fonts; the letter-spacing (0.3px, what idea-ui's Tag
        // `label` slot gives every Tag) is the part that reproduces anywhere. Asserting
        // self-consistency rather than specific pixel widths keeps the test
        // font-independent while failing for exactly this bug.
        for text in ["★ Featured", "✓ Verified", "→ Next"] {
            for size in 9..=24 {
                let node = rc.borrow_mut().create_text(text, &a11y);
                rc.borrow_mut().apply_style(
                    &node,
                    &std::rc::Rc::new(StyleRules {
                        font_size: Some(runtime_shared::Tokenized::Literal(
                            runtime_shared::Length::Px(size as f32),
                        )),
                        font_weight: Some(runtime_shared::FontWeight::SemiBold),
                        letter_spacing: Some(runtime_shared::Tokenized::Literal(0.3)),
                        ..StyleRules::default()
                    }),
                );
                let label = node
                    .widget
                    .downcast_ref::<gtk4::Label>()
                    .expect("text leaf is a GtkLabel")
                    .clone();
                // A bare leaf has no margins, so the measure's content box and
                // GTK's margin-inclusive numbers coincide and compare directly.
                let out = crate::text::measure(
                    &label,
                    runtime_layout::Size { width: None, height: None },
                    runtime_layout::Size {
                        width: runtime_layout::AvailableSpace::MaxContent,
                        height: runtime_layout::AvailableSpace::MaxContent,
                    },
                );
                let (_, h_at_reported, _, _) =
                    label.measure(gtk4::Orientation::Vertical, out.width.round() as i32);
                assert_eq!(
                    h_at_reported as f32, out.height,
                    "measure({text:?} @ {size}px, letter-spacing 0.3) reported \
                     {}x{} but GTK lays that text out {}px tall at {}px wide — \
                     the reported width is one the label cannot render in, so it \
                     wraps inside its own box",
                    out.width, out.height, h_at_reported, out.width,
                );
            }
        }

        // --- 13b. `max_lines` must cap the label AND its Taffy measure.
        //
        // `StyleRules::max_lines` (one line: ellipsize without wrap; n lines:
        // wrap + `GtkLabel:lines` + ellipsize) is only half done if the label
        // draws n lines inside a box Taffy sized for the full wrapped text — the
        // row would keep the full height with blank space under the "…". The
        // measure fn reads the label live, so this drives the real path:
        // `apply_style` → `text::apply` → `text::measure` at a narrow width.
        // Relations, not pixels, so host fonts don't matter.
        {
            let long = "a long name that certainly wraps onto several lines \
                        when it is laid out in a narrow table cell";
            let narrow = runtime_layout::Size {
                width: runtime_layout::AvailableSpace::Definite(120.0),
                height: runtime_layout::AvailableSpace::MaxContent,
            };
            let unknown = runtime_layout::Size { width: None, height: None };
            let node = rc.borrow_mut().create_text(long, &a11y);
            let label = node
                .widget
                .downcast_ref::<gtk4::Label>()
                .expect("text leaf is a GtkLabel")
                .clone();
            let style_with = |max_lines: Option<u32>| {
                std::rc::Rc::new(StyleRules {
                    font_size: Some(runtime_shared::Tokenized::Literal(
                        runtime_shared::Length::Px(14.0),
                    )),
                    max_lines,
                    ..StyleRules::default()
                })
            };

            // One unwrapped line of the same font, as the yardstick.
            let probe = rc.borrow_mut().create_text("probe", &a11y);
            rc.borrow_mut().apply_style(&probe, &style_with(None));
            let probe_label = probe.widget.downcast_ref::<gtk4::Label>().unwrap().clone();
            let one_line = crate::text::measure(&probe_label, unknown, narrow).height;

            rc.borrow_mut().apply_style(&node, &style_with(None));
            let unlimited = crate::text::measure(&label, unknown, narrow).height;
            assert!(
                unlimited > one_line * 2.5,
                "precondition: the long text wraps to 3+ lines at 120px \
                 (got {unlimited} vs one line {one_line})",
            );

            rc.borrow_mut().apply_style(&node, &style_with(Some(1)));
            assert!(!label.wraps(), "max_lines 1 must not wrap");
            assert_eq!(label.ellipsize(), gtk4::pango::EllipsizeMode::End);
            let capped1 = crate::text::measure(&label, unknown, narrow);
            assert_eq!(
                capped1.height, one_line,
                "max_lines 1 must measure ONE line tall at a narrow width",
            );
            assert!(capped1.width <= 120.0, "and take no more than the room offered");

            rc.borrow_mut().apply_style(&node, &style_with(Some(2)));
            assert!(label.wraps(), "max_lines 2 wraps (GtkLabel:lines needs wrap)");
            assert_eq!(label.lines(), 2);
            let capped2 = crate::text::measure(&label, unknown, narrow).height;
            assert!(
                capped2 > one_line && capped2 < unlimited && capped2 <= one_line * 2.0 + 1.0,
                "max_lines 2 must measure two lines (one line {one_line}, got \
                 {capped2}, unlimited {unlimited})",
            );

            // Dropping the limit must restore today's defaults exactly.
            rc.borrow_mut().apply_style(&node, &style_with(None));
            assert!(label.wraps(), "dropping max_lines must re-enable wrapping");
            assert_eq!(label.lines(), -1);
            assert_eq!(label.ellipsize(), gtk4::pango::EllipsizeMode::None);
            assert_eq!(
                crate::text::measure(&label, unknown, narrow).height,
                unlimited,
                "dropping max_lines must give the full wrapped height back",
            );
        }

        // --- 14. The app canvas must follow the app's THEME.
        //
        // `AppEnvOps::set_app_background` was never implemented here, so the
        // call `idea-theme` makes on every theme install and swap hit the
        // trait's no-op default and the canvas stayed pinned to the hardcoded
        // white `CANVAS_DEFAULT`. Invisible under a light theme; under a dark
        // one every region the author does not paint — the whole page
        // background and both gutters — showed white behind light-on-dark text.
        {
            use runtime_vocabulary::caps::AppEnvOps;
            let window = gtk4::Window::new();
            let mut backend = LinuxBackend::new(window.clone().upcast());
            backend.canvas_provider = Some(install_canvas_background(&window));
            assert!(
                window.has_css_class("idealyst-canvas"),
                "canvas class not applied to the window"
            );
            // GTK re-serializes the stylesheet, so match its normalized form.
            assert!(
                backend.canvas_provider.as_ref().unwrap().to_str().contains("rgb(255,255,255)"),
                "the canvas should start white, before any theme speaks"
            );
            backend.set_app_background(&Tokenized::Literal(Color("#0f1625".into())));
            let css = backend.canvas_provider.as_ref().unwrap().to_str().to_string();
            assert!(
                css.contains("rgb(15,22,37)"),
                "set_app_background did not reach the canvas provider; css = {css:?}"
            );
        }

        // --- 21. A text input's BOX must be painted at its Taffy frame, not on
        // the GTK widget — or a bordered input draws a SECOND ring inside its
        // shell's.
        //
        // GTK draws widget CSS on the widget, and a text input's widget is
        // smaller than its Taffy frame: its padding becomes GTK margins and the
        // entry then sizes to content (measured 438x30 inside a 480x48 frame).
        // A border emitted through the widget's CSS therefore lands ~9px
        // inside the shell's border, and the two read as two concentric rings
        // (visible only on inputs that carry their own border). Web draws the
        // input's box at the input's own border box, so there the two
        // coincide.
        {
            let mut backend = LinuxBackend::new(gtk4::Window::new());
            let mut shell = backend.create_view(&a11y);
            let input = backend.create_text_input(
                "",
                None,
                std::rc::Rc::new(|_: String| {}),
                None,
                None,
                false,
                &a11y,
            );
            backend.insert(&mut shell, input.clone());
            let bordered = std::rc::Rc::new(StyleRules {
                border_top_width: Some(Tokenized::Literal(1.0)),
                border_right_width: Some(Tokenized::Literal(1.0)),
                border_bottom_width: Some(Tokenized::Literal(1.0)),
                border_left_width: Some(Tokenized::Literal(1.0)),
                border_top_color: Some(Tokenized::Literal(Color("#6366f1".into()))),
                border_right_color: Some(Tokenized::Literal(Color("#6366f1".into()))),
                border_bottom_color: Some(Tokenized::Literal(Color("#6366f1".into()))),
                border_left_color: Some(Tokenized::Literal(Color("#6366f1".into()))),
                background: Some(Tokenized::Literal(Color("#ffffff".into()))),
                padding_left: Some(Tokenized::Literal(Length::Px(12.0))),
                padding_right: Some(Tokenized::Literal(Length::Px(12.0))),
                ..Default::default()
            });
            backend.apply_style(&input, &bordered);

            // The PARENT must carry the box, so it paints at the child's frame.
            let parent = input
                .widget
                .parent()
                .and_then(|p| p.downcast::<IdealystView>().ok())
                .expect("input must be parented by an IdealystView");
            let model = parent
                .child_model(&input.widget)
                .expect("parent must know this child");
            assert!(
                model.border.as_ref().is_some_and(|b| b.widths[0] > 0.0),
                "a bordered text input's border must reach the PARENT's paint, \
                 which draws it at the node's Taffy frame"
            );
            assert!(
                model.background.is_some(),
                "the input's background must travel with its border"
            );

            // …and the widget's own CSS must NOT draw one, or both appear.
            let css = backend
                .native_css
                .get(&input.id)
                .map(|p| p.to_str().to_string())
                .expect("entry must have a CSS provider");
            // GTK normalizes to per-side longhands, so match its own spelling.
            assert!(
                css.contains("border-top-width: 0"),
                "the widget's CSS still draws a border; GTK paints widget CSS on \
                 the WIDGET, which is smaller than the node's Taffy frame, so it \
                 lands inside the shell's border and renders as a second ring:\n{css}"
            );
            assert!(
                css.contains("background-color: rgba(0,0,0,0)"),
                "the widget's CSS still fills a background; it would paint the \
                 smaller widget box and misalign with the border:\n{css}"
            );
        }

        // --- 20. The text-input HANDLE must be real.
        //
        // `make_text_input_handle` was never implemented, so it fell to
        // `NoopTextInputOps`: an author's `handle.focus()` / `blur()` /
        // `select_all()` / `insert_text()` all did nothing on this backend, and
        // the robot's focus/blur verbs silently no-opped with it. That last
        // part makes focus behaviour UNTESTABLE here — it is how a measurement
        // of "does the focus ring apply" came back meaningless and produced a
        // wrong conclusion.
        {
            let mut backend = LinuxBackend::new(gtk4::Window::new());
            let node = backend.create_text_input(
                "hello world",
                None,
                std::rc::Rc::new(|_: String| {}),
                None,
                None,
                false,
                &a11y,
            );
            let handle = crate::handles::make_text_input_handle(&backend, &node);
            let entry = node.widget.downcast_ref::<gtk4::Entry>().expect("entry");

            handle.select_all();
            assert_eq!(
                entry.selection_bounds(),
                Some((0, 11)),
                "select_all must select the whole value"
            );

            // Replaces the selection and leaves the caret after the insert.
            handle.insert_text("bye");
            assert_eq!(entry.text(), "bye", "insert_text must replace the selection");
            assert_eq!(entry.position(), 3, "caret must land after the inserted text");

            // With no selection it inserts at the caret.
            entry.set_position(0);
            handle.insert_text("oh ");
            assert_eq!(entry.text(), "oh bye");
        }

        // --- 19. Widget callbacks must not fire during TEARDOWN.
        //
        // GTK moves focus out of a subtree it is destroying, firing
        // `EventControllerFocus::leave` on the way down. Delivered to the
        // author, that calls into a component whose reactive scope is already
        // dropped — `stale-signal-handle`, and because the callback runs in a
        // non-unwinding GTK trampoline the process ABORTS rather than unwinds.
        // Repro: mount a page with a text input, then navigate away.
        //
        // `is_live_interaction` is the discriminator: a widget with no root is
        // not in a window, so it has no focus to lose and no user could have
        // typed in it. Pinned here because the guard is invisible at the call
        // site and trivially "cleaned up" by someone who has not seen the abort.
        {
            let window = gtk4::Window::new();
            let entry = gtk4::Entry::new();
            window.set_child(Some(&entry));
            assert!(
                is_live_interaction(&entry),
                "a widget inside a window is a live interaction target"
            );
            // What teardown looks like: the widget leaves the tree.
            window.set_child(None::<&gtk4::Widget>);
            assert!(
                !is_live_interaction(&entry),
                "an unrooted widget must be treated as teardown — delivering its \
                 focus-leave to the author aborts the process on a freed signal"
            );
        }

        // --- 18. An anchored portal's TRIGGER RECT must be resolved OUTSIDE
        // the layout pass's mutable borrow.
        //
        // `spec.target.rect()` goes back out through the author's handle,
        // whose ops re-enter this backend's `RefCell`. The layout pass runs
        // under `try_borrow_mut`, so resolving the rect in there always failed
        // — and the handle's contract is to return the ZERO rect when it
        // cannot read, not an error. `resolve_anchored_placement` then treated
        // it as a real 0x0 target at the window origin and parked every
        // popover in the top-left corner. The existing placement test above
        // could not catch it: its `FixedAnchor` answers without touching the
        // backend.
        {
            let backend = std::rc::Rc::new(std::cell::RefCell::new(LinuxBackend::new(
                gtk4::Window::new(),
            )));
            backend.borrow_mut().set_self_ref(std::rc::Rc::downgrade(&backend));

            let trigger_node = backend.borrow_mut().create_pressable(std::rc::Rc::new(|| {}), &a11y);
            // Give it a frame, the way a layout pass would.
            if let Some(st) = backend.borrow_mut().nodes.get_mut(&trigger_node.id) {
                st.frame = (100.0, 200.0, 80.0, 20.0);
            }
            let handle = {
                let b = backend.borrow();
                crate::handles::make_pressable_handle(&b, &trigger_node)
            };

            use runtime_shared::primitives::portal::AnchorableHandle;
            // Outside any mutable borrow the handle reports the real rect.
            let free = handle.rect();
            assert_eq!(
                (free.x, free.y, free.width, free.height),
                (100.0, 200.0, 80.0, 20.0),
                "a pressable handle must report its real rect — a zero rect here is \
                 what pins popovers to the window origin"
            );

            // Under a mutable borrow — i.e. from inside the layout pass — it
            // CANNOT read, and degrades to the zero rect. This is the hazard,
            // pinned so the resolution order is not "simplified" back later.
            let guard = backend.borrow_mut();
            let blocked = handle.rect();
            assert_eq!(
                (blocked.x, blocked.y, blocked.width, blocked.height),
                (0.0, 0.0, 0.0, 0.0),
                "expected the re-entrant read to fail closed; if this now returns a \
                 real rect the borrow hazard is gone and `anchor_trigger_rect` can be \
                 folded back into `anchor_override`"
            );
            drop(guard);
        }

        // --- 17. TEXT INPUTS must be visible and wired.
        //
        // `create_text_input` built a bare `GtkEntry`, set its text, and
        // dropped the rest: no measure fn, so Taffy had no height source and
        // every field laid out at `426x0` — present in the tree, findable by
        // the robot, invisible on screen; no placeholder; and nothing connected
        // to `changed`, so typing never reached the app. `update_text_input_*`
        // and `set_text_input_focus_handler` were not implemented at all, and
        // their trait defaults are silent no-ops, so a `value`-bound input
        // never followed its signal.
        {
            let mut backend = LinuxBackend::new(gtk4::Window::new());
            let seen: std::rc::Rc<std::cell::RefCell<Vec<String>>> =
                std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let sink = seen.clone();
            let node = backend.create_text_input(
                "hello",
                Some("you@example.com"),
                std::rc::Rc::new(move |v: String| sink.borrow_mut().push(v)),
                None,
                None,
                false,
                &a11y,
            );
            let entry = node
                .widget
                .downcast_ref::<gtk4::Entry>()
                .expect("text input must be a GtkEntry");
            assert_eq!(entry.text(), "hello");
            assert_eq!(
                entry.placeholder_text().map(|s| s.to_string()).as_deref(),
                Some("you@example.com"),
                "the placeholder was dropped"
            );

            // It must have an intrinsic height, or it renders as a 0px sliver.
            // Asserted through the real layout path: put it in a parent and
            // run the pass, exactly as a page does.
            let mut parent = backend.create_view(&a11y);
            backend.insert(&mut parent, node.clone());
            let parent_layout = backend.nodes.get(&parent.id).unwrap().layout;
            backend.layout.compute(parent_layout, 400.0, 300.0);
            let input_layout = backend.nodes.get(&node.id).unwrap().layout;
            let frame = backend.layout.frame_of(input_layout);
            assert!(
                frame.height > 1.0,
                "a text input laid out {}x{} — with no measure fn Taffy has no \
                 height source and the field is invisible on screen",
                frame.width,
                frame.height
            );

            // Typing reaches the author.
            entry.set_text("typed");
            assert_eq!(
                seen.borrow().last().map(String::as_str),
                Some("typed"),
                "on_change never fired — the input is inert"
            );

            // A programmatic (controlled) write must NOT echo back to the
            // author, or the signal and the widget fight every keystroke.
            let before = seen.borrow().len();
            backend.update_text_input_value(&node, "from signal");
            assert_eq!(entry.text(), "from signal", "controlled value did not apply");
            assert_eq!(
                seen.borrow().len(),
                before,
                "a backend-driven write echoed back through on_change"
            );

            backend.update_text_input_placeholder(&node, Some("changed"));
            assert_eq!(
                entry.placeholder_text().map(|s| s.to_string()).as_deref(),
                Some("changed")
            );
        }

        // --- 16. COLOUR INHERITANCE. A text node or icon that declares no
        // colour of its own must follow the nearest ancestor that does.
        //
        // Web gets this from CSS: an unstyled `<span>` inherits `color`, and an
        // icon's `currentColor` resolves the same way — which is why
        // `idea-ui`'s Icon documents "with neither set, the icon inherits the
        // ambient text color". Native backends have no cascade, so an unset
        // colour fell back to opaque black: correct-looking under a light theme
        // and invisible under a dark one. 173 text nodes across the docs
        // catalogue plus every untinted icon.
        {
            let mut backend = LinuxBackend::new(gtk4::Window::new());
            let mut root = backend.create_view(&a11y);
            let light = std::rc::Rc::new(StyleRules {
                color: Some(Tokenized::Literal(Color("#e6edf6".into()))),
                ..Default::default()
            });
            backend.apply_style(&root, &light);

            // A text child that says nothing about colour inherits it.
            let quiet = backend.create_text("inherits", &a11y);
            backend.insert(&mut root, quiet.clone());
            backend.apply_style(&quiet, &std::rc::Rc::new(StyleRules::default()));
            let got = backend.nodes.get(&quiet.id).unwrap().text.color;
            assert!(
                (got[0] - 0.902).abs() < 1e-2 && (got[2] - 0.965).abs() < 1e-2,
                "text with no colour of its own must inherit the ancestor's, \
                 got {got:?} (opaque black here means it is invisible on a dark theme)"
            );

            // A child that DECLARES a colour keeps it.
            let loud = backend.create_text("declares", &a11y);
            backend.insert(&mut root, loud.clone());
            backend.apply_style(
                &loud,
                &std::rc::Rc::new(StyleRules {
                    color: Some(Tokenized::Literal(Color("#ff0000".into()))),
                    ..Default::default()
                }),
            );
            let got = backend.nodes.get(&loud.id).unwrap().text.color;
            assert!(got[0] > 0.9 && got[1] < 0.1, "declared colour was overridden: {got:?}");

            // --- 16b. A theme swap on the ANCESTOR must reach descendants that
            // inherit — they resolved against the old value already.
            let dark = std::rc::Rc::new(StyleRules {
                color: Some(Tokenized::Literal(Color("#101820".into()))),
                ..Default::default()
            });
            backend.apply_style(&root, &dark);
            let got = backend.nodes.get(&quiet.id).unwrap().text.color;
            assert!(
                got[0] < 0.2 && got[2] < 0.2,
                "an inheriting descendant did not follow the ancestor's new \
                 colour, got {got:?} — this is the theme-swap case"
            );
            // …and the one that declared its own is untouched.
            let got = backend.nodes.get(&loud.id).unwrap().text.color;
            assert!(got[0] > 0.9, "a declared colour must survive an ancestor swap: {got:?}");
        }

        // --- 15. A `text` primitive's BOX — background / border / radius —
        // must paint, INCLUDING when the style lands before the node is
        // inserted (which is the normal order: `apply_style` then `insert`).
        //
        // `apply_style`'s `NodeKind::Text` arm resolved typography and colour
        // only, so box styling on a text node was dropped here while web
        // handed the same `StyleRules` to a `<span>` and CSS painted all of it.
        // A pill drawn as one styled `text` is exactly that shape — white text
        // on a coloured fill — so on GTK it rendered white text on the page background:
        // nothing visible at all in the light theme. 80 text nodes across the
        // docs catalogue were losing box styling this way.
        //
        // The parent paints it: `GtkLabel` is final in GTK4, so a text leaf
        // cannot subclass its way to a box and has no `IdealystView` of its own.
        {
            let mut backend = LinuxBackend::new(gtk4::Window::new());
            let mut row = backend.create_view(&a11y);
            let badge = backend.create_text("Danger", &a11y);
            backend.insert(&mut row, badge.clone());
            let style = std::rc::Rc::new(StyleRules {
                background: Some(Tokenized::Literal(Color("#dc2626".into()))),
                border_top_left_radius: Some(Tokenized::Literal(Length::Full)),
                border_top_right_radius: Some(Tokenized::Literal(Length::Full)),
                border_bottom_left_radius: Some(Tokenized::Literal(Length::Full)),
                border_bottom_right_radius: Some(Tokenized::Literal(Length::Full)),
                color: Some(Tokenized::Literal(Color("#ffffff".into()))),
                ..Default::default()
            });
            backend.apply_style(&badge, &style);

            let parent = badge
                .widget
                .parent()
                .and_then(|p| p.downcast::<IdealystView>().ok())
                .expect("text node must be parented by an IdealystView");
            let model = parent
                .child_model(&badge.widget)
                .expect("parent must know this child");
            let bg = model.background.expect(
                "a text node's background was dropped — a text pill renders white text on nothing",
            );
            assert!(
                (bg[0] - 0.8627).abs() < 1e-2 && bg[1] < 0.2 && bg[2] < 0.2,
                "background is not the authored red: {bg:?}"
            );
            assert!(
                model.radius.iter().all(|r| r.is_infinite()),
                "a `Length::Full` radius must reach the paint unbounded so the \
                 paint-time clamp can make it a pill at any size: {:?}",
                model.radius
            );
            let st = backend.nodes.get(&badge.id).expect("node");
            assert_eq!(st.text.color, [1.0, 1.0, 1.0, 1.0], "white text colour lost");

            // A restyle that removes the background must stop painting it.
            backend.apply_style(&badge, &std::rc::Rc::new(StyleRules::default()));
            assert!(
                !parent.child_model(&badge.widget).unwrap().paints(),
                "a restyle that removes the background must stop painting it"
            );

            // And unstyled text — the common case — must paint no box at all.
            let plain = backend.create_text("plain", &a11y);
            backend.insert(&mut row, plain.clone());
            backend.apply_style(&plain, &std::rc::Rc::new(StyleRules::default()));
            assert!(
                !parent.child_model(&plain.widget).unwrap().paints(),
                "an unstyled text node must not paint a box"
            );

            // --- 15b. STYLE BEFORE INSERT — the order the framework actually
            // uses. The first cut of this fix only pushed the box at
            // `apply_style`, when a freshly created node has no parent yet, so
            // every real badge still painted nothing: 67 nodes in the docs
            // catalogue logged "parent is not an IdealystView" and stayed
            // invisible while the unit test (which inserted first) passed.
            let mut row2 = backend.create_view(&a11y);
            let late = backend.create_text("Danger", &a11y);
            backend.apply_style(&late, &style);
            backend.insert(&mut row2, late.clone());
            let parent2 = late
                .widget
                .parent()
                .and_then(|p| p.downcast::<IdealystView>().ok())
                .expect("inserted text node must have an IdealystView parent");
            assert!(
                parent2
                    .child_model(&late.widget)
                    .expect("parent must know this child")
                    .background
                    .is_some(),
                "a box styled BEFORE insertion never reached a painter — this is \
                 the order the framework uses, so the box never drew at all"
            );
        }

        // --- 20. DASHED / DOTTED borders reach GSK as a real pattern:
        // rasterized offscreen, the gaps between dashes and dots are clear
        // and the marks inked, while a solid border still inks the gap
        // pixel. Lives here because it needs this thread's GTK.
        crate::view::patterned_border_render_tests::check_gsk_patterned_borders();

        // --- 21. An input-transparent container (an anchored portal's
        // full-viewport container) lets clicks in its empty area through to
        // the dismiss-catcher beneath, while its children stay pickable.
        // Lives here for the same one-GTK-thread reason as 20.
        crate::view::input_transparency_tests::an_input_transparent_container_passes_clicks_through_but_keeps_its_children();

        // --- 22. A `pointer_events: None` view passes clicks in its empty
        // area AND in descendants that declare nothing, while an `Auto`
        // descendant keeps its own — the click-through overlay shape.
        crate::view::input_transparency_tests::regression_click_through_none_root_keeps_auto_children_pickable();

        // --- 23. A pressable carries its author a11y name on its GTK
        // accessible. Regression: `create_pressable` dropped its
        // `AccessibilityProps`, so a glyph-only `Button(label = "⌫",
        // accessibility_label = "Backspace")` (or a labelled IconButton) had
        // no name for Orca, unlike web/UIKit/AppKit/Android.
        regression_pressable_carries_accessible_name();
    }

    /// `gtk_test_accessible_check_property` returns NULL when the property
    /// holds `expected`, else a message. (Variadic C — no safe binding.)
    fn check_string_property(
        widget: &gtk4::Widget,
        property: gtk4::AccessibleProperty,
        expected: &str,
    ) -> Result<(), String> {
        use gtk4::glib::translate::{IntoGlib, ToGlibPtr};
        let want = std::ffi::CString::new(expected).unwrap();
        let acc: &gtk4::Accessible = widget.upcast_ref();
        let msg = unsafe {
            gtk4::ffi::gtk_test_accessible_check_property(acc.to_glib_none().0, property.into_glib(), want.as_ptr())
        };
        if msg.is_null() {
            Ok(())
        } else {
            let text = unsafe { std::ffi::CStr::from_ptr(msg) }.to_string_lossy().into_owned();
            unsafe { gtk4::glib::ffi::g_free(msg.cast()) };
            Err(text)
        }
    }

    fn regression_pressable_carries_accessible_name() {
        use gtk4::AccessibleProperty;
        use runtime_shared::accessibility::AccessibilityProps;
        let mut backend = LinuxBackend::new(gtk4::Window::new());
        let a11y = AccessibilityProps {
            label: Some("Backspace".into()),
            hint: Some("Deletes one digit".into()),
            ..Default::default()
        };
        let named = backend.create_pressable(std::rc::Rc::new(|| {}), &a11y);
        check_string_property(&named.widget, AccessibleProperty::Label, "Backspace")
            .expect("the pressable's accessible label is the author's name");
        check_string_property(&named.widget, AccessibleProperty::Description, "Deletes one digit")
            .expect("the hint is the accessible description");

        let plain = backend.create_pressable(std::rc::Rc::new(|| {}), &AccessibilityProps::default());
        assert!(
            !gtk4::test_accessible_has_property(&plain.widget, AccessibleProperty::Label),
            "no author name → no label set, so GTK's computed name still applies"
        );
    }
}

#[cfg(test)]
mod canvas_background_tests {
    use super::*;

    /// The app canvas must follow the theme, not stay pinned to white.
    ///
    /// Regression: `AppEnvOps::set_app_background` was never implemented on
    /// this backend, so the call `idea-theme` makes on every theme install and
    /// swap hit the trait's no-op default and the canvas kept the hardcoded
    /// white [`CANVAS_DEFAULT`]. Invisible in a light theme; in a dark theme
    /// every region the author does not paint — the entire page background and
    /// both gutters, measured as fully transparent in a GSK capture — showed
    /// white behind light-on-dark text.
    ///
    /// Asserts on the emitted stylesheet rather than a rendered pixel so it
    /// runs without a display; `regression_canvas_css_reaches_the_window`
    /// covers the provider actually being installed.
    #[test]
    fn regression_app_background_retargets_the_canvas_to_the_theme_colour() {
        use runtime_shared::{Color, Tokenized};

        let dark = Tokenized::Literal(Color("#0f1625".into()));
        let rgba = color::to_srgb(&dark.resolve());
        let css = canvas_css(rgba);

        assert!(
            css.contains("rgba(15, 22, 37"),
            "canvas stylesheet did not carry the theme colour: {css}"
        );
        assert!(
            !css.contains("255, 255, 255"),
            "canvas stayed white after the theme asked for a dark surface: {css}"
        );
        // And the default really is white, so the bug's "looks fine in light
        // mode" property is pinned rather than assumed.
        assert!(
            canvas_css(CANVAS_DEFAULT).contains("rgba(255, 255, 255"),
            "the pre-theme canvas default is no longer white"
        );
    }
}
