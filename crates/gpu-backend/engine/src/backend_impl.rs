//! `WgpuBackend` — the backend mechanism behind the caps traits
//! (`crate::newcore` adapts these inherent `*_impl` methods onto
//! `runtime_scene::Host` + `runtime_vocabulary::caps`).
//!
//! Builds and mutates the node tree + Taffy layout tree. Text state
//! (text buffers + the shared `FontSystem`) lives in two shared
//! `Rc<RefCell<>>`s so this module can mutate them inline from
//! backend methods while the renderer and Taffy measure closures
//! reach the same data through their own clones.
//!
//! The renderer ([`crate::Renderer`]) walks the tree on each frame
//! and submits draws — the backend itself never talks to wgpu.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
// Framework clock (wasm32-safe) — see `crate::time` for the rationale.
use crate::time::Instant;

use render_text::FontSystem;
use runtime_layout::{LayoutNode, LayoutTree, Size as TaffySize, WrapWidth};
use runtime_shared::accessibility::{
    default_role, AccessibilityNode, AccessibilityProps, AccessibilityRect, AccessibilityTree,
    LiveRegionPriority, PrimitiveKind, Role,
};
use runtime_shared::primitives::activity_indicator::ActivityIndicatorSize;
use runtime_shared::primitives::text_input::{ContentSensitivity, KeyboardKind, ReturnKey};
use runtime_shared::{Action, Color, ColorScheme, Easing, StateBits, StyleRules};

use crate::animation::{AnimProperty, Animator, TweenKey};
use crate::node::{
    new_node, NodeData, NodeKind, WgpuNode, ACTIVITY_INDICATOR_LARGE_SIZE,
    ACTIVITY_INDICATOR_SMALL_SIZE, ICON_DEFAULT_SIZE, SLIDER_DEFAULT_WIDTH,
    SLIDER_HEIGHT, TEXT_INPUT_DEFAULT_HEIGHT, TOGGLE_ANIM_MS,
    TOGGLE_HEIGHT, TOGGLE_WIDTH,
};
use crate::scheduler::request_redraw;
use crate::style_convert::parse_color;
use crate::text::{resolve_rich_spans, TextStore};

/// Bullet glyph rendered per character for `secure` (password) text
/// inputs. One `•` per source char so the field width still tracks the
/// typed length.
fn mask_value(value: &str) -> String {
    "\u{2022}".repeat(value.chars().count())
}

/// Resize the shell's window so its content area is `width` × `height`
/// logical px, or say why it can't (`Err`: full screen, maximized, a fixed
/// device screen).
pub type WindowResizeHook = Rc<dyn Fn(f32, f32) -> Result<(), String>>;

/// Prepare turning the shell's screen to an orientation: the turn to run once
/// the Robot has released the backend, or `None` where the app can't turn its
/// screen on this device (a multitasking iPad app).
pub type OrientationHook = Rc<
    dyn Fn(runtime_vocabulary::caps::ScreenOrientation) -> Option<runtime_vocabulary::caps::NativeInjection>,
>;

/// A text area's selection listener and the range, in UTF-16 code units,
/// it last heard.
pub(crate) struct SelectionListener {
    node: Weak<RefCell<crate::node::NodeData>>,
    listener: Rc<dyn Fn(usize, usize)>,
    last: (usize, usize),
}

/// A text area's selection as `(start, end)` UTF-16 offsets into its value.
fn text_area_selection_utf16(node: &WgpuNode) -> Option<(usize, usize)> {
    let data = node.borrow();
    let NodeKind::TextArea { value, edit, .. } = &data.kind else { return None };
    let sel = edit.selection();
    Some((crate::text_edit::utf16_offset(value, sel.start), crate::text_edit::utf16_offset(value, sel.end)))
}

/// Tell each text area's `on_selection_change` listener about a selection
/// that moved since it last heard: typing, an arrow key, a press or drag,
/// an input method, a paste, a handle's `set_selection` / `select_all` /
/// `insert_text`, or a value the app wrote.
///
/// The engine's selection lives in many edit paths, so instead of a call
/// in each, this compares every listened area's selection with the range
/// it last reported. It runs with the backend released, because the
/// vocabulary's listener reads the value back through the area's handle
/// (to turn UTF-16 into bytes) and the author's handler is app code:
/// after each `Host` input entry point (`Host::selection_report`), after
/// the handle calls, on the microtask after a value write-back, and in
/// `Host::tick`. A listener is never told its own range twice in a row.
pub(crate) fn report_selection_changes(backend: &RefCell<WgpuBackend>) {
    let due: Vec<(Rc<dyn Fn(usize, usize)>, (usize, usize))> = {
        let Ok(mut b) = backend.try_borrow_mut() else { return };
        if b.selection_listeners.is_empty() {
            return;
        }
        b.selection_listeners.retain(|l| l.node.strong_count() > 0);
        b.selection_listeners
            .iter_mut()
            .filter_map(|l| {
                let range = text_area_selection_utf16(&l.node.upgrade()?)?;
                (range != l.last).then(|| {
                    l.last = range;
                    (l.listener.clone(), range)
                })
            })
            .collect()
    };
    for (listener, (start, end)) in due {
        listener(start, end);
    }
}

pub struct WgpuBackend {
    pub(crate) layout: LayoutTree,
    /// Root node of the rendered tree. The mount path calls
    /// `finish(root)` once realize has emitted every
    /// create/insert/apply_style for the tree; we remember the root
    /// there so the renderer can find it.
    pub(crate) roots: Vec<WgpuNode>,
    /// Shared text-buffer store. Cloned into Taffy measure closures
    /// and read by the renderer's frame walk.
    pub(crate) text: Rc<RefCell<TextStore>>,
    /// Shared font system. Same shape and reason as `text`.
    pub(crate) font_system: Rc<RefCell<FontSystem>>,
    /// Tween engine driving native-widget animations (toggle
    /// slide, future slider snap, button press scale, …). Owned
    /// here so any backend method can start a tween; sampled by
    /// the renderer in `walk()`; ticked by the host before each
    /// frame.
    pub(crate) animator: Animator,
    /// Color scheme reported to the app on init. Variants override
    /// via the constructor.
    pub(crate) color_scheme: ColorScheme,
    /// Count of live `ActivityIndicator` nodes in the tree.
    /// Incremented in `create_activity_indicator_impl`,
    /// decremented in [`drop_subtree`]. The host's `tick` returns
    /// `true` while this is non-zero so spinners keep spinning.
    pub(crate) active_spinner_count: u32,
    /// Keyframe loops (`ViewOps::install_keyframe_animation`), stepped by
    /// the host's `tick` at the rate each needs.
    pub(crate) keyframes: crate::keyframes::Keyframes,
    /// Active skin — held here so `apply_style` can merge
    /// platform defaults (button visuals, etc.) under the
    /// author's stylesheet without a round-trip through the
    /// host. The renderer holds its own clone; both stay in
    /// sync because changing the skin requires a full
    /// re-render.
    pub(crate) skin: Rc<dyn crate::painter::Painter>,
    /// Weak reference to *this* backend's outer `Rc<RefCell<Self>>`.
    /// Set once by `Host::new` immediately after the backend Rc
    /// is constructed. Nothing in this crate reads it; code that
    /// must reach the backend from outside a borrow uses
    /// [`global_self`] instead.
    pub(crate) self_weak: std::cell::OnceCell<std::rc::Weak<RefCell<WgpuBackend>>>,
    /// One-shot live-region announcements queued by
    /// `announce_for_accessibility_impl`. The host shell drains the
    /// queue via
    /// [`WgpuBackend::drain_pending_announcements`] on its next
    /// layout-commit pass and posts each entry to the platform's
    /// announcement API (NSAccessibility, UIAccessibility,
    /// `aria-live`).
    ///
    /// Not embedded in [`AccessibilityTree`] because that struct
    /// is the persistent semantics tree (queryable any time for
    /// AX-walker focus resolution); announcements are transient
    /// fire-and-forget messages. The two have different drain
    /// lifetimes, so they live on separate getters.
    ///
    /// **Host shell consumer**: `host-wgpu-accesskit`. See
    /// `docs/accessibility-design.md` §5 for the projection
    /// contract.
    pub(crate) pending_announcements: Vec<(String, LiveRegionPriority)>,
    /// Active per-node presence tweens. Keyed by node pointer
    /// (stable for the node's lifetime). Each tween interpolates
    /// the four animatable presence properties (opacity,
    /// translate_x, translate_y, scale) from a captured "from"
    /// state to a target "to" state over `duration` with `easing`.
    /// [`tick_presence_tweens`] (called from `host::tick`)
    /// advances each tween, writes intermediate values to the
    /// node's `AnimatedOverrides`, and drops finished entries.
    pub(crate) presence_tweens: std::collections::HashMap<usize, PresenceTween>,
    /// `Position::Sticky` bookkeeping. Keyed by sticky-node
    /// pointer (`Rc::as_ptr(node) as usize`). Each entry carries
    /// the pin threshold, the enclosing scroll view's Taffy id
    /// (or `None` if there's no scrolling ancestor), and the
    /// cached natural-y in the scroll view's content space.
    ///
    /// Populated by `apply_style_impl` when a node's
    /// `position` becomes `Sticky`; drained by [`drop_subtree`]
    /// when the node is removed; refreshed (natural-y values
    /// only) by [`crate::sticky::refresh_layout_positions`] after
    /// every Taffy compute. The render walker consults this
    /// registry per-node to decide whether to apply a pin
    /// translate. See `crate::sticky` for the full design.
    pub(crate) sticky_registry: crate::sticky::StickyRegistry,
    /// Layout ids of every live `ScrollView` node, so a sticky child
    /// finds its scroll ancestor by a Taffy-parent walk (see
    /// [`crate::sticky::ScrollViewLayouts`]). Added in
    /// `create_scroll_view_impl`, removed in `drop_subtree`.
    pub(crate) scroll_view_layouts: crate::sticky::ScrollViewLayouts,
    /// Layout ids of `Graphics` nodes freed since the last frame. The
    /// renderer drops their offscreen targets at the start of its next
    /// frame (`Renderer::render`); `drop_subtree` adds them.
    pub(crate) released_graphics: Vec<runtime_layout::LayoutNode>,
    /// Every live virtualizer's content node, for the renderer's
    /// per-frame window passes (`crate::virtualizer`).
    pub(crate) virtualizers: Vec<std::rc::Weak<RefCell<crate::node::NodeData>>>,
    /// Every live `virtual_grid`'s content node, for the same passes
    /// (`crate::virtual_grid`).
    pub(crate) virtual_grids: Vec<std::rc::Weak<RefCell<crate::node::NodeData>>>,
    /// Text inputs that may make the screen sensitive to a screen share
    /// (`note_sensitive_candidate`): `Host::shows_sensitive_text` walks the
    /// shown tree only while one of them is alive. Dead entries are pruned
    /// there.
    pub(crate) sensitive_candidates: Vec<Weak<RefCell<NodeData>>>,
    /// Scrollers watched for the reader arriving at their end
    /// (`observe_scroll_end`), sampled after each frame's layout.
    pub(crate) scroll_end_watchers: Vec<crate::scroll_end::EndWatcher>,
    /// Image-asset bytes (`embed_asset!` / `BundledEmbedded`) keyed by
    /// `AssetId`. Populated by `register_asset` for `AssetTag::Image`;
    /// an `image()` whose src is `asset://{id}` decodes them
    /// (`crate::image_load`).
    pub(crate) image_asset_bytes: std::collections::HashMap<runtime_shared::AssetId, Vec<u8>>,
    /// Font assets and declared typefaces in the shaper's font database
    /// (`crate::typefaces`): a typeface's name finds its faces whatever
    /// the files call themselves, and both can be released.
    pub(crate) typefaces: crate::typefaces::Typefaces,
    /// `image()` src loading: decoded-image cache, in-flight fetches,
    /// bundled/remote image assets. See [`crate::image_load`].
    pub(crate) images: crate::image_load::ImageLoader,
    /// Served-file URLs of `Bundled` fonts the app registered but
    /// whose bytes aren't in the binary (i.e. `embed-font-bytes` is
    /// off — the web host path). `register_asset` pushes `/{path}`
    /// here; the async host (`host-web`) drains this via
    /// [`WgpuBackend::drain_pending_font_urls`] after mount, fetches
    /// each file, and feeds the bytes to the font database. Stays empty on
    /// native, where `face!` carries the bytes inline (`BundledEmbedded`)
    /// and they're loaded synchronously below.
    pub(crate) pending_font_urls: Vec<String>,
    /// App-level keyboard sink (receives every key down AND up regardless
    /// of focus, plus `focus_lost`), installed by `set_keyboard_sink` while
    /// at least one app key listener is live. Read by `Host::key` before
    /// the focused-input path and by `Host::focus_lost`. Callers clone it
    /// out and drop the backend borrow before calling it — listeners can
    /// add/remove listeners, which re-enters `set_keyboard_sink`.
    pub(crate) keyboard_sink: Option<runtime_shared::primitives::key::KeyboardSink>,
    /// Live `keyboard_avoiding_view`s, moved by the system keyboard the
    /// shell reports (`Host::set_system_keyboard_height`).
    pub(crate) keyboard_avoiders: Vec<KeyboardAvoider>,
    /// The text input holding keyboard focus. Owned here, not by the
    /// `Host`, so the field's handle (`focus` / `blur`) and the Robot's
    /// `is_focused` query reach it; the host reads and writes it through
    /// `Host::focused_input` / `Host::set_focused_input`.
    pub(crate) focused_input: Option<WgpuNode>,
    /// A handle `focus()` that reached a field not yet in the mounted
    /// tree (realize builds a subtree before inserting it; `autofocus`
    /// runs right after the field mounts). Focused when an attach makes
    /// the field reachable from `mounted_root` ([`request_focus`]).
    pub(crate) pending_focus: runtime_shared::primitives::text_input::PendingFocus<WgpuNode>,
    /// One drain of `pending_focus` is queued; later attaches in the same
    /// flush don't queue another.
    pub(crate) pending_focus_queued: bool,
    /// The root `finish` mounted: a node is attached when it is reachable
    /// from here. `None` until the first mount.
    pub(crate) mounted_root: Option<WgpuNode>,
    /// Text areas with an `on_selection_change`
    /// (`set_text_area_selection_listener`), each with the range it last
    /// reported. See [`report_selection_changes`].
    pub(crate) selection_listeners: Vec<SelectionListener>,
    /// The focus-within chain of `focused_input` when it took focus: the
    /// field and its ancestors up to its overlay layer, outermost first
    /// ([`focus_chain`]). Held weakly and kept from the moment of focus,
    /// so the containers it entered still hear the leave after the field
    /// is unmounted or moved.
    pub(crate) focus_chain: Vec<std::rc::Weak<RefCell<crate::node::NodeData>>>,
    /// The selection in a read-only text, if the reader made one
    /// (`crate::text_select`). Cleared by the next press elsewhere.
    pub(crate) text_selection: Option<crate::text_select::TextSelection>,
    /// Where the last frame drew the active selection's ends and
    /// highlight (`crate::touch_select`), for touches on its handles and
    /// the edit menu's placement.
    pub(crate) drawn_selection: std::cell::Cell<crate::touch_select::DrawnSelection>,
    /// Whether the active selection was made by touch, so it draws its
    /// handles. A mouse press or an edit from the keyboard clears it.
    pub(crate) touch_handles: std::cell::Cell<bool>,
    /// Pointer input the Robot asked for (`IntrospectionOps::native_pointer`),
    /// waiting for the host. The backend cannot reach the `Host` that owns
    /// it, so the injection queues here and requests a frame; `Host::tick`
    /// replays the queue through its own `pointer_*` entry points, the
    /// path a shell's real events take.
    pub(crate) injected_pointer: Vec<InjectedPointer>,
    /// Key presses the Robot asked for (`IntrospectionOps::native_key`),
    /// queued like `injected_pointer` and replayed through `Host::key`.
    pub(crate) injected_keys: Vec<render_api::KeyEvent>,
    /// What a text field's copy, cut and paste read and write: the
    /// shell's system clipboard (`Host::set_clipboard`), else a
    /// process-local one.
    pub(crate) clipboard: Rc<dyn render_api::Clipboard>,
    /// App-level pointer sink (mouse buttons / moves / wheel anywhere in
    /// the app, `lock_changed`, `focus_lost`), installed by
    /// `set_pointer_sink` while the pointer dispatcher wants a source.
    /// Read by `Host`'s pointer entry points; cloned out before calling,
    /// same re-entrancy rule as `keyboard_sink`.
    pub(crate) pointer_sink: Option<runtime_shared::pointer_input::PointerSink>,
    /// The platform shell's handler for lock / cursor requests
    /// (`Host::set_pointer_control_hook`). `None` = this shell cannot
    /// lock or hide the cursor; requests are dropped.
    pub(crate) pointer_control: Option<crate::app_pointer::PointerControlHook>,
    /// The platform shell's full-screen switch
    /// (`Host::set_fullscreen_hook`), handed to `set_fullscreen` through
    /// `AppEnvOps::fullscreen_setter`. `None` = this shell has no window
    /// to make full-screen; `set_fullscreen` does nothing.
    pub(crate) fullscreen: Option<Rc<dyn Fn(bool)>>,
    /// The platform shell's window resize (`Host::set_window_resize_hook`),
    /// run by the Robot's `set_viewport` (`IntrospectionOps::resize_window`).
    /// `None` = this shell has no window it can resize; the verb is then
    /// unsupported.
    pub(crate) window_resize: Option<WindowResizeHook>,
    /// The platform shell's screen turn (`Host::set_orientation_hook`), run
    /// by the Robot's `set_orientation` (`IntrospectionOps::set_orientation`).
    /// `None` = this shell can't turn its screen (a desktop window or a
    /// browser tab resizes instead; an Android app can only request an
    /// orientation); the verb is then unsupported.
    pub(crate) orientation: Option<OrientationHook>,
    /// The logical viewport the tree is laid out against: the last
    /// layout pass's, or the shell's (`Host::set_viewport`) before any.
    /// `None` until either — there is no size to lay out at yet.
    pub(crate) layout_viewport: Option<[f32; 2]>,
    /// The platform shell's URL opener (`Host::set_url_opener`), handed to
    /// `open_url` through `AppEnvOps::url_opener`. `None` = this shell
    /// cannot reach a browser; `open_url` does nothing.
    pub(crate) url_opener: Option<Rc<dyn Fn(&str)>>,
    /// The shell's opener for `open_url_in_place`
    /// (`Host::set_url_in_place_opener`): the browser host navigates its
    /// own tab. `None` = no tab to replace; `open_url_in_place` uses
    /// `url_opener`.
    pub(crate) url_in_place_opener: Option<Rc<dyn Fn(&str)>>,
    /// The platform shell's system Back switch (`Host::set_system_back_hook`),
    /// run by `AppEnvOps::set_system_back_wanted`. `None` = this shell has
    /// no system Back (desktop, iOS, the browser); `on_back` handlers are
    /// registered and never run, as on the native backends there.
    pub(crate) system_back: Option<Rc<dyn Fn(bool)>>,
    /// The theme's app background (`AppEnvOps::set_app_background`),
    /// resolved to the target's color numbers: what each frame clears to,
    /// so the letterbox, the safe-area edges and a root with no background
    /// of its own show the theme, as the native backends' window
    /// background does. `None` until a theme sets one: white.
    pub(crate) app_background: Option<[f32; 4]>,
    /// The theme's overlay scrollbar thumb (`AppEnvOps::set_scrollbar_theme`),
    /// resolved; `None` until a theme sets one
    /// (`renderer::DEFAULT_SCROLLBAR_THUMB`).
    pub(crate) scrollbar_thumb: Option<[f32; 4]>,
    /// Last lock state the app asked for (forwarded to the hook).
    pub(crate) pointer_lock_requested: bool,
    /// Platform views placed over the surface, and where this frame's
    /// walks saw them. A `RefCell` because the walks hold the backend
    /// by shared reference.
    pub(crate) native_views: RefCell<crate::native_views::NativeViews>,
    /// What this backend's native views attach under: the host's parent
    /// as it stood when the backend was made, else the one set since
    /// (`render_api::native_view::native_parent`). Several hosts share a
    /// thread on the web (one canvas per embedded app, all in the page's
    /// world), and a node one of them mounts later must attach over its
    /// own canvas, not over the canvas mounted last.
    native_parent: Option<render_api::native_view::NativeParent>,
    /// This frame's turns for the texts inside rotated views, filled by
    /// the renderer's walk (`rotate_staged`) and read when the glyphs are
    /// prepared. Cleared at the start of each frame.
    pub(crate) text_turns: RefCell<crate::text_draw::TextTurns>,
    /// Lock state the shell reported through
    /// `EventSink::pointer_lock_changed`.
    pub(crate) pointer_locked: bool,
    /// Last cursor-hidden state the app asked for.
    pub(crate) cursor_hidden: bool,
}

/// Per-node presence interpolation entry. `node` is a strong ref so
/// the tween survives even if the rest of the framework drops its
/// last handle mid-animation — the framework drives drop via
/// `clear_children`, which only fires after the exit animation's
/// scheduled task completes (see `runtime_vocabulary`'s
/// `handlers/presence.rs`). The tween's lifetime is therefore upper-bounded by the
/// duration, after which `tick_presence_tweens` removes the entry
/// and drops the strong ref.
pub(crate) struct PresenceTween {
    pub(crate) node: WgpuNode,
    pub(crate) from: PresenceSnapshot,
    pub(crate) to: PresenceSnapshot,
    pub(crate) started: Instant,
    pub(crate) duration: std::time::Duration,
    pub(crate) easing: Easing,
}

/// Concrete (non-`Option`) snapshot of the four animatable presence
/// properties. `PresenceState` uses `Option` so authors can declare
/// "only opacity changes"; the tween path resolves the `None`s to
/// each field's identity value (1.0 / 0.0 / 1.0) before recording
/// `from` / `to` so the interpolator doesn't need to special-case
/// missing fields per frame.
#[derive(Copy, Clone, Debug)]
pub(crate) struct PresenceSnapshot {
    pub(crate) opacity: f32,
    pub(crate) translate_x: f32,
    pub(crate) translate_y: f32,
    pub(crate) scale: f32,
}

impl PresenceSnapshot {
    /// "Rest" identity — the rendered values when no presence
    /// override is active.
    pub(crate) fn rest() -> Self {
        Self {
            opacity: 1.0,
            translate_x: 0.0,
            translate_y: 0.0,
            scale: 1.0,
        }
    }
}

impl WgpuBackend {
    pub fn new(
        text: Rc<RefCell<TextStore>>,
        font_system: Rc<RefCell<FontSystem>>,
        color_scheme: ColorScheme,
        skin: Rc<dyn crate::painter::Painter>,
    ) -> Self {
        Self {
            layout: LayoutTree::new(),
            roots: Vec::new(),
            text,
            font_system,
            animator: Animator::new(),
            color_scheme,
            active_spinner_count: 0,
            keyframes: crate::keyframes::Keyframes::default(),
            skin,
            self_weak: std::cell::OnceCell::new(),
            focused_input: None,
            pending_focus: Default::default(),
            pending_focus_queued: false,
            mounted_root: None,
            selection_listeners: Vec::new(),
            focus_chain: Vec::new(),
            text_selection: None,
            drawn_selection: Default::default(),
            touch_handles: std::cell::Cell::new(false),
            injected_pointer: Vec::new(),
            injected_keys: Vec::new(),
            clipboard: Rc::new(crate::text_edit::LocalClipboard::default()),
            pending_announcements: Vec::new(),
            presence_tweens: std::collections::HashMap::new(),
            sticky_registry: crate::sticky::StickyRegistry::new(),
            scroll_view_layouts: crate::sticky::ScrollViewLayouts::new(),
            released_graphics: Vec::new(),
            virtualizers: Vec::new(),
            virtual_grids: Vec::new(),
            sensitive_candidates: Vec::new(),
            scroll_end_watchers: Vec::new(),
            image_asset_bytes: std::collections::HashMap::new(),
            typefaces: Default::default(),
            images: Default::default(),
            pending_font_urls: Vec::new(),
            keyboard_sink: None,
            keyboard_avoiders: Vec::new(),
            pointer_sink: None,
            pointer_control: None,
            fullscreen: None,
            window_resize: None,
            orientation: None,
            layout_viewport: None,
            url_opener: None,
            url_in_place_opener: None,
            system_back: None,
            app_background: None,
            scrollbar_thumb: None,
            pointer_lock_requested: false,
            pointer_locked: false,
            cursor_hidden: false,
            native_views: RefCell::new(Default::default()),
            native_parent: render_api::native_view::native_parent(),
            text_turns: RefCell::new(Default::default()),
        }
    }

    /// Look up the raw bytes for a registered (embedded) image asset.
    /// `None` if no asset with that id carries bytes.
    pub fn image_asset_bytes(&self, id: runtime_shared::AssetId) -> Option<&[u8]> {
        self.image_asset_bytes.get(&id).map(|v| v.as_slice())
    }

    /// Drain the live-region announcement queue accumulated by
    /// `announce_for_accessibility_impl`. Returns the
    /// announcements in insertion order and clears the internal
    /// buffer.
    ///
    /// The host shell calls this after every layout-commit pass
    /// (same point it calls
    /// [`WgpuBackend::dump_accessibility_tree_impl`]) and routes each entry
    /// to the platform announcement API:
    ///
    /// - macOS host: `NSAccessibilityAnnouncementRequestedNotification`.
    /// - iOS host:   `UIAccessibility.post(notification: .announcement, ...)`.
    /// - Linux/AT-SPI host: `AtspiObject.Announcement` signal.
    ///
    /// Separate from
    /// [`WgpuBackend::dump_accessibility_tree_impl`] because announcements
    /// are transient one-shots (each fires once and is gone), whereas
    /// the semantics tree is a persistent snapshot the AX walker
    /// can re-query at any time.
    pub fn drain_pending_announcements(&mut self) -> Vec<(String, LiveRegionPriority)> {
        std::mem::take(&mut self.pending_announcements)
    }

    /// Take the served-file URLs of `Bundled`/`Remote` fonts the app
    /// registered without inline bytes (the web path; see
    /// [`WgpuBackend::pending_font_urls`]). The host shell fetches each
    /// and feeds the bytes back via the font system. Empty on native.
    pub fn drain_pending_font_urls(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_font_urls)
    }

    /// Snapshot of the active root, or `None` if nothing has been
    /// mounted yet. The renderer reads this on each frame.
    pub fn root(&self) -> Option<WgpuNode> {
        self.roots.last().cloned()
    }

    /// `node`'s frame from the last layout: position relative to its
    /// parent's border box, and size. For hosts and tests that check
    /// where something was laid out.
    pub fn layout_frame(&self, node: &WgpuNode) -> runtime_layout::Frame {
        self.layout.frame_of(node.borrow().layout)
    }

    /// Shape every text and button label at the content width layout
    /// gave its node (see [`TextStore::shape_to_laid_out_widths`]). Call
    /// after the frame's layout pass, before drawing.
    pub fn shape_text_to_layout(&self) {
        let layout = &self.layout;
        self.text.borrow_mut().shape_to_laid_out_widths(&mut self.font_system.borrow_mut(), |id| {
            Some(layout.content_box_of(id).width)
        });
    }

    /// Drop transient per-tree state — presence tweens, animator,
    /// sticky registry — so a subsequent mount into the same backend
    /// doesn't carry stale references into the new tree. For a host
    /// that unmounts and remounts (no in-repo host calls it today).
    /// GPU pipelines and shared device/queue resources survive.
    ///
    /// `presence_tweens` is the load-bearing one: it holds strong
    /// `WgpuNode` refs and is iterated by [`tick_presence_tweens`]
    /// every frame. Without this clear, the per-frame tick keeps
    /// advancing tweens on ghosts of the previous tree, and the
    /// renderer's walk over the new root's subtree never visits
    /// them — net effect is the renderer emits no draws for what
    /// the user expects to see.
    pub fn reset_per_tree_state(&mut self) {
        self.presence_tweens.clear();
        self.animator.clear();
        self.keyframes.clear();
        self.sticky_registry = crate::sticky::StickyRegistry::new();
        self.active_spinner_count = 0;
        // `text.buffers` is keyed by Taffy `LayoutNode` IDs. Taffy's
        // SlotMap recycles freed IDs, so without this clear the new
        // tree's text nodes may inherit stale `BufferEntry` values
        // from the old tree (the keys collide). That's the highest-
        // probability cause of "everything rendered fine on initial
        // mount, but a remount renders a blank canvas" — the walk
        // reads `text.buffers.get(&data.layout)` and either skips
        // (if the stale entry is unusable) or stages the old glyph
        // data which doesn't match the new viewport.
        self.text.borrow_mut().buffers.clear();
    }

    /// Install a Taffy measure callback that asks the text store for the
    /// wrapped extent given the constraint Taffy passes in. Captures
    /// `Weak`s to the shared text + font_system stores so the
    /// closure can outlive the backend without dangling.
    /// A text input is as tall as its line, as a browser's `<input>` is:
    /// layout adds its padding and border, so a field styled at a larger
    /// font grows instead of clipping its text. A skin that draws its own
    /// frame insets by a fixed amount and keeps its platform's minimum
    /// height. An unconstrained width is the default the native fields
    /// take (`measured_width`, a browser `<input>`'s stable box): a styled
    /// width or a column's stretch wins, and the text never sizes it.
    fn install_text_input_measure(&mut self, id: LayoutNode) {
        let text_weak: Weak<RefCell<TextStore>> = Rc::downgrade(&self.text);
        let skin_frames = self.skin.draws_widget_frames();
        self.layout.set_measure_fn(
            id,
            Rc::new(move |known, _available| {
                let line = text_weak
                    .upgrade()
                    .and_then(|text| text.borrow().buffers.get(&id).map(|e| e.buffer.metrics().line_height))
                    .unwrap_or(0.0);
                let height = if skin_frames {
                    (line + crate::widgets::TEXT_INPUT_VPAD * 2.0).max(TEXT_INPUT_DEFAULT_HEIGHT)
                } else {
                    line
                };
                runtime_layout::Size {
                    width: runtime_shared::primitives::text_input::measured_width(known.width),
                    height: known.height.unwrap_or(height),
                }
            }),
        );
    }

    /// A text area is as tall as its lines, between `min_rows` and
    /// `max_rows` lines (`resolve_text_area_height`, the rows→px rule every
    /// backend follows): layout adds its padding and border, as a browser
    /// adds them to a `<textarea>`'s rows. A skin that draws its own frame
    /// insets by a fixed amount. An unconstrained width is the one a text
    /// input takes (`measured_width`), a stable box as a browser's
    /// `<textarea cols=20>` is: a styled width or a column's stretch wins,
    /// and the text never sizes it.
    pub(crate) fn install_text_area_measure(&mut self, id: LayoutNode, min_rows: Option<u32>, max_rows: Option<u32>) {
        let text_weak: Weak<RefCell<TextStore>> = Rc::downgrade(&self.text);
        let fs_weak: Weak<RefCell<FontSystem>> = Rc::downgrade(&self.font_system);
        let skin_frames = self.skin.draws_widget_frames();
        self.layout.set_measure_fn(
            id,
            Rc::new(move |known, available| {
                // A soft-wrapping area's lines depend on its width: lay the
                // buffer out at the room the field gives its text (the
                // renderer's `text_field_room`: the content box, less the
                // skin's own padding when it draws the frame) before reading
                // them. The same width `sync_text_area_widths` sets at draw
                // time, so the measured lines are the drawn ones.
                //
                // Not `known.width`: Taffy passes that as the border box,
                // and gives `available.width` as the content box (the
                // known width less padding and border) whenever the width
                // is known. Wrapping at the border box measured the lines
                // as wider than they draw, so the area grew a few
                // characters after its text wrapped.
                //
                // With no known width the box takes the default, so the
                // lines wrap there, or at a smaller `max_width` (which
                // Taffy has already clamped `available` to).
                let unsized_width = runtime_shared::primitives::text_input::measured_width(None);
                let width = match available.width {
                    runtime_layout::AvailableSpace::Definite(w) if known.width.is_some() => Some(w),
                    runtime_layout::AvailableSpace::Definite(w) => Some(w.min(unsized_width)),
                    _ => known.width.is_none().then_some(unsized_width),
                };
                let h_pad = if skin_frames { crate::widgets::TEXT_INPUT_HPAD } else { 0.0 };
                let (line, content) = text_weak
                    .upgrade()
                    .and_then(|text| {
                        if let Some(fs) = fs_weak.upgrade() {
                            let mut fs = fs.borrow_mut();
                            let mut text = text.borrow_mut();
                            text.ensure_shaped(&mut fs, id);
                            if let (Some(w), Some(entry)) = (width, text.buffers.get_mut(&id)) {
                                let room = Some((w - h_pad * 2.0).max(0.0));
                                if entry.buffer.size().0 != room {
                                    entry.buffer.set_size(&mut fs, room, None);
                                }
                            }
                        }
                        let text = text.borrow();
                        let buffer = &text.buffers.get(&id)?.buffer;
                        let content = crate::text_field::lines_height(buffer);
                        Some((buffer.metrics().line_height, content))
                    })
                    .unwrap_or((0.0, 0.0));
                let v_pad = if skin_frames { crate::widgets::TEXT_INPUT_VPAD } else { 0.0 };
                let height = runtime_shared::primitives::text_area::resolve_text_area_height(
                    content, line, v_pad, min_rows, max_rows,
                );
                runtime_layout::Size {
                    width: runtime_shared::primitives::text_input::measured_width(known.width),
                    height: known.height.unwrap_or(height),
                }
            }),
        );
    }

    fn install_text_measure(&mut self, id: LayoutNode) {
        self.text.borrow_mut().mark_flowed(id);
        let text_weak: Weak<RefCell<TextStore>> = Rc::downgrade(&self.text);
        let fs_weak: Weak<RefCell<FontSystem>> = Rc::downgrade(&self.font_system);
        // A text measure: the tree keeps its answer per wrap width, so the
        // text is shaped once per width rather than at each of Taffy's inputs.
        self.layout.set_text_measure_fn(
            id,
            Rc::new(move |wrap| {
                let (Some(text), Some(fs)) = (text_weak.upgrade(), fs_weak.upgrade()) else {
                    return TaffySize {
                        width: 0.0,
                        height: 0.0,
                    };
                };
                let mut text = text.borrow_mut();
                let mut fs = fs.borrow_mut();
                // Three distinct widths. Collapsing MinContent into the
                // unbounded (max-content) path let `min-width:0` flex/grid
                // items shrink text to width 0 (per-glyph wrapping).
                // MaxContent is the unwrapped single-line width; MinContent
                // is the longest-word floor.
                let (w, h) = match wrap {
                    WrapWidth::Definite(v) => text.measure(&mut fs, id, Some(v)),
                    WrapWidth::MaxContent => text.measure(&mut fs, id, None),
                    WrapWidth::MinContent => text.measure_min_content(&mut fs, id),
                };
                TaffySize {
                    width: w,
                    height: h,
                }
            }),
        );
    }
}

// The backend mechanism, as inherent methods. `newcore.rs` adapts them
// onto `runtime_scene::Host` + the `runtime_vocabulary::caps::*Ops`
// capability traits, one delegation per method. `_impl` suffix keeps
// the adapter's call sites unambiguous.
impl WgpuBackend {
    pub(crate) fn platform_impl(&self) -> runtime_shared::Platform {
        // The wgpu renderer itself is platform-agnostic; the active
        // `Painter` decides what host it's pretending to be. Delegating
        // here means iOS-sim / android-sim skins each self-report
        // (typically `Custom("Sim")`) without the wgpu crate having
        // to enumerate them.
        self.skin.platform()
    }

    pub(crate) fn color_scheme_impl(&self) -> ColorScheme {
        self.color_scheme
    }

    pub(crate) fn create_view_impl(
        &mut self,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> WgpuNode {
        let layout = self.layout.new_node();
        let node = new_node(NodeKind::View, layout);
        init_node_a11y(&node, a11y, PrimitiveKind::View);
        self.roots.push(node.clone());
        node
    }

    pub(crate) fn create_text_impl(
        &mut self,
        content: &str,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> WgpuNode {
        let layout = self.layout.new_node();
        {
            let mut text = self.text.borrow_mut();
            let mut fs = self.font_system.borrow_mut();
            text.create(&mut fs, layout, content, crate::style_convert::UNSTYLED_FONT_SIZE);
        }
        self.install_text_measure(layout);
        let node = new_node(
            NodeKind::Text {
                content: content.to_string(),
            },
            layout,
        );
        init_node_a11y(&node, a11y, PrimitiveKind::Text);
        self.roots.push(node.clone());
        node
    }

    pub(crate) fn create_styled_text_impl(
        &mut self,
        runs: &[runtime_shared::TextRun],
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> WgpuNode {
        let layout = self.layout.new_node();
        let plain = runtime_shared::styled_text::plain_text_of(runs);
        {
            let mut text = self.text.borrow_mut();
            let mut fs = self.font_system.borrow_mut();
            text.create_rich(&mut fs, layout, resolve_rich_spans(runs), crate::style_convert::UNSTYLED_FONT_SIZE);
        }
        self.install_text_measure(layout);
        let node = new_node(NodeKind::Text { content: plain }, layout);
        init_node_a11y(&node, a11y, PrimitiveKind::Text);
        self.roots.push(node.clone());
        node
    }

    pub(crate) fn update_styled_text_impl(
        &mut self,
        node: &WgpuNode,
        runs: &[runtime_shared::TextRun],
    ) {
        // Theme-cohort re-realization: run token colors resolve inside
        // `resolve_rich_spans` against the NEW theme. Re-shape + mark
        // dirty (a run font delta can move metrics) + repaint.
        let layout = node.borrow().layout;
        {
            let mut data = node.borrow_mut();
            if let NodeKind::Text { content } = &mut data.kind {
                *content = runtime_shared::styled_text::plain_text_of(runs);
            }
        }
        {
            let mut text = self.text.borrow_mut();
            let mut fs = self.font_system.borrow_mut();
            text.set_rich(&mut fs, layout, resolve_rich_spans(runs));
        }
        self.layout.mark_dirty(layout);
        request_redraw();
    }

    pub(crate) fn create_button_impl(
        &mut self,
        label: &str,
        on_click: &Action,
        leading_icon: Option<&runtime_shared::primitives::icon::IconData>,
        trailing_icon: Option<&runtime_shared::primitives::icon::IconData>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> WgpuNode {
        let layout = self.layout.new_node();
        {
            let mut text = self.text.borrow_mut();
            let mut fs = self.font_system.borrow_mut();
            text.create(&mut fs, layout, label, crate::style_convert::UNSTYLED_FONT_SIZE);
        }
        self.install_text_measure(layout);
        let fire = on_click.fire.clone();
        let cb: Rc<dyn Fn()> = Rc::new(move || {
            fire();
            request_redraw();
        });
        let node = new_node(
            NodeKind::Button {
                label: label.to_string(),
                on_click: cb,
                leading_icon: None,
                trailing_icon: None,
            },
            layout,
        );
        init_node_a11y(&node, a11y, PrimitiveKind::Button);
        self.update_button_icons_impl(&node, leading_icon, trailing_icon);

        // Stamp the skin's defaults at create time: the framework calls
        // `apply_style` only for primitives the author styles, and an
        // author style later re-stamps through the same merge.
        self.apply_style_defaults(&node);

        self.roots.push(node.clone());
        node
    }

    /// Set or swap a button's icons on the mounted node; the label re-measures
    /// around them.
    pub(crate) fn update_button_icons_impl(
        &mut self,
        node: &WgpuNode,
        leading_icon: Option<&runtime_shared::primitives::icon::IconData>,
        trailing_icon: Option<&runtime_shared::primitives::icon::IconData>,
    ) {
        let layout = {
            let mut data = node.borrow_mut();
            let layout = data.layout;
            let NodeKind::Button { leading_icon: leading, trailing_icon: trailing, .. } = &mut data.kind
            else {
                return;
            };
            *leading = leading_icon.copied();
            *trailing = trailing_icon.copied();
            layout
        };
        let slots = u8::from(leading_icon.is_some()) + u8::from(trailing_icon.is_some());
        self.text.borrow_mut().set_icon_slots(layout, slots);
        self.layout.mark_dirty(layout);
        request_redraw();
    }

    pub(crate) fn create_pressable_impl(
        &mut self,
        on_click: Rc<dyn Fn()>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> WgpuNode {
        self.create_pressable_with_activation_impl(on_click, runtime_shared::PressActivation::Release, a11y)
    }

    /// One node shape for both activation modes: the mode is a field on
    /// `NodeKind::Pressable`, read only by the host's pointer dispatch
    /// (`Host::pointer_down` / `pick_action`), so styling, layout, a11y
    /// and hit-testing are shared.
    pub(crate) fn create_pressable_with_activation_impl(
        &mut self,
        on_click: Rc<dyn Fn()>,
        activation: runtime_shared::PressActivation,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> WgpuNode {
        let layout = self.layout.new_node();
        // Wrap to request a redraw — the user's closure mutates
        // app state, but the framework doesn't drive a redraw on
        // its own; we ping winit so the next frame paints the
        // updated tree.
        let cb: Rc<dyn Fn()> = Rc::new(move || {
            on_click();
            request_redraw();
        });
        let node = new_node(NodeKind::Pressable { on_click: cb, activation }, layout);
        init_node_a11y(&node, a11y, PrimitiveKind::Pressable);
        self.roots.push(node.clone());
        node
    }

    pub(crate) fn install_touch_handler_impl(
        &mut self,
        node: &WgpuNode,
        handler: runtime_shared::TouchHandler,
    ) {
        node.borrow_mut().touch_handler = Some(handler);
    }

    // `claim_touch` keeps the default no-op. The wgpu Host owns the
    // touch dispatcher end-to-end, so claim bookkeeping lives there
    // — there is no external native subsystem to inform. iOS and
    // Android backends will override this to call into UIKit /
    // Android-View claim mechanisms.

    pub(crate) fn create_text_input_impl(
        &mut self,
        initial_value: &str,
        placeholder: Option<&str>,
        on_change: Rc<dyn Fn(String)>,
        on_key_down: Option<runtime_shared::primitives::key::KeyDownHandler>,
        on_blur: Option<runtime_shared::primitives::text_input::BlurHandler>,
        secure: bool,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> WgpuNode {
        let layout = self.layout.new_node();
        // The visible glyph buffer holds whichever of value /
        // placeholder is currently being shown. Empty value =>
        // placeholder; otherwise => value (masked when `secure`). The
        // widget renderer reads `value.is_empty()` from the node to
        // know which color to use.
        let masked = if secure && !initial_value.is_empty() {
            Some(mask_value(initial_value))
        } else {
            None
        };
        let visible: &str = if initial_value.is_empty() {
            placeholder.unwrap_or("")
        } else {
            masked.as_deref().unwrap_or(initial_value)
        };
        {
            let mut text = self.text.borrow_mut();
            let mut fs = self.font_system.borrow_mut();
            text.create(&mut fs, layout, visible, crate::style_convert::UNSTYLED_FONT_SIZE);
        }
        self.install_text_input_measure(layout);
        let node = new_node(
            NodeKind::TextInput {
                value: initial_value.to_string(),
                placeholder: placeholder.map(|s| s.to_string()),
                placeholder_color: None,
                secure,
                on_change,
                on_key_down,
                on_paste: None,
                edit: crate::text_edit::EditState::at_end(initial_value),
                keyboard: Default::default(),
                return_key: Default::default(),
                content_sensitivity: Default::default(),
            },
            layout,
        );
        node.borrow_mut().blur_handler = on_blur;
        self.note_sensitive_candidate(&node);
        init_node_a11y(&node, a11y, PrimitiveKind::TextInput);
        self.apply_style_defaults(&node);
        self.roots.push(node.clone());
        node
    }

    /// The app set the field's value.
    pub(crate) fn update_text_input_value_impl(&mut self, node: &WgpuNode, value: &str) {
        self.set_text_input_value(node, value, true);
    }

    /// Store `value` in a text input. `from_app`: the app set it, so a
    /// value that differs from the field's own moves the caret to the end
    /// and drops the undo history, as setting a browser input's `value`
    /// does; a user edit (`store_text_edit`) leaves both to the edit.
    fn set_text_input_value(&mut self, node: &WgpuNode, value: &str, from_app: bool) {
        let layout = node.borrow().layout;
        let visible = {
            let mut data = node.borrow_mut();
            if let NodeKind::TextInput {
                value: stored,
                placeholder,
                secure,
                edit,
                ..
            } = &mut data.kind
            {
                if from_app && stored != value {
                    edit.value_replaced(value);
                }
                *stored = value.to_string();
                if value.is_empty() {
                    placeholder.clone().unwrap_or_default()
                } else if *secure {
                    mask_value(value)
                } else {
                    value.to_string()
                }
            } else {
                return;
            }
        };
        {
            let mut text = self.text.borrow_mut();
            let mut fs = self.font_system.borrow_mut();
            text.set_text(&mut fs, layout, &visible);
        }
        self.layout.mark_dirty(layout);
        request_redraw();
    }

    /// The app changed the field's placeholder (`None` clears it). An
    /// empty field shows the new one at once; a field with a value keeps
    /// it for when it empties.
    pub(crate) fn update_text_input_placeholder_impl(&mut self, node: &WgpuNode, new: Option<&str>) {
        let layout = node.borrow().layout;
        let visible = {
            let mut data = node.borrow_mut();
            let NodeKind::TextInput { value, placeholder, .. } = &mut data.kind else {
                return;
            };
            *placeholder = new.map(str::to_string);
            if !value.is_empty() {
                return;
            }
            new.unwrap_or_default().to_string()
        };
        {
            let mut text = self.text.borrow_mut();
            let mut fs = self.font_system.borrow_mut();
            text.set_text(&mut fs, layout, &visible);
        }
        self.layout.mark_dirty(layout);
        request_redraw();
    }

    /// The placeholder's ink for a text input or text area (`None`: the
    /// skin's own, a faded text color), as the native backends set their
    /// widget's hint color. Resolved here; the renderer hands it to the
    /// skin (`TextFieldPaint::placeholder_color`).
    pub(crate) fn update_field_placeholder_color_impl(&mut self, node: &WgpuNode, color: Option<&Color>) {
        let resolved = color.map(|c| crate::style_convert::srgb_rgba_to_linear(crate::style_convert::parse_color(c)));
        match &mut node.borrow_mut().kind {
            NodeKind::TextInput { placeholder_color, .. } | NodeKind::TextArea { placeholder_color, .. } => {
                *placeholder_color = resolved;
            }
            _ => return,
        }
        request_redraw();
    }

    pub(crate) fn update_text_input_secure_impl(&mut self, node: &WgpuNode, secure: bool) {
        // Flip the stored mask flag and re-render the displayed glyphs from
        // the (cleartext) stored value — bullets when secure, plain otherwise.
        let layout = node.borrow().layout;
        let visible = {
            let mut data = node.borrow_mut();
            if let NodeKind::TextInput {
                value,
                placeholder,
                secure: stored,
                ..
            } = &mut data.kind
            {
                *stored = secure;
                if value.is_empty() {
                    placeholder.clone().unwrap_or_default()
                } else if secure {
                    mask_value(value)
                } else {
                    value.clone()
                }
            } else {
                return;
            }
        };
        {
            let mut text = self.text.borrow_mut();
            let mut fs = self.font_system.borrow_mut();
            text.set_text(&mut fs, layout, &visible);
        }
        self.layout.mark_dirty(layout);
        self.note_sensitive_candidate(node);
        request_redraw();
    }

    /// The soft keyboard a phone shell raises for this text input
    /// (`Host::focused_soft_keyboard`). Stored only: a shell reads it as
    /// the field takes focus, and again each frame while it has focus, so
    /// a live kind changing mid-edit reaches a keyboard already up.
    pub(crate) fn update_text_input_keyboard_impl(&mut self, node: &WgpuNode, kind: KeyboardKind) {
        if let NodeKind::TextInput { keyboard, .. } = &mut node.borrow_mut().kind {
            *keyboard = kind;
        }
    }

    /// What the soft keyboard's return key says on a text input or text
    /// area. Stored only, as [`Self::update_text_input_keyboard_impl`].
    pub(crate) fn update_field_return_key_impl(&mut self, node: &WgpuNode, key: ReturnKey) {
        match &mut node.borrow_mut().kind {
            NodeKind::TextInput { return_key, .. } | NodeKind::TextArea { return_key, .. } => *return_key = key,
            _ => {}
        }
    }

    /// Whether a screen share must not show this text input
    /// (`Host::shows_sensitive_text`, which the Android shell turns into
    /// its view's `setContentSensitivity`).
    pub(crate) fn update_text_input_content_sensitivity_impl(&mut self, node: &WgpuNode, sensitivity: ContentSensitivity) {
        if let NodeKind::TextInput { content_sensitivity, .. } = &mut node.borrow_mut().kind {
            *content_sensitivity = sensitivity;
        }
        self.note_sensitive_candidate(node);
    }

    /// Remember a text input that may make the screen sensitive (one marked
    /// `Sensitive`, or a masked one, which Android counts sensitive unless
    /// told otherwise), so `Host::shows_sensitive_text` walks the tree only
    /// while one exists.
    pub(crate) fn note_sensitive_candidate(&mut self, node: &WgpuNode) {
        let candidate = match &node.borrow().kind {
            NodeKind::TextInput { secure, content_sensitivity, .. } => {
                *secure || *content_sensitivity == ContentSensitivity::Sensitive
            }
            _ => false,
        };
        if candidate && !self.sensitive_candidates.iter().any(|w| w.as_ptr() == Rc::as_ptr(node)) {
            self.sensitive_candidates.push(Rc::downgrade(node));
        }
    }

    pub(crate) fn create_text_area_impl(
        &mut self,
        initial_value: &str,
        placeholder: Option<&str>,
        // Soft-wrap at the field's width (prose), or keep each hard line
        // whole (code). The box grows with its laid-out lines between the
        // row bounds (`install_text_area_measure`).
        wrap: bool,
        min_rows: Option<u32>,
        max_rows: Option<u32>,
        on_change: Rc<dyn Fn(String)>,
        on_key_down: Option<runtime_shared::primitives::key::KeyDownHandler>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> WgpuNode {
        // The renderer + host treat NodeKind::TextArea the same as
        // NodeKind::TextInput but for `text_align`, which its lines carry,
        // and its height, which follows its lines and row bounds.
        let layout = self.layout.new_node();
        let visible = if initial_value.is_empty() {
            placeholder.unwrap_or("")
        } else {
            initial_value
        };
        {
            let mut text = self.text.borrow_mut();
            let mut fs = self.font_system.borrow_mut();
            text.create(&mut fs, layout, visible, crate::style_convert::UNSTYLED_FONT_SIZE);
            text.mark_text_area(&mut fs, layout, wrap);
        }
        self.install_text_area_measure(layout, min_rows, max_rows);
        let node = new_node(
            NodeKind::TextArea {
                value: initial_value.to_string(),
                placeholder: placeholder.map(|s| s.to_string()),
                placeholder_color: None,
                on_change,
                on_key_down,
                on_paste: None,
                edit: crate::text_edit::EditState::at_end(initial_value),
                return_key: Default::default(),
            },
            layout,
        );
        init_node_a11y(&node, a11y, PrimitiveKind::TextArea);
        self.apply_style_defaults(&node);
        self.roots.push(node.clone());
        node
    }

    /// Store a user edit in a text input or text area before it is
    /// reported through `on_change`. The field owns its text, as a native
    /// widget does: an uncontrolled field (nothing pushes a value back)
    /// keeps what was typed, and a controlled one is overwritten by the
    /// value the framework pushes back through `update_*_value`.
    pub(crate) fn store_text_edit(&mut self, node: &WgpuNode, value: &str) {
        let is_input = match &node.borrow().kind {
            NodeKind::TextInput { .. } => true,
            NodeKind::TextArea { .. } => false,
            _ => return,
        };
        if is_input {
            self.set_text_input_value(node, value, false);
        } else {
            self.set_text_area_value(node, value, false);
        }
    }

    /// The app set the text area's value.
    pub(crate) fn update_text_area_value_impl(&mut self, node: &WgpuNode, value: &str) {
        self.set_text_area_value(node, value, true);
        // An app-written value puts the caret at its end. This runs under
        // the backend's borrow; the report waits for it to be released.
        if !self.selection_listeners.is_empty() {
            runtime_shared::scheduling::schedule_microtask(|| {
                if let Some(rc) = global_self().and_then(|w| w.upgrade()) {
                    report_selection_changes(&rc);
                }
            });
        }
    }

    /// `set_text_area_selection_listener`: report `node`'s selection moves
    /// to `listener` ([`report_selection_changes`]). The range it has now
    /// counts as heard, so registering reports nothing.
    pub(crate) fn set_text_area_selection_listener_impl(&mut self, node: &WgpuNode, listener: Rc<dyn Fn(usize, usize)>) {
        let Some(last) = text_area_selection_utf16(node) else { return };
        self.selection_listeners.push(SelectionListener { node: Rc::downgrade(node), listener, last });
    }

    /// [`Self::set_text_input_value`] for a text area.
    fn set_text_area_value(&mut self, node: &WgpuNode, value: &str, from_app: bool) {
        let layout = node.borrow().layout;
        let visible = {
            let mut data = node.borrow_mut();
            if let NodeKind::TextArea {
                value: stored,
                placeholder,
                edit,
                ..
            } = &mut data.kind
            {
                if from_app && stored != value {
                    edit.value_replaced(value);
                }
                *stored = value.to_string();
                if value.is_empty() {
                    placeholder.clone().unwrap_or_default()
                } else {
                    value.to_string()
                }
            } else {
                return;
            }
        };
        {
            let mut text = self.text.borrow_mut();
            let mut fs = self.font_system.borrow_mut();
            text.set_text(&mut fs, layout, &visible);
        }
        self.layout.mark_dirty(layout);
        request_redraw();
    }

    pub(crate) fn create_toggle_impl(
        &mut self,
        initial_value: bool,
        on_change: Rc<dyn Fn(bool)>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> WgpuNode {
        let layout = self.layout.new_node();
        self.layout
            .set_intrinsic_size(layout, TOGGLE_WIDTH, TOGGLE_HEIGHT);
        let node = new_node(
            NodeKind::Toggle {
                value: initial_value,
                on_change,
            },
            layout,
        );
        init_node_a11y(&node, a11y, PrimitiveKind::Toggle);
        self.roots.push(node.clone());
        node
    }

    pub(crate) fn update_toggle_value_impl(&mut self, node: &WgpuNode, value: bool) {
        let layout = node.borrow().layout;
        // Only animate on an actual value change. The framework
        // re-fires the controlled-value Effect even when the new
        // value matches the old, and we don't want a wasted tween.
        let old_value = match &node.borrow().kind {
            NodeKind::Toggle { value: stored, .. } => *stored,
            _ => return,
        };
        if let NodeKind::Toggle { value: stored, .. } = &mut node.borrow_mut().kind {
            *stored = value;
        }
        if old_value != value {
            let target = if value { 1.0 } else { 0.0 };
            // The rest position *before* this flip is where the
            // thumb visually sits when there's no in-flight tween.
            // Pass it so the very first animation (no existing
            // tween to sample) starts from the right place.
            let rest_before = if old_value { 1.0 } else { 0.0 };
            self.animator.animate(
                TweenKey::new(layout, AnimProperty::ToggleThumb),
                target,
                rest_before,
                TOGGLE_ANIM_MS,
                Easing::EaseOut,
                Instant::now(),
            );
        }
        request_redraw();
    }

    pub(crate) fn create_slider_impl(
        &mut self,
        initial_value: f32,
        min: f32,
        max: f32,
        step: Option<f32>,
        on_change: Rc<dyn Fn(f32)>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> WgpuNode {
        let layout = self.layout.new_node();
        self.layout
            .set_intrinsic_size(layout, SLIDER_DEFAULT_WIDTH, SLIDER_HEIGHT);
        let node = new_node(
            NodeKind::Slider {
                value: initial_value,
                min,
                max,
                step,
                on_change,
            },
            layout,
        );
        init_node_a11y(&node, a11y, PrimitiveKind::Slider);
        self.roots.push(node.clone());
        node
    }

    pub(crate) fn update_slider_value_impl(&mut self, node: &WgpuNode, value: f32) {
        if let NodeKind::Slider { value: stored, .. } = &mut node.borrow_mut().kind {
            *stored = value;
        }
        request_redraw();
    }

    pub(crate) fn create_activity_indicator_impl(
        &mut self,
        size: ActivityIndicatorSize,
        color: Option<&Color>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> WgpuNode {
        let layout = self.layout.new_node();
        let diameter = activity_indicator_diameter(size);
        // Intrinsic square — author can still override via `width`
        // / `height` in styles, same convention as the other native
        // widgets.
        self.layout.set_intrinsic_size(layout, diameter, diameter);
        let node = new_node(
            NodeKind::ActivityIndicator {
                size,
                color: color.map(parse_color),
            },
            layout,
        );
        init_node_a11y(&node, a11y, PrimitiveKind::ActivityIndicator);
        self.active_spinner_count = self.active_spinner_count.saturating_add(1);
        self.roots.push(node.clone());
        request_redraw();
        node
    }

    pub(crate) fn update_activity_indicator_size_impl(&mut self, node: &WgpuNode, size: ActivityIndicatorSize) {
        let layout = {
            let mut data = node.borrow_mut();
            if let NodeKind::ActivityIndicator { size: stored, .. } = &mut data.kind {
                *stored = size;
            }
            data.layout
        };
        let diameter = activity_indicator_diameter(size);
        self.layout.set_intrinsic_size(layout, diameter, diameter);
        self.layout.mark_dirty(layout);
        request_redraw();
    }

    pub(crate) fn create_scroll_view_impl(
        &mut self,
        axis: runtime_shared::ScrollAxis,
        on_scroll: Option<Rc<dyn Fn(f32, f32)>>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> WgpuNode {
        let layout = self.layout.new_node();
        // `overflow: scroll` on every scrolling axis (the same Taffy
        // contract iOS / Android / macOS / terminal use): a scroll
        // container's automatic min-size is 0 on those axes, so a
        // `flex_grow` viewport is bounded by its parent instead of
        // growing to its content's size (the CSS flex-item `min: auto`
        // trap), and when X scrolls the children are exempt from the
        // default `max-width: 100%` clamp so content can be wider than
        // the viewport. `Both` gets both. The children also get
        // `flex_shrink: 0` in `insert` so they keep their natural sizes
        // and overflow the viewport frame.
        self.layout.set_overflow_scroll_axis(layout, axis);
        self.scroll_view_layouts.insert(layout);
        let node = new_node(
            NodeKind::ScrollView {
                axis,
                offset_x: 0.0,
                offset_y: 0.0,
                on_scroll,
                bounces: true,
                always_bounce: true,
            },
            layout,
        );
        init_node_a11y(&node, a11y, PrimitiveKind::ScrollView);
        self.roots.push(node.clone());
        node
    }

    /// `bounces` / `always_bounce` on a scroll view ([`NodeKind::ScrollView`]).
    pub(crate) fn set_scroll_bounce_impl(&mut self, node: &WgpuNode, bounces: Option<bool>, always: Option<bool>) {
        if let NodeKind::ScrollView { bounces: b, always_bounce: a, .. } = &mut node.borrow_mut().kind {
            if let Some(v) = bounces {
                *b = v;
            }
            if let Some(v) = always {
                *a = v;
            }
        }
    }

    /// A reactive anchor: the stable node an `if`/`for` region hands its
    /// parent. Its layout node is a contents node, so its children lay out
    /// as the real ancestor's own (a row parent's `for` children sit in
    /// the row, a `flex_grow` child still grows, `gap` applies between
    /// them); a plain flex item here stacked a row's children vertically.
    /// Its frame is that ancestor's box at the origin and the children's
    /// frames are relative to the ancestor, so the renderer's walk through
    /// the anchor places them with no translation. With no style and no
    /// handlers it never takes a hit.
    pub(crate) fn create_reactive_anchor_impl(&mut self) -> WgpuNode {
        let layout = self.layout.new_contents_node();
        let node = new_node(NodeKind::ReactiveAnchor, layout);
        // It never carries author-supplied a11y props (the scene doesn't
        // pass a primitive kind for it). Defaults on `NodeData` are
        // correct (empty props, no inferred role).
        self.roots.push(node.clone());
        node
    }

    // -----------------------------------------------------------
    // Link — text + on-activate. Same interaction shape as
    // Pressable; the framework hands us the on_activate closure
    // pre-baked with its push/replace/reset dispatch logic.
    // -----------------------------------------------------------

    pub(crate) fn create_link_impl(
        &mut self,
        config: runtime_shared::primitives::link::LinkConfig,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> WgpuNode {
        let layout = self.layout.new_node();
        // Wrap the activate closure to also request a redraw so
        // a click that mutates app state repaints immediately.
        let activate = config.on_activate.clone();
        let cb: Rc<dyn Fn()> = Rc::new(move || {
            activate();
            request_redraw();
        });
        let node = new_node(NodeKind::Link { on_activate: cb }, layout);
        init_node_a11y(&node, a11y, PrimitiveKind::Link);
        self.roots.push(node.clone());
        node
    }

    // -----------------------------------------------------------
    // Image — `src` loading follows docs/image-src.md; see
    // `crate::image_load` for the routing, threading and events.
    // -----------------------------------------------------------

    pub(crate) fn create_image_impl(
        &mut self,
        src: &str,
        alt: Option<&str>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> WgpuNode {
        let node = self.new_image_node(src, alt, a11y);
        self.begin_image_load(&node);
        node
    }

    /// A bytes image (`image(bytes = …)`): no `src`, decoded in place and
    /// never cached — see `crate::image_load`, "Bytes".
    pub(crate) fn create_image_bytes_impl(
        &mut self,
        bytes: &[u8],
        alt: Option<&str>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> WgpuNode {
        let node = self.new_image_node("", alt, a11y);
        self.begin_image_bytes(&node, bytes);
        node
    }

    pub(crate) fn update_image_bytes_impl(&mut self, node: &WgpuNode, bytes: &[u8]) {
        self.begin_image_bytes(node, bytes);
        request_redraw();
    }

    /// An image node with nothing loading yet.
    fn new_image_node(
        &mut self,
        src: &str,
        alt: Option<&str>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> WgpuNode {
        let layout = self.layout.new_node();
        let load = crate::image_load::ImageLoadState::default();
        // A measure fn, not `set_intrinsic_size`: that writes a
        // `min_size` floor, which would hold an image styled smaller
        // than its natural size at the natural size.
        self.layout
            .set_measure_fn(layout, crate::image_load::image_measure_fn(load.natural.clone()));
        let node = new_node(
            NodeKind::Image {
                src: src.to_string(),
                alt: alt.map(|s| s.to_string()),
                load,
            },
            layout,
        );
        init_node_a11y(&node, a11y, PrimitiveKind::Image);
        self.roots.push(node.clone());
        node
    }

    pub(crate) fn update_image_src_impl(&mut self, node: &WgpuNode, src: &str) {
        let changed = match &mut node.borrow_mut().kind {
            NodeKind::Image { src: stored, .. } => {
                // The same src again is a no-op (mount runs create +
                // update with one value): no reload, no second event.
                // A different src supersedes; a src that failed loads
                // afresh when it is set again after another one, since
                // failures aren't cached.
                let unchanged = stored == src;
                *stored = src.to_string();
                !unchanged
            }
            _ => false,
        };
        if changed {
            self.begin_image_load(node);
        }
        request_redraw();
    }

    pub(crate) fn update_image_alt_impl(&mut self, node: &WgpuNode, alt: Option<&str>) {
        if let NodeKind::Image { alt: stored, .. } = &mut node.borrow_mut().kind {
            *stored = alt.map(str::to_string);
        }
    }

    // -----------------------------------------------------------
    // Icon — placeholder square. Path/SDF rendering pending; the
    // icon's tint flows through `update_icon_color`.
    // -----------------------------------------------------------

    pub(crate) fn create_icon_impl(
        &mut self,
        data: &runtime_shared::primitives::icon::IconData,
        color: Option<&Color>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> WgpuNode {
        let layout = self.layout.new_node();
        // The default square is the icon's content size, not a minimum: a
        // declared `width` / `height` arrives as a known dimension and
        // replaces it on that axis, as on every other backend. A minimum
        // would hold an 18px icon at 24px tall, since only a declared
        // width also floors the box at its own size.
        self.layout.set_measure_fn(
            layout,
            Rc::new(|known, _available| runtime_layout::Size {
                width: known.width.unwrap_or(ICON_DEFAULT_SIZE),
                height: known.height.unwrap_or(ICON_DEFAULT_SIZE),
            }),
        );
        // `IconData.paths` is `&'static [&'static str]` and
        // `view_box` is plain `(u16, u16)` — both Copy and
        // safe to stash on the node without lifetime tricks.
        let node = new_node(
            NodeKind::Icon {
                paths: data.paths,
                view_box: data.view_box,
                color: color.map(parse_color),
                stroke_progress: std::cell::Cell::new(1.0),
                filled: data.filled,
            },
            layout,
        );
        init_node_a11y(&node, a11y, PrimitiveKind::Icon);
        self.roots.push(node.clone());
        node
    }

    pub(crate) fn update_icon_color_impl(&mut self, node: &WgpuNode, color: &Color) {
        if let NodeKind::Icon { color: stored, .. } = &mut node.borrow_mut().kind {
            *stored = Some(parse_color(color));
        }
        request_redraw();
    }

    /// Swap the glyph in place (`icon().data_dyn(…)`, `Icon(data = rx!(…))`).
    /// The renderer paints the paths from the node each frame, so the
    /// next frame draws the new glyph.
    pub(crate) fn update_icon_data_impl(&mut self, node: &WgpuNode, data: &runtime_shared::primitives::icon::IconData) {
        if let NodeKind::Icon { paths, view_box, filled, .. } = &mut node.borrow_mut().kind {
            *paths = data.paths;
            *view_box = data.view_box;
            *filled = data.filled;
        }
        request_redraw();
    }

    pub(crate) fn update_icon_stroke_impl(&mut self, node: &WgpuNode, progress: f32) {
        if let NodeKind::Icon {
            stroke_progress, ..
        } = &node.borrow().kind
        {
            stroke_progress.set(progress.clamp(0.0, 1.0));
        }
        request_redraw();
    }

    pub(crate) fn animate_icon_stroke_impl(
        &mut self,
        node: &WgpuNode,
        from: f32,
        to: f32,
        duration_ms: u32,
        easing: Easing,
        _infinite: bool,
        _autoreverses: bool,
    ) {
        // Looping / autoreverse aren't wired yet — the animator
        // only tracks one-shot tweens. For V1 we run the one-shot
        // from→to; infinite + autoreverse fall back to "play
        // once and hold at `to`", which is the most useful
        // degenerate behavior for static screenshots.
        let layout = node.borrow().layout;
        if let NodeKind::Icon {
            stroke_progress, ..
        } = &node.borrow().kind
        {
            stroke_progress.set(from.clamp(0.0, 1.0));
        }
        self.animator.animate(
            TweenKey::new(layout, AnimProperty::IconStroke),
            to,
            from,
            duration_ms,
            easing,
            Instant::now(),
        );
        request_redraw();
    }

    // -----------------------------------------------------------
    // Portals — painted in a top-z pass after the main walk.
    //
    // We own the entire frame, so a portal is just a scene-graph
    // entry hoisted to a viewport-rooted top-z layer. The
    // renderer's existing `walk_overlay` pass handles both viewport
    // placement and anchor tracking — anchor positions are
    // re-queried each frame, which is cheap because we re-render
    // every frame anyway. A `Named` slot has no registry on any
    // backend yet; it mounts as a centered viewport portal (below).
    // -----------------------------------------------------------

    pub(crate) fn create_portal_impl(
        &mut self,
        target: runtime_shared::primitives::portal::PortalTarget,
        on_dismiss: Option<Rc<dyn Fn()>>,
        _trap_focus: bool,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> WgpuNode {
        let target = named_portal_fallback(target);
        let layout = self.layout.new_node();
        // The renderer computes every portal as a separate viewport root.
        self.layout.mark_hoisted_portal(layout);
        use runtime_shared::primitives::portal::{anchored_container_rules, AnchoredPlacer, PortalTarget, ANCHOR_EDGE_GAP};
        let placer = match &target {
            PortalTarget::Anchor { side, align, offset, collision_insets, .. } => {
                // The pass in `render` sizes a portal root to the viewport:
                // this neutral column is what lets its content keep its own
                // size, which the placer needs to measure.
                self.layout.set_style(layout, &anchored_container_rules());
                Some(std::cell::Cell::new(
                    AnchoredPlacer::new(*side, *align, *offset, ANCHOR_EDGE_GAP)
                        .with_collision_insets(*collision_insets),
                ))
            }
            _ => None,
        };
        let node = new_node(NodeKind::Portal { target, on_dismiss, placer, origin: Default::default(), hidden: Default::default() }, layout);
        self.apply_style_defaults(&node);
        init_node_a11y(&node, a11y, PrimitiveKind::Portal);
        self.roots.push(node.clone());
        node
    }

    // -----------------------------------------------------------
    // Virtualizer — a scroll view over a windowed grid of rows; see
    // `crate::virtualizer`.
    // -----------------------------------------------------------

    pub(crate) fn create_virtualizer_impl(
        &mut self,
        callbacks: runtime_shared::VirtualizerCallbacks<WgpuNode>,
        overscan: f32,
        virt_layout: runtime_shared::VirtualLayout,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> WgpuNode {
        // Rows mount from the renderer's frame passes, never here: this
        // runs under `backend.borrow_mut()` and `mount_item` realizes
        // rows through the same `Rc<RefCell<WgpuBackend>>`.
        crate::virtualizer::create(self, callbacks, overscan, virt_layout, a11y)
    }

    pub(crate) fn virtualizer_data_changed_impl(&mut self, node: &WgpuNode) {
        // Called under `backend.borrow_mut()`: the refill runs in the next
        // frame's window pass, with the backend unborrowed.
        crate::virtualizer::data_changed(node);
    }

    // -----------------------------------------------------------
    // Navigators — each is a container node that the framework's
    // dispatcher pushes/pops/replaces screens into via the
    // backend's normal `insert` / `clear_children` paths.
    //
    // Our dispatcher implementation is the simplest possible:
    // commands re-insert the mounted screen, framework releases
    // popped scopes via `release_screen`. For chrome (header
    // bar, tab bar, drawer sidebar) we paint a platform-skinned
    // strip around the active screen's rect.
    // -----------------------------------------------------------

    pub(crate) fn create_graphics_impl(
        &mut self,
        _on_ready: runtime_shared::primitives::graphics::OnReady,
        _on_resize: runtime_shared::primitives::graphics::OnResize,
        _on_lost: runtime_shared::primitives::graphics::OnLost,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> WgpuNode {
        // We can't satisfy the framework's `OnReady(GraphicsSurface)`
        // contract — `GraphicsSurface` is a real-window handle, and
        // we're rendering into a sub-region of our own surface, not
        // into a child window. Authors register a draw closure via
        // [`crate::register_graphics_drawer`] instead; the
        // framework callbacks are dropped on the floor here.
        //
        // Layout: a leaf node with a non-zero intrinsic size so an
        // unsized Graphics still occupies space until the author
        // gives it a width/height via stylesheet.
        let layout = self.layout.new_node();
        self.layout.set_intrinsic_size(layout, 200.0, 200.0);
        let node = new_node(
            NodeKind::Graphics {
                drawer: std::cell::RefCell::new(None),
                created_at: crate::time::Instant::now(),
            },
            layout,
        );
        init_node_a11y(&node, a11y, PrimitiveKind::Graphics);
        self.roots.push(node.clone());
        node
    }

    pub(crate) fn make_graphics_handle_impl(
        &self,
        node: &WgpuNode,
    ) -> runtime_shared::primitives::graphics::GraphicsHandle {
        // Wrap the `WgpuNode` itself as the handle's userdata so
        // `register_graphics_drawer` can downcast back to recover
        // it. `WgpuNode = Rc<RefCell<NodeData>>`; the `Rc<dyn Any>`
        // GraphicsHandle holds therefore points at a fresh Rc whose
        // inner concrete type is `WgpuNode` (i.e.
        // `Rc<RefCell<NodeData>>`). Downcast target on retrieval
        // is the same `WgpuNode` type alias.
        runtime_shared::primitives::graphics::GraphicsHandle::new(
            Rc::new(node.clone()) as Rc<dyn std::any::Any>,
            &WgpuGraphicsOps,
        )
    }

    pub(crate) fn insert_impl(&mut self, parent: &mut WgpuNode, child: WgpuNode) {
        let end = parent.borrow().children.len();
        self.insert_at_impl(parent, child, end);
    }

    /// Insert `child` among `parent`'s children at `index` (clamped to the
    /// child count). A `child` already among them is MOVED, with DOM
    /// `insertBefore` semantics: the reference sibling is the one at
    /// `index` before the move, as `LayoutTree::add_child_at_index`
    /// resolves it, so the node list and the layout tree agree. The keyed
    /// reconciler's reorder pass depends on it. Moves are within one
    /// parent: a node mounted under another parent is detached from
    /// there first (`remove_child`), as the scene does.
    pub(crate) fn insert_at_impl(&mut self, parent: &mut WgpuNode, child: WgpuNode, index: usize) {
        let reference = parent.borrow().children.get(index).cloned();
        if reference.as_ref().is_some_and(|r| Rc::ptr_eq(r, &child)) {
            return; // before itself: already there
        }
        parent.borrow_mut().children.retain(|c| !Rc::ptr_eq(c, &child));
        let at = {
            let p = parent.borrow();
            reference
                .and_then(|r| p.children.iter().position(|c| Rc::ptr_eq(c, &r)))
                .unwrap_or(p.children.len())
        };
        let parent_layout = parent.borrow().layout;
        let child_layout = child.borrow().layout;
        // An anchor's children lay out as its real ancestor's, so a child
        // inserted into an anchor under a scroll view is that scroll
        // view's content too.
        let parent_is_scroll = match parent.borrow().kind {
            NodeKind::ScrollView { .. } => true,
            NodeKind::ReactiveAnchor => self
                .layout
                .parent_of(parent_layout)
                .is_some_and(|p| self.scroll_view_layouts.contains(&p)),
            _ => false,
        };
        // Viewport portals carry absolute positioning in their layout
        // defaults. A position-only write would reset FullScreen's grid.
        let needs_floating_style = matches!(
            child.borrow().kind,
            NodeKind::Portal { target: runtime_shared::primitives::portal::PortalTarget::Anchor { .. }, .. }
        );
        self.layout.add_child_at_index(parent_layout, child_layout, index);
        parent.borrow_mut().children.insert(at, child.clone());
        // The child is no longer orphaned — drop it from `roots`.
        self.roots.retain(|n| !Rc::ptr_eq(n, &child));
        self.queue_pending_focus();
        // A sticky node styled before this subtree was attached under
        // its scroll view gains that ancestor now.
        crate::sticky::resolve_pending(
            &mut self.sticky_registry,
            &self.layout,
            &self.scroll_view_layouts,
        );

        if needs_floating_style {
            // `position: absolute` removes the node from flex
            // flow; the renderer's portal pass places it
            // against the viewport directly, so we don't need
            // explicit insets here. Taffy still lays the
            // portal's *children* out within whatever size we
            // compute for the portal node itself.
            let floating = StyleRules {
                position: Some(runtime_shared::Position::Absolute),
                ..Default::default()
            };
            self.layout.set_style(child_layout, &floating);
        }

        // ScrollView children must not shrink. Taffy defaults
        // `flex_shrink: 1.0`; when the scrollview's frame is
        // constrained by its parent (typically `flex_grow: 1` to
        // fill remaining space), Taffy compresses children to fit
        // — so the content never overflows the viewport and
        // there's nothing to scroll. Pinning shrink to 0 keeps
        // children at their natural sizes; the overflow is what
        // makes the scroll machinery actually do something.
        //
        // The author can still override via an explicit
        // `flex_shrink` in their stylesheet — this only sets the
        // Taffy default for children of scrollviews.
        if parent_is_scroll {
            self.pin_scroll_content(&child);
        }

        request_redraw();
    }

    /// `flex_shrink: 0` on `node`, or, for an anchor, on each node under
    /// it that lays out (an anchor built bottom-up gets its children
    /// before it reaches the scroll view).
    fn pin_scroll_content(&mut self, node: &WgpuNode) {
        if matches!(node.borrow().kind, NodeKind::ReactiveAnchor) {
            let children = node.borrow().children.clone();
            for child in &children {
                self.pin_scroll_content(child);
            }
        } else {
            self.layout.set_flex_shrink(node.borrow().layout, 0.0);
        }
    }

    pub(crate) fn update_text_impl(&mut self, node: &WgpuNode, content: &str) {
        let layout = node.borrow().layout;
        {
            let mut data = node.borrow_mut();
            match &mut data.kind {
                NodeKind::Text { content: existing } => *existing = content.to_string(),
                NodeKind::Button { label, .. } => *label = content.to_string(),
                _ => {}
            }
        }
        {
            let mut text = self.text.borrow_mut();
            let mut fs = self.font_system.borrow_mut();
            text.set_text(&mut fs, layout, content);
        }
        self.layout.mark_dirty(layout);
        request_redraw();
    }

    /// Detach `child` from `parent`, the one-child form of
    /// [`Self::clear_children_impl`]: detach only, the caller frees a
    /// discarded child through `release_subtree`. A child that is not
    /// `parent`'s is left alone.
    pub(crate) fn remove_child_impl(&mut self, parent: &WgpuNode, child: &WgpuNode) {
        let removed = {
            let mut p = parent.borrow_mut();
            let before = p.children.len();
            p.children.retain(|c| !Rc::ptr_eq(c, child));
            p.children.len() != before
        };
        if !removed {
            return;
        }
        let parent_layout = parent.borrow().layout;
        let child_layout = child.borrow().layout;
        self.layout.remove_child(parent_layout, child_layout);
        request_redraw();
    }

    /// Detach every child of `node`. Detach only: the navigator detaches
    /// a `LazyPersistent` screen here and re-inserts the same nodes when
    /// it comes back, its reactive styles still live meanwhile. What is
    /// thrown away is freed by [`Self::release_subtree_impl`].
    pub(crate) fn clear_children_impl(&mut self, node: &WgpuNode) {
        let parent_layout = node.borrow().layout;
        let children: Vec<WgpuNode> = node.borrow_mut().children.drain(..).collect();
        for child in &children {
            let child_layout = child.borrow().layout;
            self.layout.remove_child(parent_layout, child_layout);
        }
        request_redraw();
    }

    /// Free what this backend keeps for a discarded subtree: its layout
    /// nodes, text buffers, tweens and registrations (Taffy doesn't
    /// reference-count its slots, so a subtree dropped without this
    /// leaks them). The scene calls it for every subtree it throws away,
    /// detached or about to be.
    pub(crate) fn release_subtree_impl(&mut self, node: &WgpuNode) {
        drop_subtree(
            &mut self.layout,
            &self.text,
            &mut self.animator,
            &mut self.active_spinner_count,
            &mut self.sticky_registry,
            &mut self.scroll_view_layouts,
            &mut self.released_graphics,
            node,
        );
        self.drop_released_focus();
        request_redraw();
    }

    /// Let go of the focus a just-released subtree held. A field whose
    /// layout slot is freed must not stay the key target: the next
    /// keystroke would edit it and mark the freed slot dirty, which
    /// panics in Taffy (#3006, a reply box rebuilt while it had focus).
    ///
    /// The field itself hears nothing: it is gone, and this runs inside
    /// the scene's teardown with the backend borrowed, where no author
    /// code may run. Its ancestors that are still mounted and follow
    /// focus within them hear `false` on a microtask, so none of them
    /// keeps thinking focus is inside.
    pub(crate) fn drop_released_focus(&mut self) {
        let released = self.focused_input.as_ref().is_some_and(|f| self.layout.is_dropped(f.borrow().layout));
        if !released {
            return;
        }
        self.focused_input = None;
        let survivors: Vec<WgpuNode> = std::mem::take(&mut self.focus_chain)
            .iter()
            .filter_map(std::rc::Weak::upgrade)
            .filter(|n| !self.layout.is_dropped(n.borrow().layout))
            .collect();
        let handlers: Vec<Rc<dyn Fn(bool)>> =
            survivors.iter().rev().filter_map(|n| n.borrow().focus_within_handler.clone()).collect();
        if !handlers.is_empty() {
            runtime_shared::scheduling::schedule_microtask(move || {
                for h in handlers {
                    h(false);
                }
            });
        }
    }

    /// Register a `keyboard_avoiding_view`. If a keyboard is already up
    /// (a screen mounted while typing), the host's next frame brings it
    /// to its overlap.
    pub(crate) fn mark_keyboard_avoiding_impl(&mut self, node: &WgpuNode, avoid: runtime_shared::KeyboardAvoid) {
        self.keyboard_avoiders.push(KeyboardAvoider {
            node: Rc::downgrade(node),
            avoid,
            applied: 0.0,
            lift: None,
        });
        crate::scheduler::request_redraw();
    }

    pub(crate) fn set_keyboard_sink_impl(
        &mut self,
        sink: Option<runtime_shared::primitives::key::KeyboardSink>,
    ) {
        // Stored here; the shell's key events already flow through
        // `Host::key` / `Host::focus_lost`, which read it. There is no
        // separate native source to install or tear down — `None` simply
        // stops delivery.
        self.keyboard_sink = sink;
    }

    pub(crate) fn set_pointer_sink_impl(
        &mut self,
        sink: Option<runtime_shared::pointer_input::PointerSink>,
    ) {
        // Like the keyboard sink, the shell's pointer events already flow
        // through `Host`, which reads this field — installing is storing.
        // Teardown additionally hands the window back: release a lock we
        // asked for and show a cursor we hid (the dispatcher only removes
        // the source once nothing wants it, but a platform-side grab must
        // never outlive it).
        if sink.is_none() {
            let hook = self.pointer_control.clone();
            if self.pointer_lock_requested || self.pointer_locked {
                self.pointer_lock_requested = false;
                if let Some(h) = &hook {
                    h(crate::app_pointer::PointerControl::Lock(false));
                }
            }
            if self.cursor_hidden {
                self.cursor_hidden = false;
                if let Some(h) = &hook {
                    h(crate::app_pointer::PointerControl::HideCursor(false));
                }
            }
        }
        self.pointer_sink = sink;
    }

    pub(crate) fn set_pointer_lock_impl(&mut self, locked: bool) {
        // Forwarded to the shell; the answer comes back through
        // `Host::pointer_lock_changed`. No hook → unsupported: nothing is
        // ever reported, so the app never believes it is locked.
        self.pointer_lock_requested = locked;
        if let Some(h) = self.pointer_control.clone() {
            h(crate::app_pointer::PointerControl::Lock(locked));
        }
    }

    pub(crate) fn set_cursor_hidden_impl(&mut self, hidden: bool) {
        self.cursor_hidden = hidden;
        if let Some(h) = self.pointer_control.clone() {
            h(crate::app_pointer::PointerControl::HideCursor(hidden));
        }
    }

    pub(crate) fn finish_impl(&mut self, root: WgpuNode) {
        // The mount path hands us the root once realize has
        // emitted every create/insert/apply_style for this tree.
        // Make sure it's the only entry in `roots` (every other
        // node has either been inserted as a child or is stale).
        self.roots.retain(|n| Rc::ptr_eq(n, &root));
        // An app rooted in several nodes or in a reactive region hands
        // over a contents node, which has no box and no ancestor for its
        // children to join: without this nothing lays them out, and the
        // whole tree is 0×0. It becomes the window's box, as on every
        // other backend; a no-op on an element root.
        self.layout.blockify_root(root.borrow().layout);
        if self.roots.is_empty() {
            self.roots.push(root.clone());
        }
        self.mounted_root = Some(root);
        self.queue_pending_focus();
        request_redraw();
    }

    /// Whether `node` is in the mounted tree (reachable from the root
    /// `finish` mounted), the GPU engine's "in a window": a subtree
    /// realize has built but not yet inserted is not.
    pub(crate) fn is_attached(&self, node: &WgpuNode) -> bool {
        reaches(self.mounted_root.as_ref(), node)
    }

    /// An attach point ran: if a focus waits for its field, check it once
    /// the current call has returned. The focus itself can't run here:
    /// this holds `&mut self`, and focus handlers are author code that
    /// re-enters the backend.
    fn queue_pending_focus(&mut self) {
        if self.pending_focus.is_pending() && !self.pending_focus_queued {
            self.pending_focus_queued = true;
            runtime_shared::scheduling::schedule_microtask(drain_pending_focus);
        }
    }

    pub(crate) fn attach_states_impl(
        &mut self,
        node: &WgpuNode,
        setter: Rc<dyn Fn(StateBits, bool)>,
    ) {
        node.borrow_mut().state_setter = Some(setter);
    }

    pub(crate) fn make_view_handle_impl(&self, node: &WgpuNode) -> runtime_shared::ViewHandle {
        runtime_shared::ViewHandle::new(Rc::new(node.clone()), &crate::handles::WGPU_VIEW_OPS)
    }

    pub(crate) fn make_text_handle_impl(&self, node: &WgpuNode) -> runtime_shared::TextHandle {
        runtime_shared::TextHandle::new(Rc::new(node.clone()), &crate::handles::WGPU_TEXT_OPS)
    }

    pub(crate) fn set_animated_f32_impl(
        &mut self,
        node: &WgpuNode,
        prop: runtime_shared::animation::AnimProp,
        value: f32,
    ) {
        {
            let mut data = node.borrow_mut();
            let ov = data
                .animated
                .get_or_insert_with(|| Box::new(crate::node::AnimatedOverrides::default()));
            // MaxHeight has no animation here (it lands on the next layout
            // pass through the style); the color props are the wrong
            // family for this path and are ignored, as on iOS and web.
            crate::keyframes::write_override(ov, prop, value);
        }
        request_redraw();
    }

    /// Run a keyframe loop on `node`. `false` (the caller falls back to
    /// its per-frame clock) for a prop the renderer has no override for,
    /// or nothing to animate.
    pub(crate) fn install_keyframe_animation_impl(
        &mut self,
        node: &WgpuNode,
        prop: runtime_shared::animation::AnimProp,
        keyframes: &[(f32, f32)],
        duration_ms: u32,
        repeat_forever: bool,
        autoreverse: bool,
    ) -> bool {
        if !crate::keyframes::supported(prop) {
            return false;
        }
        let now = Instant::now();
        let Some(anim) = crate::keyframes::KeyframeAnim::new(
            node,
            prop,
            keyframes,
            duration_ms,
            repeat_forever,
            autoreverse,
            now,
        ) else {
            return false;
        };
        // The first frame shows the start value; `Host::tick` steps it
        // from there.
        {
            let mut data = node.borrow_mut();
            let ov = data
                .animated
                .get_or_insert_with(|| Box::new(crate::node::AnimatedOverrides::default()));
            crate::keyframes::write_override(ov, prop, anim.sample(now).0);
        }
        self.keyframes.install(anim, node);
        request_redraw();
        true
    }

    pub(crate) fn register_asset_impl(
        &mut self,
        id: runtime_shared::AssetId,
        kind: runtime_shared::AssetTag,
        source: &runtime_shared::AssetSource,
    ) {
        // Two paths: Font assets go into the font database so
        // the text shaper can resolve them. Image assets go into
        // our local byte cache so an `image()` whose src is
        // `asset://{id}` decodes them (`crate::image_load`). Other asset
        // kinds (Audio, Blob) flow through their own pipelines or
        // aren't supported yet — silently ignored.
        match kind {
            runtime_shared::AssetTag::Font => {
                match source {
                    // Bytes-in-binary path (native, `embed-font-bytes`
                    // on): `face!` emits `BundledEmbedded` (path +
                    // bytes); `Embedded` covers a hand-rolled
                    // `embed_asset!` font. Load synchronously — the
                    // bytes are `'static`, so `to_vec()` is a cheap
                    // one-time-per-font clone.
                    runtime_shared::AssetSource::Embedded { bytes, .. }
                    | runtime_shared::AssetSource::BundledEmbedded { bytes, .. } => {
                        self.typefaces.load_asset(&mut self.font_system.borrow_mut(), id, bytes.to_vec());
                        // A `font_metrics` signal for this family can now
                        // be answered from the real face.
                        runtime_shared::backend::fonts_changed();
                    }
                    // Bytes-free path. Two consumers:
                    //
                    // - **web** (`embed-font-bytes` off): the font lives
                    //   as a served file at root-absolute `/{path}` the
                    //   DOM backend links via `@font-face`. The renderer
                    //   can't issue an async fetch, so queue the URL for
                    //   the host shell (`host-web`) to fetch +
                    //   `load_font_data` after mount, before the first
                    //   frame. See `drain_pending_font_urls`.
                    //
                    // - **native, notably the headless screenshot
                    //   backend**: in runtime-server mode every font
                    //   arrives over the wire as `Bundled { path }`
                    //   (the recorder strips bytes for transport), and
                    //   there is no async fetch hook. Load the file
                    //   straight from disk so registered weights (e.g.
                    //   `Inter-Bold`) actually shape — without this the
                    //   shaper only has the bundled default
                    //   (`Inter-Regular`) and bold/italic/etc. silently
                    //   fall back to a wrong font, so a screenshot
                    //   diverges from the real iOS/Android render.
                    //   `path` is the app-relative path the recorder
                    //   captured; it resolves against the process CWD
                    //   (the project dir for a dev-server sidecar).
                    runtime_shared::AssetSource::Bundled { path } => {
                        #[cfg(target_arch = "wasm32")]
                        {
                            self.expect_font_url(format!("/{path}"), id);
                        }
                        #[cfg(not(target_arch = "wasm32"))]
                        {
                            match std::fs::read(path) {
                                Ok(bytes) => {
                                    self.typefaces.load_asset(&mut self.font_system.borrow_mut(), id, bytes);
                                    runtime_shared::backend::fonts_changed();
                                }
                                Err(e) => {
                                    // Keep the served-URL hook populated
                                    // too — harmless on native, and lets
                                    // any future fetch-capable native
                                    // host still resolve it.
                                    self.expect_font_url(format!("/{path}"), id);
                                    eprintln!(
                                        "[render-wgpu] bundled font {path:?} not loadable from \
                                         disk ({e}); text in this family/weight will fall back \
                                         to the default font"
                                    );
                                }
                            }
                        }
                    }
                    // Arbitrary remote URL — same deferred-fetch hook.
                    runtime_shared::AssetSource::Remote { url } => {
                        self.expect_font_url((*url).to_string(), id);
                    }
                }
            }
            runtime_shared::AssetTag::Image => {
                // Recorded here, decoded when an `image()` with
                // `asset://{id}` loads (`crate::image_load`). A
                // re-registration (hot reload) drops the decoded copy
                // so the next load sees the new bytes.
                self.images.evict(&format!("{}{}", runtime_shared::image_src::ASSET_URL_PREFIX, id.0));
                match source {
                    runtime_shared::AssetSource::Embedded { bytes, .. }
                    | runtime_shared::AssetSource::BundledEmbedded { bytes, .. } => {
                        self.image_asset_bytes.insert(id, bytes.to_vec());
                    }
                    runtime_shared::AssetSource::Bundled { path } => {
                        self.images.bundled_assets.insert(id, path);
                    }
                    runtime_shared::AssetSource::Remote { url } => {
                        self.images.remote_assets.insert(id, url);
                    }
                }
            }
            _ => {}
        }
    }

    /// A served font the shell fetches (`Host::take_pending_font_urls`)
    /// and hands back by URL (`Host::load_font_bytes_from`).
    fn expect_font_url(&mut self, url: String, id: runtime_shared::AssetId) {
        self.typefaces.expect_url(url.clone(), id);
        self.pending_font_urls.push(url);
    }

    /// Declare a typeface (`crate::typefaces`). Its faces' assets are
    /// registered first in the same flush, or arrive later from the shell.
    pub(crate) fn register_typeface_impl(
        &mut self,
        id: runtime_shared::assets::TypefaceId,
        family_name: &str,
        faces: &[runtime_shared::assets::TypefaceFace],
    ) {
        self.typefaces.register(&mut self.font_system.borrow_mut(), id, family_name, faces);
        self.reshape_all_text();
    }

    /// Release a typeface: its name stops finding its faces, and text in
    /// it shapes again in its fallback.
    pub(crate) fn unregister_typeface_impl(&mut self, id: runtime_shared::assets::TypefaceId) {
        self.typefaces.unregister(&mut self.font_system.borrow_mut(), id);
        self.reshape_all_text();
    }

    /// The font database changed under shaped text: `font_metrics`
    /// signals answer again, and every text node is laid out (so shaped)
    /// again on the next frame, against faces that may have gone.
    pub(crate) fn reshape_all_text(&mut self) {
        runtime_shared::backend::fonts_changed();
        let nodes: Vec<runtime_layout::LayoutNode> = self.text.borrow().buffers.keys().copied().collect();
        for node in nodes {
            self.layout.mark_dirty(node);
        }
        request_redraw();
    }

    pub(crate) fn unregister_asset_impl(
        &mut self,
        id: runtime_shared::AssetId,
        kind: runtime_shared::AssetTag,
    ) {
        // Remove the cached bytes when the framework hot-reloads or
        // explicitly retires an asset. A font's faces leave the font
        // database, with every typeface alias made from them.
        if matches!(kind, runtime_shared::AssetTag::Font) {
            self.typefaces.unload_asset(&mut self.font_system.borrow_mut(), id);
            self.reshape_all_text();
        }
        if matches!(kind, runtime_shared::AssetTag::Image) {
            self.image_asset_bytes.remove(&id);
            self.images.bundled_assets.remove(&id);
            self.images.remote_assets.remove(&id);
            self.images.evict(&format!("{}{}", runtime_shared::image_src::ASSET_URL_PREFIX, id.0));
        }
    }

    pub(crate) fn apply_presence_impl(
        &mut self,
        node: &WgpuNode,
        state: runtime_shared::primitives::presence::PresenceState,
        transition: Option<(u32, Easing)>,
    ) {
        let node_key = Rc::as_ptr(node) as usize;

        // The framework calls apply_presence with the new target on
        // top of a possibly-in-flight previous animation. Capture the
        // node's CURRENT rendered values (which the renderer reads
        // from AnimatedOverrides) so a mid-animation reversal lerps
        // from where we visually are, not from the previous start.
        let current = read_presence_state(node);
        let target = resolve_presence_target(state, current);

        // Cancel any prior tween on this node — apply_presence is
        // authoritative: the framework just decided where this node
        // is going, and any prior interpolation toward a different
        // target would visibly stutter.
        self.presence_tweens.remove(&node_key);

        match transition {
            None => {
                // Snap. Write the target values directly to the
                // node's AnimatedOverrides; the renderer composites
                // them with the stylesheet on the next frame.
                write_presence_overrides(node, &state, target);
                request_redraw();
            }
            Some((duration_ms, _easing)) if duration_ms == 0 => {
                // Zero-duration transition is just a snap with
                // overrides cleared/written. Don't insert a tween.
                write_presence_overrides(node, &state, target);
                request_redraw();
            }
            Some((duration_ms, easing)) => {
                // Start a tween. The interpolator (driven by
                // `tick_presence_tweens` via the host's per-frame
                // tick) writes intermediate values until elapsed
                // ≥ duration, then `tick_presence_tweens` removes
                // the entry.
                //
                // Important: write the FROM state immediately so
                // the next frame paints the captured starting
                // values rather than whatever stale ones might
                // have leaked through. The framework's enter
                // sequence relies on this — it calls
                // `apply_presence(state=enter, None)` to snap, then
                // `apply_presence(state=rest, Some((ms, ease)))` one
                // frame later to animate toward rest. Our snap
                // already wrote the enter values; here we just
                // queue the tween + redraw.
                self.presence_tweens.insert(
                    node_key,
                    PresenceTween {
                        node: node.clone(),
                        from: current,
                        to: target,
                        started: Instant::now(),
                        duration: std::time::Duration::from_millis(duration_ms as u64),
                        easing,
                    },
                );
                request_redraw();
            }
        }
    }

    pub(crate) fn set_animated_color_impl(
        &mut self,
        node: &WgpuNode,
        prop: runtime_shared::animation::AnimProp,
        value: [f32; 4],
    ) {
        use runtime_shared::animation::AnimProp;
        {
            let mut data = node.borrow_mut();
            let ov = data
                .animated
                .get_or_insert_with(|| Box::new(crate::node::AnimatedOverrides::default()));
            match prop {
                AnimProp::BackgroundColor => ov.background_color = Some(value),
                AnimProp::ForegroundColor => ov.foreground_color = Some(value),
                AnimProp::GradientStopColor(idx) => {
                    // Per-stop override: replace if the stop is already
                    // tracked, else append. Linear scan is fine — a
                    // gradient typically has < 8 stops.
                    if let Some(slot) = ov.gradient_stops.iter_mut().find(|(i, _)| *i == idx) {
                        slot.1 = value;
                    } else {
                        ov.gradient_stops.push((idx, value));
                    }
                }
                // Wrong family — silently ignored.
                AnimProp::Opacity
                | AnimProp::TranslateX
                | AnimProp::TranslateY
                | AnimProp::Scale
                | AnimProp::ScaleX
                | AnimProp::ScaleY
                | AnimProp::RotateZ
                | AnimProp::ZIndex
                | AnimProp::MaxHeight => {}
            }
        }
        request_redraw();
    }

    pub(crate) fn set_disabled_impl(&mut self, node: &WgpuNode, disabled: bool) {
        // Native inertness: the host's input dispatch reads this flag
        // (`pick_action` refuses a disabled node; `Host::drop_inert_focus`
        // releases focus a disabled input holds on the next frame / key /
        // press). This is the GPU backend's equivalent of web `disabled`,
        // AppKit `setEnabled:NO` and GTK `set_sensitive(false)`.
        node.borrow_mut().disabled = disabled;
        // The framework's state-overlay system handles the
        // visual side — any stylesheet with a
        // `state { disabled, … }` overlay re-resolves and
        // pushes a fresh style through `apply_style` once the
        // state bit flips. Flip it via the setter that
        // `attach_states` cached on the node.
        let setter = node.borrow().state_setter.clone();
        if let Some(setter) = setter {
            setter(StateBits::DISABLED, disabled);
        }
        // Always redraw, setter or not: the next frame's `tick` is where
        // a focused input that just went inert drops its focus (and the
        // on-screen keyboard slides away).
        request_redraw();
    }

    pub(crate) fn frame_impl(
        &self,
        node: &WgpuNode,
    ) -> Option<runtime_shared::primitives::portal::ViewportRect> {
        let layout = node.borrow().layout;
        if self.layout.is_dropped(layout) {
            return None;
        }
        // Local frame (relative to the parent's content box) —
        // straight out of Taffy's computed layout.
        let frame = self.layout.frame_of(layout);
        Some(runtime_shared::primitives::portal::ViewportRect {
            x: frame.x,
            y: frame.y,
            width: frame.width,
            height: frame.height,
        })
    }

    pub(crate) fn absolute_frame_impl(
        &self,
        node: &WgpuNode,
    ) -> Option<runtime_shared::primitives::portal::ViewportRect> {
        let layout = node.borrow().layout;
        if self.layout.is_dropped(layout) {
            return None;
        }
        // Where the node is drawn, found by the walk the host's pointer
        // dispatch places nodes with: its transforms move and scale the
        // rect, as a web `getBoundingClientRect` and a UIKit
        // `convert(_:to:)` include them. Before any rotation. A node no
        // root reaches reads its layout size at the origin.
        let (x, y, width, height) = crate::host::absolute_drawn(self, node).map_or_else(
            || {
                let size = self.layout.frame_of(layout);
                (0.0, 0.0, size.width, size.height)
            },
            |drawn| drawn.rect(),
        );
        Some(runtime_shared::primitives::portal::ViewportRect { x, y, width, height })
    }

    // -----------------------------------------------------------------
    // Accessibility — wgpu is a GPU/canvas backend so there is no
    // platform widget for the AX walker to find. The strategy is the
    // **parallel semantics tree** described in
    // `docs/accessibility-design.md` §5: every `create_*` stashes the
    // author's `AccessibilityProps` onto the node, the layout pass
    // updates each node's bounds, and the host shell pulls a snapshot
    // via `dump_accessibility_tree` once per layout commit and
    // projects it into the platform AX layer (NSAccessibility on
    // macOS, UIAccessibilityElement[] on iOS, AT-SPI on Linux).
    //
    // The consumer is `host-wgpu-accesskit`; see
    // `docs/accessibility-design.md` §5 for the projection contract.
    // -----------------------------------------------------------------

    pub(crate) fn update_accessibility_impl(
        &mut self,
        node: &WgpuNode,
        a11y: &AccessibilityProps,
        inferred_role: Option<Role>,
    ) {
        // Replace the prop bag wholesale — the framework's reactive
        // a11y Effect re-fires this on every change to any field. No
        // caching: `dump_accessibility_tree` rebuilds from scratch
        // each call (wgpu re-renders every frame anyway), so the new
        // props are visible to the host on its next AX pull. We
        // refresh `inferred_role` too in case the primitive's kind
        // changed via an `if`/`match` swap — the scene passes the
        // currently-mounted primitive's kind regardless of whether
        // it differs from the original `create_*` call.
        let mut data = node.borrow_mut();
        data.accessibility = a11y.clone();
        data.inferred_role = inferred_role;
    }

    pub(crate) fn announce_for_accessibility_impl(
        &mut self,
        msg: &str,
        priority: LiveRegionPriority,
    ) {
        // Append to the one-shot queue; the host shell drains via
        // `drain_pending_announcements()` and posts each entry to
        // the platform announcement API. We don't dedupe — two
        // identical announcements queued in the same frame really
        // are two announcements (matching the contract on
        // UIAccessibility / NSAccessibilityAnnouncement requests).
        self.pending_announcements.push((msg.to_string(), priority));
    }

    // `pub` (not `pub(crate)`): the AccessKit host bridge
    // (`host-wgpu-accesskit`) projects this tree into the platform AX
    // layer. It reaches the mechanism through this inherent method via
    // its own local `TreeSource` trait
    // (same orphan-rule-dodging pattern as `AnnouncementSource`).
    pub fn dump_accessibility_tree_impl(&self) -> Option<AccessibilityTree> {
        // Build the parallel semantics tree from the active root.
        // Returns `None` if nothing has been mounted yet — matches
        // the `roots` invariant ("`root()` is the last entry, or
        // `None` if empty").
        let root = self.roots.last()?;
        Some(AccessibilityTree {
            root: build_a11y_node(&self.layout, &self.text.borrow(), root),
        })
    }

    pub(crate) fn apply_safe_area_padding_impl(
        &mut self,
        node: &WgpuNode,
        sides: runtime_shared::SafeAreaSides,
    ) {
        // The vocabulary calls this from an effect that re-fires on
        // every change to the insets signal, so this only sets the
        // node's safe-area layer from the current value.
        apply_safe_area_to_node(&mut self.layout, node, sides);
        request_redraw();
    }

    pub(crate) fn apply_scroll_view_safe_area_inset_impl(
        &mut self,
        node: &WgpuNode,
        sides: runtime_shared::SafeAreaSides,
    ) {
        // For the wgpu sim the two paths produce the same
        // visual: padding on the scrollview node. Real native
        // backends distinguish so the scroll surface (track,
        // scrollbar) bleeds edge-to-edge while only the content
        // origin insets. Our renderer paints the scrollbar
        // against the scrollview's frame regardless of padding,
        // so a plain padding push gives the right look here.
        apply_safe_area_to_node(&mut self.layout, node, sides);
        request_redraw();
    }

    pub(crate) fn on_node_unstyled_impl(&mut self, node: &WgpuNode) {
        // Clear the setter so a stale closure can't fire on a
        // node whose style scope has dropped.
        node.borrow_mut().state_setter = None;
    }

    /// The backend's default style for a primitive of `kind`, merged under
    /// the author's, or `None` when it has none.
    fn style_defaults_for(&self, kind: &NodeKind) -> Option<StyleRules> {
        use runtime_shared::primitives::portal::{viewport_container_rules, PortalTarget};
        let defaults = match kind {
            // The portal fills the viewport. Taffy places its content so
            // painting, hit testing and view measurements see the same frame.
            NodeKind::Portal { target: PortalTarget::Viewport(placement), .. } => {
                return Some(StyleRules {
                    position: Some(runtime_shared::Position::Absolute),
                    ..viewport_container_rules(*placement)
                });
            }
            NodeKind::Button { .. } => self.skin.button_defaults(),
            NodeKind::TextInput { .. } | NodeKind::TextArea { .. } => self.skin.text_input_defaults(),
            _ => return None,
        };
        (!defaults_are_empty(&defaults)).then_some(defaults)
    }

    /// Give a just-created node its default style, so an unstyled
    /// one looks right before (or without) an author `apply_style`.
    fn apply_style_defaults(&mut self, node: &WgpuNode) {
        if self.style_defaults_for(&node.borrow().kind).is_some() {
            self.apply_style_impl(node, &Rc::new(StyleRules::default()));
        }
    }

    pub(crate) fn apply_style_impl(&mut self, node: &WgpuNode, style: &Rc<StyleRules>) {
        let layout = node.borrow().layout;

        // Merge skin-supplied defaults *under* the author style for
        // primitives that ship with a look of their own: buttons, and
        // text inputs and areas. Author rules win on any field they
        // set; the default fills in the rest so an unstyled
        // `button(...)` renders as iOS-tinted text or an M3 filled-pill,
        // and an unstyled field has a border and padding, without the
        // author writing a stylesheet at all.
        let defaults = self.style_defaults_for(&node.borrow().kind);
        // `merge` semantics: any field set in `style` overrides the
        // corresponding field in `defaults`. Allocate a new Rc only when
        // defaults actually contribute something.
        let effective_style: Rc<StyleRules> = match defaults {
            Some(defaults) => Rc::new(defaults.merge(style.as_ref())),
            None => style.clone(),
        };
        let style: &Rc<StyleRules> = &effective_style;

        self.layout.set_author_style(layout, style);

        // Snapshot the colors that have transitions declared
        // *before* applying the new style. If the property's old
        // value differs from the new one, start a color tween via
        // the animator. Otherwise the value snaps as it did before.
        //
        // `had_prior_style` distinguishes the very first apply on
        // a node (no "old" value to lerp from — snap to initial)
        // from later re-applies driven by theme swap or state
        // overlay flip.
        let had_prior_style = node.borrow().style.is_some();
        let old_render = node.borrow().render.clone();
        // Where the transform is on screen now, mid-tween or not: a new
        // `transform_transition` starts from here.
        let shown_transform = node.borrow().drawn_transform(&self.animator, Instant::now());

        // A text field's line takes its font from the style too, as a
        // label's does: every other backend's native field follows the
        // author's font size, family and weight.
        let (is_text, font_size, new_render) = {
            let mut data = node.borrow_mut();
            data.render.apply(style);
            data.style = Some(style.clone());
            (
                matches!(
                    data.kind,
                    NodeKind::Text { .. }
                        | NodeKind::Button { .. }
                        | NodeKind::TextInput { .. }
                        | NodeKind::TextArea { .. }
                ),
                data.render.font_size,
                data.render.clone(),
            )
        };

        if had_prior_style {
            let now = Instant::now();
            let opacity = TweenKey::new(layout, AnimProperty::Opacity);
            match style.opacity_transition.filter(|t| t.duration_ms > 0) {
                None => self.animator.clear_scalar(opacity),
                Some(t) if old_render.opacity != new_render.opacity => {
                    self.animator.animate(
                        opacity, new_render.opacity, old_render.opacity, t.duration_ms, t.easing, now,
                    );
                }
                Some(_) => {} // An unrelated restyle leaves the fade in flight.
            }
            // A changed transform tweens over `transform_transition` from
            // where it stands on screen, or jumps without one. An
            // unchanged one leaves a tween in flight to finish.
            let target = crate::style_convert::folded_transform(&new_render);
            if target != crate::style_convert::folded_transform(&old_render) {
                let from = style.transform_transition.as_ref().map(|t| {
                    self.animator.restart(TweenKey::new(layout, AnimProperty::Transform), t.duration_ms, t.easing, now);
                    shown_transform
                });
                node.borrow_mut().transform_from = from;
            }
            maybe_animate_color(
                &mut self.animator,
                layout,
                AnimProperty::BackgroundColor,
                old_render.background.unwrap_or([0.0; 4]),
                new_render.background.unwrap_or([0.0; 4]),
                style.background_transition.as_ref(),
                now,
            );
            maybe_animate_color(
                &mut self.animator,
                layout,
                AnimProperty::TextColor,
                old_render.color,
                new_render.color,
                style.color_transition.as_ref(),
                now,
            );
            maybe_animate_color(
                &mut self.animator,
                layout,
                AnimProperty::BorderTopColor,
                old_render.border_color[0],
                new_render.border_color[0],
                style.border_top_color_transition.as_ref(),
                now,
            );
            maybe_animate_color(
                &mut self.animator,
                layout,
                AnimProperty::BorderRightColor,
                old_render.border_color[1],
                new_render.border_color[1],
                style.border_right_color_transition.as_ref(),
                now,
            );
            maybe_animate_color(
                &mut self.animator,
                layout,
                AnimProperty::BorderBottomColor,
                old_render.border_color[2],
                new_render.border_color[2],
                style.border_bottom_color_transition.as_ref(),
                now,
            );
            maybe_animate_color(
                &mut self.animator,
                layout,
                AnimProperty::BorderLeftColor,
                old_render.border_color[3],
                new_render.border_color[3],
                style.border_left_color_transition.as_ref(),
                now,
            );
            if let Some(t) = style.shadow_transition.as_ref() {
                animate_shadow(&mut self.animator, node, layout, old_render.shadow, new_render.shadow, t, now);
            }
        }

        // Position::Sticky → register against the enclosing
        // ScrollView so the render walker pins this node when
        // scrolled past the threshold. Any other Position value
        // (or `None`) deregisters so a previous Sticky →
        // {Relative, Absolute} transition cleans up its registry
        // entry. Mirrors iOS's `apply_style` sticky branch (see
        // `backend/ios/mobile/src/imp/mod.rs`). Idempotent — the
        // registry's `insert` replaces any existing entry, so a
        // re-apply with a new `top` value updates the threshold.
        //
        // We register here (post-`set_style`) rather than at
        // create-time so the lookup walks the freshly-applied
        // style. Realize fires `apply_style`
        // BEFORE the parent's `insert(parent, child)` call, so on
        // a first mount the ancestor walk won't yet find a
        // scrolling parent — the registry entry's
        // `scroll_layout` is `None` until `insert_impl`'s
        // `resolve_pending` finds it once the subtree is attached
        // under the scroll view.
        match style.position {
            Some(runtime_shared::Position::Sticky) => {
                let insets = runtime_shared::sticky::StickyInsets::from_style(style);
                // Split-borrow the registry against `layout` and
                // `scroll_view_layouts` — `register` walks Taffy parents to
                // resolve the enclosing scroll view, which would
                // otherwise alias `&mut self`.
                let WgpuBackend {
                    sticky_registry,
                    layout,
                    scroll_view_layouts,
                    ..
                } = self;
                crate::sticky::register(sticky_registry, layout, scroll_view_layouts, node, insets);
            }
            _ => {
                crate::sticky::deregister(&mut self.sticky_registry, node);
            }
        }

        if is_text {
            let mut text = self.text.borrow_mut();
            let mut fs = self.font_system.borrow_mut();
            text.set_font_size(&mut fs, layout, font_size);
            // Re-shape with the resolved font attributes. Cheap when
            // attrs haven't changed (the store's set_attrs returns
            // early on equal-attrs); the welcome's stylesheet picks
            // up `INTER` here so the headline / subtitle stop falling
            // back to the generic SansSerif.
            let attrs = crate::text::TextAttrs {
                family: new_render.font_family.clone(),
                weight: new_render.font_weight,
                style: new_render.font_style,
                align: new_render.text_align,
                line_height: new_render.line_height,
                letter_spacing: new_render.letter_spacing,
                transform: new_render.text_transform,
                max_lines: style.max_lines.map(|n| n as usize),
            };
            text.set_attrs(&mut fs, layout, attrs);
            drop(text);
            drop(fs);
            self.layout.mark_dirty(layout);
        }
        request_redraw();
    }

    pub(crate) fn create_external_impl(
        &mut self,
        type_id: std::any::TypeId,
        type_name: &'static str,
        payload: &Rc<dyn std::any::Any>,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> WgpuNode {
        use render_api::native_view::{native_parent, native_view_factory, NativeViewCx};
        // There is no backend-side External registry: third-party
        // primitives register a payload handler on the scene `Registry`
        // (`runtime_scene::Registry::register`), which dispatches BEFORE
        // reaching a backend cap. This method is reached when an SDK's
        // handler has no leg of its own for this host. If the SDK
        // registered a native-view factory for the payload and the host
        // set a parent to attach views under, the payload becomes a
        // platform view placed over the surface each frame.
        if let (Some(factory), Some(parent)) = (native_view_factory(type_id), self.native_parent.or_else(native_parent)) {
            let cx = NativeViewCx { parent, flush: Rc::new(crate::newcore::schedule_flush) };
            let view = factory(payload, &cx);
            let layout = self.layout.new_node();
            let node = new_node(NodeKind::NativeView { view: view.clone() }, layout);
            init_node_a11y(&node, a11y, PrimitiveKind::View);
            self.native_views.borrow_mut().adopt(layout, view);
            self.roots.push(node.clone());
            return node;
        }
        // Otherwise: visible text naming what is missing, so the author
        // sees it at runtime instead of an empty rect. A built-in primitive
        // this engine has not implemented reaches here through
        // `missing_primitive_placeholder` (`type_name` names it): that is
        // this backend's gap, not an SDK's, and says so.
        let msg = missing_external_message(type_id, type_name);
        self.create_text_impl(&msg, a11y)
    }

    pub(crate) fn release_external_impl(&mut self, node: &WgpuNode) {
        let data = node.borrow();
        if let NodeKind::NativeView { .. } = data.kind {
            self.native_views.borrow_mut().release(data.layout);
        }
    }
}

/// The target a portal mounts at. `Named` slots are reserved: no backend
/// keeps a slot registry yet, so a named portal mounts as a viewport
/// portal centered over the app, as on Android, and says so once in the
/// log, rather than panicking and taking the app down.
pub(crate) fn named_portal_fallback(
    target: runtime_shared::primitives::portal::PortalTarget,
) -> runtime_shared::primitives::portal::PortalTarget {
    use runtime_shared::primitives::portal::{PortalTarget, ViewportPlacement};
    match target {
        PortalTarget::Named(name) => {
            static WARNED: std::sync::Once = std::sync::Once::new();
            WARNED.call_once(|| {
                log::warn!("portal: named slot {name:?} has no registry; mounting it centered over the viewport");
            });
            PortalTarget::Viewport(ViewportPlacement::Center)
        }
        other => other,
    }
}

/// The text `create_external_impl` shows for a node it cannot build: a
/// built-in primitive the GPU engine does not implement yet
/// (`runtime_vocabulary::caps::is_missing_primitive`), or a third-party
/// payload whose SDK registered no scene handler for this host.
pub(crate) fn missing_external_message(type_id: std::any::TypeId, type_name: &str) -> String {
    if runtime_vocabulary::caps::is_missing_primitive(type_id) {
        format!("Primitive \"{type_name}\" is not implemented on the GPU backend yet")
    } else {
        format!(
            "External \"{type_name}\" not registered on wgpu \
             — the SDK leaf must register a scene handler for its payload"
        )
    }
}

#[cfg(test)]
mod missing_external_message_tests {
    use super::missing_external_message;
    use runtime_vocabulary::caps::ExternalOps;

    /// A built-in primitive the engine lacked (`virtual_grid` before this
    /// backend had a grid engine) read "External … not registered on wgpu —
    /// the SDK leaf must register a scene handler", sending the author to an
    /// SDK that does not exist. It names the backend's own gap; a
    /// third-party payload with no handler keeps the SDK message.
    #[test]
    fn regression_missing_primitive_placeholder_blamed_the_sdk_leaf() {
        let host = crate::Host::new(
            std::rc::Rc::new(crate::native_skin::NativeSkin::new(runtime_shared::Platform::MacOs)),
            runtime_shared::ColorScheme::Light,
        );
        let node = host
            .backend()
            .borrow_mut()
            .missing_primitive_placeholder("virtual_grid (this backend has no two-axis grid engine)");
        let msg = match &node.borrow().kind {
            crate::node::NodeKind::Text { content } => content.clone(),
            other => panic!("a text placeholder, got {other:?}"),
        };
        assert_eq!(
            msg,
            "Primitive \"virtual_grid (this backend has no two-axis grid engine)\" is not implemented on the GPU backend yet"
        );
        assert!(!msg.contains("SDK"), "{msg}");

        struct SomeSdkPayload;
        let msg = missing_external_message(std::any::TypeId::of::<SomeSdkPayload>(), "SomeSdkPayload");
        assert!(msg.contains("not registered on wgpu") && msg.contains("SDK leaf"), "{msg}");
    }
}

// =========================================================================
// Accessibility — node-side stash + semantics-tree construction.
// =========================================================================

/// Stash the framework's `AccessibilityProps` (and the primitive's
/// inferred default role) on a freshly-created wgpu node. Called from
/// every `create_*_impl` immediately after the `new_node` ctor so
/// the node carries its a11y state from the moment it enters the
/// tree.
///
/// The wgpu backend has no platform widget to attach a11y to, so the
/// data is kept verbatim on `NodeData` and surfaced via
/// [`WgpuBackend::dump_accessibility_tree_impl`] later. See
/// `docs/accessibility-design.md` §5.
pub(crate) fn init_node_a11y(node: &WgpuNode, a11y: &AccessibilityProps, kind: PrimitiveKind) {
    let mut data = node.borrow_mut();
    data.accessibility = a11y.clone();
    data.inferred_role = default_role(kind);
}

/// Build an [`AccessibilityNode`] subtree rooted at `node`. Walks
/// `NodeData.children` in insertion order — wgpu has no z-index
/// reordering yet, so insertion order matches the visual top-to-
/// bottom, left-to-right traversal a screen-reader expects. When
/// z-ordering lands the walk should switch to a layout-coord
/// traversal-order pass per the design doc.
///
/// Bounds are pulled fresh from Taffy on every call. `frame_of`
/// returns the **parent-relative** rect; the host shell is
/// responsible for accumulating origins (it owns the
/// surface-to-platform coordinate transform). Returning local rects
/// matches what `frame_impl` already exposes.
///
/// Node id is the pointer address of the `Rc<RefCell<NodeData>>`. It
/// is stable for the node's lifetime (the Rc is never reallocated
/// once `create_*` returns) and unique across live nodes (no two
/// distinct `Rc`s share an address). Drops + new allocations may
/// reuse the address, but the host shell diffs per layout-commit
/// against the **current** tree; an id collision can only happen
/// when the old node is already gone from the tree.
///
/// A styled text with link runs gets one `Link` child per run per line it
/// wraps onto, labelled with the run's words and placed over its glyphs,
/// so a screen reader finds each link as its own element. Its id is the
/// text's id with the span index (plus one) in the bits above 48, which no
/// user-space address reaches.
fn build_a11y_node(layout: &LayoutTree, text: &TextStore, node: &WgpuNode) -> AccessibilityNode {
    let frame = layout.frame_of(node.borrow().layout);
    let (mut props, role, words, children) = {
        let data = node.borrow();
        let role = data
            .accessibility
            .role
            .or(data.inferred_role)
            .unwrap_or(Role::Group);
        let children: Vec<WgpuNode> = data.children.clone();
        let words = match &data.kind {
            NodeKind::Text { content } => Some(content.clone()),
            NodeKind::Button { label, .. } => Some(label.clone()),
            _ => None,
        };
        (data.accessibility.clone(), role, words, children)
    };
    let id = Rc::as_ptr(node) as usize as u64;
    // A `display: none` subtree leaves the accessibility tree, as it
    // leaves the page (`node::is_display_none`).
    let children: Vec<AccessibilityNode> = children
        .iter()
        .filter(|child| !crate::node::is_display_none(child))
        .map(|child| build_a11y_node(layout, text, child))
        .chain(link_a11y_nodes(layout, text, node, id))
        .collect();
    // With no label from the author, a text is named by its words and a
    // control by what it holds.
    if props.label.as_deref().is_none_or(str::is_empty) {
        props.label = words.or_else(|| role.reads_as_one_element().then(|| content_name(&children)).flatten());
    }
    AccessibilityNode {
        id,
        props,
        role,
        bounds: AccessibilityRect {
            x: frame.x,
            y: frame.y,
            width: frame.width,
            height: frame.height,
        },
        children,
    }
}

/// The name an unlabelled control takes from the nodes in it. AccessKit's own
/// fallback reads only `Label` and `Image` nodes under a few roles, and a
/// `text` is a `Paragraph` to it.
fn content_name(children: &[AccessibilityNode]) -> Option<String> {
    fn collect(nodes: &[AccessibilityNode], names: &mut Vec<String>) {
        for node in nodes.iter().filter(|node| !node.props.hidden) {
            match node.props.label.as_ref().filter(|label| !label.is_empty()) {
                Some(label) => names.push(label.clone()),
                None => collect(&node.children, names),
            }
        }
    }
    let mut names = Vec::new();
    collect(children, &mut names);
    runtime_shared::accessibility::name_from_content(names)
}

/// The `Link` children [`build_a11y_node`] gives a styled text's link runs.
fn link_a11y_nodes(layout: &LayoutTree, text: &TextStore, node: &WgpuNode, id: u64) -> Vec<AccessibilityNode> {
    let data = node.borrow();
    if data.link_handler.is_none() {
        return Vec::new();
    }
    let content = layout.content_box_of(data.layout);
    text.link_rects(data.layout)
        .into_iter()
        .map(|(span, [x, y, w, h])| AccessibilityNode {
            id: id | ((span as u64 + 1) << 48),
            props: AccessibilityProps {
                label: text.span_text(data.layout, span).map(str::to_string),
                ..Default::default()
            },
            role: Role::Link,
            bounds: AccessibilityRect { x: content.x + x, y: content.y + y, width: w, height: h },
            children: Vec::new(),
        })
        .collect()
}

// =========================================================================
// Global self-handle — lets the framework's animation subscribers
// (`AnimatedValue` bindings) reach the backend from outside the
// backend borrow window. Same shape as iOS's `IOS_BACKEND_SELF`:
// thread-local Weak to the outer `Rc<RefCell<WgpuBackend>>` set once
// at backend construction.
// =========================================================================

thread_local! {
    static WGPU_BACKEND_SELF: std::cell::RefCell<Option<std::rc::Weak<RefCell<WgpuBackend>>>> =
        const { std::cell::RefCell::new(None) };
}

/// Install the backend's self-reference. The wgpu host (`Host::new`)
/// calls this once after wrapping the backend in `Rc<RefCell<>>`.
/// Subsequent calls overwrite the previous install — the most recent
/// host wins, which matches the single-active-host assumption the
/// renderer already makes (one global scheduler hook, one global skin).
pub fn install_global_self(weak: std::rc::Weak<RefCell<WgpuBackend>>) {
    WGPU_BACKEND_SELF.with(|s| {
        *s.borrow_mut() = Some(weak);
    });
}

/// Clone-out the currently-installed Weak, if any. Used internally by
/// the `*Ops` handles to reach the backend's Taffy state from the
/// type-erased side.
pub(crate) fn global_self() -> Option<std::rc::Weak<RefCell<WgpuBackend>>> {
    WGPU_BACKEND_SELF.with(|s| s.borrow().clone())
}

/// Give keyboard focus to `next` (or to nothing) and tell everything
/// that hears it: the field that lost focus and the one that gained it,
/// through their `focus_handler`s, then the focus-within handlers
/// (`view` / `pressable` `on_focus`) on the containers focus left and
/// entered. This is the one way focus changes, whatever moved it (a
/// press, Escape, a field going inert, a handle's `focus()` / `blur()`).
///
/// Focus-within follows web's `focusout` / `focusin`: a container whose
/// subtree holds both the old and the new field hears nothing, the
/// leaving side hears `false` innermost first, the entering side `true`
/// outermost first. The chain stops at the field's overlay layer, as a
/// web portal's content is mounted under `<body>` and its author-side
/// ancestors never see its focus.
///
/// Every handler runs with the backend unborrowed: they are author code
/// and may move focus again (a combobox opening as a sheet blurs its
/// field), which comes back through here. Returns `false`, changing
/// nothing, when the backend is already mutably borrowed.
///
/// No veto here: moving to another field always transfers focus, and a
/// field going inert must drop it. A dismiss to nothing that the field's
/// `on_blur` may refuse goes through [`dismiss_focus`].
pub(crate) fn move_focus(backend: &RefCell<WgpuBackend>, next: Option<WgpuNode>) -> bool {
    let Ok(mut b) = backend.try_borrow_mut() else { return false };
    if b.focused_input.as_ref().map(Rc::as_ptr) == next.as_ref().map(Rc::as_ptr) {
        return true;
    }
    let gained = next.as_ref().map(|n| focus_chain(&b.roots, n)).unwrap_or_default();
    let lost: Vec<WgpuNode> = std::mem::replace(&mut b.focus_chain, gained.iter().map(Rc::downgrade).collect())
        .iter()
        .filter_map(std::rc::Weak::upgrade)
        .collect();
    let previous = std::mem::replace(&mut b.focused_input, next.clone());
    // Focus arriving anywhere makes its selection the current one: a
    // read-only selection goes, as a page's does when a field is focused.
    if next.is_some() {
        b.set_text_selection(None);
    }
    drop(b);
    // Focus leaving a field ends its input method composition: the marked
    // text stays, as a browser's does on blur.
    if let Some(prev) = &previous {
        if let NodeKind::TextInput { edit, .. } | NodeKind::TextArea { edit, .. } = &mut prev.borrow_mut().kind {
            edit.end_composition();
        }
    }
    let in_chain = |chain: &[WgpuNode], n: &WgpuNode| chain.iter().any(|c| Rc::ptr_eq(c, n));
    let within = |n: &WgpuNode| n.borrow().focus_within_handler.clone();
    let handler = |n: &WgpuNode| n.borrow().focus_handler.clone();
    if let Some(blur) = previous.as_ref().and_then(handler) {
        blur(false);
    }
    for left in lost.iter().rev().filter(|n| !in_chain(&gained, n)) {
        if let Some(h) = within(left) {
            h(false);
        }
    }
    // Unless a blur handler already moved focus on.
    let still = || backend.try_borrow().is_ok_and(|b| b.focused_input.as_ref().map(Rc::as_ptr) == next.as_ref().map(Rc::as_ptr));
    if still() {
        if let Some(focus) = next.as_ref().and_then(handler) {
            focus(true);
        }
        for entered in gained.iter().filter(|n| !in_chain(&lost, n)) {
            if !still() {
                break;
            }
            if let Some(h) = within(entered) {
                h(true);
            }
        }
    }
    crate::scheduler::request_redraw();
    true
}

/// Drop keyboard focus to nothing, as a dismiss: a press outside the
/// field, Escape, or the field handle's `blur()`. The focused field's
/// cancelable `on_blur` is asked first, and `BlurOutcome::Keep` leaves
/// it focused with its caret, matching AppKit's outside-click and
/// `blur()` veto and web's re-`focus()`. Returns whether focus dropped.
/// Take keyboard focus from the field inside `container` that holds it,
/// firing its blur as a user's blur would and handing focus to nothing
/// (`PortalOps::portal_focus_release`). No-op when focus is elsewhere.
/// A user's blur, so it goes through [`dismiss_focus`] and the field's
/// `on_blur` may keep focus, as the web's `blur()` and AppKit's resign do
/// on the other backends.
pub(crate) fn release_focus_within(backend: &RefCell<WgpuBackend>, container: &WgpuNode) -> bool {
    fn contains(node: &WgpuNode, target: &WgpuNode) -> bool {
        node.borrow().children.iter().any(|c| Rc::ptr_eq(c, target) || contains(c, target))
    }
    let focused = backend.try_borrow().ok().and_then(|b| b.focused_input.clone());
    match focused {
        Some(field) if contains(container, &field) => dismiss_focus(backend),
        _ => false,
    }
}

pub(crate) fn dismiss_focus(backend: &RefCell<WgpuBackend>) -> bool {
    let Some(field) = backend.try_borrow().ok().and_then(|b| b.focused_input.clone()) else {
        return false;
    };
    // Cloned out: the handler is author code and may reach the backend.
    let ask = field.borrow().blur_handler.clone();
    if let Some(ask) = ask {
        if ask() == runtime_shared::primitives::text_input::BlurOutcome::Keep {
            crate::scheduler::request_redraw();
            return false;
        }
        // The handler moved focus itself: that move stands.
        let same = backend.try_borrow().is_ok_and(|b| b.focused_input.as_ref().is_some_and(|f| Rc::ptr_eq(f, &field)));
        if !same {
            return false;
        }
    }
    move_focus(backend, None)
}

/// A handle's `focus()` on a text field, attach-safe as on every backend
/// (the `TextInputOps::focus` contract): a field in the mounted tree
/// takes focus now; one realize hasn't inserted yet takes it when an
/// attach (`insert`, `finish`) makes it reachable. The latest request
/// wins and `blur()` cancels a pending one ([`PendingFocus`]), so when
/// several `autofocus` fields mount together only the last one focuses,
/// and its focus-within ancestors hear it (the chain is computed once
/// it is in the tree).
///
/// [`PendingFocus`]: runtime_shared::primitives::text_input::PendingFocus
pub(crate) fn request_focus(backend: &RefCell<WgpuBackend>, node: WgpuNode) {
    use runtime_shared::primitives::text_input::FocusRequest;
    let req = {
        let Ok(mut b) = backend.try_borrow_mut() else { return };
        let attached = b.is_attached(&node);
        let req = b.pending_focus.request(node, attached);
        if matches!(req, FocusRequest::Deferred) {
            // The common case, realize inserting the subtree later in the
            // same flush, is caught by the attach hooks; this drain covers
            // a field that was attached by the time the request landed.
            b.queue_pending_focus();
        }
        req
    };
    if let FocusRequest::Now(n) = req {
        move_focus(backend, Some(n));
    }
}

/// A `blur()` on `node`: drop its pending focus, if it has one.
pub(crate) fn cancel_pending_focus(backend: &mut WgpuBackend, node: &WgpuNode) {
    backend.pending_focus.cancel(|p| Rc::ptr_eq(p, node));
}

/// Focus the pending field if an attach has put it in the mounted tree;
/// otherwise it keeps waiting. Runs as a microtask queued by
/// [`WgpuBackend::queue_pending_focus`].
fn drain_pending_focus() {
    let Some(rc) = global_self().and_then(|w| w.upgrade()) else { return };
    let ready = {
        let Ok(mut b) = rc.try_borrow_mut() else { return };
        b.pending_focus_queued = false;
        let b = &mut *b;
        let root = b.mounted_root.as_ref();
        b.pending_focus.take_attached(|n| reaches(root, n))
    };
    // A field that went inert while it waited is skipped, as `focus()`
    // on a disabled field is.
    if let Some(n) = ready.filter(|n| !n.borrow().disabled) {
        move_focus(&rc, Some(n));
    }
}

/// Whether `target` is `root` or one of its descendants.
fn reaches(root: Option<&WgpuNode>, target: &WgpuNode) -> bool {
    fn walk(node: &WgpuNode, target: &WgpuNode) -> bool {
        Rc::ptr_eq(node, target) || node.borrow().children.iter().any(|c| walk(c, target))
    }
    root.is_some_and(|r| walk(r, target))
}

/// `target` and its ancestors, outermost first, up to and including the
/// nearest portal (an overlay layer: its content's author-side ancestors
/// don't hear its focus, as on web where a portal mounts under
/// `<body>`). Empty when `target` is in no tree under `roots`. The engine
/// keeps no parent links, so this walks down from the roots; it runs
/// once per focus change.
pub(crate) fn focus_chain(roots: &[WgpuNode], target: &WgpuNode) -> Vec<WgpuNode> {
    fn walk(node: &WgpuNode, target: &WgpuNode, path: &mut Vec<WgpuNode>) -> bool {
        path.push(node.clone());
        if Rc::ptr_eq(node, target) {
            return true;
        }
        let children = node.borrow().children.clone();
        if children.iter().any(|c| walk(c, target, path)) {
            return true;
        }
        path.pop();
        false
    }
    let mut path = Vec::new();
    if !roots.iter().any(|r| walk(r, target, &mut path)) {
        return Vec::new();
    }
    if let Some(i) = path.iter().rposition(|n| matches!(n.borrow().kind, crate::node::NodeKind::Portal { .. })) {
        path.drain(..i);
    }
    path
}

/// Push a scalar animation property update to `node` through the
/// installed global backend. Cross-platform animation subscribers
/// call this when they detect a wgpu node handle. Same shape as
/// `backend_ios::set_animated_f32`.
///
/// Quietly no-ops if no backend has been installed (pre-render), the
/// install has been dropped (post-teardown), or the backend is
/// already borrowed (an in-flight Rust call will see the new value
/// at its next frame — no harm done).
pub fn set_animated_f32(
    node: &crate::node::WgpuNode,
    prop: runtime_shared::animation::AnimProp,
    value: f32,
) {
    let Some(weak) = global_self() else { return };
    let Some(rc) = weak.upgrade() else { return };
    if let Ok(mut b) = rc.try_borrow_mut() {
        b.set_animated_f32_impl(node, prop, value);
    };
}

/// Install a keyframe loop on `node` through the installed backend
/// (see [`WgpuBackend::install_keyframe_animation_impl`]). `false` when no
/// backend is reachable.
pub(crate) fn install_keyframe_animation(
    node: &crate::node::WgpuNode,
    prop: runtime_shared::animation::AnimProp,
    keyframes: &[(f32, f32)],
    duration_ms: u32,
    repeat_forever: bool,
    autoreverse: bool,
) -> bool {
    let Some(rc) = global_self().and_then(|w| w.upgrade()) else { return false };
    let Ok(mut b) = rc.try_borrow_mut() else { return false };
    b.install_keyframe_animation_impl(node, prop, keyframes, duration_ms, repeat_forever, autoreverse)
}

/// Color-family counterpart of [`set_animated_f32`].
pub fn set_animated_color(
    node: &crate::node::WgpuNode,
    prop: runtime_shared::animation::AnimProp,
    value: [f32; 4],
) {
    let Some(weak) = global_self() else { return };
    let Some(rc) = weak.upgrade() else { return };
    if let Ok(mut b) = rc.try_borrow_mut() {
        b.set_animated_color_impl(node, prop, value);
    };
}

/// `GraphicsOps` impl for wgpu. Unit struct that lets
/// `make_graphics_handle` hand a `&'static dyn GraphicsOps`
/// reference back through the framework's `GraphicsHandle`. No
/// imperative ops today; future host→author commands (resize
/// hints, capture-frame) would land here.
struct WgpuGraphicsOps;
impl runtime_shared::primitives::graphics::GraphicsOps for WgpuGraphicsOps {}

/// Install a per-frame draw closure on a `GraphicsHandle`'s
/// node. The handle must be obtained from
/// `runtime_shared::primitives::graphics::graphics(...).bind(ref)`
/// + the framework's `Ref<GraphicsHandle>::get()` after mount.
///
/// The closure is invoked from the renderer's pre-pass each
/// frame with a [`GraphicsFrame`] holding the shared
/// `wgpu::Device` / `Queue`, the node's offscreen texture
/// and its view, the pixel scale, and the elapsed time since
/// the node was created. The device meets the WebGPU default
/// limits when the adapter does ([`crate::device_limits`]); a
/// drawer that needs them checks [`crate::meets_webgpu_defaults`].
/// The
/// closure encodes draw calls against `frame.encoder` and
/// returns — the host owns the queue submit and composites the
/// resulting texture into the main UI walk.
///
/// Calling this on a non-`Graphics` handle (or a `GraphicsHandle`
/// produced by a different backend's `make_graphics_handle`) is a
/// no-op — the downcast silently fails. Calling it twice
/// replaces the previously-installed drawer (the replaced closure
/// drops at end-of-statement).
pub fn register_graphics_drawer(
    handle: &runtime_shared::primitives::graphics::GraphicsHandle,
    drawer: crate::node::GraphicsDrawer,
) {
    let Some(wgpu_node) = handle.node().downcast_ref::<WgpuNode>() else {
        return;
    };
    if let NodeKind::Graphics { drawer: slot, .. } = &wgpu_node.borrow().kind {
        *slot.borrow_mut() = Some(drawer);
        request_redraw();
    }
}

// Mounting a drawer: the framework's `graphics(..)` primitive bound to
// a `Ref<GraphicsHandle>`, plus a [`register_graphics_drawer`] call once
// the handle arrives.

/// Start a color tween for `property` on `node` if the supplied
/// transition spec exists and the value actually changed. No-op
/// otherwise (the new value already lives in `RenderStyle` and
/// will be sampled as the fallback).
fn maybe_animate_color(
    animator: &mut Animator,
    node: LayoutNode,
    property: AnimProperty,
    old_value: [f32; 4],
    new_value: [f32; 4],
    transition: Option<&runtime_shared::Transition>,
    now: Instant,
) {
    let Some(t) = transition else { return };
    animator.animate_color(
        TweenKey::new(node, property),
        new_value,
        old_value,
        t.duration_ms,
        t.easing,
        now,
    );
}

/// Tween a box shadow's color across one apply, the way CSS
/// `transition: box-shadow` does, which interpolates `none` as a
/// transparent shadow:
///
/// - kept: from the on-screen (sampled) color to the new one;
/// - added: from the new color at zero alpha, so a hover glow grows in;
/// - dropped: the old geometry is put back with a transparent rest color
///   and tweens out to it, so the glow fades rather than vanishing.
///
/// The from-value is SAMPLED, not the old rest value, so a hover that
/// leaves mid-fade reverses from where the glow is on screen.
fn animate_shadow(
    animator: &mut Animator,
    node: &WgpuNode,
    layout: LayoutNode,
    old: Option<crate::style_convert::ResolvedShadow>,
    new: Option<crate::style_convert::ResolvedShadow>,
    transition: &runtime_shared::Transition,
    now: Instant,
) {
    let clear = |c: [f32; 4]| [c[0], c[1], c[2], 0.0];
    let key = TweenKey::new(layout, AnimProperty::ShadowColor);
    let (from_rest, to) = match (old, new) {
        (Some(o), Some(n)) => (o.color, n.color),
        (None, Some(n)) => (clear(n.color), n.color),
        (Some(o), None) => {
            let faded = clear(o.color);
            node.borrow_mut().render.shadow =
                Some(crate::style_convert::ResolvedShadow { color: faded, ..o });
            (o.color, faded)
        }
        (None, None) => return,
    };
    let from = animator.sample_color(key, from_rest, now);
    maybe_animate_color(animator, layout, AnimProperty::ShadowColor, from, to, Some(transition), now);
}

/// Cheap check used to short-circuit the `defaults.merge(...)` +
/// `Rc::new` allocation when the skin returns no defaults. A
/// proper `StyleRules::is_empty()` would be nicer but every field
/// is `Option<_>` so a per-field scan would balloon; covering the
/// handful of fields skins actually set keeps this hot path tight.
fn defaults_are_empty(r: &StyleRules) -> bool {
    r.background.is_none()
        && r.color.is_none()
        && r.font_size.is_none()
        && r.font_weight.is_none()
        && r.padding_top.is_none()
        && r.padding_right.is_none()
        && r.padding_bottom.is_none()
        && r.padding_left.is_none()
        && r.border_top_left_radius.is_none()
        && r.border_top_right_radius.is_none()
        && r.border_bottom_left_radius.is_none()
        && r.border_bottom_right_radius.is_none()
}

pub(crate) fn drop_subtree(
    layout: &mut LayoutTree,
    text: &Rc<RefCell<TextStore>>,
    animator: &mut Animator,
    spinner_count: &mut u32,
    sticky_registry: &mut crate::sticky::StickyRegistry,
    scroll_view_layouts: &mut crate::sticky::ScrollViewLayouts,
    released_graphics: &mut Vec<runtime_layout::LayoutNode>,
    node: &WgpuNode,
) {
    let mut children: Vec<WgpuNode> = node.borrow().children.clone();
    // A list's spacer and filler cells are its own nodes, in its grid
    // only while the window needs them: free them with it.
    if let NodeKind::Virtualizer { state, .. } = &node.borrow().kind {
        children.extend(state.borrow().grid_nodes());
    }
    for child in &children {
        drop_subtree(
            layout,
            text,
            animator,
            spinner_count,
            sticky_registry,
            scroll_view_layouts,
            released_graphics,
            child,
        );
    }
    let id = node.borrow().layout;
    // Once per node: a subtree released twice (its own release, then an
    // ancestor's) must not free a slot Taffy may have handed out again.
    if layout.is_dropped(id) {
        return;
    }
    // Taffy recycles freed ids — a stale entry would make a later node
    // at the same slot read as a scroll ancestor.
    scroll_view_layouts.remove(&id);
    if matches!(node.borrow().kind, NodeKind::ActivityIndicator { .. }) {
        *spinner_count = spinner_count.saturating_sub(1);
    }
    // A drawer can own a lot of GPU memory (a canvas-vello renderer holds
    // ~165 MB), and the node can outlive its release in a handle or closure
    // someone kept: drop the drawer now, and have the renderer free the
    // node's offscreen target on its next frame (#3618).
    if let NodeKind::Graphics { drawer, .. } = &node.borrow().kind {
        drop(drawer.borrow_mut().take());
        released_graphics.push(id);
    }
    // Drop the sticky registry entry (if any). Sticky entries
    // hold a layout-id pair (`child_layout` + `scroll_layout`)
    // that are about to be removed from Taffy below; leaving the
    // entry behind would have `refresh_layout_positions` read
    // stale slots on the next layout pass.
    let node_key = Rc::as_ptr(node) as usize;
    crate::sticky::deregister_by_ptr(sticky_registry, node_key);
    text.borrow_mut().remove(id);
    animator.drop_node(id);
    layout.remove_node(id);
    // Header title buffer + its free-standing layout key live
    // outside the Taffy parent chain — clean them up explicitly
    // so dropping a popped screen doesn't leak a glyph buffer.
    if let Some(title_id) = node.borrow().screen_title_layout {
        text.borrow_mut().remove(title_id);
        layout.remove_node(title_id);
    }
}

/// `NodeData.style` is held even though only `render` is read on
/// the hot path — future state-overlay / transition passes will
/// re-derive from `style` without re-allocating.
const _: fn() = || {
    let _: fn(&NodeData) -> Option<&Rc<StyleRules>> = |n| n.style.as_ref();
};

/// Hand the framework's current safe-area insets for the opted-in
/// `sides` to the layout tree as the node's safe-area layer
/// (`LayoutTree::set_safe_area_extra`), as the UIKit and Android
/// backends do. The layer is kept apart from the author's padding, so:
/// - an author style applied later (a deferred first apply, a theme or
///   state re-apply) recombines with the inset rather than replacing it;
/// - a `keyboard_avoiding_view`'s keyboard padding collapses a bottom
///   inset the keyboard covers, so the content sits on the keyboard
///   without a home-indicator-sized gap.
fn apply_safe_area_to_node(layout: &mut LayoutTree, node: &WgpuNode, sides: runtime_shared::SafeAreaSides) {
    use runtime_shared::SafeAreaSides;
    let insets = runtime_shared::safe_area_insets().get();
    let side = |flag: SafeAreaSides, inset: f32| if sides.contains(flag) { inset } else { 0.0 };
    let id = node.borrow().layout;
    layout.set_safe_area_extra(
        id,
        side(SafeAreaSides::TOP, insets.top),
        side(SafeAreaSides::RIGHT, insets.right),
        side(SafeAreaSides::BOTTOM, insets.bottom),
        side(SafeAreaSides::LEFT, insets.left),
    );
    layout.mark_dirty(id);
}

/// Stub: navigator transitions are not supported on this backend.
/// Returns `false` so the host's
/// tick loop doesn't keep redrawing.
pub(crate) fn tick_nav_transitions(_backend: &Rc<RefCell<WgpuBackend>>, _now: Instant) -> bool {
    false
}

/// Stub: drawer animations are not supported on this backend yet.
/// See [`tick_nav_transitions`] for context.
pub(crate) fn drawer_anim_alive(_backend: &Rc<RefCell<WgpuBackend>>) -> bool {
    false
}

/// Capture the four presence-animatable values currently rendered
/// for `node`. Reads from `AnimatedOverrides` and falls back to each
/// property's identity (1.0 / 0.0 / 1.0) when no override is active.
///
/// Used by `apply_presence` to establish the `from` end of a tween,
/// so a mid-animation reversal lerps from the currently-visible
/// state rather than the start state of the cancelled tween.
fn read_presence_state(node: &WgpuNode) -> PresenceSnapshot {
    let data = node.borrow();
    let av = data.animated.as_deref();
    PresenceSnapshot {
        opacity: av.and_then(|a| a.opacity).unwrap_or(1.0),
        translate_x: av.and_then(|a| a.translate_x).unwrap_or(0.0),
        translate_y: av.and_then(|a| a.translate_y).unwrap_or(0.0),
        // Read scale from the X axis — `apply_presence` always
        // writes both axes from a single `state.scale`, so reading
        // either is equivalent. Authors who set scale_x/scale_y
        // independently via `set_animated_f32` will see the X axis
        // as "the" presence scale at the next reversal; that's
        // acceptable because the presence API exposes only uniform
        // scale (per `PresenceState`'s field shape).
        scale: av.and_then(|a| a.scale_x).unwrap_or(1.0),
    }
}

/// Resolve a `PresenceState` against the current rendered state to
/// produce a concrete `PresenceSnapshot` target. `None` fields in
/// the input pull from the identity values, NOT from `current` —
/// this matches the web leaf's behavior of "fields not declared on
/// `state` snap back to rest" (web clears the inline `style`
/// property, which reveals the stylesheet rest value).
fn resolve_presence_target(
    state: runtime_shared::primitives::presence::PresenceState,
    _current: PresenceSnapshot,
) -> PresenceSnapshot {
    let rest = PresenceSnapshot::rest();
    PresenceSnapshot {
        opacity: state.opacity.unwrap_or(rest.opacity),
        translate_x: state.translate_x.unwrap_or(rest.translate_x),
        translate_y: state.translate_y.unwrap_or(rest.translate_y),
        scale: state.scale.unwrap_or(rest.scale),
    }
}

/// Write a presence target snapshot to `node`'s AnimatedOverrides.
/// Honors the original `PresenceState`'s `Option` shape: fields
/// declared by the author get the resolved target value; fields
/// the author left as `None` are cleared back to `None` on the
/// override so the renderer falls through to the stylesheet rest
/// value (identical to the web leaf's `style.remove_property`).
fn write_presence_overrides(
    node: &WgpuNode,
    state: &runtime_shared::primitives::presence::PresenceState,
    target: PresenceSnapshot,
) {
    let mut data = node.borrow_mut();
    let ov = data
        .animated
        .get_or_insert_with(|| Box::new(crate::node::AnimatedOverrides::default()));
    ov.opacity = state.opacity.map(|_| target.opacity);
    ov.translate_x = state.translate_x.map(|_| target.translate_x);
    ov.translate_y = state.translate_y.map(|_| target.translate_y);
    if state.scale.is_some() {
        ov.scale_x = Some(target.scale);
        ov.scale_y = Some(target.scale);
    } else {
        ov.scale_x = None;
        ov.scale_y = None;
    }
}

/// Per-frame interpolation step for active presence tweens. Returns
/// `true` while any tween is still alive so the host's render loop
/// keeps requesting redraws.
///
/// Called from [`crate::host::Host::tick`] before navigator
/// transitions and momentum scrolling, so the per-tween writes are
/// composited into the frame the host is about to submit.
pub(crate) fn tick_presence_tweens(backend: &Rc<RefCell<WgpuBackend>>, now: Instant) -> bool {
    let b = backend.borrow();
    if b.presence_tweens.is_empty() {
        return false;
    }
    let mut done: Vec<usize> = Vec::new();
    // Collect node + interpolated values first; we need to release
    // the outer borrow on `b.presence_tweens` before reaching into
    // each node's RefCell (a node can't be borrowed mutably while we
    // also hold an immutable borrow on the tween map's iterator).
    let mut updates: Vec<(WgpuNode, PresenceSnapshot, bool)> =
        Vec::with_capacity(b.presence_tweens.len());
    for (key, tween) in b.presence_tweens.iter() {
        let elapsed = now.saturating_duration_since(tween.started);
        let raw_t = if tween.duration.is_zero() {
            1.0
        } else {
            (elapsed.as_secs_f32() / tween.duration.as_secs_f32()).clamp(0.0, 1.0)
        };
        let t = runtime_shared::animation::apply_easing(raw_t, tween.easing);
        let sample = PresenceSnapshot {
            opacity: lerp(tween.from.opacity, tween.to.opacity, t),
            translate_x: lerp(tween.from.translate_x, tween.to.translate_x, t),
            translate_y: lerp(tween.from.translate_y, tween.to.translate_y, t),
            scale: lerp(tween.from.scale, tween.to.scale, t),
        };
        let finished = elapsed >= tween.duration;
        if finished {
            done.push(*key);
        }
        updates.push((tween.node.clone(), sample, finished));
    }
    drop(b);

    for (node, sample, finished) in updates {
        let mut data = node.borrow_mut();
        let ov = data
            .animated
            .get_or_insert_with(|| Box::new(crate::node::AnimatedOverrides::default()));
        ov.opacity = Some(sample.opacity);
        ov.translate_x = Some(sample.translate_x);
        ov.translate_y = Some(sample.translate_y);
        ov.scale_x = Some(sample.scale);
        ov.scale_y = Some(sample.scale);
        // On the final tick, clear overrides whose `to` matches the
        // rest identity. Without this, a presence-driven exit would
        // leave permanent `opacity = 1.0` / `translate = 0` writes
        // that block subsequent stylesheet-driven changes from
        // taking effect (the override always wins). Match what the
        // web leaf does: at rest, remove the inline property so the
        // node falls through to the stylesheet.
        if finished {
            if (sample.opacity - 1.0).abs() < f32::EPSILON {
                ov.opacity = None;
            }
            if sample.translate_x.abs() < f32::EPSILON {
                ov.translate_x = None;
            }
            if sample.translate_y.abs() < f32::EPSILON {
                ov.translate_y = None;
            }
            if (sample.scale - 1.0).abs() < f32::EPSILON {
                ov.scale_x = None;
                ov.scale_y = None;
            }
        }
    }

    let mut b = backend.borrow_mut();
    for key in done {
        b.presence_tweens.remove(&key);
    }
    !b.presence_tweens.is_empty()
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

// ---------------------------------------------------------------------------
// Accessibility tests — `docs/accessibility-design.md` §5.
//
// Exercise the parallel-semantics-tree contract end-to-end at the
// backend layer:
//
// 1. `create_*` stashes `AccessibilityProps` + the inferred role on
//    each node.
// 2. `insert` keeps the parent→child relationship in sync.
// 3. `dump_accessibility_tree` materialises an `AccessibilityTree`
//    that matches the visual tree (root + children, roles, labels,
//    bounds from Taffy).
// 4. `update_accessibility` swaps a node's prop bag and the next
//    dump reflects the change.
// 5. `announce_for_accessibility` queues one-shot announcements that
//    `drain_pending_announcements` returns in order, exactly once.
// ---------------------------------------------------------------------------

fn activity_indicator_diameter(size: ActivityIndicatorSize) -> f32 {
    match size {
        ActivityIndicatorSize::Small => ACTIVITY_INDICATOR_SMALL_SIZE,
        ActivityIndicatorSize::Large => ACTIVITY_INDICATOR_LARGE_SIZE,
    }
}

#[cfg(test)]
pub(crate) mod a11y_tests {
    use super::*;
    use runtime_shared::accessibility::{
        AccessibilityProps, AccessibilityTraits, LiveRegionPriority, Role,
    };
    use runtime_shared::{ColorScheme, Length, Tokenized};

    /// Standalone `Painter` for headless accessibility tests. Implements
    /// the full trait surface with no-op paints — the a11y tests
    /// never enter the renderer, so the visual paths are dead code
    /// at this scope. Kept local rather than pulled into a shared
    /// helper because `host::tests` carries its own (stale) test-skin
    /// and unifying them would entangle two unrelated changes.
    struct TestPainter;
    impl crate::painter::Painter for TestPainter {
        fn keyboard_rows(&self) -> Vec<Vec<crate::keyboard::KeySpec>> {
            Vec::new()
        }
        fn keyboard_layout_metrics(&self) -> crate::keyboard::LayoutMetrics {
            crate::keyboard::LayoutMetrics {
                key_gap: 0.0,
                row_gap: 0.0,
                side_margin: 0.0,
                vert_margin: 0.0,
            }
        }
        fn paint_keyboard<'a>(
            &self,
            _keyboard_rect: (f32, f32, f32, f32),
            _laid_keys: &[crate::keyboard::LaidKey],
            _pressed_label: Option<&'static str>,
            _glyphs: &'a std::collections::HashMap<&'static str, render_text::Buffer>,
            _rects: &mut Vec<crate::pipeline::Instance>,
            _texts: &mut Vec<crate::text::StagedText<'a>>,
        ) {
        }
        fn paint_navigator_header<'a, 'b>(
            &self,
            _rect: (f32, f32, f32, f32),
            _chrome: crate::painter::NavigatorHeaderChrome<'a, 'b>,
            _rects: &mut Vec<crate::pipeline::Instance>,
            _texts: &mut Vec<crate::text::StagedText<'a>>,
            _hit_regions: &mut Vec<crate::painter::NavigatorHeaderHit>,
        ) {
        }
    }

    pub(crate) fn make_backend() -> WgpuBackend {
        let text = Rc::new(RefCell::new(crate::text::TextStore::new()));
        let fs = Rc::new(RefCell::new(render_text::FontSystem::new()));
        WgpuBackend::new(text, fs, ColorScheme::Light, Rc::new(TestPainter))
    }

    /// `insert_at` is the keyed reconciler's move (idealyst #3104): the
    /// node list and the layout tree must take the same order, with DOM
    /// `insertBefore` semantics for a child already mounted.
    #[test]
    fn insert_at_moves_a_child_in_the_node_list_and_the_layout_alike() {
        let mut b = make_backend();
        let mut parent = b.create_view_impl(&Default::default());
        let kids: Vec<WgpuNode> = (0..3).map(|_| b.create_view_impl(&Default::default())).collect();
        for k in &kids {
            b.insert_impl(&mut parent, k.clone());
        }
        let order = |b: &WgpuBackend, parent: &WgpuNode| -> (Vec<usize>, Vec<usize>) {
            let index_of = |n: &WgpuNode| kids.iter().position(|k| Rc::ptr_eq(k, n)).unwrap();
            let nodes = parent.borrow().children.iter().map(index_of).collect();
            let layouts = b
                .layout
                .children_of(parent.borrow().layout)
                .iter()
                .map(|l| kids.iter().position(|k| k.borrow().layout == *l).unwrap())
                .collect();
            (nodes, layouts)
        };
        assert_eq!(order(&b, &parent), (vec![0, 1, 2], vec![0, 1, 2]));
        // Move the last to the front.
        b.insert_at_impl(&mut parent, kids[2].clone(), 0);
        assert_eq!(order(&b, &parent), (vec![2, 0, 1], vec![2, 0, 1]));
        // Move the first before the one at index 2 (insertBefore: lands
        // before node 1, resolved before the move).
        b.insert_at_impl(&mut parent, kids[2].clone(), 2);
        assert_eq!(order(&b, &parent), (vec![0, 2, 1], vec![0, 2, 1]));
        // An index past the end appends; inserting before itself is a no-op.
        b.insert_at_impl(&mut parent, kids[0].clone(), 9);
        assert_eq!(order(&b, &parent), (vec![2, 1, 0], vec![2, 1, 0]));
        b.insert_at_impl(&mut parent, kids[1].clone(), 1);
        assert_eq!(order(&b, &parent), (vec![2, 1, 0], vec![2, 1, 0]));
        // A fresh node lands at the index.
        let fresh = b.create_view_impl(&Default::default());
        b.insert_at_impl(&mut parent, fresh.clone(), 1);
        assert!(Rc::ptr_eq(&parent.borrow().children[1], &fresh));
        assert_eq!(b.layout.children_of(parent.borrow().layout)[1], fresh.borrow().layout);
    }

    /// Regression test: a `Bundled { path }` font asset must be loaded
    /// from disk on native. In runtime-server mode every font reaches
    /// the (headless) wgpu backend over the wire as `Bundled { path }`
    /// — bytes stripped for transport — so if this arm only queued a
    /// web-fetch URL (the pre-fix behavior), the shaper would be left
    /// with just the bundled default weight and bold/italic text would
    /// fall back to a wrong font, making a headless screenshot diverge
    /// from the real iOS/Android render.
    ///
    /// `cargo test` runs with the crate dir as CWD, so the bundled
    /// Inter-Regular under `assets/fonts/` resolves via the same
    /// app-relative path the recorder would emit.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn bundled_font_is_loaded_from_disk_on_native() {
        use runtime_shared::{AssetId, AssetSource, AssetTag};

        let mut b = make_backend();
        let before = b.font_system.borrow().db().len();
        b.register_asset_impl(
            AssetId(1),
            AssetTag::Font,
            &AssetSource::Bundled {
                path: "assets/fonts/Inter-Regular.ttf",
            },
        );
        let after = b.font_system.borrow().db().len();
        assert!(
            after > before,
            "a Bundled font must be loaded into the shaper's DB on native \
             (faces before={before}, after={after}); otherwise headless \
             screenshots render registered weights with a fallback font"
        );
    }

    /// Regression: `clear_children` freed the detached subtree. The
    /// navigator detaches a `LazyPersistent` screen with it and re-inserts
    /// the same nodes on return, and the screen's responsive styles stay
    /// live meanwhile, so the next viewport change after any navigation
    /// restyled a freed layout node and panicked. Detaching keeps the
    /// nodes; `release_subtree` frees them, once.
    #[test]
    fn regression_gpu_detached_screen_restyled_a_freed_node() {
        let mut b = make_backend();
        let mut root = b.create_view_impl(&Default::default());
        let mut screen = b.create_view_impl(&Default::default());
        let label = b.create_text_impl("40", &AccessibilityProps::default());
        b.insert_impl(&mut screen, label.clone());
        b.insert_impl(&mut root, screen.clone());
        let (root_layout, screen_layout, label_layout) =
            (root.borrow().layout, screen.borrow().layout, label.borrow().layout);

        b.clear_children_impl(&root);
        let wide = Rc::new(StyleRules {
            padding_left: Some(Tokenized::Literal(Length::Px(8.0))),
            ..Default::default()
        });
        b.apply_style_impl(&screen, &wide);
        b.insert_impl(&mut root, screen.clone());
        b.layout.compute(root_layout, 400.0, 100.0);
        assert!(b.layout.frame_of(label_layout).width > 0.0, "the screen came back laid out");

        b.release_subtree_impl(&screen);
        assert!(b.layout.is_dropped(screen_layout) && b.layout.is_dropped(label_layout));
        assert!(!b.text.borrow().buffers.contains_key(&label_layout), "its text buffer is freed");
        b.release_subtree_impl(&screen);
    }

    /// Regression: on this backend every `if`/`for` region sits under an
    /// anchor, and the anchor was a plain flex item, so a row's `for`
    /// children (the Tabs strip's triggers, a code block's tokens) stacked
    /// in a column inside it. An anchor's children lay out as the row's
    /// own.
    #[test]
    fn regression_gpu_anchor_stacked_a_rows_children() {
        let mut b = make_backend();
        let row = b.create_view_impl(&Default::default());
        b.apply_style_impl(
            &row,
            &Rc::new(StyleRules {
                flex_direction: Some(runtime_shared::FlexDirection::Row),
                ..Default::default()
            }),
        );
        let mut anchor = b.create_reactive_anchor_impl();
        let first = b.create_text_impl("Overview", &AccessibilityProps::default());
        let second = b.create_text_impl("Activity", &AccessibilityProps::default());
        b.insert_impl(&mut anchor, first.clone());
        b.insert_impl(&mut anchor, second.clone());
        let mut parent = row.clone();
        b.insert_impl(&mut parent, anchor.clone());

        b.layout.compute(row.borrow().layout, 400.0, 100.0);
        let (f1, f2) = (b.layout.frame_of(first.borrow().layout), b.layout.frame_of(second.borrow().layout));
        assert_eq!(f1.y, f2.y, "side by side, got {f1:?} and {f2:?}");
        assert!(f2.x >= f1.x + f1.width, "the second follows the first, got {f1:?} and {f2:?}");
    }

    #[test]
    fn regression_released_scroll_handle_still_dispatches_scroll() {
        use runtime_shared::primitives::scroll_view::ScrollViewOps;
        let mut b = make_backend();
        let scroll = b.create_scroll_view_impl(
            runtime_shared::ScrollAxis::Vertical,
            Some(Rc::new(|_, _| panic!("released handle fired on_scroll"))),
            &Default::default(),
        );
        b.release_subtree_impl(&scroll);
        let backend = Rc::new(RefCell::new(b));
        install_global_self(Rc::downgrade(&backend));
        crate::handles::WGPU_SCROLL_VIEW_OPS.scroll_to(&scroll, 0.0, 30.0);
    }

    #[test]
    fn regression_released_handle_reports_a_phantom_zero_rect() {
        let mut b = make_backend();
        let node = b.create_view_impl(&Default::default());
        // A live zero-sized box is still a valid frame.
        assert!(b.frame_impl(&node).is_some());
        assert!(b.absolute_frame_impl(&node).is_some());
        b.release_subtree_impl(&node);
        assert!(b.frame_impl(&node).is_none());
        assert!(b.absolute_frame_impl(&node).is_none());
    }

    #[cfg(feature = "robot")]
    #[test]
    fn regression_robot_treats_released_geometry_as_a_scroll_target() {
        use runtime_vocabulary::robot::{Query, Robot, RobotError};
        let backend = Rc::new(RefCell::new(make_backend()));
        let _app = crate::newcore::start(backend.clone(), |_| {}, || {
            runtime_vocabulary::view().test_id("target").build()
        });
        let robot = Robot::new();
        let target = robot.find(Query::test_id("target")).unwrap();
        assert!(robot.frame(&target).unwrap().is_some());
        // Exercise the interval before the scene teardown removes the
        // Robot registration, with the backend node already released.
        let node = backend.borrow().root().unwrap();
        backend.borrow_mut().release_subtree_impl(&node);
        assert!(matches!(robot.frame(&target), Err(RobotError::ElementGone)));
        assert!(matches!(robot.absolute_frame(&target), Err(RobotError::ElementGone)));
        assert!(matches!(robot.scroll_into_view(&target), Err(RobotError::ElementGone)));
    }

    #[test]
    fn regression_scroll_end_drops_watcher_for_released_but_retained_scroller() {
        let mut b = make_backend();
        let scroll = b.create_scroll_view_impl(
            runtime_shared::ScrollAxis::Vertical, None, &Default::default(),
        );
        crate::scroll_end::observe(&mut b, &scroll, false, 0.0, Rc::new(|| {
            panic!("released scroller fired on_end_reached")
        }));
        // A user callback can keep the handle alive beyond subtree release.
        let retained = move || scroll.clone();
        b.release_subtree_impl(&retained());
        let backend = Rc::new(RefCell::new(b));
        crate::scroll_end::sample(&backend);
        assert!(backend.borrow().scroll_end_watchers.is_empty());
        assert!(backend.borrow().layout.is_dropped(retained().borrow().layout));
    }

    /// A scroll view's content keeps its natural size (`flex_shrink: 0`)
    /// when it reaches the scroll view through an anchor, including an
    /// anchor that got its children before it was attached.
    #[test]
    fn gpu_scroll_content_under_an_anchor_keeps_its_size() {
        let tall = Rc::new(StyleRules {
            height: Some(Tokenized::Literal(Length::Px(300.0))),
            ..Default::default()
        });
        let mut b = make_backend();
        let mut scroll = b.create_scroll_view_impl(runtime_shared::ScrollAxis::Vertical, None, &Default::default());
        let mut anchor = b.create_reactive_anchor_impl();
        let before = b.create_view_impl(&Default::default());
        b.apply_style_impl(&before, &tall);
        b.insert_impl(&mut anchor, before.clone());
        b.insert_impl(&mut scroll, anchor.clone());
        let after = b.create_view_impl(&Default::default());
        b.apply_style_impl(&after, &tall);
        b.insert_impl(&mut anchor, after.clone());

        b.layout.compute(scroll.borrow().layout, 200.0, 100.0);
        for (name, n) in [("before", &before), ("after", &after)] {
            assert_eq!(b.layout.frame_of(n.borrow().layout).height, 300.0, "{name} kept its height");
        }
    }

    /// Regression: a label drew wrapped at a width it wasn't laid out
    /// to, so "Browse components" showed only "Browse". The layout tree
    /// answers a width it has measured before from its cache, without
    /// calling the measure that reshapes the buffer, so after laying out
    /// at 400, then 40, then 400 again the buffer was still wrapped at 40
    /// while the frame was one 400-wide line. Drawing reshapes each
    /// label at the width it was laid out to.
    #[test]
    fn regression_gpu_label_drew_wrapped_at_a_cached_width() {
        let mut b = make_backend();
        let root = b.create_view_impl(&Default::default());
        let label = b.create_text_impl("Browse components", &AccessibilityProps::default());
        let (root_layout, layout) = (root.borrow().layout, label.borrow().layout);
        let mut parent = root.clone();
        b.insert_impl(&mut parent, label.clone());
        let lines = |b: &WgpuBackend| b.text.borrow().buffers[&layout].buffer.layout_runs().count();

        b.layout.compute(root_layout, 400.0, 100.0);
        b.layout.compute(root_layout, 40.0, 100.0);
        b.layout.compute(root_layout, 400.0, 100.0);
        let frame = b.layout.frame_of(layout);
        assert!(frame.height < 30.0, "laid out as one line, got {frame:?}");
        assert!(lines(&b) > 1, "the cached width left the buffer wrapped at 40");

        b.shape_text_to_layout();
        assert_eq!(lines(&b), 1, "shaped at the laid-out width, the label is one line");
    }

    /// `size_dyn` was ignored after creation: the spinner kept its first
    /// diameter in layout and in the `kind` the renderer paints from.
    /// A button's icons take room in its measure: 1em each plus a 0.4em gap,
    /// and the live update gives the room back (#3982).
    #[test]
    fn button_icons_widen_the_label_measure() {
        use runtime_vocabulary::caps::ViewOps;
        const DATA: runtime_shared::primitives::icon::IconData =
            runtime_shared::primitives::icon::IconData {
                view_box: (24, 24),
                paths: &["M0 0L24 24"],
                fill_rule: runtime_shared::FillRule::NonZero,
                filled: false,
            };
        let mut b = make_backend();
        let mut root = b.create_view(&Default::default());
        b.apply_style_impl(
            &root,
            &Rc::new(StyleRules {
                align_items: Some(runtime_shared::AlignItems::FlexStart),
                ..Default::default()
            }),
        );
        let click = runtime_shared::IntoAction::into_action(|| {});
        let button = b.create_button_impl("Save", &click, None, None, &Default::default());
        b.apply_style_impl(
            &button,
            &Rc::new(StyleRules {
                font_size: Some(Tokenized::Literal(Length::Px(20.0))),
                ..Default::default()
            }),
        );
        b.insert_impl(&mut root, button.clone());
        b.finish_impl(root);
        let backend = Rc::new(RefCell::new(b));
        let width = || {
            crate::renderer::lay_out(&backend, [400.0, 400.0]);
            backend.borrow().layout_frame(&button).width
        };

        let bare = width();
        backend.borrow_mut().update_button_icons_impl(&button, Some(&DATA), Some(&DATA));
        let with_both = width();
        assert!((with_both - bare - 56.0).abs() <= 1.0, "{bare} -> {with_both}");
        backend.borrow_mut().update_button_icons_impl(&button, None, None);
        assert_eq!(width(), bare);
    }

    /// REGRESSION: an icon's 24px default was a minimum size, so an icon
    /// declared 18x18 laid out 18x24 and made a button row 6px taller
    /// than on web. A declared size replaces the default on both axes;
    /// an unsized icon keeps the 24px square.
    #[test]
    fn regression_gpu_icon_default_floored_a_declared_height() {
        const DATA: runtime_shared::primitives::icon::IconData =
            runtime_shared::primitives::icon::IconData {
                view_box: (24, 24),
                paths: &[],
                fill_rule: runtime_shared::FillRule::NonZero,
                filled: false,
            };
        let mut b = make_backend();
        let root = b.create_view_impl(&Default::default());
        let sized = b.create_icon_impl(&DATA, None, &Default::default());
        let bare = b.create_icon_impl(&DATA, None, &Default::default());
        let root_layout = root.borrow().layout;
        let mut parent = root.clone();
        b.insert_impl(&mut parent, sized.clone());
        b.insert_impl(&mut parent, bare.clone());
        let px = |v| Some(runtime_shared::Tokenized::Literal(runtime_shared::Length::Px(v)));
        b.apply_style_impl(
            &root,
            &Rc::new(StyleRules {
                align_items: Some(runtime_shared::AlignItems::FlexStart),
                ..Default::default()
            }),
        );
        b.apply_style_impl(
            &sized,
            &Rc::new(StyleRules { width: px(18.0), height: px(18.0), ..Default::default() }),
        );

        b.layout.compute(root_layout, 200.0, 100.0);
        let f = b.layout.frame_of(sized.borrow().layout);
        assert_eq!((f.width, f.height), (18.0, 18.0), "a declared size wins on both axes");
        let f = b.layout.frame_of(bare.borrow().layout);
        assert_eq!((f.width, f.height), (ICON_DEFAULT_SIZE, ICON_DEFAULT_SIZE), "unsized icon keeps the default");
    }

    #[test]
    fn regression_gpu_activity_indicator_ignored_a_live_size() {
        let mut b = make_backend();
        let root = b.create_view_impl(&Default::default());
        let spinner = b.create_activity_indicator_impl(ActivityIndicatorSize::Small, None, &Default::default());
        let root_layout = root.borrow().layout;
        let mut parent = root.clone();
        b.insert_impl(&mut parent, spinner.clone());

        b.layout.compute(root_layout, 200.0, 100.0);
        assert_eq!(b.layout.frame_of(spinner.borrow().layout).height, ACTIVITY_INDICATOR_SMALL_SIZE);

        b.update_activity_indicator_size_impl(&spinner, ActivityIndicatorSize::Large);
        b.layout.compute(root_layout, 200.0, 100.0);
        assert_eq!(b.layout.frame_of(spinner.borrow().layout).height, ACTIVITY_INDICATOR_LARGE_SIZE);
        assert!(matches!(
            spinner.borrow().kind,
            NodeKind::ActivityIndicator { size: ActivityIndicatorSize::Large, .. }
        ));
    }


    /// Build a small View(Text) tree directly through the Backend
    /// trait, populate Taffy intrinsic sizes so layout produces
    /// non-zero rects, and compute layout against a 200×100 box.
    /// Returns (backend, root) — root is the View; root.children[0]
    /// is the Text.
    fn build_view_with_text() -> (WgpuBackend, WgpuNode) {
        let mut b = make_backend();
        let view_a11y = AccessibilityProps {
            label: Some("greeting card".into()),
            identifier: Some("greeting-card".into()),
            ..Default::default()
        };
        let text_a11y = AccessibilityProps {
            label: Some("Hello world".into()),
            ..Default::default()
        };
        let mut root = b.create_view_impl(&view_a11y);
        let text = b.create_text_impl("Hello world", &text_a11y);
        b.insert_impl(&mut root, text);
        // Stamp intrinsic sizes so the layout pass produces
        // non-degenerate rects — `frame_of` returns the zero rect
        // when no compute has run. View fills, text takes 80×20.
        let view_layout = root.borrow().layout;
        let text_layout = root.borrow().children[0].borrow().layout;
        b.layout.set_intrinsic_size(text_layout, 80.0, 20.0);
        b.layout.compute(view_layout, 200.0, 100.0);
        b.finish_impl(root.clone());
        (b, root)
    }

    #[test]
    fn dump_tree_reflects_view_with_text_child() {
        let (b, root) = build_view_with_text();
        let tree = b
            .dump_accessibility_tree_impl()
            .expect("tree present after mount");

        // Root: View carries the custom label / identifier and the
        // `default_role(View)` returns `None` → resolved
        // role falls back to `Group` per `build_a11y_node`.
        assert_eq!(tree.root.props.label.as_deref(), Some("greeting card"));
        assert_eq!(tree.root.props.identifier.as_deref(), Some("greeting-card"));
        assert_eq!(tree.root.role, Role::Group);
        assert_eq!(tree.root.id, Rc::as_ptr(&root) as usize as u64);
        // Root bounds match the 200×100 compute box.
        assert_eq!(tree.root.bounds.width, 200.0);
        assert_eq!(tree.root.bounds.height, 100.0);
        // Origin is in the parent's coord space — root is its own
        // parent, so (0, 0).
        assert_eq!(tree.root.bounds.x, 0.0);
        assert_eq!(tree.root.bounds.y, 0.0);

        // Child: Text node carries its label + the inferred Text role.
        assert_eq!(tree.root.children.len(), 1);
        let text_node = &tree.root.children[0];
        assert_eq!(text_node.props.label.as_deref(), Some("Hello world"));
        assert_eq!(text_node.role, Role::Text);
        // Bounds come straight from Taffy's computed frame. We don't
        // pin exact dimensions — flex stretch interacts with
        // `set_intrinsic_size`'s `min_size`-only effect in ways
        // orthogonal to the a11y data path. What matters is:
        //   - non-zero size (Taffy ran and the rect made it through),
        //   - height respects the intrinsic minimum (>= 20),
        //   - rect lives inside the parent's 200×100 box.
        assert!(text_node.bounds.height >= 20.0);
        assert!(text_node.bounds.width > 0.0);
        assert!(text_node.bounds.x >= 0.0);
        assert!(text_node.bounds.y >= 0.0);
        assert!(text_node.bounds.x + text_node.bounds.width <= tree.root.bounds.width);
        assert!(text_node.bounds.y + text_node.bounds.height <= tree.root.bounds.height);
        // Distinct id from the parent — the pointer-address scheme
        // guarantees this whenever the two nodes are alive together.
        assert_ne!(text_node.id, tree.root.id);
        // Text is a leaf in this tree.
        assert!(text_node.children.is_empty());
    }

    /// LumiTask #4396: a text and a control with no label had no name in the
    /// tree, so AccessKit had nothing to read for either.
    #[test]
    fn regression_4396_a_control_is_named_by_its_text() {
        let none = AccessibilityProps::default();
        let mut b = make_backend();
        let mut row = b.create_pressable_impl(Rc::new(|| {}), &none);
        let title = b.create_text_impl("Group by", &none);
        let mut trailing = b.create_view_impl(&none);
        let summary = b.create_text_impl("Status", &none);
        let glyph = b.create_text_impl("›", &AccessibilityProps { hidden: true, ..Default::default() });
        b.insert_impl(&mut trailing, summary.clone());
        b.insert_impl(&mut trailing, glyph);
        b.insert_impl(&mut row, title);
        b.insert_impl(&mut row, trailing);
        b.finish_impl(row.clone());
        let tree = |b: &WgpuBackend| b.dump_accessibility_tree_impl().expect("mounted").root;

        let root = tree(&b);
        assert_eq!(root.role, Role::Button);
        assert_eq!(root.props.label.as_deref(), Some("Group by, Status"));
        assert_eq!(root.children[0].props.label.as_deref(), Some("Group by"));
        assert_eq!(root.children[1].props.label, None, "a plain container is walked into, not named");

        b.update_text_impl(&summary, "Priority");
        assert_eq!(tree(&b).props.label.as_deref(), Some("Group by, Priority"), "follows its text");

        let named = AccessibilityProps { label: Some("Grouping".into()), ..Default::default() };
        b.update_accessibility_impl(&row, &named, Some(Role::Button));
        assert_eq!(tree(&b).props.label.as_deref(), Some("Grouping"), "the author's label wins");
    }

    #[test]
    fn dump_tree_is_none_before_mount() {
        let b = make_backend();
        assert!(b.dump_accessibility_tree_impl().is_none());
    }

    #[test]
    fn announce_for_accessibility_drains_in_order() {
        let (mut b, _root) = build_view_with_text();
        // Drain before any announce — empty.
        assert!(b.drain_pending_announcements().is_empty());

        b.announce_for_accessibility_impl("loading", LiveRegionPriority::Polite);
        b.announce_for_accessibility_impl("complete", LiveRegionPriority::Assertive);

        let drained = b.drain_pending_announcements();
        assert_eq!(drained.len(), 2);
        assert_eq!(drained[0].0, "loading");
        assert_eq!(drained[0].1, LiveRegionPriority::Polite);
        assert_eq!(drained[1].0, "complete");
        assert_eq!(drained[1].1, LiveRegionPriority::Assertive);

        // Drain is one-shot — the queue is empty next call. This
        // matches the contract documented on
        // `drain_pending_announcements`: each entry fires once and
        // is gone, mirroring how platform AX announcement APIs work.
        let drained_again = b.drain_pending_announcements();
        assert!(drained_again.is_empty());

        // The semantics tree itself does NOT carry announcements —
        // they're separate concerns (tree is persistent, announcements
        // are transient one-shots). Sanity-check that announcing
        // doesn't accidentally mutate the tree shape.
        let tree = b
            .dump_accessibility_tree_impl()
            .expect("tree still present");
        assert_eq!(tree.root.children.len(), 1);
    }

    #[test]
    fn update_accessibility_replaces_prop_bag_on_next_dump() {
        let (mut b, root) = build_view_with_text();
        let text = root.borrow().children[0].clone();

        // Before: text role inferred, label "Hello world".
        {
            let tree = b.dump_accessibility_tree_impl().expect("tree");
            let text_node = &tree.root.children[0];
            assert_eq!(text_node.props.label.as_deref(), Some("Hello world"));
            assert!(text_node.props.traits.is_empty());
        }

        // Patch via the method the framework's reactive a11y Effect
        // calls. The vocabulary passes `PrimitiveKind::Text`'s
        // default role here; we replicate
        // that for the test.
        let new_props = AccessibilityProps {
            label: Some("Greetings, world".into()),
            traits: AccessibilityTraits::SELECTED,
            ..Default::default()
        };
        b.update_accessibility_impl(&text, &new_props, Some(Role::Text));

        // After: the next dump must reflect the swap.
        let tree = b.dump_accessibility_tree_impl().expect("tree");
        let text_node = &tree.root.children[0];
        assert_eq!(text_node.props.label.as_deref(), Some("Greetings, world"));
        assert!(text_node
            .props
            .traits
            .contains(AccessibilityTraits::SELECTED));
        assert_eq!(text_node.role, Role::Text);

        // Re-dumping after a no-op call still produces the same
        // tree — no caching means stale data can never lag.
        let tree2 = b.dump_accessibility_tree_impl().expect("tree");
        assert_eq!(
            tree2.root.children[0].props.label.as_deref(),
            Some("Greetings, world")
        );
    }

    /// Regression: `apply_presence` was a no-op on this backend, so presence's enter/exit
    /// state writes (opacity / translate / scale) silently did
    /// nothing on the wgpu backend. The exit animation's snap to
    /// the exit state, the rest-target tween — all dropped.
    /// This test verifies that `apply_presence(None)` writes the
    /// declared properties to `AnimatedOverrides`, and that the
    /// Regression: before this landed, the wgpu backend's
    /// `register_asset` only handled `AssetTag::Font`. Image
    /// assets from `image_asset!()` (which the framework emits as
    /// `asset://{id}` URLs) silently dropped on the floor and the
    /// renderer's filesystem resolver fell through to "not found"
    /// → placeholder paint. This test verifies that
    /// `register_asset` for an Image asset stashes the bytes and
    /// `image_asset_bytes(id)` returns them. Loading an `asset://`
    /// src from those bytes is covered in `crate::image_load`'s tests.
    #[test]
    fn regression_wgpu_register_asset_caches_image_bytes() {
        use runtime_shared::{AssetId, AssetSource, AssetTag};
        let mut b = make_backend();
        let id = AssetId(42);
        const BYTES: &[u8] = b"hello-image-bytes";
        b.register_asset_impl(
            id,
            AssetTag::Image,
            &AssetSource::Embedded {
                bytes: BYTES,
                extension: "png",
            },
        );
        assert_eq!(
            b.image_asset_bytes(id),
            Some(BYTES),
            "register_asset(Image, Embedded) must populate the byte cache"
        );

        b.unregister_asset_impl(id, AssetTag::Image);
        assert!(
            b.image_asset_bytes(id).is_none(),
            "unregister_asset(Image) must clear the byte cache so hot-reload re-decodes"
        );
    }

    /// Regression: with `embed-font-bytes` off (the web host path),
    /// `face!` emits a bytes-free `Bundled { path }` font. The old
    /// `register_asset` dropped those on the floor — the wgpu
    /// simulator then shaped every glyph against its single embedded
    /// default face, so the website's Bold/Medium/etc. weights never
    /// rendered. Now the backend queues each font's served-file URL
    /// (`/{path}`, matching the DOM backend's `@font-face` URL) for the
    /// async host shell to fetch + load. This test pins the URL
    /// collection + drain contract; the fetch itself lives in
    /// `host-web` and is exercised on-device.
    #[test]
    fn regression_wgpu_bundled_font_queues_served_url() {
        use runtime_shared::{AssetId, AssetSource, AssetTag};
        let mut b = make_backend();

        // A bytes-free Bundled font (embed-font-bytes off) must be
        // queued as a root-absolute served URL, not dropped.
        b.register_asset_impl(
            AssetId(1),
            AssetTag::Font,
            &AssetSource::Bundled {
                path: "fonts/Inter-Bold.ttf",
            },
        );
        // A Remote font is queued by its absolute URL verbatim.
        b.register_asset_impl(
            AssetId(2),
            AssetTag::Font,
            &AssetSource::Remote {
                url: "https://cdn.example/Roboto.ttf",
            },
        );
        // A BundledEmbedded font (native, bytes inline) is loaded
        // synchronously and must NOT add to the fetch queue.
        b.register_asset_impl(
            AssetId(3),
            AssetTag::Font,
            &AssetSource::BundledEmbedded {
                path: "fonts/Inter-Regular.ttf",
                bytes: b"not-a-real-font-but-load_font_data-tolerates-it",
                extension: "ttf",
            },
        );

        let urls = b.drain_pending_font_urls();
        assert_eq!(
            urls,
            vec![
                "/fonts/Inter-Bold.ttf".to_string(),
                "https://cdn.example/Roboto.ttf".to_string(),
            ],
            "Bundled fonts must queue `/{{path}}` and Remote its URL; \
             BundledEmbedded carries bytes and must not enqueue a fetch"
        );
        assert!(
            b.drain_pending_font_urls().is_empty(),
            "drain must empty the queue so a second host pass doesn't refetch"
        );
    }

    /// Regression: before this landed, `create_external` fell
    /// through to the framework's default `unimplemented!()`.
    /// Author code mounting Maps / WebView / any other external
    /// on a wgpu app crashed at mount. The fix is a visible
    /// "External X not yet implemented on wgpu" text placeholder
    /// so mounting succeeds even though the SDK rendering is
    /// pending — overlay-per-host strategy lands later. This test
    /// verifies the method produces a `NodeKind::Text` placeholder
    /// without panicking.
    ///
    /// `create_navigator` has the same fix but isn't tested here
    /// because constructing a real `NavigatorHost` requires
    /// supplying ~10 fake `Rc<dyn Fn>` callbacks; we'd test the
    /// scaffolding more than the behavior. The placeholder path
    /// is shape-identical to External's, so a future Navigator-
    /// substrate test can cover both at once.
    #[test]
    fn regression_wgpu_external_renders_placeholder_text() {
        use std::any::TypeId;
        use std::rc::Rc;

        let mut b = make_backend();
        let payload: Rc<dyn std::any::Any> = Rc::new(());
        let ext_node = b.create_external_impl(
            TypeId::of::<()>(),
            "test_external",
            &payload,
            &AccessibilityProps::default(),
        );
        assert!(
            matches!(ext_node.borrow().kind, NodeKind::Text { .. }),
            "wgpu create_external must produce a Text placeholder, not panic"
        );
    }

    /// `Some(transition)` path enrolls a tween.
    #[test]
    fn regression_wgpu_apply_presence_writes_overrides_and_enrolls_tween() {
        use runtime_shared::primitives::presence::PresenceState;

        let mut b = make_backend();
        let node = b.create_view_impl(&AccessibilityProps::default());

        // Snap path. `state.opacity = Some(0.0)` should land on
        // `node.animated.opacity`; untouched fields stay None.
        b.apply_presence_impl(&node, PresenceState::rest().opacity(0.0), None);
        {
            let data = node.borrow();
            let ov = data
                .animated
                .as_ref()
                .expect("snap must allocate AnimatedOverrides");
            assert_eq!(
                ov.opacity,
                Some(0.0),
                "apply_presence(None) must write opacity to the override"
            );
            assert!(
                ov.translate_x.is_none(),
                "fields the author didn't declare on PresenceState must stay None"
            );
        }

        // Tween path. Should enroll an entry in `presence_tweens`,
        // keyed by the node's pointer.
        let key = Rc::as_ptr(&node) as usize;
        b.apply_presence_impl(
            &node,
            PresenceState::rest(),
            Some((150, runtime_shared::Easing::EaseInOut)),
        );
        assert!(
            b.presence_tweens.contains_key(&key),
            "Some(transition) must enroll a presence tween for this node"
        );
    }

    fn glow_rules(color: Option<&str>, transition: bool) -> Rc<StyleRules> {
        Rc::new(StyleRules {
            background: Some(runtime_shared::Color("#101010".into()).into()),
            shadow: color.map(|c| runtime_shared::Shadow {
                x: 0.0,
                y: 0.0,
                blur: 18.0,
                color: runtime_shared::Color(c.into()).into(),
            }),
            shadow_transition: transition
                .then(|| runtime_shared::Transition::new(150, runtime_shared::Easing::Linear)),
            ..Default::default()
        })
    }

    /// Regression: `RenderStyle::apply` only ever SET the shadow, so a
    /// style that dropped it (a hover glow leaving) kept painting the old
    /// one forever on the GPU backends, while web and Apple cleared it.
    #[test]
    fn regression_wgpu_dropped_shadow_stops_painting() {
        let mut b = make_backend();
        let node = b.create_view_impl(&AccessibilityProps::default());
        b.apply_style_impl(&node, &glow_rules(Some("#ff00ff"), false));
        assert!(node.borrow().render.shadow.is_some());
        b.apply_style_impl(&node, &glow_rules(None, false));
        assert!(node.borrow().render.shadow.is_none(), "a dropped shadow must stop painting");
    }

    /// `shadow_transition` on the hover glow: leaving fades the glow out
    /// from its color to transparent (keeping its geometry for the fade),
    /// and re-entering fades it back in — CSS's `box-shadow: none` ↔
    /// shadow interpolation.
    #[test]
    fn shadow_transition_fades_a_glow_out_and_back_in() {
        let mut b = make_backend();
        let node = b.create_view_impl(&AccessibilityProps::default());
        let layout = node.borrow().layout;
        let key = TweenKey::new(layout, AnimProperty::ShadowColor);
        b.apply_style_impl(&node, &glow_rules(Some("#ff00ff"), true));

        b.apply_style_impl(&node, &glow_rules(None, true));
        let start = Instant::now();
        let rest = node.borrow().render.shadow.expect("the fading glow keeps its geometry");
        assert_eq!(rest.color[3], 0.0, "it rests transparent");
        assert!(b.animator.sample_color(key, rest.color, start)[3] > 0.9, "…but starts from the visible glow");
        let done = start + std::time::Duration::from_secs(1);
        assert_eq!(b.animator.sample_color(key, rest.color, done)[3], 0.0, "…and ends invisible");

        b.apply_style_impl(&node, &glow_rules(Some("#ff00ff"), true));
        let back = node.borrow().render.shadow.expect("the glow is back");
        let later = Instant::now() + std::time::Duration::from_secs(1);
        assert_eq!(b.animator.sample_color(key, back.color, later), [1.0, 0.0, 1.0, 1.0], "it fades back in fully");
    }

    /// #3027: a changed `transform` jumped on the GPU engine, which never
    /// read `transform_transition`, while web, iOS, Android and macOS
    /// tween it (an Icon's `rotate`, a style turning a chevron). Over the
    /// transition the drawn transform passes through the values between,
    /// translate percents and scale included; without one it jumps; and
    /// a change mid-tween starts from where the transform stands.
    #[test]
    fn regression_gpu_transform_transition_jumped() {
        use runtime_shared::{Easing, Length, Transform, Transition};
        use std::time::Duration;
        let style = |deg: f32, pct: f32, scale: f32, transition: bool| {
            Rc::new(StyleRules {
                transform: Some(vec![
                    Transform::Rotate(deg),
                    Transform::TranslateX(Length::Percent(pct)),
                    Transform::Scale(scale),
                ]),
                transform_transition: transition.then(|| Transition::new(100, Easing::Linear)),
                ..Default::default()
            })
        };
        // The retarget below waits on the real clock; with no source
        // installed `Instant::now()` reads 0 forever.
        runtime_shared::time::install_time_source(Box::new(runtime_shared::time::InstantTimeSource::new()));
        let mut b = make_backend();
        let node = b.create_view_impl(&AccessibilityProps::default());
        let drawn = |b: &WgpuBackend, at: Instant| node.borrow().drawn_transform(&b.animator, at);

        b.apply_style_impl(&node, &style(0.0, 0.0, 1.0, true));
        let start = Instant::now();
        b.apply_style_impl(&node, &style(90.0, 50.0, 2.0, true));
        let mid = drawn(&b, start + Duration::from_millis(50));
        assert!((mid.rotate - 45.0).abs() < 3.0, "halfway through, half turned: {mid:?}");
        assert!((mid.scale[0] - 1.5).abs() < 0.05, "and half grown: {mid:?}");
        let pct = mid.translate.x.expect("a translate").percent;
        assert!((pct - 25.0).abs() < 2.0, "and half moved, in percent: {mid:?}");
        let end = drawn(&b, start + Duration::from_millis(200));
        assert_eq!((end.rotate, end.scale), (90.0, [2.0, 2.0]), "at rest at the new transform");

        // Retarget partway (the apply reads the real clock, so wait into
        // the tween): the reversal starts from where the turn stands, not
        // from either end.
        b.apply_style_impl(&node, &style(90.0, 50.0, 2.0, true));
        std::thread::sleep(Duration::from_millis(40));
        b.apply_style_impl(&node, &style(0.0, 0.0, 1.0, true));
        let right_after = drawn(&b, Instant::now());
        assert!(
            right_after.rotate > 10.0 && right_after.rotate < 85.0,
            "a reversal starts from where it stood: {right_after:?}"
        );

        // No transition: a change jumps.
        b.apply_style_impl(&node, &style(30.0, 0.0, 1.0, false));
        assert_eq!(drawn(&b, Instant::now()).rotate, 30.0);
    }

    /// Regression: `RenderStyle::apply` kept every prop a style dropped, so a
    /// variant flipping to one without `opacity`, a `color`, a font or a
    /// `transform` stayed as it was, while web resets through the class swap. Each
    /// prop goes back to what a node with no style has.
    #[test]
    fn regression_gpu_dropped_style_props_keep_their_old_value() {
        use runtime_shared::{FontFamily, FontStyle, FontWeight, ObjectFit, Transform};
        let color = |c: &str| Some(Tokenized::Literal(runtime_shared::Color(c.into())));
        let full = Rc::new(StyleRules {
            background: color("#ff0000"),
            color: color("#00ff00"),
            font_size: Some(Tokenized::Literal(runtime_shared::Length::Px(30.0))),
            font_family: Some(FontFamily::System("Menlo".into())),
            font_weight: Some(FontWeight::Bold),
            font_style: Some(FontStyle::Italic),
            object_fit: Some(ObjectFit::Cover),
            object_position: Some(runtime_shared::ObjectPosition::Top),
            opacity: Some(Tokenized::Literal(0.5)),
            border_top_width: Some(Tokenized::Literal(2.0)),
            border_right_width: Some(Tokenized::Literal(2.0)),
            border_bottom_width: Some(Tokenized::Literal(2.0)),
            border_left_width: Some(Tokenized::Literal(2.0)),
            border_top_color: color("#0000ff"),
            border_right_color: color("#0000ff"),
            border_bottom_color: color("#0000ff"),
            border_left_color: color("#0000ff"),
            border_style: Some(runtime_shared::BorderStyle::Dashed),
            transform: Some(vec![
                Transform::TranslateX(runtime_shared::Length::Px(10.0)),
                Transform::TranslateX(runtime_shared::Length::Percent(50.0)),
                Transform::Scale(2.0),
            ]),
            ..Default::default()
        });
        let mut b = make_backend();
        let node = b.create_text_impl("Twelve", &AccessibilityProps::default());
        let layout = node.borrow().layout;
        let unstyled = crate::style_convert::RenderStyle::default();

        b.apply_style_impl(&node, &full);
        assert_eq!(node.borrow().render.opacity, 0.5);
        let translate = node.borrow().render.static_translate;
        assert_eq!(translate.x.unwrap().resolve(40.0), 30.0, "50% of 40 and 10px add up");
        assert_eq!(b.text.borrow().buffers[&layout].buffer.metrics().font_size, 30.0);

        b.apply_style_impl(&node, &Rc::new(StyleRules::default()));
        let r = node.borrow().render.clone();
        assert_eq!(r.background, None, "background");
        assert_eq!(r.color, unstyled.color, "color");
        assert_eq!(r.font_size, unstyled.font_size, "font_size");
        assert_eq!(r.font_family, None, "font_family");
        assert_eq!(r.font_weight, FontWeight::Normal, "font_weight");
        assert_eq!(r.font_style, FontStyle::Normal, "font_style");
        assert_eq!(r.object_fit, unstyled.object_fit, "object_fit");
        assert_eq!(r.object_position, unstyled.object_position, "object_position");
        assert_eq!(r.opacity, 1.0, "opacity");
        assert_eq!(r.border_width, [0.0; 4], "border widths");
        assert_eq!(r.border_color, unstyled.border_color, "border colours");
        assert_eq!(r.border_style, runtime_shared::BorderStyle::Solid, "border style");
        assert_eq!(r.static_translate, unstyled.static_translate, "translate");
        assert_eq!(r.static_scale, [1.0, 1.0], "scale");
        assert_eq!(
            b.text.borrow().buffers[&layout].buffer.metrics().font_size,
            unstyled.font_size,
            "the shaped text follows the font size back"
        );
    }

    /// A dropped `color` fades over its `color_transition` like any other change
    /// of colour, from the old value to the unstyled one.
    #[test]
    fn dropped_color_fades_over_its_transition() {
        let mut b = make_backend();
        let node = b.create_text_impl("Twelve", &AccessibilityProps::default());
        let layout = node.borrow().layout;
        let key = TweenKey::new(layout, AnimProperty::TextColor);
        let color_transition = Some(runtime_shared::Transition::new(150, runtime_shared::Easing::Linear));
        b.apply_style_impl(&node, &Rc::new(StyleRules {
            color: Some(Tokenized::Literal(runtime_shared::Color("#ffffff".into()))),
            color_transition,
            ..Default::default()
        }));

        b.apply_style_impl(&node, &Rc::new(StyleRules { color_transition, ..Default::default() }));
        let rest = node.borrow().render.color;
        let start = Instant::now();
        assert_eq!(rest, crate::style_convert::RenderStyle::default().color);
        assert!(b.animator.sample_color(key, rest, start)[0] > 0.9, "it starts from the old colour");
        let done = start + std::time::Duration::from_secs(1);
        assert_eq!(b.animator.sample_color(key, rest, done), rest, "and ends on the unstyled one");
    }

    /// A restyle that never stated these props leaves an animated value alone:
    /// the animated overrides are composed on top of `render`, not written into it.
    #[test]
    fn dropped_opacity_keeps_the_animated_override() {
        let mut b = make_backend();
        let node = b.create_view_impl(&AccessibilityProps::default());
        b.apply_style_impl(&node, &Rc::new(StyleRules {
            opacity: Some(Tokenized::Literal(0.5)),
            ..Default::default()
        }));
        b.set_animated_f32_impl(&node, runtime_shared::animation::AnimProp::Opacity, 0.25);
        b.apply_style_impl(&node, &Rc::new(StyleRules::default()));
        assert_eq!(node.borrow().render.opacity, 1.0);
        assert_eq!(node.borrow().animated.as_ref().and_then(|a| a.opacity), Some(0.25));
    }

    /// Regression: `RenderStyle` kept the last alignment when a style dropped it,
    /// so a `text` stayed aligned, both on the buffer's lines and on the offset the
    /// renderer works out from `render.text_align`. Back to `None` on the lines is
    /// the paragraph direction's start, which puts right-to-left text on the right.
    #[test]
    fn regression_gpu_removed_text_align_keeps_alignment_on_text() {
        use runtime_shared::TextAlign;
        let mut b = make_backend();
        let node = b.create_text_impl("Twelve", &AccessibilityProps::default());
        let layout = node.borrow().layout;
        let rules = |text_align| Rc::new(StyleRules { text_align, ..Default::default() });
        let line_align = |b: &WgpuBackend| b.text.borrow().buffers[&layout].buffer.align();

        b.apply_style_impl(&node, &rules(Some(TextAlign::Right)));
        assert_eq!(node.borrow().render.text_align, TextAlign::Right);
        assert_eq!(line_align(&b), Some(render_text::Align::Right));

        b.apply_style_impl(&node, &rules(None));
        assert_eq!(node.borrow().render.text_align, TextAlign::Left);
        assert_eq!(line_align(&b), None);
    }

    /// Regression: before this landed, `create_text_area` hit the
    /// framework's default `unimplemented!()`, so any author code
    /// that mounted a `TextArea` on the wgpu backend crashed at
    /// mount time. The minimal test is: call the method, verify it
    /// returns a `NodeKind::TextArea` node without panicking, then
    /// confirm `update_text_area_value` mutates the stored value
    /// (proving the update path lines up with the create path's
    /// NodeKind variant).
    #[test]
    fn regression_wgpu_text_area_creates_and_updates_without_panic() {
        let mut b = make_backend();
        let on_change_called: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let on_change_called_clone = on_change_called.clone();
        let on_change: Rc<dyn Fn(String)> = Rc::new(move |s| {
            on_change_called_clone.borrow_mut().push(s);
        });
        let node = b.create_text_area_impl(
            "initial",
            Some("placeholder"),
            true,
            None, // min_rows
            None, // max_rows
            on_change,
            None, // on_key_down
            &AccessibilityProps::default(),
        );
        assert!(
            matches!(node.borrow().kind, NodeKind::TextArea { .. }),
            "create_text_area must produce a NodeKind::TextArea, not a fallback"
        );
        b.update_text_area_value_impl(&node, "updated");
        match &node.borrow().kind {
            NodeKind::TextArea { value, .. } => assert_eq!(value, "updated"),
            other => panic!("expected NodeKind::TextArea after update, got {other:?}"),
        }
        // on_change is invoked from the host's key dispatch, not from
        // update_text_area_value (which is the framework pushing
        // authoritative value INTO the backend). So the change
        // callback must NOT have been called by this code path —
        // that's the whole point of the controlled-component pattern.
        assert!(
            on_change_called.borrow().is_empty(),
            "update_text_area_value must not fire on_change (framework → backend pump only)"
        );
    }

    /// Regression for #2860: a text area ignored its row bounds and was
    /// 144 px tall whatever its rows, so a one-row reply box stood far
    /// taller than on web. It is as tall as its lines between `min_rows`
    /// and `max_rows` (plus padding), so one row matches a text input.
    #[test]
    fn regression_gpu_one_row_text_area_taller_than_web() {
        let mut b = make_backend();
        let mut root = b.create_view_impl(&Default::default());
        let area = |b: &mut WgpuBackend, value: &str, min_rows, max_rows| {
            b.create_text_area_impl(value, None, true, min_rows, max_rows, Rc::new(|_| {}), None, &AccessibilityProps::default())
        };
        let input = b.create_text_input_impl("", None, Rc::new(|_| {}), None, None, false, &AccessibilityProps::default());
        let one = area(&mut b, "", Some(1), Some(10));
        let three = area(&mut b, "", Some(3), None);
        let capped = area(&mut b, "a\nb\nc\nd", Some(1), Some(2));
        let grown = area(&mut b, "a\nb", Some(1), Some(10));
        for n in [&input, &one, &three, &capped, &grown] {
            b.insert_impl(&mut root, n.clone());
        }
        let root_layout = root.borrow().layout;
        b.layout.compute(root_layout, 400.0, 800.0);
        let h = |n: &WgpuNode| b.layout.frame_of(n.borrow().layout).height;
        let line = b.text.borrow().buffers[&one.borrow().layout].buffer.metrics().line_height;
        assert!(line > 0.0);
        // Within a pixel: layout rounds each edge where it lands.
        let near = |a: f32, b: f32| (a - b).abs() <= 1.0;
        assert!(near(h(&one), h(&input)), "one row is a text input's height");
        assert!(near(h(&three), h(&one) + 2.0 * line), "three rows: two lines more");
        assert!(near(h(&capped), h(&one) + line), "four lines capped at two rows");
        assert!(near(h(&grown), h(&one) + line), "two lines grow the box by one");
    }

    #[test]
    fn role_falls_back_to_inferred_when_props_role_is_none() {
        // A `Button` primitive with author label but no `role` override
        // should resolve to `Role::Button` via `default_role`, not the
        // `Group` ultimate-fallback.
        let mut b = make_backend();
        let a11y = AccessibilityProps {
            label: Some("Submit".into()),
            ..Default::default()
        };
        // Build an `Action` from a bare closure via `IntoAction`. The
        // closure path produces an Action with empty `method` /
        // `inputs` — fine for this test, which never fires the button.
        let action = runtime_shared::IntoAction::into_action(|| {});
        let btn = b.create_button_impl("Submit", &action, None, None, &a11y);
        let btn_layout = btn.borrow().layout;
        b.layout.set_intrinsic_size(btn_layout, 100.0, 30.0);
        b.layout.compute(btn_layout, 100.0, 30.0);
        b.finish_impl(btn);

        let tree = b.dump_accessibility_tree_impl().expect("tree");
        assert_eq!(tree.root.role, Role::Button);
        assert_eq!(tree.root.props.label.as_deref(), Some("Submit"));
    }
}

#[cfg(test)]
mod virtualizer_z_order_tests {
    //! `StyleRules::z_index` on a virtualizer's ROWS. On web the rows are
    //! plain siblings in one container, so a `z_index` on an item's root
    //! orders that row against its neighbours. The engine must match:
    //! each mounted row's root is a direct child of the `Virtualizer`
    //! node (no per-row wrapper), so the renderer's sibling paint sort and
    //! the host's reverse-paint-order hit-walks both see the row roots'
    //! effective z.
    //!
    //! The rows are mounted by the renderer's window passes
    //! (`crate::virtualizer::before_layout` / `after_layout`), driven here
    //! by `Fixture::frame`.
    //! The node is built directly rather than through
    //! `create_virtualizer_impl` because lib unit tests run on the
    //! no-scheduler synchronous fallback, where the create-time fill
    //! would run inside the backend borrow (the integration suite in
    //! `tests/newcore.rs` covers that deferral with a buffering
    //! scheduler; `tests/headless_screenshot.rs` covers row paint order
    //! through the vocabulary's mount path).
    use super::*;
    use runtime_shared::animation::AnimProp;
    use runtime_shared::{Length, Platform, Position, Tokenized};

    /// A 40×40 absolute box at (30, 30): every row overlaps exactly.
    fn row_style(z_index: Option<i32>) -> Rc<StyleRules> {
        let px = |v| Some(Tokenized::Literal(Length::Px(v)));
        Rc::new(StyleRules {
            width: px(40.0),
            height: px(40.0),
            position: Some(Position::Absolute),
            left: px(30.0),
            top: px(30.0),
            z_index,
            ..Default::default()
        })
    }

    fn fill_style() -> Rc<StyleRules> {
        Rc::new(StyleRules {
            width: Some(Tokenized::Literal(Length::Px(100.0))),
            height: Some(Tokenized::Literal(Length::Px(100.0))),
            ..Default::default()
        })
    }

    struct Fixture {
        host: crate::Host,
        root: WgpuNode,
        scroller: WgpuNode,
        /// The scroller's content node: the rows' parent.
        virt: WgpuNode,
        /// Each row's `z_index`, read by `mount_item` — the item data.
        zs: Rc<RefCell<Vec<Option<i32>>>>,
        released: Rc<RefCell<Vec<u64>>>,
    }

    /// Root 100×100 holding a virtualizer whose three rows are
    /// overlapping pressables, row `i` styled with `zs[i]`.
    fn fixture(zs: Vec<Option<i32>>) -> Fixture {
        let host = crate::Host::new(
            Rc::new(crate::native_skin::NativeSkin::new(Platform::MacOs)),
            ColorScheme::Light,
        );
        let rc = host.backend().clone();
        let zs = Rc::new(RefCell::new(zs));
        let released: Rc<RefCell<Vec<u64>>> = Rc::new(RefCell::new(Vec::new()));
        let next_id = Rc::new(std::cell::Cell::new(0u64));
        let mount_item: Rc<dyn Fn(usize) -> (WgpuNode, u64)> = {
            let rc = rc.clone();
            let zs = zs.clone();
            Rc::new(move |i| {
                let mut b = rc.borrow_mut();
                let row = b.create_pressable_impl(Rc::new(|| {}), &Default::default());
                b.apply_style_impl(&row, &row_style(zs.borrow()[i]));
                let id = next_id.get();
                next_id.set(id + 1);
                (row, id)
            })
        };
        let release_item: Rc<dyn Fn(u64)> = {
            let released = released.clone();
            Rc::new(move |id| released.borrow_mut().push(id))
        };
        let count = {
            let zs = zs.clone();
            Rc::new(move || zs.borrow().len()) as Rc<dyn Fn() -> usize>
        };
        let callbacks = runtime_shared::VirtualizerCallbacks {
            item_count: count,
            item_key: Rc::new(|i| i as u64),
            item_size: Rc::new(|_| 40.0),
            measure_sizes: false,
            mount_item,
            release_item,
            set_measured_size: Rc::new(|_, _| {}),
            on_scroll: None,
            item_changed: None,
        };
        let (root, scroller, virt) = {
            let mut b = rc.borrow_mut();
            let mut root = b.create_view_impl(&Default::default());
            b.apply_style_impl(&root, &fill_style());
            let scroller = b.create_virtualizer_impl(callbacks, 1.0, Default::default(), &Default::default());
            b.apply_style_impl(&scroller, &fill_style());
            b.insert_impl(&mut root, scroller.clone());
            b.finish_impl(root.clone());
            let virt = scroller.borrow().children[0].clone();
            (root, scroller, virt)
        };
        let f = Fixture { host, root, scroller, virt, zs, released };
        f.frame();
        f
    }

    impl Fixture {
        fn relayout(&self) {
            let mut b = self.host.backend().borrow_mut();
            let root_layout = self.root.borrow().layout;
            b.layout.compute(root_layout, 100.0, 100.0);
        }

        /// What the renderer does around its layout pass: mount the
        /// window, lay out, read back until settled.
        fn frame(&self) {
            let rc = self.host.backend().clone();
            crate::virtualizer::before_layout(&rc);
            self.relayout();
            while crate::virtualizer::after_layout(&rc) {
                self.relayout();
            }
        }

        fn row(&self, i: usize) -> WgpuNode {
            self.virt.borrow().children[i].clone()
        }

        /// Index of the row the pointer resolves to at the overlap.
        fn hit_row(&self) -> usize {
            let b = self.host.backend().borrow();
            let hit = crate::host::hit_test_node(&b, &self.root, 0.0, 0.0, (50.0, 50.0))
                .expect("the overlap is interactive")
                .0;
            let rows = self.virt.borrow().children.clone();
            rows.iter().position(|r| Rc::ptr_eq(r, &hit)).expect("hit a row root")
        }

        /// Row indices in the order the renderer paints them.
        fn paint_order(&self) -> Vec<usize> {
            let rows = self.virt.borrow().children.clone();
            let mut sorted = rows.clone();
            crate::node::sort_into_paint_order(&mut sorted, |n| n);
            sorted
                .iter()
                .map(|s| rows.iter().position(|r| Rc::ptr_eq(r, s)).expect("row"))
                .collect()
        }
    }

    /// A mounted row whose root carries `z_index` stacks over the
    /// neighbouring rows for paint AND pointer, like web; without one,
    /// rows keep row order (the last row on top).
    #[test]
    fn virtualizer_row_z_index_orders_row_against_neighbouring_rows() {
        let f = fixture(vec![Some(1), None, None]);
        assert_eq!(f.virt.borrow().children.len(), 3, "rows are the virtualizer's direct children");
        assert_eq!(f.paint_order(), [1, 2, 0]);
        assert_eq!(f.hit_row(), 0, "the raised first row takes the pointer");

        let f = fixture(vec![None, None, None]);
        assert_eq!(f.paint_order(), [0, 1, 2]);
        assert_eq!(f.hit_row(), 2, "ties keep row order: the last row is on top");

        let f = fixture(vec![None, Some(2), Some(2)]);
        assert_eq!(f.hit_row(), 2, "equal z ties in row order");
    }

    /// Restyling a mounted row's root, and an animated `ZIndex` on it,
    /// re-order the rows on the next walk.
    #[test]
    fn virtualizer_row_z_follows_restyle_and_animated_z_index() {
        let f = fixture(vec![Some(1), None, None]);
        assert_eq!(f.hit_row(), 0);

        let row0 = f.row(0);
        f.host.backend().borrow_mut().apply_style_impl(&row0, &row_style(None));
        f.relayout();
        assert_eq!(f.hit_row(), 2, "dropping z_index restores row order");

        let row1 = f.row(1);
        f.host.backend().borrow_mut().set_animated_f32_impl(&row1, AnimProp::ZIndex, 3.0);
        assert_eq!(f.hit_row(), 1, "animated ZIndex raises the middle row");
        assert_eq!(f.paint_order(), [0, 2, 1]);
    }

    /// A data refill releases every row and mounts fresh ones: the new
    /// rows stack by the NEW items' z, never a released row's.
    #[test]
    fn virtualizer_refilled_rows_take_the_new_items_z() {
        let f = fixture(vec![Some(1), None, None]);
        let row1 = f.row(1);
        f.host.backend().borrow_mut().set_animated_f32_impl(&row1, AnimProp::ZIndex, 5.0);
        assert_eq!(f.hit_row(), 1);

        *f.zs.borrow_mut() = vec![None, None, Some(1)];
        crate::virtualizer::data_changed(&f.scroller);
        f.frame();
        assert_eq!(f.released.borrow().len(), 3, "every old row released");
        assert_eq!(f.hit_row(), 2);
        assert_eq!(f.paint_order(), [0, 1, 2]);

        *f.zs.borrow_mut() = vec![Some(4), None, None];
        crate::virtualizer::data_changed(&f.scroller);
        f.frame();
        assert_eq!(f.hit_row(), 0);
    }
}

/// A `keyboard_avoiding_view` and the overlap last applied to it.
pub(crate) struct KeyboardAvoider {
    pub(crate) node: Weak<RefCell<NodeData>>,
    pub(crate) avoid: runtime_shared::KeyboardAvoid,
    /// The overlap now applied: keyboard padding for `Padding`, the lift
    /// a `Translate` avoider is at or heading to.
    pub(crate) applied: f32,
    /// A `Translate` avoider's lift moving in step with the keyboard.
    pub(crate) lift: Option<LiftTween>,
}

/// A `Translate` avoider's lift sliding between two heights on the
/// keyboard's own timing.
#[derive(Clone, Copy)]
pub(crate) struct LiftTween {
    pub(crate) from: f32,
    pub(crate) to: f32,
    pub(crate) started: crate::time::Instant,
    pub(crate) duration: std::time::Duration,
    pub(crate) easing: runtime_shared::Easing,
}

impl LiftTween {
    /// The lift at `now`, and whether the tween is still running.
    pub(crate) fn sample(&self, now: crate::time::Instant) -> (f32, bool) {
        let dur = self.duration.as_secs_f32();
        let elapsed = now.saturating_duration_since(self.started).as_secs_f32();
        if dur <= 0.0 || elapsed >= dur {
            return (self.to, false);
        }
        let t = runtime_shared::animation::curve::apply_easing(elapsed / dur, self.easing);
        (self.from + (self.to - self.from) * t, true)
    }
}

impl WgpuBackend {
    /// Queue the Robot's key `press` for the host, as a press and a
    /// release through `Host::key` (see `injected_keys`): the path a
    /// shell's real keys take, so a focused field's `on_key_down`, its
    /// editing shortcuts and the app's key listeners all see it.
    pub(crate) fn native_key_impl(
        &self,
        press: &runtime_vocabulary::caps::KeyPress,
    ) -> Option<runtime_vocabulary::caps::NativeInjection> {
        use render_api::{Key, KeyEvent, KeyModifiers};
        let key = match press.key.as_str() {
            "Enter" => Key::Enter,
            "Escape" => Key::Escape,
            "Tab" => Key::Tab,
            "Backspace" => Key::Backspace,
            "Delete" => Key::Delete,
            "Insert" => Key::Insert,
            "Home" => Key::Home,
            "End" => Key::End,
            "PageUp" => Key::PageUp,
            "PageDown" => Key::PageDown,
            "ArrowUp" => Key::ArrowUp,
            "ArrowDown" => Key::ArrowDown,
            "ArrowLeft" => Key::ArrowLeft,
            "ArrowRight" => Key::ArrowRight,
            "Shift" => Key::Shift,
            "Control" => Key::Control,
            "Alt" => Key::Alt,
            "Meta" => Key::Meta,
            "CapsLock" => Key::CapsLock,
            k if k.chars().count() == 1 => Key::Character,
            k => match k.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()) {
                Some(n) => Key::F(n),
                None => Key::Unknown,
            },
        };
        let down = KeyEvent {
            key,
            // What the platform's text path delivers: nothing for a chord.
            text: press.text().map(String::from),
            modifiers: KeyModifiers { shift: press.shift, ctrl: press.ctrl, alt: press.alt, meta: press.meta },
            pressed: true,
            code: press.code.clone(),
            repeat: false,
        };
        let up = KeyEvent { pressed: false, text: None, ..down.clone() };
        let weak = self.self_weak.get()?.clone();
        Some(Box::new(move || {
            let rc = weak.upgrade().ok_or("the GPU backend is gone")?;
            rc.try_borrow_mut().map_err(|_| "the GPU backend is busy")?.injected_keys.extend([down.clone(), up.clone()]);
            request_redraw();
            Ok(())
        }))
    }
}

/// One queued Robot pointer step (see `WgpuBackend::injected_pointer`).
#[derive(Clone, Copy, Debug)]
pub(crate) enum InjectedPointer {
    Down(render_api::PointerEvent),
    Move(render_api::PointerEvent),
    Up(render_api::PointerEvent),
}

impl WgpuBackend {
    /// Queue the Robot's pointer `steps` for the host (see
    /// `injected_pointer`). A touch skin (iOS, Android) gets one finger and
    /// refuses a hover or a secondary click, as the touch backends do; a
    /// desktop skin gets the mouse.
    pub(crate) fn native_pointer_impl(
        &self,
        steps: &[runtime_vocabulary::caps::PointerStep],
    ) -> Option<runtime_vocabulary::caps::NativeInjection> {
        use render_api::{PointerButton, PointerEvent, PointerId};
        use runtime_vocabulary::caps::PointerStepPhase as P;
        let touch = matches!(self.platform_impl(), runtime_shared::Platform::Ios | runtime_shared::Platform::Android);
        // A finger id no shell hands out, so a Robot touch never merges
        // with a real one in progress.
        let id = if touch { PointerId(u64::MAX) } else { PointerId::MOUSE };
        let ev = |x: f32, y: f32, button| PointerEvent { id, button, position: (x, y) };
        let mut queue = Vec::new();
        for s in steps {
            match s.phase {
                P::Down => queue.push(InjectedPointer::Down(ev(s.x, s.y, PointerButton::Primary))),
                P::Move => queue.push(InjectedPointer::Move(ev(s.x, s.y, PointerButton::Primary))),
                P::Up => queue.push(InjectedPointer::Up(ev(s.x, s.y, PointerButton::Primary))),
                P::Hover if !touch => queue.push(InjectedPointer::Move(ev(s.x, s.y, PointerButton::Primary))),
                P::SecondaryClick if !touch => {
                    queue.push(InjectedPointer::Down(ev(s.x, s.y, PointerButton::Secondary)));
                    queue.push(InjectedPointer::Up(ev(s.x, s.y, PointerButton::Secondary)));
                }
                P::Hover | P::SecondaryClick => return None,
            }
        }
        let weak = self.self_weak.get()?.clone();
        Some(Box::new(move || {
            let rc = weak.upgrade().ok_or("the GPU backend is gone")?;
            rc.try_borrow_mut().map_err(|_| "the GPU backend is busy")?.injected_pointer.extend(queue);
            request_redraw();
            Ok(())
        }))
    }
}
