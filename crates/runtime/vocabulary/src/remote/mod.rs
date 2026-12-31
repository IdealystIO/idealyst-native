//! The remote element codec: how a remote component's `Element` tree crosses
//! from its wasm bundle to the host app (crates/streaming).
//!
//! A remote bundle runs the real framework code — `#[component]`, `ui!`,
//! builders — against the bridged kernel, so its signals and effects already
//! live in the host's graph (runtime-world `bridge`). What it cannot hand
//! over directly is the `Element` it builds: payloads are `Box<dyn Any>` and
//! full of closures. So:
//!
//! - **[`bundle`]** (in the bundle) walks the tree into a [`Node`] — plain
//!   data. Every closure (a `Value::Dyn` getter, an `on_press`, a `Dyn`
//!   hole's builder, a keyed list's items and render, a stylesheet) is kept
//!   in a bundle-side table under a callback id, and the id crosses instead.
//!   A component's `Owned` crosses as the host scope id it already is.
//! - **[`host`]** (in the app) turns a [`Node`] back into an `Element` of
//!   real prims whose closures call the bundle by id, through a [`host::Link`].
//!   When the host drops such a closure its id is released, and the bundle
//!   frees the closure — the same lifetime rule the kernel's proxies follow.
//!
//! The decoded tree is then realized by the host's ordinary registry and
//! backend. Nothing on the host knows the subtree came from a bundle.
//!
//! # Plain data, and every primitive decided
//!
//! [`crossing`] names every builtin payload and says whether it crosses.
//! The `remote_elements` test fails when `register_builtins` gains a
//! payload this table has no entry for, so adding a primitive forces the
//! decision. A payload that does not cross panics at encode, naming itself
//! — never silently dropped. The same goes for a field of a crossing
//! payload that the codec does not carry yet (an `on_touch`, a `ref`).
//!
//! # App components are imported, not bundled
//!
//! A bundle uses the app's own components (idea-ui's `Card`, the app's
//! `Avatar`) by NAME: [`bundle::import`] emits a [`Node::Import`], and the
//! host looks the name up among the components it registered with
//! [`host::register_import`]. A bundle that needs a component the app does
//! not export fails to decode with [`host::DecodeError::MissingImport`] — the
//! "old binary, new bundle" case, reported instead of half-rendered.
//!
//! # Styles keep the app's theme
//!
//! Style rules cross with token NAMES intact (`runtime-shared`'s
//! `remote-serde`), so the app's theme resolves them. A stylesheet crosses
//! as its shape ([`runtime_shared::SheetShape`]); the host rebuilds the same
//! sheet with every closure proxied back to the bundle, and the host's style
//! engine (state, breakpoint and container overlays, the variant cache)
//! treats it as it treats any sheet.

use serde::{Deserialize, Serialize};

use runtime_shared::{SheetShape, StyleRules, VariantSet};

#[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
pub mod bundle;
pub mod bulk;
pub mod handles;
#[cfg(not(idealyst_stream_guest))]
pub mod host;
/// The app's registrations bundles reach by name, on every target
/// ([`table::app_components`], [`table::install`] on wasm32).
#[cfg(not(idealyst_stream_guest))]
pub mod table;
pub mod host_fn;
/// Plugin points: signatures an app declares that bundles implement
/// ([`point::PluginPoint`]).
pub mod point;
/// What a sandboxed bundle's trees may build ([`sandbox::ComponentSet`],
/// [`sandbox::TreeSandbox`]).
pub mod sandbox;
pub use host_fn::HostFnDef;
pub mod shape;
pub mod site;
pub use shape::RemoteShape;
/// The bundle half's wasm exports.
#[cfg(idealyst_stream_guest)]
pub mod wasm;

/// The codec's format version. A bundle reports the one it was built with
/// (`idealyst_ui_codec_version`) and the app refuses a bundle whose
/// version differs: two builds that disagree about how a value is laid out
/// would otherwise misread each other's bytes, sometimes into plausible
/// values. Raise it with every change to how a value encodes.
///
/// - 1: every value through postcard (implicit: those bundles report none).
/// - 2: a list of numbers is one little-endian byte run ([`bulk`]).
/// - 3: [`Node::View`] carries `keyboard_avoid` (`keyboard_avoiding_view`).
/// - 4: [`Node::TextInput`], [`Node::TextArea`], [`Node::Toggle`] and
///   [`Node::Slider`] carry `disabled`.
/// - 5: [`Node::TextInput`] carries `keyboard` (the soft-keyboard hint).
/// - 6: [`Node::Pressable`] carries `on_hover`.
/// - 7: [`Node::ScrollView`] carries `axis` (a [`runtime_shared::ScrollAxis`])
///   in place of `horizontal`.
/// - 8: [`Node::View`] and [`Node::Pressable`] carry `on_focus`.
/// - 9: [`TextContent::Runs`] is a [`Val`] (a reactive run list crosses
///   as a getter). `&'static str`, `ImageSource` and `KeyboardKind` cross
///   as props and plain data: a field of one of those types, which a
///   bundle used to send as nothing, now carries its value.
/// - 10: [`Node::Pressable`] carries `a11y_state`; [`WirePortalTarget::Anchor`]
///   carries `collision_insets`; a [`runtime_shared::style::Length`] can be
///   `FitContent`.
/// - 11: a [`KeyboardKind`](runtime_shared::primitives::text_input::KeyboardKind)
///   can be `SignedDecimal`.
/// - 12: [`Node::Text`] carries `selectable` (`text(selectable = true)`).
/// - 13: [`Node::Pressable`] carries `activation` (a
///   [`runtime_shared::PressActivation`]).
/// - 14: [`Node::VirtualGrid`] carries `frozen` (a
///   [`runtime_shared::primitives::virtual_grid::FrozenPanes`]).
/// - 15: [`Node::TextInput`] and [`Node::TextArea`] carry
///   `placeholder_color`.
/// - 16: [`Node::TextInput`] carries `content_sensitivity`.
/// - 17: [`Node::TextInput`] carries `return_key`.
/// - 18: [`Node::SwapNavigator`] carries `back_history`, and its
///   `WireSwapNav` carries `can_go_back` and `back`.
/// - 19: [`Node::TextArea`] carries `on_selection_change`.
/// - 20: [`Node::VirtualGrid`]'s `overscan` is a
///   [`runtime_shared::primitives::virtual_grid::GridOverscan`] (per axis).
/// - 21: [`Node::Virtualizer`] carries `anchor`, `on_start_reached`,
///   `start_reached_threshold` and `on_at_end`.
/// - 22: [`Node::SwapNavigator`] and [`Node::StackNavigator`] carry
///   `scroll_restoration`.
/// - 23: [`Node::TextArea`] carries `return_key`; a key handler's
///   [`KeyEvent`](runtime_shared::primitives::key::KeyEvent) carries
///   `composing` and `source`.
/// - 24: [`Node::Text`] carries `on_link`, and a
///   [`TextRun`](runtime_shared::TextRun) carries `link`.
/// - 25: [`Node::Virtualizer`] carries `content_inset_start` and
///   `content_inset_end`.
/// - 26: [`Node::TextInput`] and [`Node::TextArea`] carry `on_paste`
///   (a [`WirePaste`]).
/// - 27: [`Node::View`] carries `focusable`, `on_key_down`, `on_key_up`,
///   `on_text` (a [`TextEvent`](runtime_shared::TextEvent)) and
///   `on_focus_change`; a view handle takes `Focus` and `Blur`.
/// - 28: a [`PressActivation`](runtime_shared::PressActivation), a
///   `Fn() -> bool` predicate and a `Fn(&PasteEvent)` handler cross as app
///   component props (`Button(activation)`, `Field(trailing_when)`,
///   `Field(on_paste)`): a field of one of those types, which a bundle used
///   to send as nothing, now carries its value.
/// - 29: [`A11y`] carries `heading_level`; [`Node::View`] carries
///   `on_mount`.
/// - 30: [`Node::Link`] carries `target`.
/// - 31: [`Node::Image`] carries `srcset`, `loading`, `fetch_priority`
///   and `size`.
/// - 32: [`Node::View`] carries `anchor` and `scroll_margin_top`,
///   [`Node::Link`] carries `anchor`, and [`Node::ScrollView`] carries
///   `scroll_padding_top`.
/// - 33: the props that became live cross as a [`Val`]: on
///   [`Node::View`], [`Node::Pressable`], [`Node::Text`], [`Node::Button`],
///   [`Node::Link`], [`Node::Slider`], [`Node::ActivityIndicator`],
///   [`Node::TextArea`], [`Node::ScrollView`], [`Node::Presence`],
///   [`Node::Portal`] and [`Node::Virtualizer`]; [`A11y`] carries `live`.
/// - 34: [`StyleRules`](runtime_shared::StyleRules) carries `hit_slop_top`,
///   `hit_slop_right`, `hit_slop_bottom`, `hit_slop_left` and
///   `min_hit_size`, right after `pointer_events` (a style crosses by
///   position).
/// - 35: [`Node::StackNavigator`] carries `presenters`, `presentations` and
///   `screen_behavior`, its `WireStackNav` carries `presented`,
///   [`Node::Portal`] carries `on_back`, [`Node::App`] is new, and a
///   navigator handle takes `NavShow`.
/// - 36: [`Node::View`] carries `keeps_keyboard`.
/// - 37: [`Node::StackNavigator`] carries `default_detail`, its
///   `WireStackNav` carries `front_path` and `WirePresented` carries
///   `keeps_open`.
/// - 38: `WirePresentation` carries `in_fragment`, and `WireDefaultDetail` an
///   optional `in_fragment`.
pub const CODEC_VERSION: u32 = 38;

/// A bundle-side callback id. Local to one bundle: a host serving several
/// bundles holds one [`host::Link`] per bundle.
pub type Cb = u32;

/// A tree as it crosses in a reply: its root, and what crossed with it.
#[derive(Serialize, Deserialize, Debug)]
pub struct Tree {
    pub node: Node,
    pub crossed: Crossed,
}

/// Everything a [`Tree`] handed the app a copy of — so an app that fails
/// to decode it part-way (an import it doesn't have, props that don't
/// decode) can release what it never reached. Without it, each callback id
/// and scope past the failure point stayed live in the bundle for good,
/// including ids inside import props, which only their component can parse.
#[derive(Serialize, Deserialize, Debug, Default)]
pub struct Crossed {
    /// Callback ids registered for this tree, as `first..=last` ranges
    /// (one for the encode, one per imported component's props, which
    /// were sent when the bundle built the element): each crossed once.
    pub fresh: Vec<(Cb, Cb)>,
    /// Existing ids that crossed again (a shared stylesheet), with how many
    /// times. Counted rather than listed: a screen re-crosses a few sheets
    /// once per styled node, and this record is built (in interpreted
    /// code) and sent with every tree.
    /// crossing.
    pub again: Vec<(Cb, u32)>,
    /// Scopes released into the tree ([`Node::Owned`]).
    pub scopes: Vec<u32>,
}

/// One node of a remote tree.
///
/// This is the remote codec's own wire shape, not author API: only the
/// codec (`remote::bundle` encodes, `remote::host` decodes) builds or
/// matches it, and its variants change with [`CODEC_VERSION`].
#[derive(Serialize, Deserialize, Debug)]
pub enum Node {
    View {
        common: Common,
        safe_area: Val<u8>,
        preserves_focus: Val<bool>,
        /// `keeps_keyboard = true` (CODEC_VERSION 36).
        keeps_keyboard: bool,
        is_container: bool,
        /// `Some` for a `keyboard_avoiding_view` (CODEC_VERSION 3).
        /// `(behavior, animated)`.
        keyboard_avoid: Option<(Val<runtime_shared::KeyboardAvoidBehavior>, Val<bool>)>,
        /// Event handlers, each a callback taking the encoded event and
        /// replying the encoded response (see [`Handler`]).
        on_touch: Option<Cb>,
        on_wheel: Option<Cb>,
        on_hover: Option<Cb>,
        /// Takes a `bool` (CODEC_VERSION 8).
        on_focus: Option<Cb>,
        /// `focusable = …` (CODEC_VERSION 27).
        focusable: Option<Val<bool>>,
        /// Take a [`KeyEvent`](runtime_shared::KeyEvent), reply a
        /// [`KeyOutcome`](runtime_shared::KeyOutcome) (CODEC_VERSION 27).
        on_key_down: Option<Cb>,
        on_key_up: Option<Cb>,
        /// Takes a [`TextEvent`](runtime_shared::TextEvent) (CODEC_VERSION 27).
        on_text: Option<Cb>,
        /// Takes a `bool` (CODEC_VERSION 27).
        on_focus_change: Option<Cb>,
        /// Takes a [`WireFileDrop`].
        on_file_drop: Option<Cb>,
        /// The view's `on_mount` hooks, called like `Common::fill` with
        /// the app's handle id, and only where the app's host runs mount
        /// hooks (CODEC_VERSION 29).
        on_mount: Option<Cb>,
        /// `anchor = "…"` and `scroll_margin_top = …` (CODEC_VERSION 32).
        anchor: Option<String>,
        scroll_margin_top: Option<Val<f32>>,
        children: Vec<Node>,
    },
    Pressable {
        common: Common,
        on_press: Cb,
        /// Release or press-down activation (CODEC_VERSION 13).
        activation: Val<runtime_shared::PressActivation>,
        /// Takes a `bool` (CODEC_VERSION 6).
        on_hover: Option<Cb>,
        /// Takes a `bool` (CODEC_VERSION 8).
        on_focus: Option<Cb>,
        disabled: Option<Val<bool>>,
        /// [`AccessibilityTraits`](runtime_shared::accessibility::AccessibilityTraits)
        /// bits (CODEC_VERSION 10).
        a11y_state: Option<Val<u16>>,
        preserves_focus: Val<bool>,
        children: Vec<Node>,
    },
    Text {
        common: Common,
        content: TextContent,
        /// `text(selectable = true)` (CODEC_VERSION 12).
        selectable: Val<bool>,
        /// The text's link handler: called with an activated link run's
        /// target, answering a
        /// [`LinkAction`](runtime_shared::LinkAction) (CODEC_VERSION 24).
        on_link: Option<Cb>,
    },
    Button {
        common: Common,
        label: Val<String>,
        on_press: WireAction,
        leading_icon: Option<Val<WireIcon>>,
        trailing_icon: Option<Val<WireIcon>>,
        disabled: Option<Val<bool>>,
    },
    Image {
        common: Common,
        src: Val<String>,
        alt: Val<Option<String>>,
        /// Takes an `ImageLoadEvent`.
        on_load: Option<Cb>,
        on_error: Option<Cb>,
        asset: Option<WireAsset>,
        srcset: Option<Val<runtime_shared::ImageSrcSet>>,
        loading: runtime_shared::ImageLoading,
        fetch_priority: runtime_shared::FetchPriority,
        size: Option<Val<runtime_shared::ImageSize>>,
    },
    Icon {
        common: Common,
        data: Val<WireIcon>,
        color: Option<Val<runtime_shared::Color>>,
        stroke: Option<Val<f32>>,
        draw_in: Option<runtime_shared::primitives::icon::StrokeAnimation>,
    },
    Link {
        common: Common,
        url: Val<String>,
        route: Option<String>,
        external: bool,
        /// Where it opens on web (CODEC_VERSION 30).
        target: Val<runtime_shared::primitives::link::LinkTarget>,
        /// A route link's in-page anchor (CODEC_VERSION 32).
        anchor: Option<Val<String>>,
        on_activate: Option<Cb>,
        children: Vec<Node>,
    },
    Toggle {
        common: Common,
        value: Val<bool>,
        /// Takes a `bool`.
        on_change: Cb,
        /// `Some` when the author bound `disabled` (CODEC_VERSION 4).
        disabled: Option<Val<bool>>,
    },
    Slider {
        common: Common,
        value: Val<f32>,
        /// Takes an `f32`.
        on_change: Cb,
        min: Val<f32>,
        max: Val<f32>,
        step: Option<Val<f32>>,
        /// `Some` when the author bound `disabled` (CODEC_VERSION 4).
        disabled: Option<Val<bool>>,
    },
    ActivityIndicator {
        common: Common,
        size: Val<runtime_shared::primitives::activity_indicator::ActivityIndicatorSize>,
        color: Option<Val<runtime_shared::Color>>,
    },
    TextInput {
        common: Common,
        value: Val<String>,
        /// Takes a `String`.
        on_change: Cb,
        /// Takes a `KeyEvent`, replies a `KeyOutcome`.
        on_key_down: Option<Cb>,
        /// Replies a `BlurOutcome`.
        on_blur: Option<Cb>,
        /// Takes a `bool`.
        on_focus: Option<Cb>,
        /// Takes a [`WirePaste`], replies whether the handler skipped the
        /// paste's text (CODEC_VERSION 26).
        on_paste: Option<Cb>,
        placeholder: Val<Option<String>>,
        secure: Val<bool>,
        /// The soft-keyboard hint (CODEC_VERSION 5).
        keyboard: Val<runtime_shared::primitives::text_input::KeyboardKind>,
        /// Whether a screen share may show it (CODEC_VERSION 16).
        content_sensitivity: Val<runtime_shared::primitives::text_input::ContentSensitivity>,
        /// The soft keyboard's return-key label (CODEC_VERSION 17).
        return_key: Val<runtime_shared::primitives::text_input::ReturnKey>,
        /// The placeholder's ink (CODEC_VERSION 15).
        placeholder_color: Val<Option<runtime_shared::Color>>,
        /// `Some` when the author bound `disabled` (CODEC_VERSION 4).
        disabled: Option<Val<bool>>,
    },
    TextArea {
        common: Common,
        value: Val<String>,
        on_change: Cb,
        on_key_down: Option<Cb>,
        /// Takes a `Range<usize>` (CODEC_VERSION 19).
        on_selection_change: Option<Cb>,
        /// As [`Node::TextInput`]'s (CODEC_VERSION 26).
        on_paste: Option<Cb>,
        placeholder: Val<Option<String>>,
        /// The placeholder's ink (CODEC_VERSION 15).
        placeholder_color: Val<Option<runtime_shared::Color>>,
        wrap: Val<bool>,
        min_rows: Option<Val<u32>>,
        max_rows: Option<Val<u32>>,
        /// The soft keyboard's return key (CODEC_VERSION 23).
        return_key: Val<runtime_shared::primitives::text_input::ReturnKey>,
        /// `Some` when the author bound `disabled` (CODEC_VERSION 4).
        disabled: Option<Val<bool>>,
    },
    ScrollView {
        common: Common,
        /// Which axes scroll (CODEC_VERSION 7).
        axis: runtime_shared::ScrollAxis,
        /// Takes `(f32, f32)`.
        on_scroll: Option<Cb>,
        on_end_reached: Option<Cb>,
        end_reached_threshold: Val<f32>,
        safe_area: Option<Val<u8>>,
        bounces: Option<Val<bool>>,
        always_bounce: Option<Val<bool>>,
        /// `scroll_padding_top = …` (CODEC_VERSION 32).
        scroll_padding_top: Option<Val<f32>>,
        children: Vec<Node>,
    },
    /// A static `for` lowering: `row` takes a `usize`, replies a [`Node`].
    Repeat { count: usize, row: Cb },
    Presence {
        test_id: Option<String>,
        a11y: Option<Box<A11y>>,
        fill: Option<Cb>,
        /// Replies a [`Node`].
        child: Cb,
        /// Replies a `bool`.
        present: Cb,
        enter: Option<Val<runtime_shared::primitives::presence::PresenceAnim>>,
        exit: Option<Val<runtime_shared::primitives::presence::PresenceAnim>>,
    },
    Portal {
        target: Val<WirePortalTarget>,
        fill: Option<Cb>,
        on_dismiss: Option<Cb>,
        /// System Back alone (CODEC_VERSION 35).
        on_back: Option<Cb>,
        trap_focus: Val<bool>,
        style: Option<Box<Style>>,
        a11y: Option<Box<A11y>>,
        children: Vec<Node>,
    },
    Virtualizer {
        common: Common,
        /// Replies a `usize`.
        item_count: Cb,
        /// Takes a `usize`, replies a `u64`.
        item_key: Cb,
        /// Whether sizes are measured (`ItemSize::Measured`) or known.
        measured: bool,
        /// Takes a `usize`, replies an `f32`.
        item_size: Cb,
        /// Takes a `usize`, replies a [`Node`].
        render_item: Cb,
        /// `(capture, differs)`: `capture` takes a `usize` and replies an
        /// `Option<Cb>` (a snapshot held bundle-side, released by the host
        /// when it drops it); `differs` takes `(snapshot, usize)`, replies a
        /// `bool`.
        item_diff: Option<(Cb, Cb)>,
        overscan: Val<f32>,
        layout: runtime_shared::primitives::virtualizer::VirtualLayout,
        /// Each overrides its field of `layout`.
        lanes: Option<Val<runtime_shared::primitives::virtualizer::Lanes>>,
        main_spacing: Option<Val<f32>>,
        cross_spacing: Option<Val<f32>>,
        on_scroll: Option<Cb>,
        on_end_reached: Option<Cb>,
        end_reached_threshold: Val<f32>,
        safe_area: Option<Val<u8>>,
        anchor: runtime_shared::primitives::virtualizer_anchor::ListAnchor,
        on_start_reached: Option<Cb>,
        start_reached_threshold: f32,
        /// The `start_reached_threshold` prop, when set.
        start_reached_live: Option<Val<f32>>,
        /// Takes a `bool`.
        on_at_end: Option<Cb>,
        content_inset_start: Option<Val<f32>>,
        content_inset_end: Option<Val<f32>>,
    },
    VirtualGrid {
        common: Common,
        /// Each replies a `usize`.
        col_count: Cb,
        row_count: Cb,
        /// Each takes a `usize`, replies an `f32`.
        col_width: Cb,
        row_height: Cb,
        /// Takes `(usize, usize)`, replies a `u64`.
        cell_key: Cb,
        /// Takes `(usize, usize)`, replies a [`Node`].
        render_cell: Cb,
        overscan: runtime_shared::primitives::virtual_grid::GridOverscan,
        on_scroll: Option<Cb>,
        frozen: runtime_shared::primitives::virtual_grid::FrozenPanes,
    },
    StackNavigator {
        config: WireNavConfig,
        /// The author layout: replies a [`Node`]. Reads `StackNav` from
        /// context, which crosses from the app (`navigation_contexts`).
        layout: Option<Cb>,
        retention: crate::prims::StackRetention,
        style: Option<Box<Style>>,
        a11y: Option<Box<A11y>>,
        /// Takes the app's id for the navigator's handle.
        on_handle: Option<Cb>,
        nav_label: Option<String>,
        scroll_restoration: bool,
        /// The surfaces the routes draw, each once however many routes
        /// share it: that identity is what stacks them in one surface.
        presenters: Vec<WirePresenter>,
        presentations: Vec<WirePresentation>,
        default_detail: Option<WireDefaultDetail>,
        /// Takes a screen's options id (`Option<Cb>`); replies
        /// `Option<(back_enabled, fullscreen)>`.
        screen_behavior: Option<Cb>,
    },
    SwapNavigator {
        config: WireNavConfig,
        layout: Option<Cb>,
        mount_policy: crate::prims::MountPolicy,
        /// `(route, select args)`: replies `Option<(String, Cb)>` — a url and
        /// a params item held bundle-side.
        select_args: Vec<(String, Cb)>,
        style: Option<Box<Style>>,
        a11y: Option<Box<A11y>>,
        on_handle: Option<Cb>,
        nav_label: Option<String>,
        back_history: bool,
        scroll_restoration: bool,
    },
    NavigatorOutlet {
        style: Option<Box<Style>>,
        a11y: Option<Box<A11y>>,
    },
    Fragment(Vec<Node>),
    /// An element the app builds, by its `Held::Element` id: a stack's
    /// surface slot, or the outlet of a surface.
    App { id: u32 },
    /// `dyn_element`: rebuild on every fire. `build` replies a [`Node`].
    Dyn { build: Cb },
    /// `dyn_keyed` / `dyn_guarded`: `changed` replies a `bool`, `build` a
    /// [`Node`].
    Guarded { changed: Cb, build: Cb },
    /// `keyed`: `items` replies `Vec<(WireKey, Cb)>` (each row's item held
    /// bundle-side); `render` takes an item's id and replies a [`Node`].
    Keyed { items: Cb, render: Cb },
    /// A component boundary: the scope id is the host's (see
    /// `runtime_world::remote::claim_scope`).
    Owned { scope: u32, element: Box<Node> },
    /// An app component, by name; `props` are its serialized props.
    Import { name: String, props: Vec<u8>, children: Vec<Node> },
}

/// A `text`'s content.
#[derive(Serialize, Deserialize, Debug)]
pub enum TextContent {
    Value(Val<String>),
    /// Styled runs; a getter replies `Vec<TextRun>` (CODEC_VERSION 9).
    Runs(Val<Vec<runtime_shared::styled_text::TextRun>>),
}

/// An `IconData`. Its paths are `&'static` on the prim, so the host interns
/// each distinct icon (see `host::intern_icon`).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct WireIcon {
    pub view_box: (u16, u16),
    pub paths: Vec<String>,
    pub fill_rule: runtime_shared::primitives::icon::FillRule,
    pub filled: bool,
}

impl From<runtime_shared::primitives::icon::IconData> for WireIcon {
    fn from(i: runtime_shared::primitives::icon::IconData) -> Self {
        WireIcon {
            view_box: i.view_box,
            paths: i.paths.iter().map(|p| p.to_string()).collect(),
            fill_rule: i.fill_rule,
            filled: i.filled,
        }
    }
}

/// The most the interners below leak for the process's life, in bytes.
/// The prims hold names, icons and asset bytes as `&'static` (and props
/// hold test ids and other `&'static str`s), so what crosses is leaked once
/// per DISTINCT value — bounded, for a real bundle, by what it ships (its
/// string literals, icons and `include_bytes!` assets; fonts and images run
/// to a few MB) times the versions loaded. A bundle that keeps
/// sending NEW values (generated, or hostile) would grow the app without
/// limit; past this budget the interners answer placeholders and the app
/// stops the bundle ([`take_intern_exceeded`]). 64 MB is an order of
/// magnitude above any bundle's assets we have measured.
pub(crate) const INTERN_BUDGET_BYTES: usize = 64 << 20;

static INTERN_BUDGET: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(INTERN_BUDGET_BYTES);
static INTERNED_BYTES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Lower the interning budget, for tests that exercise it without
/// allocating 64 MB. Process-global: use from a test binary of its own.
#[doc(hidden)]
pub fn __set_intern_budget(bytes: usize) {
    INTERN_BUDGET.store(bytes, std::sync::atomic::Ordering::Relaxed);
}
static INTERN_EXCEEDED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Account for `n` bytes about to be leaked: `false` (and the budget
/// marked exceeded) when they would pass [`INTERN_BUDGET_BYTES`].
pub(crate) fn charge_intern(n: usize) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    let mut current = INTERNED_BYTES.load(Relaxed);
    loop {
        let budget = INTERN_BUDGET.load(Relaxed);
        let Some(next) = current.checked_add(n).filter(|&t| t <= budget) else {
            INTERN_EXCEEDED.store(true, Relaxed);
            return false;
        };
        match INTERNED_BYTES.compare_exchange_weak(current, next, Relaxed, Relaxed) {
            Ok(_) => return true,
            Err(now) => current = now,
        }
    }
}

/// Whether an interner refused a value since the last call (and clear it):
/// the app checks after decoding a bundle's tree, and stops the bundle.
pub(crate) fn take_intern_exceeded() -> bool {
    INTERN_EXCEEDED.swap(false, std::sync::atomic::Ordering::Relaxed)
}

/// Interned `'static` copies of what crosses as owned data but is
/// `'static` on the other side (an icon's paths, a name, a `test_id`). Either side may
/// need them: the app for a bundle's icon, a bundle for one the app sends.
/// Each distinct value is leaked once, within [`INTERN_BUDGET_BYTES`]
/// (past it: `""`).
pub(crate) fn intern(s: &str) -> &'static str {
    use std::collections::HashSet;
    use std::sync::{Mutex, OnceLock};
    static NAMES: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    let mut names = NAMES.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&n) = names.get(s) {
        return n;
    }
    if !charge_intern(s.len()) {
        return "";
    }
    let n: &'static str = Box::leak(s.to_owned().into_boxed_str());
    names.insert(n);
    n
}

/// An `IconData` built from what crossed (see [`intern`]).
pub(crate) fn intern_icon(w: WireIcon) -> runtime_shared::primitives::icon::IconData {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    use runtime_shared::primitives::icon::IconData;
    static ICONS: OnceLock<Mutex<HashMap<(Vec<String>, (u16, u16), bool, u8), IconData>>> = OnceLock::new();
    let rule = w.fill_rule as u8;
    let key = (w.paths, w.view_box, w.filled, rule);
    let mut icons = ICONS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = icons.get(&key) {
        return *i;
    }
    // The path slice and the map's key copy, beyond the interned strings.
    let overhead = key.0.len() * std::mem::size_of::<&str>() + key.0.iter().map(String::len).sum::<usize>();
    if !charge_intern(overhead) {
        return IconData { view_box: (0, 0), paths: &[], fill_rule: w.fill_rule, filled: false };
    }
    let paths: Vec<&'static str> = key.0.iter().map(|p| intern(p)).collect();
    let icon = IconData { view_box: w.view_box, paths: Box::leak(paths.into_boxed_slice()), fill_rule: w.fill_rule, filled: w.filled };
    icons.insert(key, icon);
    icon
}

/// An image `Asset`: its id and where its bytes are. Embedded bytes cross
/// with it (a bundle's own asset); a bundled path names a file the APP
/// ships.
#[derive(Serialize, Deserialize, Debug)]
pub struct WireAsset {
    pub id: u64,
    pub source: WireAssetSource,
}

#[derive(Serialize, Deserialize, Debug)]
pub enum WireAssetSource {
    Embedded { bytes: Vec<u8>, extension: String },
    Bundled { path: String },
    BundledEmbedded { path: String, bytes: Vec<u8>, extension: String },
    Remote { url: String },
}

impl From<runtime_shared::assets::Asset<runtime_shared::assets::kinds::Image>> for WireAsset {
    fn from(a: runtime_shared::assets::Asset<runtime_shared::assets::kinds::Image>) -> Self {
        WireAsset { id: a.id.0, source: a.source.into() }
    }
}

impl From<runtime_shared::assets::AssetSource> for WireAssetSource {
    fn from(s: runtime_shared::assets::AssetSource) -> Self {
        use runtime_shared::assets::AssetSource;
        match s {
            AssetSource::Embedded { bytes, extension } => {
                WireAssetSource::Embedded { bytes: bytes.to_vec(), extension: extension.to_owned() }
            }
            AssetSource::Bundled { path } => WireAssetSource::Bundled { path: path.to_owned() },
            AssetSource::BundledEmbedded { path, bytes, extension } => WireAssetSource::BundledEmbedded {
                path: path.to_owned(),
                bytes: bytes.to_vec(),
                extension: extension.to_owned(),
            },
            AssetSource::Remote { url } => WireAssetSource::Remote { url: url.to_owned() },
        }
    }
}

impl WireAsset {
    /// The image asset this names, its strings and bytes interned (an
    /// `Asset` holds them as `&'static`).
    pub(crate) fn interned(self) -> runtime_shared::assets::Asset<runtime_shared::assets::kinds::Image> {
        runtime_shared::assets::Asset::new(runtime_shared::assets::AssetId(self.id), self.source.interned())
    }
}

impl WireAssetSource {
    pub(crate) fn interned(self) -> runtime_shared::assets::AssetSource {
        use runtime_shared::assets::AssetSource;
        match self {
            WireAssetSource::Embedded { bytes, extension } => {
                AssetSource::Embedded { bytes: intern_bytes(bytes), extension: intern(&extension) }
            }
            WireAssetSource::Bundled { path } => AssetSource::Bundled { path: intern(&path) },
            WireAssetSource::BundledEmbedded { path, bytes, extension } => AssetSource::BundledEmbedded {
                path: intern(&path),
                bytes: intern_bytes(bytes),
                extension: intern(&extension),
            },
            WireAssetSource::Remote { url } => AssetSource::Remote { url: intern(&url) },
        }
    }
}

/// An asset's bytes as `'static`, as [`intern`] does a string: one leak per
/// DISTINCT blob, within [`INTERN_BUDGET_BYTES`] (past it: empty).
fn intern_bytes(b: Vec<u8>) -> &'static [u8] {
    use std::collections::HashSet;
    use std::sync::{Mutex, OnceLock};
    static BLOBS: OnceLock<Mutex<HashSet<&'static [u8]>>> = OnceLock::new();
    let mut blobs = BLOBS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&x) = blobs.get(&b[..]) {
        return x;
    }
    if !charge_intern(b.len()) {
        return &[];
    }
    let x: &'static [u8] = Box::leak(b.into_boxed_slice());
    blobs.insert(x);
    x
}

/// A `FileDropEvent` without the web-only opaque `source` (a bundle runs on
/// native targets, where files carry a path).
#[derive(Serialize, Deserialize, Debug)]
pub struct WireFileDrop {
    pub phase: WireDropPhase,
    pub position: runtime_shared::touch::TouchPoint,
}

#[derive(Serialize, Deserialize, Debug)]
pub enum WireDropPhase {
    Entered,
    Exited,
    Dropped(Vec<WireDroppedFile>),
}

#[derive(Serialize, Deserialize, Debug)]
pub struct WireDroppedFile {
    pub name: String,
    pub mime: String,
    pub size: Option<u64>,
    pub path: Option<std::path::PathBuf>,
}

/// A `PasteEvent` as it crosses. A pasted item with a path carries the
/// path; one held in memory (`FileBytes`) carries its bytes. A web `File`
/// (opaque, in-page) does not cross: a bundle runs on a native target.
#[derive(Serialize, Deserialize, Debug)]
pub struct WirePaste {
    pub files: Vec<WirePastedFile>,
    pub has_text: bool,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct WirePastedFile {
    pub name: String,
    pub mime: String,
    pub size: Option<u64>,
    pub path: Option<std::path::PathBuf>,
    pub bytes: Option<Vec<u8>>,
}

/// A navigator's screens. Each screen's typed params live in the bundle:
/// `from_segments` takes the url's segments (`HashMap<String, String>`)
/// and replies `Option<Cb>` — a params item held bundle-side; `build` takes
/// such an item and replies a [`WireScreen`].
#[derive(Serialize, Deserialize, Debug)]
pub struct WireNavConfig {
    pub initial: String,
    pub initial_path: String,
    pub screens: Vec<WireScreenEntry>,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct WireScreenEntry {
    pub name: String,
    pub path: String,
    pub order: usize,
    pub build: Cb,
    pub from_segments: Cb,
}

/// A screen build's params: an item the bundle holds (it made them —
/// `from_segments`, `select_args`), or `()` (the navigator builds its
/// initial `Route<()>` screen with unit params of its own).
#[derive(Serialize, Deserialize, Debug, Clone, Copy)]
pub enum WireParams {
    Item(Cb),
    Unit,
}

/// A built screen: its tree, and its chrome options — held bundle-side
/// (the bundle's layout reads them back through `StackNav::screen_chrome`).
#[derive(Serialize, Deserialize, Debug)]
pub struct WireScreen {
    pub element: Tree,
    pub options: Option<Cb>,
}

/// A portal's target.
#[derive(Serialize, Deserialize, Debug)]
pub enum WirePortalTarget {
    Viewport(runtime_shared::primitives::portal::ViewportPlacement),
    Named(String),
    /// An anchor to a node the bundle holds a `ref` to. `rect` replies an
    /// `Option<ViewportRect>` — the bundle's `AnchorTarget::rect`, which
    /// asks the app's real handle (see [`handles`]).
    Anchor {
        rect: Cb,
        side: runtime_shared::primitives::portal::ElementSide,
        align: runtime_shared::primitives::portal::ElementAlign,
        offset: f32,
        /// `[top, right, bottom, left]`.
        collision_insets: [f32; 4],
    },
}

/// What every crossing primitive carries.
#[derive(Serialize, Deserialize, Debug, Default)]
pub struct Common {
    pub test_id: Option<String>,
    /// Boxed: a `Style` carries `StyleRules` inline (kilobytes), and the
    /// encoder recurses on a bundle's small stack — see
    /// `regression_a_node_stays_small_enough_for_a_bundles_stack`.
    pub style: Option<Box<Style>>,
    pub a11y: Option<Box<A11y>>,
    /// The prim's `ref_fill`: called once with the app's id for the real
    /// handle (see [`handles`]).
    pub fill: Option<Cb>,
}

impl Common {
    pub fn with_fill(mut self, fill: Option<Cb>) -> Self {
        self.fill = fill;
        self
    }
}

/// A `Value<T>`: a constant, or a getter the host's binding effect calls
/// (its reads subscribe that effect — the bundle's signals are the host's).
#[derive(Serialize, Deserialize, Debug)]
pub enum Val<T> {
    Const(T),
    Dyn(Cb),
}

/// A `StyleProp`.
#[derive(Serialize, Deserialize, Debug)]
pub enum Style {
    Rules(StyleRules),
    /// Replies `StyleRules`.
    Dynamic(Cb),
    Sheet(App),
    /// Replies an [`App`].
    SheetDynamic(Cb),
}

/// A `StyleApplication`.
#[derive(Serialize, Deserialize, Debug)]
pub struct App {
    pub sheet: SheetRef,
    pub variants: VariantSet,
    pub overrides: Option<StyleRules>,
    pub inline: Option<StyleRules>,
    /// `(cache key, compute)`; `compute` replies `StyleRules`.
    pub computed: Option<(String, Cb)>,
}

/// A stylesheet: its shape, and the callback that evaluates one of its
/// parts — takes `(SheetPart, VariantSet)`, replies `StyleRules`. The same
/// sheet always crosses under the same id while the host holds it, so the
/// host builds one proxy per bundle sheet and its variant cache is shared
/// by every node using it.
#[derive(Serialize, Deserialize, Debug)]
pub struct SheetRef {
    pub id: Cb,
    pub shape: SheetShape,
}

/// A button's `Action`. `fire` is the runtime evaluator; the rest is the
/// structured metadata generator backends read (`initial` as JSON text —
/// it is `serde_json::Value`, which a compact format cannot carry as is).
#[derive(Serialize, Deserialize, Debug)]
pub struct WireAction {
    pub fire: Cb,
    pub method: String,
    pub inputs: Vec<u64>,
    pub initial: String,
    pub output: Option<u64>,
}

/// `AccessibilityProps`, when not default or when any of it is live.
#[derive(Serialize, Deserialize, Debug, Default)]
pub struct A11y {
    pub label: Option<String>,
    pub hint: Option<String>,
    pub role: Option<runtime_shared::accessibility::Role>,
    pub traits: u16,
    pub hidden: bool,
    pub live_region: Option<runtime_shared::accessibility::LiveRegionPriority>,
    /// `(name, handler)`.
    pub actions: Vec<(String, Cb)>,
    pub identifier: Option<String>,
    pub heading_level: Option<u8>,
    /// Replies the whole bag as it is now, `actions` empty (they never
    /// change); the other fields above are its value at encode.
    pub live: Option<Cb>,
}

/// A keyed row's `Key`.
#[derive(Serialize, Deserialize, Debug)]
pub enum WireKey {
    Int(i64),
    UInt(u64),
    Str(String),
}

impl From<runtime_scene::Key> for WireKey {
    fn from(k: runtime_scene::Key) -> Self {
        match k {
            runtime_scene::Key::Int(v) => WireKey::Int(v),
            runtime_scene::Key::UInt(v) => WireKey::UInt(v),
            runtime_scene::Key::Str(v) => WireKey::Str(v),
        }
    }
}

impl From<WireKey> for runtime_scene::Key {
    fn from(k: WireKey) -> Self {
        match k {
            WireKey::Int(v) => runtime_scene::Key::Int(v),
            WireKey::UInt(v) => runtime_scene::Key::UInt(v),
            WireKey::Str(v) => runtime_scene::Key::Str(v),
        }
    }
}

/// Encode a wire value. The codec's only format.
pub fn to_bytes<T: Serialize + ?Sized>(v: &T) -> Vec<u8> {
    postcard::to_allocvec(v).unwrap_or_else(|e| panic!("remote codec: encode failed: {e}"))
}

/// Decode a wire value.
pub fn from_bytes<'a, T: Deserialize<'a>>(b: &'a [u8]) -> Result<T, postcard::Error> {
    postcard::from_bytes(b)
}

/// Whether a builtin payload crosses from a bundle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Crossing {
    /// The codec carries it.
    Supported(&'static str),
    /// It panics at encode, with this reason.
    Unsupported(&'static str, &'static str),
}

impl Crossing {
    pub fn name(self) -> &'static str {
        match self {
            Crossing::Supported(n) | Crossing::Unsupported(n, _) => n,
        }
    }
}

/// The codec's decision for builtin payload `ty` (a `PrimCell<…Prim>`
/// type id); `None` for a payload it has never heard of — which, for a
/// builtin, is the completeness test failing.
pub fn crossing(ty: std::any::TypeId) -> Option<Crossing> {
    use crate::prims::*;
    use std::any::TypeId;
    macro_rules! table {
        ($($prim:ty => $c:expr),* $(,)?) => {
            $(if ty == TypeId::of::<PrimCell<$prim>>() { return Some($c); })*
        };
    }
    table! {
        ViewPrim => Crossing::Supported("view"),
        PressablePrim => Crossing::Supported("pressable"),
        TextPrim => Crossing::Supported("text"),
        ButtonPrim => Crossing::Supported("button"),
        ImagePrim => Crossing::Supported("image"),
        IconPrim => Crossing::Supported("icon"),
        LinkPrim => Crossing::Supported("link"),
        TogglePrim => Crossing::Supported("toggle"),
        SliderPrim => Crossing::Supported("slider"),
        ActivityIndicatorPrim => Crossing::Supported("activity_indicator"),
        TextInputPrim => Crossing::Supported("text_input"),
        TextAreaPrim => Crossing::Supported("text_area"),
        ScrollViewPrim => Crossing::Supported("scroll_view"),
        RepeatPrim => Crossing::Supported("repeat (static `for` lowering)"),
        LazyPrim => Crossing::Unsupported(
            "lazy",
            "web code splitting has no meaning inside a bundle — `remote` and `lazy` are per-target alternatives",
        ),
        VirtualizerPrim => Crossing::Supported("virtualizer"),
        VirtualGridPrim => Crossing::Supported("virtual_grid"),
        GraphicsPrim => Crossing::Unsupported(
            "graphics",
            "it hands the author's code a native GPU surface, which a bundle — interpreted wasm — can't drive; \
             draw in an app component and use it from the remote component",
        ),
        PortalPrim => Crossing::Supported("portal"),
        PresencePrim => Crossing::Supported("presence"),
        StackNavigatorPrim => Crossing::Supported("stack navigator"),
        SwapNavigatorPrim => Crossing::Supported("swap navigator"),
        NavigatorOutletPrim => Crossing::Supported("navigator outlet"),
    }
    None
}

// ---------------------------------------------------------------------------
// Props of a `#[component(remote)]`
// ---------------------------------------------------------------------------

/// How a `#[component(remote)]` prop crosses from the app to the bundle.
/// The macro calls `send` in the app's stub and `receive` in the bundle's
/// mount export, in parameter order.
///
/// - `ReadSignal<T>` / `Signal<T>` cross as HANDLES: the app exports its
///   signal (the export lives as long as the mounted component) and the
///   bundle imports it — reads subscribe in the app's graph, and a
///   `Signal`'s writes land in the app's signal.
/// - Plain values (`String`, numbers, `bool`, `Vec`/`Option` of them) cross
///   as a copy, fixed at mount.
///
/// Your own types get it from `#[derive(Remote)]`.
pub trait RemoteProp: Sized + 'static {
    /// Encode `self` for the bundle; anything that must live as long as the
    /// mount (an export guard) goes in `keep`.
    #[cfg(not(idealyst_stream_guest))]
    fn send(&self, out: &mut Vec<u8>, keep: &mut host::Keep);
    /// Decode one prop from the front of `input`.
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn receive(input: &mut &[u8]) -> Self;

    /// A list's elements (after its length). One by one, unless the type
    /// crosses as a byte run ([`bulk`]).
    #[doc(hidden)]
    #[cfg(not(idealyst_stream_guest))]
    fn send_many(items: &[Self], out: &mut Vec<u8>, keep: &mut host::Keep) {
        for v in items {
            v.send(out, keep);
        }
    }
    /// `n` elements of a list, as [`send_many`](Self::send_many) wrote them.
    #[doc(hidden)]
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn receive_many(n: usize, input: &mut &[u8]) -> Vec<Self> {
        (0..n).map(|_| Self::receive(input)).collect()
    }
}

/// A crossed `Vec`'s element count, checked against the bytes left. Every
/// element of a type that crosses encodes to at least one byte (only a
/// zero-sized one encodes to none, and a vector of those can't cross longer
/// than the rest of its input), so a count past them is malformed — not a
/// reason to loop, or allocate, that many times on the other side's say-so.
fn checked_len(n: u64, input: &[u8]) -> Result<usize, String> {
    usize::try_from(n)
        .ok()
        .filter(|&n| n <= input.len())
        .ok_or_else(|| format!("remote codec: a list claims {n} items with {} bytes left", input.len()))
}

#[doc(hidden)]
pub fn __send_value<T: Serialize>(v: &T, out: &mut Vec<u8>) {
    out.extend_from_slice(&to_bytes(v));
}

#[doc(hidden)]
pub fn __receive_value<T: serde::de::DeserializeOwned>(input: &mut &[u8]) -> T {
    let (v, rest) = postcard::take_from_bytes(input)
        .unwrap_or_else(|e| panic!("remote component: a prop does not decode — the app and the bundle disagree about the props ({e})"));
    *input = rest;
    v
}

/// `impl RemoteProp` (and the rest) for the vocabulary's own plain-data
/// types: they cross as a copy, fixed at mount. Internal — its cfgs are
/// this crate's; an author's type derives `Remote` instead.
macro_rules! remote_value {
    ($($t:ty),* $(,)?) => {$(
        $crate::__import_value!($t);
        $crate::__value_via_serde!($t);
        impl $crate::remote::RemoteProp for $t {
            #[cfg(not(idealyst_stream_guest))]
            fn send(&self, out: &mut ::std::vec::Vec<u8>, _keep: &mut $crate::remote::host::Keep) {
                $crate::remote::__send_value(self, out)
            }
            #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
            fn receive(input: &mut &[u8]) -> Self {
                $crate::remote::__receive_value(input)
            }
        }
    )*};
}

// RemoteProp only: `__import_value!` below covers ImportArg for these.
macro_rules! remote_prop_only {
    ($($t:ty),*) => {$(
        impl RemoteProp for $t {
            #[cfg(not(idealyst_stream_guest))]
            fn send(&self, out: &mut Vec<u8>, _keep: &mut host::Keep) {
                __send_value(self, out)
            }
            #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
            fn receive(input: &mut &[u8]) -> Self {
                __receive_value(input)
            }
        }
    )*};
}
remote_prop_only!(String, bool, char, usize, isize);

impl<T: RemoteProp> RemoteProp for Option<T> {
    #[cfg(not(idealyst_stream_guest))]
    fn send(&self, out: &mut Vec<u8>, keep: &mut host::Keep) {
        __send_value(&self.is_some(), out);
        if let Some(v) = self {
            v.send(out, keep);
        }
    }
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn receive(input: &mut &[u8]) -> Self {
        __receive_value::<bool>(input).then(|| T::receive(input))
    }
}

impl<T: RemoteProp> RemoteProp for Vec<T> {
    #[cfg(not(idealyst_stream_guest))]
    fn send(&self, out: &mut Vec<u8>, keep: &mut host::Keep) {
        __send_value(&(self.len() as u64), out);
        T::send_many(self, out, keep);
    }
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn receive(input: &mut &[u8]) -> Self {
        let n = __receive_value::<u64>(input);
        let n = checked_len(n, input).unwrap_or_else(|e| panic!("{e}"));
        T::receive_many(n, input)
    }
}

/// A value that crosses as plain data, in either direction, with no
/// context: what a signal's value needs (once the app holds a bundle's
/// signal, every bundle read and write re-encodes it), and a callback's
/// arguments and result. Primitives, `String`, `Option` / `Vec` / tuples /
/// arrays of values, and the vocabulary's plain-data types have it;
/// `#[derive(Remote)]` gives it field by field.
pub trait RemoteValue: Sized + 'static {
    fn encode(&self, out: &mut Vec<u8>);
    fn decode(input: &mut &[u8]) -> Result<Self, String>;

    /// A list's (or array's) elements. One by one, unless the type crosses
    /// as a byte run ([`bulk`]).
    #[doc(hidden)]
    fn encode_many(items: &[Self], out: &mut Vec<u8>) {
        for v in items {
            v.encode(out);
        }
    }
    /// `n` elements, as [`encode_many`](Self::encode_many) wrote them.
    #[doc(hidden)]
    fn decode_many(n: usize, input: &mut &[u8]) -> Result<Vec<Self>, String> {
        (0..n).map(|_| Self::decode(input)).collect()
    }

    /// Report what inside `Self` can't cross as plain data ([`CrossCheck`]).
    /// A leaf type crosses whole; containers forward to their elements and
    /// `#[derive(Remote)]` checks each field.
    #[doc(hidden)]
    fn check_value(_c: &mut CrossCheck) {}
}

/// What a static walk of a type found that can't cross: the type names, and
/// where they sit. A field type that can't cross compiles (the probes defer
/// the error to the moment a value crosses — so a library can derive
/// `Remote` everywhere), which also means nothing fails until a bundle
/// uses it; [`host::uncrossable_app_props`] walks every app component's
/// props up front, for a test to assert on.
#[doc(hidden)]
#[derive(Default, Debug)]
pub struct CrossCheck {
    failed: Vec<String>,
    /// The derived types being walked, innermost last (recursion guard,
    /// and the path a failure is reported under).
    open: Vec<&'static str>,
}

impl CrossCheck {
    /// `T` can't cross `how` ("as a prop", "as plain data").
    pub fn fail<T>(&mut self, how: &str) {
        let at = if self.open.is_empty() { String::new() } else { format!(" (in {})", self.open.join(" > ")) };
        let msg = format!("`{}` can't cross {how}{at}", std::any::type_name::<T>());
        if !self.failed.contains(&msg) {
            self.failed.push(msg);
        }
    }
    /// Start walking a derived type's fields; `false` when it is already
    /// being walked (a type that contains itself).
    pub fn enter<T>(&mut self) -> bool {
        let name = std::any::type_name::<T>();
        if self.open.contains(&name) {
            return false;
        }
        self.open.push(name);
        true
    }
    pub fn leave(&mut self) {
        self.open.pop();
    }
    pub fn into_failures(self) -> Vec<String> {
        self.failed
    }
}

/// What inside `T` can't cross from a bundle to an app component.
#[doc(hidden)]
pub fn uncrossable_import<T: ImportArg>() -> Vec<String> {
    let mut c = CrossCheck::default();
    T::check_import(&mut c);
    c.into_failures()
}

/// What inside `T` can't cross as plain data.
#[doc(hidden)]
pub fn uncrossable_value<T: RemoteValue>() -> Vec<String> {
    let mut c = CrossCheck::default();
    T::check_value(&mut c);
    c.into_failures()
}

/// `RemoteValue` through serde (postcard).
#[macro_export]
#[doc(hidden)]
macro_rules! __value_via_serde {
    ($($t:ty),* $(,)?) => {$(
        impl $crate::remote::RemoteValue for $t {
            fn encode(&self, out: &mut ::std::vec::Vec<u8>) {
                $crate::remote::__send_value(self, out)
            }
            fn decode(input: &mut &[u8]) -> ::core::result::Result<Self, ::std::string::String> {
                $crate::remote::__try_receive_value(input)
            }
        }
    )*};
}

__value_via_serde!((), String, bool, char, usize, isize, StyleRules);

impl<T: RemoteValue> RemoteValue for Option<T> {
    fn encode(&self, out: &mut Vec<u8>) {
        __send_value(&self.is_some(), out);
        if let Some(v) = self {
            v.encode(out);
        }
    }
    fn decode(input: &mut &[u8]) -> Result<Self, String> {
        Ok(if __try_receive_value::<bool>(input)? { Some(T::decode(input)?) } else { None })
    }
    fn check_value(c: &mut CrossCheck) {
        T::check_value(c)
    }
}

/// What a fallible `#[host_fn]` returns (`async fn take_photo(..) ->
/// Result<Photo, CameraError>`): a `bool` tag (`true` = `Ok`), then the
/// value — the same framing as `Option`.
impl<T: RemoteValue, E: RemoteValue> RemoteValue for Result<T, E> {
    fn encode(&self, out: &mut Vec<u8>) {
        __send_value(&self.is_ok(), out);
        match self {
            Ok(v) => v.encode(out),
            Err(e) => e.encode(out),
        }
    }
    fn decode(input: &mut &[u8]) -> Result<Self, String> {
        Ok(if __try_receive_value::<bool>(input)? { Ok(T::decode(input)?) } else { Err(E::decode(input)?) })
    }
    fn check_value(c: &mut CrossCheck) {
        T::check_value(c);
        E::check_value(c);
    }
}

impl<T: RemoteValue> RemoteValue for Vec<T> {
    fn encode(&self, out: &mut Vec<u8>) {
        __send_value(&(self.len() as u64), out);
        T::encode_many(self, out);
    }
    fn decode(input: &mut &[u8]) -> Result<Self, String> {
        let n = checked_len(__try_receive_value::<u64>(input)?, input)?;
        T::decode_many(n, input)
    }
    fn check_value(c: &mut CrossCheck) {
        T::check_value(c)
    }
}

impl<T: RemoteValue, const N: usize> RemoteValue for [T; N] {
    fn encode(&self, out: &mut Vec<u8>) {
        T::encode_many(self, out);
    }
    fn decode(input: &mut &[u8]) -> Result<Self, String> {
        // N is the type's, not the input's: still refuse a count the input
        // can't hold before allocating for it.
        let n = checked_len(N as u64, input)?;
        T::decode_many(n, input)?.try_into().map_err(|_| "array length".to_string())
    }
    fn check_value(c: &mut CrossCheck) {
        T::check_value(c)
    }
}

macro_rules! value_tuple {
    ($($n:ident),+) => {
        impl<$($n: RemoteValue),+> RemoteValue for ($($n,)+) {
            #[allow(non_snake_case)]
            fn encode(&self, out: &mut Vec<u8>) {
                let ($($n,)+) = self;
                $($n.encode(out);)+
            }
            fn decode(input: &mut &[u8]) -> Result<Self, String> {
                Ok(($($n::decode(input)?,)+))
            }
            fn check_value(c: &mut CrossCheck) {
                $($n::check_value(c);)+
            }
        }
    };
}
value_tuple!(A, B);
value_tuple!(A, B, C);
value_tuple!(A, B, C, D);

/// The `Reactive` handles [`decoded_reactive`] made for one `T` in one
/// world, by the bytes each was decoded from.
struct DecodedReactives<T>(std::rc::Rc<std::cell::RefCell<std::collections::HashMap<Box<[u8]>, crate::glue::Reactive<T>>>>);

impl<T> Clone for DecodedReactives<T> {
    fn clone(&self) -> Self {
        DecodedReactives(self.0.clone())
    }
}

/// The handle for a `value` just decoded from `bytes`.
///
/// Decoding is not a one-time act: a bundle decodes an app signal's value
/// again on every read of it, and an event's argument on every call. Inside
/// a scope being built each handle is that scope's, freed with it. With no
/// scope (an effect's re-run, a handler) a handle's slot lives as long as the
/// world, so making one per decode grew the world by one per read. There the
/// decodes of equal bytes share one slot: a fixed value never changes, so
/// they can't be told apart. The world keeps one slot per DISTINCT value.
///
/// Data that changes a lot should hold a `LiveValue`, which takes no slot.
fn decoded_reactive<T: 'static>(value: T, bytes: &[u8]) -> crate::glue::Reactive<T> {
    use crate::glue::Reactive;
    if runtime_world::in_collector() {
        return Reactive::Static(value);
    }
    // Outside every world: `Reactive::Static` panics by name.
    let Some(made) = runtime_world::world_local(|| DecodedReactives::<T>(Default::default())) else {
        return Reactive::Static(value);
    };
    if let Some(&handle) = made.0.borrow().get(bytes) {
        return handle;
    }
    // Shared by whoever decodes these bytes next, so it is the world's.
    let handle = runtime_world::unscoped(|| Reactive::Static(value));
    made.0.borrow_mut().insert(bytes.into(), handle);
    handle
}

/// A `Reactive<T>` inside a value (an option's label in a `Vec` a signal
/// holds) crosses as its CURRENT value: data has no closures. See
/// [`decoded_reactive`] for the slot a decode takes.
impl<T: RemoteValue + Clone + 'static> RemoteValue for crate::glue::Reactive<T> {
    fn encode(&self, out: &mut Vec<u8>) {
        self.get().encode(out)
    }
    fn decode(input: &mut &[u8]) -> Result<Self, String> {
        let from = *input;
        let value = T::decode(input)?;
        Ok(decoded_reactive(value, &from[..from.len() - input.len()]))
    }
    fn check_value(c: &mut CrossCheck) {
        T::check_value(c)
    }
}

/// A `LiveValue<T>` inside a value (an option's label in a `Vec` a signal
/// holds) crosses as its CURRENT value: data has no closures.
impl<T: RemoteValue + Clone> RemoteValue for crate::glue::LiveValue<T> {
    fn encode(&self, out: &mut Vec<u8>) {
        self.get().encode(out)
    }
    fn decode(input: &mut &[u8]) -> Result<Self, String> {
        Ok(crate::glue::LiveValue::Static(T::decode(input)?))
    }
    fn check_value(c: &mut CrossCheck) {
        T::check_value(c)
    }
}

// The framework's own value types: props an app component takes
// (`align: TextAlign`, `side: ElementSide`), and callback arguments
// (`Fn(&KeyEvent)`). Plain data, so they cross as copies.
remote_value!(
    runtime_shared::style::Color,
    runtime_shared::style::Length,
    runtime_shared::style::FlexDirection,
    runtime_shared::style::FlexWrap,
    runtime_shared::style::JustifyContent,
    runtime_shared::style::AlignItems,
    runtime_shared::style::AlignSelf,
    runtime_shared::style::Position,
    runtime_shared::style::FontWeight,
    runtime_shared::style::FontStyle,
    runtime_shared::style::TextAlign,
    runtime_shared::style::TextTransform,
    runtime_shared::style::Overflow,
    runtime_shared::style::ObjectFit,
    runtime_shared::style::ObjectPosition,
    runtime_shared::style::Cursor,
    runtime_shared::style::Easing,
    runtime_shared::accessibility::Role,
    runtime_shared::primitives::portal::ElementSide,
    runtime_shared::primitives::portal::ElementAlign,
    runtime_shared::primitives::portal::ViewportRect,
    runtime_shared::primitives::key::KeyEvent,
    runtime_shared::primitives::key::KeyOutcome,
    runtime_shared::primitives::image::ImageLoadEvent,
    runtime_shared::primitives::text_input::KeyboardKind,
    runtime_shared::primitives::text_input::ContentSensitivity,
    runtime_shared::primitives::text_input::ReturnKey,
    runtime_shared::primitives::pressable::PressActivation,
    runtime_shared::touch::TouchPoint,
    runtime_shared::host::ColorScheme,
);

/// `ImportArg` + `RemoteProp` for a type that is a [`RemoteValue`]: it
/// crosses as that plain data, either way.
macro_rules! cross_as_value {
    ($($t:ty),* $(,)?) => {$(
        impl ImportArg for $t {
            #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
            fn send(self, out: &mut Vec<u8>) {
                RemoteValue::encode(&self, out)
            }
            #[cfg(not(idealyst_stream_guest))]
            fn receive(input: &mut &[u8], _cx: &host::ImportCx) -> Result<Self, String> {
                <$t as RemoteValue>::decode(input)
            }
        }
        impl RemoteProp for $t {
            #[cfg(not(idealyst_stream_guest))]
            fn send(&self, out: &mut Vec<u8>, _keep: &mut host::Keep) {
                RemoteValue::encode(self, out)
            }
            #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
            fn receive(input: &mut &[u8]) -> Self {
                <$t as RemoteValue>::decode(input).unwrap_or_else(|e| panic!("remote codec: a value does not decode: {e}"))
            }
        }
    )*};
}

/// An icon: its paths are `'static` where it's used, so the receiving side
/// interns them.
impl RemoteValue for runtime_shared::primitives::icon::IconData {
    fn encode(&self, out: &mut Vec<u8>) {
        __send_value(&WireIcon::from(*self), out)
    }
    fn decode(input: &mut &[u8]) -> Result<Self, String> {
        Ok(intern_icon(__try_receive_value(input)?))
    }
}
cross_as_value!(runtime_shared::primitives::icon::IconData);

/// A `&'static str` — a `test_id`, a row item's id literal. The two sides
/// are different binaries (a wasm bundle and the app), so the text crosses
/// as a string (the same bytes as a `String`, so its shape is `str`) and the
/// receiving side materializes it with [`intern`]: one leak per DISTINCT
/// string for the process's life. That is bounded because the values are
/// the sending binary's own literals (a `&'static str` it didn't leak
/// itself), and capped by [`INTERN_BUDGET_BYTES`] for a bundle that
/// generates new ones — past it the app stops the bundle.
impl RemoteValue for &'static str {
    fn encode(&self, out: &mut Vec<u8>) {
        __send_value(self, out)
    }
    fn decode(input: &mut &[u8]) -> Result<Self, String> {
        Ok(intern(&__try_receive_value::<String>(input)?))
    }
}
cross_as_value!(&'static str);

/// An `ImageSource`'s variant on the wire: a `u8` tag, then its payload.
const IMAGE_URL: u8 = 0;
const IMAGE_ASSET: u8 = 1;
/// A variant the codec has no encoding for: its name follows, and the
/// receiving side refuses it naming the variant (only the component that
/// took it fails).
const IMAGE_UNSUPPORTED: u8 = 2;

fn image_unsupported(name: String) -> String {
    format!("an image source of kind `{name}` can't cross a remote boundary (only URLs and assets do)")
}

/// An image source an app component takes from a bundle (idea-ui's
/// `Image(src = …)`). A URL crosses as the `Reactive<String>` it is —
/// a live one stays live (a getter into the bundle); an asset crosses as
/// its id and source, embedded bytes included, interned app-side like the
/// `image` primitive's.
impl ImportArg for runtime_shared::primitives::image::ImageSource {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send(self, out: &mut Vec<u8>) {
        use runtime_shared::primitives::image::ImageSource;
        match self {
            ImageSource::Url(url) => {
                __send_value(&IMAGE_URL, out);
                // runtime-shared's `Reactive` (what `ImageSource` holds) is
                // the glue's under another name: cross as the glue's.
                let url = match url {
                    runtime_shared::Reactive::Static(s) => crate::glue::Reactive::Static(s),
                    runtime_shared::Reactive::Dynamic(f) => crate::glue::Reactive::Dynamic(f),
                };
                url.send(out);
            }
            ImageSource::Asset(a) => {
                __send_value(&IMAGE_ASSET, out);
                __send_value(&WireAsset::from(a), out);
            }
            other => {
                __send_value(&IMAGE_UNSUPPORTED, out);
                __send_value(&other.variant_name(), out);
            }
        }
    }
    #[cfg(not(idealyst_stream_guest))]
    fn receive(input: &mut &[u8], cx: &host::ImportCx) -> Result<Self, String> {
        use runtime_shared::primitives::image::ImageSource;
        match __try_receive_value::<u8>(input)? {
            IMAGE_URL => Ok(ImageSource::Url(match (<crate::glue::Reactive<String> as ImportArg>::receive(input, cx)?).live() {
                crate::glue::LiveValue::Static(s) => runtime_shared::Reactive::Static(s),
                crate::glue::LiveValue::Dynamic(f) => runtime_shared::Reactive::Dynamic(f),
            })),
            IMAGE_ASSET => Ok(ImageSource::Asset(__try_receive_value::<WireAsset>(input)?.interned())),
            IMAGE_UNSUPPORTED => Err(image_unsupported(__try_receive_value(input)?)),
            n => Err(format!("an image source has no kind {n}: the app and the bundle disagree about it")),
        }
    }
}

/// An image source as plain data (a `#[derive(Remote)]` row's field, a
/// remote component's prop): a URL crosses as its CURRENT value, like any
/// `Reactive` inside data.
impl RemoteValue for runtime_shared::primitives::image::ImageSource {
    fn encode(&self, out: &mut Vec<u8>) {
        use runtime_shared::primitives::image::ImageSource;
        match self {
            ImageSource::Url(url) => {
                __send_value(&IMAGE_URL, out);
                __send_value(&url.get(), out);
            }
            ImageSource::Asset(a) => {
                __send_value(&IMAGE_ASSET, out);
                __send_value(&WireAsset::from(*a), out);
            }
            other => {
                __send_value(&IMAGE_UNSUPPORTED, out);
                __send_value(&other.variant_name(), out);
            }
        }
    }
    fn decode(input: &mut &[u8]) -> Result<Self, String> {
        use runtime_shared::primitives::image::ImageSource;
        match __try_receive_value::<u8>(input)? {
            IMAGE_URL => Ok(ImageSource::Url(runtime_shared::Reactive::Static(__try_receive_value::<String>(input)?))),
            IMAGE_ASSET => Ok(ImageSource::Asset(__try_receive_value::<WireAsset>(input)?.interned())),
            IMAGE_UNSUPPORTED => Err(image_unsupported(__try_receive_value(input)?)),
            n => Err(format!("an image source has no kind {n}: the app and the bundle disagree about it")),
        }
    }
}

impl RemoteProp for runtime_shared::primitives::image::ImageSource {
    #[cfg(not(idealyst_stream_guest))]
    fn send(&self, out: &mut Vec<u8>, _keep: &mut host::Keep) {
        RemoteValue::encode(self, out)
    }
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn receive(input: &mut &[u8]) -> Self {
        <Self as RemoteValue>::decode(input).unwrap_or_else(|e| panic!("remote codec: a value does not decode: {e}"))
    }
}

fn codec_encode<T: RemoteValue>(v: &T, out: &mut Vec<u8>) {
    v.encode(out)
}

fn codec_decode<T: RemoteValue>(b: &[u8]) -> Option<T> {
    T::decode(&mut &b[..]).ok()
}

/// The kernel codec a signal prop's value crosses with.
fn signal_codec<T: RemoteValue>() -> runtime_world::remote::Codec<T> {
    runtime_world::remote::Codec { encode: codec_encode::<T>, decode: codec_decode::<T> }
}

/// [`Arg`]'s probe for a field of a `#[derive(Remote)]` value:
/// [`ViaValue`] when its type is a [`RemoteValue`], else [`ViaNoValue`],
/// which fails naming the type when a value actually crosses.
#[doc(hidden)]
pub trait ViaValue<T> {
    fn encode_value(&self, v: &T, out: &mut Vec<u8>);
    fn decode_value(&self, input: &mut &[u8]) -> Result<T, String>;
    fn check_value(&self, c: &mut CrossCheck);
}

impl<T: RemoteValue> ViaValue<T> for Arg<T> {
    fn encode_value(&self, v: &T, out: &mut Vec<u8>) {
        v.encode(out)
    }
    fn decode_value(&self, input: &mut &[u8]) -> Result<T, String> {
        T::decode(input)
    }
    fn check_value(&self, c: &mut CrossCheck) {
        T::check_value(c)
    }
}

#[doc(hidden)]
pub trait ViaNoValue<T> {
    fn encode_value(&self, v: &T, out: &mut Vec<u8>);
    fn decode_value(&self, input: &mut &[u8]) -> Result<T, String>;
    fn check_value(&self, c: &mut CrossCheck);
}

impl<T> ViaNoValue<T> for &Arg<T> {
    fn encode_value(&self, _v: &T, _out: &mut Vec<u8>) {
        panic!("a value of type `{}` can't cross as plain data (in a signal, or a callback's argument)", std::any::type_name::<T>())
    }
    fn decode_value(&self, _input: &mut &[u8]) -> Result<T, String> {
        Err(format!("a value of type `{}` can't cross as plain data", std::any::type_name::<T>()))
    }
    fn check_value(&self, c: &mut CrossCheck) {
        c.fail::<T>("as plain data")
    }
}

pub type SignalHandle = (u32, u32, u32);

impl<T: RemoteValue + PartialEq> RemoteProp for runtime_world::ReadSignal<T> {
    #[cfg(not(idealyst_stream_guest))]
    fn send(&self, out: &mut Vec<u8>, keep: &mut host::Keep) {
        let (h, guard) = runtime_world::remote::export_read_signal(*self, signal_codec::<T>());
        keep.push(Box::new(guard));
        __send_value::<SignalHandle>(&h, out);
    }
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn receive(input: &mut &[u8]) -> Self {
        runtime_world::remote_guest::import_read_signal(__receive_value::<SignalHandle>(input), signal_codec::<T>())
    }
}

impl<T: RemoteValue + PartialEq> RemoteProp for runtime_world::Signal<T> {
    #[cfg(not(idealyst_stream_guest))]
    fn send(&self, out: &mut Vec<u8>, keep: &mut host::Keep) {
        let (h, guard) = runtime_world::remote::export_signal(*self, signal_codec::<T>());
        keep.push(Box::new(guard));
        __send_value::<SignalHandle>(&h, out);
    }
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn receive(input: &mut &[u8]) -> Self {
        runtime_world::remote_guest::import_signal(__receive_value::<SignalHandle>(input), signal_codec::<T>())
    }
}

// ---------------------------------------------------------------------------
// App components used from a bundle (imports)
// ---------------------------------------------------------------------------
//
// Every component NOT marked `remote` lives in the app binary. In a bundle
// build, `#[component]` compiles such a component to a stub that sends its
// props and asks the app for its own copy, by name
// (`crate::__remote_import!`); in a native app build with `remote` on, it
// registers the component so it can be built when a bundle asks
// (`crate::__remote_app_component!`, into `host::APP_COMPONENTS`). Props
// cross with [`ImportArg`] — the bundle → app direction of [`RemoteProp`].

/// How a prop of an app component crosses from a bundle to the app.
///
/// Values are copied; callbacks, `Reactive` getters and children cross as
/// callbacks into the bundle (the element codec's ids); a `Signal` the
/// bundle created is PROMOTED into the app's arena
/// (`runtime_world::remote::receive_signal`) so the app's component reads
/// it natively. A props struct is an `ImportArg` when every field is — the
/// `#[props]` / `#[component]` emission implements it field by field
/// through [`Arg`], so a field type with no impl is a runtime error naming
/// the type, never a compile error in an app that never imports it.
pub trait ImportArg: Sized + 'static {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send(self, out: &mut Vec<u8>);
    #[cfg(not(idealyst_stream_guest))]
    fn receive(input: &mut &[u8], cx: &host::ImportCx) -> Result<Self, String>;

    /// A list's elements. One by one, unless the type crosses as a byte
    /// run ([`bulk`]).
    #[doc(hidden)]
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send_many(items: Vec<Self>, out: &mut Vec<u8>) {
        for v in items {
            v.send(out);
        }
    }
    /// `n` elements, as [`send_many`](Self::send_many) wrote them.
    #[doc(hidden)]
    #[cfg(not(idealyst_stream_guest))]
    fn receive_many(n: usize, input: &mut &[u8], cx: &host::ImportCx) -> Result<Vec<Self>, String> {
        (0..n).map(|_| Self::receive(input, cx)).collect()
    }

    /// Report what inside `Self` can't cross from a bundle ([`CrossCheck`]).
    /// A leaf type crosses whole; containers forward to their elements (a
    /// signal's and a callback's to their values' [`RemoteValue`] check)
    /// and `#[derive(Remote)]` checks each field.
    #[doc(hidden)]
    fn check_import(_c: &mut CrossCheck) {}
}

/// The probe the emission calls a prop's crossing through: [`ViaImport`]
/// when the type is an [`ImportArg`], else [`ViaUnsupported`] (autoref
/// specialization — the concrete field type picks the impl).
#[doc(hidden)]
pub struct Arg<T>(std::marker::PhantomData<T>);

impl<T> Arg<T> {
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Arg(std::marker::PhantomData)
    }
}

#[doc(hidden)]
pub trait ViaImport<T> {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send(&self, v: T, out: &mut Vec<u8>);
    #[cfg(not(idealyst_stream_guest))]
    fn receive(&self, input: &mut &[u8], cx: &host::ImportCx) -> Result<T, String>;
    fn check_import(&self, c: &mut CrossCheck);
}

impl<T: ImportArg> ViaImport<T> for Arg<T> {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send(&self, v: T, out: &mut Vec<u8>) {
        v.send(out)
    }
    #[cfg(not(idealyst_stream_guest))]
    fn receive(&self, input: &mut &[u8], cx: &host::ImportCx) -> Result<T, String> {
        T::receive(input, cx)
    }
    fn check_import(&self, c: &mut CrossCheck) {
        T::check_import(c)
    }
}

#[doc(hidden)]
pub trait ViaUnsupported<T> {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send(&self, v: T, out: &mut Vec<u8>);
    #[cfg(not(idealyst_stream_guest))]
    fn receive(&self, input: &mut &[u8], cx: &host::ImportCx) -> Result<T, String>;
    fn check_import(&self, c: &mut CrossCheck);
}

impl<T> ViaUnsupported<T> for &Arg<T> {
    /// Sends nothing: the app's `receive` for the same type fails naming
    /// it before reading any bytes, so the APP COMPONENT shows `BadProps` in
    /// its place. (A panic here would trap — and stop — the whole bundle.)
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send(&self, _v: T, _out: &mut Vec<u8>) {}
    #[cfg(not(idealyst_stream_guest))]
    fn receive(&self, _input: &mut &[u8], _cx: &host::ImportCx) -> Result<T, String> {
        Err(format!("a prop of type `{}` can't cross from a remote component yet", std::any::type_name::<T>()))
    }
    fn check_import(&self, c: &mut CrossCheck) {
        c.fail::<T>("from a remote component")
    }
}

/// How an app component's PROPS cross from a bundle: by field name, and
/// only the fields the call site set (`BuildElement::build_set`). The app
/// starts from its own `defaults()` and overwrites what arrived, so:
/// - a default never crosses (a component whose defaults can't cross —
///   idea-ui's token refs, say — still imports when the call site leaves
///   them alone), and
/// - a prop the app's component doesn't have is an error naming it, not a
///   misread stream (an app and bundle built from different versions).
///
/// `#[props]` / `#[component]` implement it (`__remote_props!`).
pub trait ImportProps: Sized + 'static {
    /// Send the fields named in `set` (`None`: every field — the props
    /// were built without `ui!`, so which were set is unknown).
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send_props(self, set: Option<&[&str]>, out: &mut Vec<u8>);
    /// Overwrite `base` (the app's defaults) with the fields that arrived,
    /// and add each arrived field's name to `sent`.
    #[cfg(not(idealyst_stream_guest))]
    fn receive_props(base: Self, input: &mut &[u8], cx: &host::ImportCx, sent: &mut Vec<String>)
        -> Result<Self, String>;
    /// Each field's name and [shape](shape): what the release build checks
    /// a bundle's props against an app's.
    fn prop_shapes() -> Vec<(&'static str, String)> {
        Vec::new()
    }
    /// Check every field's type ([`ImportArg::check_import`]).
    #[doc(hidden)]
    fn check_props(_c: &mut CrossCheck) {}
}

impl ImportProps for () {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send_props(self, _set: Option<&[&str]>, out: &mut Vec<u8>) {
        __send_value(&0u32, out)
    }
    #[cfg(not(idealyst_stream_guest))]
    fn receive_props(base: Self, input: &mut &[u8], _cx: &host::ImportCx, _sent: &mut Vec<String>)
        -> Result<Self, String> {
        match __try_receive_value::<u32>(input)? {
            0 => Ok(base),
            n => Err(format!("the bundle sent {n} props to a component that takes none")),
        }
    }
}

/// [`Arg`]'s probe for a props struct: [`ViaProps`] when it is
/// [`ImportProps`], else [`ViaUnsupportedProps`] (a hand-written props
/// struct with no `#[props]`).
#[doc(hidden)]
pub trait ViaProps<T> {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send_props(&self, v: T, set: Option<&[&str]>, out: &mut Vec<u8>);
    #[cfg(not(idealyst_stream_guest))]
    fn receive_props(&self, base: T, input: &mut &[u8], cx: &host::ImportCx, sent: &mut Vec<String>)
        -> Result<T, String>;
    fn prop_shapes(&self) -> Vec<(&'static str, String)>;
    fn check_props(&self, c: &mut CrossCheck);
}

impl<T: ImportProps> ViaProps<T> for Arg<T> {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send_props(&self, v: T, set: Option<&[&str]>, out: &mut Vec<u8>) {
        v.send_props(set, out)
    }
    #[cfg(not(idealyst_stream_guest))]
    fn receive_props(&self, base: T, input: &mut &[u8], cx: &host::ImportCx, sent: &mut Vec<String>)
        -> Result<T, String> {
        T::receive_props(base, input, cx, sent)
    }
    fn prop_shapes(&self) -> Vec<(&'static str, String)> {
        T::prop_shapes()
    }
    fn check_props(&self, c: &mut CrossCheck) {
        T::check_props(c)
    }
}

#[doc(hidden)]
pub trait ViaUnsupportedProps<T> {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send_props(&self, v: T, set: Option<&[&str]>, out: &mut Vec<u8>);
    #[cfg(not(idealyst_stream_guest))]
    fn receive_props(&self, base: T, input: &mut &[u8], cx: &host::ImportCx, sent: &mut Vec<String>)
        -> Result<T, String>;
    /// None known: the props can't cross anyway.
    fn prop_shapes(&self) -> Vec<(&'static str, String)> {
        Vec::new()
    }
    fn check_props(&self, c: &mut CrossCheck) {
        c.fail::<T>("from a remote component (declare them with `#[props]`)")
    }
}

impl<T> ViaUnsupportedProps<T> for &Arg<T> {
    /// Sends nothing, as [`ViaUnsupported::send`]: the app's side fails
    /// naming the type, and only that component shows the error.
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send_props(&self, _v: T, _set: Option<&[&str]>, _out: &mut Vec<u8>) {}
    #[cfg(not(idealyst_stream_guest))]
    fn receive_props(&self, _base: T, _input: &mut &[u8], _cx: &host::ImportCx, _sent: &mut Vec<String>)
        -> Result<T, String> {
        Err(format!(
            "props of type `{}` can't cross from a remote component (declare them with `#[props]`)",
            std::any::type_name::<T>()
        ))
    }
}

/// [`Arg`]'s probe for a component's required props: [`ViaRequired`] when
/// its props are a [`BuildElement`](crate::glue::BuildElement), else
/// [`ViaNothingRequired`] (a component with no props, `()`).
#[doc(hidden)]
pub trait ViaRequired<T> {
    fn required(&self) -> &'static [crate::glue::RequiredProp];
}

impl<T: crate::glue::BuildElement> ViaRequired<T> for Arg<T> {
    fn required(&self) -> &'static [crate::glue::RequiredProp] {
        T::REQUIRED
    }
}

#[doc(hidden)]
pub trait ViaNothingRequired<T> {
    fn required(&self) -> &'static [crate::glue::RequiredProp] {
        &[]
    }
}

impl<T> ViaNothingRequired<T> for &Arg<T> {}

/// The host-side half of `#[prop(required)]` for app component `component`
/// (`module_path::Name`): a bundle's `ui!` can't leave a required prop out,
/// but the installed bundle may be older than the app. It goes by the names
/// that arrived, not the decoded values: an event holds its own unset state,
/// so one the bundle never sent and one it sent unset decode alike.
#[doc(hidden)]
pub fn __require_sent(
    component: &str,
    required: &[crate::glue::RequiredProp],
    sent: &[String],
) -> Result<(), String> {
    match required.iter().find(|r| sent.iter().all(|name| name != r.name)) {
        None => Ok(()),
        Some(missing) => Err(format!(
            "`{}`'s required prop `{}` was not sent by the bundle — rebuild the bundle against this app",
            component.rsplit("::").next().unwrap_or(component),
            missing.name
        )),
    }
}

/// [`Arg`]'s probe for the app → bundle direction (a `#[derive(Remote)]`
/// type's fields as a remote component's prop or context): [`ViaRemoteProp`]
/// when the field type is [`RemoteProp`], else [`ViaNoRemoteProp`], which
/// fails naming the type when a value actually crosses.
#[doc(hidden)]
pub trait ViaRemoteProp<T> {
    #[cfg(not(idealyst_stream_guest))]
    fn send_prop(&self, v: &T, out: &mut Vec<u8>, keep: &mut host::Keep);
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn receive_prop(&self, input: &mut &[u8]) -> T;
}

impl<T: RemoteProp> ViaRemoteProp<T> for Arg<T> {
    #[cfg(not(idealyst_stream_guest))]
    fn send_prop(&self, v: &T, out: &mut Vec<u8>, keep: &mut host::Keep) {
        v.send(out, keep)
    }
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn receive_prop(&self, input: &mut &[u8]) -> T {
        T::receive(input)
    }
}

#[doc(hidden)]
pub trait ViaNoRemoteProp<T> {
    #[cfg(not(idealyst_stream_guest))]
    fn send_prop(&self, v: &T, out: &mut Vec<u8>, keep: &mut host::Keep);
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn receive_prop(&self, input: &mut &[u8]) -> T;
}

impl<T> ViaNoRemoteProp<T> for &Arg<T> {
    #[cfg(not(idealyst_stream_guest))]
    fn send_prop(&self, _v: &T, _out: &mut Vec<u8>, _keep: &mut host::Keep) {
        panic!("a value of type `{}` can't cross from the app to a remote component yet", std::any::type_name::<T>())
    }
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn receive_prop(&self, _input: &mut &[u8]) -> T {
        panic!("a value of type `{}` can't cross from the app to a remote component yet", std::any::type_name::<T>())
    }
}

#[doc(hidden)]
pub fn __try_receive_value<T: serde::de::DeserializeOwned>(input: &mut &[u8]) -> Result<T, String> {
    let (v, rest) = postcard::take_from_bytes(input).map_err(|e| e.to_string())?;
    *input = rest;
    Ok(v)
}

/// `ImportArg` for serializable value types (also emitted by the
/// internal `remote_value!`).
#[macro_export]
#[doc(hidden)]
macro_rules! __import_value {
    ($($t:ty),* $(,)?) => {$(
        impl $crate::remote::ImportArg for $t {
            #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
            fn send(self, out: &mut ::std::vec::Vec<u8>) {
                $crate::remote::__send_value(&self, out)
            }
            #[cfg(not(idealyst_stream_guest))]
            fn receive(input: &mut &[u8], _cx: &$crate::remote::host::ImportCx) -> ::core::result::Result<Self, ::std::string::String> {
                $crate::remote::__try_receive_value(input)
            }
        }
    )*};
}

__import_value!(String, bool, char, usize, isize, StyleRules);

/// The number types: each value through postcard like any other, and a
/// LIST of them as one byte run ([`bulk`]), through every codec trait.
macro_rules! bulk_numbers {
    ($($t:ty),*) => {$(
        impl RemoteValue for $t {
            fn encode(&self, out: &mut Vec<u8>) {
                __send_value(self, out)
            }
            fn decode(input: &mut &[u8]) -> Result<Self, String> {
                __try_receive_value(input)
            }
            fn encode_many(items: &[Self], out: &mut Vec<u8>) {
                bulk::encode(items, out)
            }
            fn decode_many(n: usize, input: &mut &[u8]) -> Result<Vec<Self>, String> {
                bulk::decode(n, input)
            }
        }
        impl RemoteProp for $t {
            #[cfg(not(idealyst_stream_guest))]
            fn send(&self, out: &mut Vec<u8>, _keep: &mut host::Keep) {
                __send_value(self, out)
            }
            #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
            fn receive(input: &mut &[u8]) -> Self {
                __receive_value(input)
            }
            #[cfg(not(idealyst_stream_guest))]
            fn send_many(items: &[Self], out: &mut Vec<u8>, _keep: &mut host::Keep) {
                bulk::encode(items, out)
            }
            #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
            fn receive_many(n: usize, input: &mut &[u8]) -> Vec<Self> {
                bulk::decode(n, input).unwrap_or_else(|e| panic!("{e}"))
            }
        }
        impl ImportArg for $t {
            #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
            fn send(self, out: &mut Vec<u8>) {
                __send_value(&self, out)
            }
            #[cfg(not(idealyst_stream_guest))]
            fn receive(input: &mut &[u8], _cx: &host::ImportCx) -> Result<Self, String> {
                __try_receive_value(input)
            }
            #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
            fn send_many(items: Vec<Self>, out: &mut Vec<u8>) {
                bulk::encode(&items, out)
            }
            #[cfg(not(idealyst_stream_guest))]
            fn receive_many(n: usize, input: &mut &[u8], _cx: &host::ImportCx) -> Result<Vec<Self>, String> {
                bulk::decode(n, input)
            }
        }
    )*};
}
bulk_numbers!(u8, i8, u16, i16, u32, i32, u64, i64, f32, f64);

impl ImportArg for () {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send(self, _out: &mut Vec<u8>) {}
    #[cfg(not(idealyst_stream_guest))]
    fn receive(_input: &mut &[u8], _cx: &host::ImportCx) -> Result<Self, String> {
        Ok(())
    }
}

impl<T: ImportArg> ImportArg for Option<T> {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send(self, out: &mut Vec<u8>) {
        __send_value(&self.is_some(), out);
        if let Some(v) = self {
            v.send(out);
        }
    }
    #[cfg(not(idealyst_stream_guest))]
    fn receive(input: &mut &[u8], cx: &host::ImportCx) -> Result<Self, String> {
        if __try_receive_value::<bool>(input)? {
            Ok(Some(T::receive(input, cx)?))
        } else {
            Ok(None)
        }
    }
    fn check_import(c: &mut CrossCheck) {
        T::check_import(c)
    }
}

impl<T: ImportArg> ImportArg for Vec<T> {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send(self, out: &mut Vec<u8>) {
        __send_value(&(self.len() as u64), out);
        T::send_many(self, out);
    }
    #[cfg(not(idealyst_stream_guest))]
    fn receive(input: &mut &[u8], cx: &host::ImportCx) -> Result<Self, String> {
        let n = checked_len(__try_receive_value::<u64>(input)?, input)?;
        T::receive_many(n, input, cx)
    }
    fn check_import(c: &mut CrossCheck) {
        T::check_import(c)
    }
}

/// Children (and any `Element` prop): encoded by the element codec, so
/// whatever the bundle built under the app component crosses as a tree.
impl ImportArg for runtime_scene::Element {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send(self, out: &mut Vec<u8>) {
        __send_value(&bundle::encode(self), out)
    }
    #[cfg(not(idealyst_stream_guest))]
    fn receive(input: &mut &[u8], cx: &host::ImportCx) -> Result<Self, String> {
        let node: Node = __try_receive_value(input)?;
        cx.build(node)
    }
}

/// A render slot (`ModalContent(Rc<dyn Fn() -> Element>)`): the app calls
/// it whenever it renders the slot, the bundle builds the tree and it
/// crosses back. A bundle that can't be called renders nothing.
impl ImportArg for std::rc::Rc<dyn Fn() -> runtime_scene::Element> {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send(self, out: &mut Vec<u8>) {
        __send_value(&bundle::register_call(std::rc::Rc::new(move |_: &[u8]| to_bytes(&bundle::tree(self())))), out)
    }
    #[cfg(not(idealyst_stream_guest))]
    fn receive(input: &mut &[u8], cx: &host::ImportCx) -> Result<Self, String> {
        let r = cx.callback(__try_receive_value(input)?);
        let cx = cx.clone();
        Ok(std::rc::Rc::new(move || match r.call(&[]) {
            Some(bytes) => cx.subtree(&bytes),
            // The bundle stopped (it panicked).
            None => crate::glue::empty_absolute_view(),
        }))
    }
}

/// What an overlay anchors to (`Popover(target = AnchorTarget::from(r))`):
/// a getter into the bundle, which measures its own target — through the
/// app, when that is a ref an app component filled.
impl ImportArg for runtime_shared::primitives::portal::AnchorTarget {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send(self, out: &mut Vec<u8>) {
        __send_value(&bundle::register_getter(move || to_bytes(&self.rect())), out)
    }
    #[cfg(not(idealyst_stream_guest))]
    fn receive(input: &mut &[u8], cx: &host::ImportCx) -> Result<Self, String> {
        use runtime_shared::primitives::portal::ViewportRect;
        let get = cx.callback(__try_receive_value(input)?);
        Ok(runtime_shared::primitives::portal::AnchorTarget::from_fn(move || {
            get.get_bytes(&[]).and_then(|b| from_bytes::<Option<ViewportRect>>(&b).ok()).flatten()
        }))
    }
}

/// A `Ref` to a node handle the bundle hands an app component to fill
/// (`Button(bind_to = Some(trigger))`). The app passes the component a ref
/// of its own and holds it; the bundle's ref is filled at once with a
/// handle whose calls read the app's ref when they run — as native code
/// reads a `Ref` at call time. A call before the component filled it
/// answers the method's default.
macro_rules! node_ref_crossing {
    ($($handle:ty => $held:ident),* $(,)?) => {$(
        impl ImportArg for runtime_shared::Ref<$handle> {
            #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
            fn send(self, out: &mut Vec<u8>) {
                let r = self;
                let fill = handles::fill::<$handle>(
                    Some(Box::new(move |h| r.fill(h))),
                    |n| <$handle>::new(n, &handles::REMOTE_OPS),
                );
                __send_value(&fill.expect("a fill was given"), out)
            }
            #[cfg(not(idealyst_stream_guest))]
            fn receive(input: &mut &[u8], cx: &host::ImportCx) -> Result<Self, String> {
                let fill: Cb = __try_receive_value(input)?;
                let app_ref: runtime_shared::Ref<$handle> = runtime_shared::Ref::new();
                let id = cx.hold(handles::Held::NodeRef(std::rc::Rc::new(move || {
                    app_ref.get().map(handles::Held::$held)
                })));
                cx.callback(fill).call(&to_bytes(&id));
                Ok(app_ref)
            }
        }
    )*};
}

node_ref_crossing!(
    runtime_shared::handles::ViewHandle => View,
    runtime_shared::handles::PressableHandle => Pressable,
    runtime_shared::handles::TextHandle => Text,
    runtime_shared::handles::ButtonHandle => Button,
    runtime_shared::primitives::text_input::TextInputHandle => TextInput,
    runtime_shared::primitives::text_area::TextAreaHandle => TextArea,
    runtime_shared::primitives::scroll_view::ScrollViewHandle => ScrollView,
);

/// A `LiveValue<T>` (a record field's, or a prop's contents), for any `T` that crosses: a static value
/// crosses as `T` does; a live one becomes a getter into the bundle, read by
/// the app component's binding effects (which subscribe to whatever the
/// bundle's closure reads — the app's graph either way). Each reply is
/// decoded by `T`'s own `ImportArg`, so a live tone crosses by key like a
/// static one. `Clone` because reading a value clones it.
impl<T: ImportArg + Clone + 'static> ImportArg for crate::glue::LiveValue<T> {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send(self, out: &mut Vec<u8>) {
        match self {
            crate::glue::LiveValue::Static(v) => {
                __send_value(&false, out);
                v.send(out);
            }
            crate::glue::LiveValue::Dynamic(f) => {
                __send_value(&true, out);
                __send_value(
                    &bundle::register_getter(move || {
                        let mut reply = Vec::new();
                        f().send(&mut reply);
                        reply
                    }),
                    out,
                );
            }
        }
    }
    #[cfg(not(idealyst_stream_guest))]
    fn receive(input: &mut &[u8], cx: &host::ImportCx) -> Result<Self, String> {
        if __try_receive_value::<bool>(input)? {
            let get = cx.callback(__try_receive_value(input)?);
            let cx = cx.clone();
            // Read once now, while the bundle is known to be callable: the
            // getter then always has a last good reply to fall back on if
            // the bundle is stopped later (`T` has no default to invent).
            let first = get.get_bytes(&[]).ok_or_else(|| "the bundle stopped (it panicked)".to_string())?;
            T::receive(&mut &first[..], &cx)?;
            let good = std::cell::RefCell::new(first);
            Ok(crate::glue::LiveValue::Dynamic(std::rc::Rc::new(move || {
                let reply = get.get_bytes(&[]).unwrap_or_else(|| good.borrow().clone());
                match T::receive(&mut &reply[..], &cx) {
                    Ok(v) => {
                        *good.borrow_mut() = reply;
                        v
                    }
                    // A reply that does not decode stops the bundle; the
                    // last good one stands in until its components go.
                    Err(e) => {
                        cx.fail(format!("remote codec: a live prop's value does not decode: {e}"));
                        T::receive(&mut &good.borrow()[..], &cx).expect("decoded before")
                    }
                }
            })))
        } else {
            Ok(crate::glue::LiveValue::Static(T::receive(input, cx)?))
        }
    }
    fn check_import(c: &mut CrossCheck) {
        T::check_import(c)
    }
}

/// A prop's `Reactive<T>` crosses as its contents (see the `LiveValue`
/// impl above) and lands as a new handle owned by the scope receiving it.
/// `Clone` because a static value is read out of the `Reactive`'s arena
/// slot (shared), not moved out of it; every prop type is `Clone` already,
/// since reading a prop clones it.
impl<T: ImportArg + Clone + 'static> ImportArg for crate::glue::Reactive<T> {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send(self, out: &mut Vec<u8>) {
        self.live().send(out)
    }
    #[cfg(not(idealyst_stream_guest))]
    fn receive(input: &mut &[u8], cx: &host::ImportCx) -> Result<Self, String> {
        crate::glue::LiveValue::<T>::receive(input, cx).map(Into::into)
    }
    fn check_import(c: &mut CrossCheck) {
        T::check_import(c)
    }
}

/// A callback prop: runs in the bundle.
impl ImportArg for std::rc::Rc<dyn Fn()> {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send(self, out: &mut Vec<u8>) {
        __send_value(&bundle::register_call(std::rc::Rc::new(move |_: &[u8]| {
            self();
            Vec::new()
        })), out)
    }
    #[cfg(not(idealyst_stream_guest))]
    fn receive(input: &mut &[u8], cx: &host::ImportCx) -> Result<Self, String> {
        let r = cx.callback(__try_receive_value(input)?);
        Ok(std::rc::Rc::new(move || {
            r.call(&[]);
        }))
    }
}

/// A one-argument callback prop (`on_change: Rc<dyn Fn(bool)>`): the app
/// calls it with a value, which crosses to the bundle.
/// A two-argument callback prop (`Fn(CivilDate, CivilDate)`).
impl<A: RemoteValue, B: RemoteValue> ImportArg for std::rc::Rc<dyn Fn(A, B)> {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send(self, out: &mut Vec<u8>) {
        __send_value(&bundle::register_call(std::rc::Rc::new(move |args: &[u8]| {
            let mut args = args;
            let a = decode_arg::<A>(&mut args);
            let b = decode_arg::<B>(&mut args);
            self(a, b);
            Vec::new()
        })), out)
    }
    #[cfg(not(idealyst_stream_guest))]
    fn receive(input: &mut &[u8], cx: &host::ImportCx) -> Result<Self, String> {
        let r = cx.callback(__try_receive_value(input)?);
        Ok(std::rc::Rc::new(move |a: A, b: B| {
            r.call(&encode_args(|out| {
                a.encode(out);
                b.encode(out);
            }));
        }))
    }
    fn check_import(c: &mut CrossCheck) {
        A::check_value(c);
        B::check_value(c);
    }
}

/// A one-argument callback prop: `on_change: Fn(bool)` (`R = ()`), or one
/// that answers (`is_date_disabled: Fn(CivilDate) -> bool`) — the app calls
/// it with a value, the bundle runs it and replies. A bundle that can't be
/// called (it panicked) answers `R::default()`.
impl<A: RemoteValue, R: RemoteValue + Default> ImportArg for std::rc::Rc<dyn Fn(A) -> R> {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send(self, out: &mut Vec<u8>) {
        __send_value(&bundle::register_call(std::rc::Rc::new(move |args: &[u8]| {
            let a = decode_arg::<A>(&mut &args[..]);
            encode_args(|out| self(a).encode(out))
        })), out)
    }
    #[cfg(not(idealyst_stream_guest))]
    fn receive(input: &mut &[u8], cx: &host::ImportCx) -> Result<Self, String> {
        let r = cx.callback(__try_receive_value(input)?);
        Ok(std::rc::Rc::new(move |a: A| {
            r.call(&encode_args(|out| a.encode(out)))
                .and_then(|reply| R::decode(&mut &reply[..]).ok())
                .unwrap_or_default()
        }))
    }
    fn check_import(c: &mut CrossCheck) {
        A::check_value(c);
        R::check_value(c);
    }
}

/// An event prop (`change: Event<bool>`) crosses as the optional callback it
/// holds. The bundle runs the handler, and an event it left unset is unset in
/// the app.
impl<T: RemoteValue> ImportArg for crate::glue::Event<T> {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send(self, out: &mut Vec<u8>) {
        <Option<std::rc::Rc<dyn Fn(T)>>>::from(self).send(out)
    }
    #[cfg(not(idealyst_stream_guest))]
    fn receive(input: &mut &[u8], cx: &host::ImportCx) -> Result<Self, String> {
        <Option<std::rc::Rc<dyn Fn(T)>>>::receive(input, cx).map(Into::into)
    }
    fn check_import(c: &mut CrossCheck) {
        T::check_value(c)
    }
}

/// A key handler prop (`on_key_down: Fn(&KeyEvent) -> KeyOutcome`): the
/// event crosses by value, the bundle answers. Concrete, not a generic
/// `Fn(&A) -> R`: that would overlap `Fn(A) -> R` for higher-ranked
/// lifetimes (rustc's `coherence_leak_check`). A bundle that can't be
/// called answers `KeyOutcome::Default` (the platform's behavior), as a
/// primitive's key handler does.
impl ImportArg for std::rc::Rc<dyn Fn(&runtime_shared::primitives::key::KeyEvent) -> runtime_shared::primitives::key::KeyOutcome> {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send(self, out: &mut Vec<u8>) {
        __send_value(&bundle::register_call(std::rc::Rc::new(move |args: &[u8]| {
            let e = decode_arg::<runtime_shared::primitives::key::KeyEvent>(&mut &args[..]);
            encode_args(|out| self(&e).encode(out))
        })), out)
    }
    #[cfg(not(idealyst_stream_guest))]
    fn receive(input: &mut &[u8], cx: &host::ImportCx) -> Result<Self, String> {
        use runtime_shared::primitives::key::{KeyEvent, KeyOutcome};
        let r = cx.callback(__try_receive_value(input)?);
        Ok(std::rc::Rc::new(move |e: &KeyEvent| {
            r.call(&encode_args(|out| e.encode(out)))
                .and_then(|reply| KeyOutcome::decode(&mut &reply[..]).ok())
                .unwrap_or(KeyOutcome::Default)
        }))
    }
}

/// A predicate prop the app reads reactively (`Field(trailing_when)`: show
/// the clear button while the query isn't empty). It crosses as a getter,
/// like a live `Reactive<bool>`: the app's effect calls into the bundle, and
/// the bundle's closure reads the app's signals, so the effect subscribes to
/// them. A bundle that can't be called answers its last reply (`false`
/// before any). Concrete, not `Fn() -> R`: that would overlap `Fn()`
/// (`R = ()`).
impl ImportArg for std::rc::Rc<dyn Fn() -> bool> {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send(self, out: &mut Vec<u8>) {
        __send_value(&bundle::register_getter(move || encode_args(|out| self().encode(out))), out)
    }
    #[cfg(not(idealyst_stream_guest))]
    fn receive(input: &mut &[u8], cx: &host::ImportCx) -> Result<Self, String> {
        let get = cx.callback(__try_receive_value(input)?);
        let cx = cx.clone();
        Ok(std::rc::Rc::new(move || {
            let Some(reply) = get.get_bytes(&[]) else { return false };
            bool::decode(&mut &reply[..]).unwrap_or_else(|e| {
                cx.fail(format!("remote codec: a predicate's reply does not decode: {e}"));
                false
            })
        }))
    }
}

/// A paste handler prop (`Field(on_paste)`, `Textarea(on_paste)`): it runs
/// in the bundle exactly as the `text_input` / `text_area` primitive's own
/// `on_paste` does — the event crosses as a [`WirePaste`] (paths, and the
/// bytes of an in-memory item), and the handler's `skip_text` comes back.
impl ImportArg for std::rc::Rc<dyn Fn(&runtime_shared::PasteEvent)> {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send(self, out: &mut Vec<u8>) {
        __send_value(&bundle::paste_handler(self), out)
    }
    #[cfg(not(idealyst_stream_guest))]
    fn receive(input: &mut &[u8], cx: &host::ImportCx) -> Result<Self, String> {
        Ok(cx.paste_handler(__try_receive_value(input)?))
    }
}

#[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
fn decode_arg<A: RemoteValue>(args: &mut &[u8]) -> A {
    A::decode(args).unwrap_or_else(|e| panic!("remote codec: a callback argument does not decode: {e}"))
}

fn encode_args(f: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut out = Vec::new();
    f(&mut out);
    out
}

/// A signal prop. If the bundle created it, the app PROMOTES it: the value
/// moves into the app's arena and both sides share it from then on.
impl<T> ImportArg for runtime_world::Signal<T>
where
    T: RemoteValue + PartialEq,
{
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send(self, out: &mut Vec<u8>) {
        let h = runtime_world::remote_guest::offer_signal(self, signal_codec::<T>());
        __send_value::<SignalHandle>(&h, out)
    }
    #[cfg(not(idealyst_stream_guest))]
    fn receive(input: &mut &[u8], _cx: &host::ImportCx) -> Result<Self, String> {
        runtime_world::remote::receive_signal(__try_receive_value::<SignalHandle>(input)?, signal_codec::<T>())
    }
    fn check_import(c: &mut CrossCheck) {
        T::check_value(c)
    }
}

impl<T> ImportArg for runtime_world::ReadSignal<T>
where
    T: RemoteValue + PartialEq,
{
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send(self, out: &mut Vec<u8>) {
        let h = runtime_world::remote_guest::offer_read_signal(self, signal_codec::<T>());
        __send_value::<SignalHandle>(&h, out)
    }
    #[cfg(not(idealyst_stream_guest))]
    fn receive(input: &mut &[u8], _cx: &host::ImportCx) -> Result<Self, String> {
        runtime_world::remote::receive_signal(__try_receive_value::<SignalHandle>(input)?, signal_codec::<T>())
            .map(|s| s.read_only())
    }
    fn check_import(c: &mut CrossCheck) {
        T::check_value(c)
    }
}

/// A stylesheet prop: proxied like a node's sheet, so the app's style
/// engine (and theme) resolves it.
impl ImportArg for std::rc::Rc<runtime_shared::StyleSheet> {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send(self, out: &mut Vec<u8>) {
        __send_value(&bundle::sheet_ref(&self), out)
    }
    #[cfg(not(idealyst_stream_guest))]
    fn receive(input: &mut &[u8], cx: &host::ImportCx) -> Result<Self, String> {
        Ok(cx.sheet(__try_receive_value(input)?))
    }
}

// ---- what `#[component]` / `#[props]` emit (no-ops unless this build hosts
// ---- or is a remote bundle) ----

/// `impl ImportArg` for a props struct, field by field.
#[cfg(feature = "remote")]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_props {
    ($ty:ident { $($f:ident : $t:ty),* $(,)? }) => {
        impl $crate::remote::ImportProps for $ty {
            $crate::__remote_props_send! { $($f : $t),* }
            $crate::__remote_props_receive! { $($f : $t),* }
            fn prop_shapes() -> ::std::vec::Vec<(&'static str, ::std::string::String)> {
                ::std::vec![$( (::core::stringify!($f), $crate::__shape_of!($t)) ),*]
            }
            fn check_props(__c: &mut $crate::remote::CrossCheck) {
                #[allow(unused_imports)]
                use $crate::remote::{ViaImport as _, ViaUnsupported as _};
                let _ = &__c;
                $( (&$crate::remote::Arg::<$t>::new()).check_import(__c); )*
            }
        }
    };
}

#[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_props_send {
    ($($f:ident : $t:ty),*) => {
        fn send_props(self, __set: ::core::option::Option<&[&str]>, __out: &mut ::std::vec::Vec<u8>) {
            #[allow(unused_imports)]
            use $crate::remote::{ViaImport as _, ViaUnsupported as _};
            let __has = |name: &str| __set.map_or(true, |s| s.contains(&name));
            let Self { $($f),* } = self;
            let __count: u32 = 0 $( + __has(::core::stringify!($f)) as u32 )*;
            $crate::remote::__send_value(&__count, __out);
            $(
                if __has(::core::stringify!($f)) {
                    $crate::remote::__send_value(&::core::stringify!($f), __out);
                    (&$crate::remote::Arg::<$t>::new()).send($f, __out);
                } else {
                    // The app has its own default for it.
                    ::core::mem::drop($f);
                }
            )*
        }
    };
}

#[cfg(not(any(idealyst_stream_guest, feature = "remote-loopback")))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_props_send {
    ($($t:tt)*) => {};
}

#[cfg(not(idealyst_stream_guest))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_props_receive {
    ($($f:ident : $t:ty),*) => {
        fn receive_props(
            #[allow(unused_mut)] mut __base: Self,
            __in: &mut &[u8],
            __cx: &$crate::remote::host::ImportCx,
            __sent: &mut ::std::vec::Vec<::std::string::String>,
        ) -> ::core::result::Result<Self, ::std::string::String> {
            #[allow(unused_imports)]
            use $crate::remote::{ViaImport as _, ViaUnsupported as _};
            let __count: u32 = $crate::remote::__try_receive_value(__in)?;
            for _ in 0..__count {
                let __name: ::std::string::String = $crate::remote::__try_receive_value(__in)?;
                match __name.as_str() {
                    $( ::core::stringify!($f) => __base.$f = (&$crate::remote::Arg::<$t>::new()).receive(__in, __cx)?, )*
                    __other => {
                        return ::core::result::Result::Err(::std::format!(
                            "the app's `{}` has no prop `{}` (the bundle was built against a different version of it)",
                            ::core::any::type_name::<Self>(),
                            __other
                        ))
                    }
                }
                __sent.push(__name);
            }
            ::core::result::Result::Ok(__base)
        }
    };
}

#[cfg(idealyst_stream_guest)]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_props_receive {
    ($($t:tt)*) => {};
}

/// Let `$ty` — something an app defines natively, with behavior, from an
/// open set (idea-theme's `ToneRef`, a component's axis keys like
/// `ButtonVariant`, …) — cross from a bundle
/// to an app component BY KEY: the bundle sends `$key(&value)`, the app
/// rebuilds its own value registered under that key (`__remote_key!`). A
/// key the app has no value for is an error naming it — the same rule as
/// for components: what isn't remote is assumed to be in the app.
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_keyed {
    ($ty:ty, |$v:ident| $key:expr) => {
        impl $crate::remote::ImportArg for $ty {
            $crate::__remote_bundle_code! {
                fn send(self, out: &mut ::std::vec::Vec<u8>) {
                    $crate::remote::RemoteValue::encode(&self, out)
                }
            }
            // A prop: a key the app lacks fails, naming it, in the remote
            // component's place — there is a place to show it.
            $crate::__remote_app_code! {
                fn receive(
                    input: &mut &[u8],
                    _cx: &$crate::remote::host::ImportCx,
                ) -> ::core::result::Result<Self, ::std::string::String> {
                    let key: ::std::string::String = $crate::remote::__try_receive_value(input)?;
                    $crate::remote::__by_key::<$ty>(&key)
                }
            }
        }
        impl $crate::remote::RemoteShape for $ty {
            fn shape(s: &mut $crate::remote::shape::Shaper) {
                s.push("key<");
                s.push(::core::stringify!($ty).rsplit("::").next().unwrap_or("").trim());
                s.push(">");
            }
        }
        /// As plain data (a host function's argument): the key; only the
        /// app, which holds the registry, can decode it.
        impl $crate::remote::RemoteValue for $ty {
            fn encode(&self, out: &mut ::std::vec::Vec<u8>) {
                let $v = self;
                let key: &str = $key;
                $crate::remote::__send_value(&key, out)
            }
            /// Plain data — a host function's argument, a signal's value,
            /// a callback's argument — has no place to show an error, and
            /// failing it would stop the whole bundle (a host function's
            /// arguments that don't decode trap the call). So a key the app
            /// lacks becomes the type's default, with a warning naming it,
            /// when the type has one: a styling value from a bundle built
            /// against a newer library mustn't take the bundle down.
            fn decode(input: &mut &[u8]) -> ::core::result::Result<Self, ::std::string::String> {
                #[allow(unused_imports)]
                use $crate::remote::{ViaKeyDefault as _, ViaNoKeyDefault as _};
                let key: ::std::string::String = $crate::remote::__try_receive_value(input)?;
                $crate::remote::__by_key_or(&key, (&$crate::remote::Arg::<$ty>::new()).key_default())
            }
        }
    };
}

/// The app's value of `T` registered under `key`; a bundle has no registry
/// (values cross by key only to the app).
#[doc(hidden)]
pub fn __by_key<T: 'static>(key: &str) -> Result<T, String> {
    #[cfg(not(idealyst_stream_guest))]
    {
        host::by_key::<T>(key).ok_or_else(|| {
            format!(
                "the app has no `{}` with key `{key}` (a remote bundle can only name ones the app defines)",
                std::any::type_name::<T>()
            )
        })
    }
    #[cfg(idealyst_stream_guest)]
    {
        Err(format!("a `{}` crosses by key only to the app (`{key}`)", std::any::type_name::<T>()))
    }
}

/// The app's value of `T` registered under `key` or, when it has none and
/// `default` is given, `T`'s default — with a warning naming the key. What
/// a keyed value decodes through as plain data (`__remote_keyed!`).
#[doc(hidden)]
pub fn __by_key_or<T: 'static>(key: &str, default: Option<fn() -> T>) -> Result<T, String> {
    match (__by_key::<T>(key), default) {
        (Ok(v), _) => Ok(v),
        (Err(e), None) => Err(e),
        (Err(_), Some(default)) => {
            runtime_shared::logging::log(
                runtime_shared::logging::LogLevel::Warn,
                &format!(
                    "[remote] the app has no `{}` with key `{key}`; using its default (a bundle built against a newer version of the library that defines it?)",
                    std::any::type_name::<T>()
                ),
            );
            Ok(default())
        }
    }
}

/// [`Arg`]'s probe for a keyed type's fallback: [`ViaKeyDefault`] when it
/// has a `Default`, else [`ViaNoKeyDefault`] (no fallback: the error stands).
#[doc(hidden)]
pub trait ViaKeyDefault<T> {
    fn key_default(&self) -> Option<fn() -> T>;
}

impl<T: Default> ViaKeyDefault<T> for Arg<T> {
    fn key_default(&self) -> Option<fn() -> T> {
        Some(T::default)
    }
}

#[doc(hidden)]
pub trait ViaNoKeyDefault<T> {
    fn key_default(&self) -> Option<fn() -> T>;
}

impl<T> ViaNoKeyDefault<T> for &Arg<T> {
    fn key_default(&self) -> Option<fn() -> T> {
        None
    }
}

/// Register `$value` (an expression building it) as the app's `$ty` under
/// its own key, for bundles to name (`__remote_keyed!`). App builds only.
#[cfg(all(feature = "remote", not(idealyst_stream_guest)))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_key {
    // `@table`: the name of its wasm32 registration export
    // ([`table`](crate::remote::table)). An older `runtime-macros` emits the
    // call without one: such an entry registers natively only.
    (@table $sym:literal $item:literal, $ty:ty, |$v:ident| $key:expr, $value:expr) => {
        $crate::__remote_key!(@entry [$sym $item] $ty, |$v| $key, $value);
    };
    (@entry [$($sym:literal $item:literal)?] $ty:ty, |$v:ident| $key:expr, $value:expr) => {
        const _: () = {
            fn __make() -> $ty {
                $value
            }
            $crate::__remote_table_entry!(keyed [$($sym $item)?] $crate::remote::host::KeyedEntry {
                ty: ::core::any::TypeId::of::<$ty>,
                key: || {
                    let $v = &__make();
                    let key: &'static str = $key;
                    key
                },
                make: || ::std::boxed::Box::new(__make()),
            });
        };
    };
    ($ty:ty, |$v:ident| $key:expr, $value:expr) => {
        $crate::__remote_key!(@entry [] $ty, |$v| $key, $value);
    };
}

/// One registration of the app's ([`table`](crate::remote::table)): a
/// `linkme` element natively, and on wasm32 a static plus an exported
/// function returning it (none without a name: a call from an older
/// `runtime-macros`). `$kind` picks the slice and type.
///
/// The export is named `$sym`, the module the registration is written in,
/// `::`, then `$item`: `runtime-macros` mints `$sym`
/// (`__idealyst_table_<kind>__<hash>__`) and `$item` (the item's name), and
/// the path comes from `module_path!()` here, where it expands. A component's
/// or context's export name thus ends in the path it is registered under,
/// which is how the web build applies an app's `plugin_components` list.
#[cfg(all(feature = "remote", not(idealyst_stream_guest), not(target_arch = "wasm32")))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_table_entry {
    (component [$($sym:literal $item:literal)?] $value:expr) => {
        #[$crate::remote::__linkme::distributed_slice($crate::remote::host::APP_COMPONENTS)]
        #[linkme(crate = $crate::remote::__linkme)]
        static __ENTRY: $crate::remote::host::AppComponent = $value;
    };
    (keyed [$($sym:literal $item:literal)?] $value:expr) => {
        #[$crate::remote::__linkme::distributed_slice($crate::remote::host::KEYED)]
        #[linkme(crate = $crate::remote::__linkme)]
        static __ENTRY: $crate::remote::host::KeyedEntry = $value;
    };
    (context [$($sym:literal $item:literal)?] $value:expr) => {
        #[$crate::remote::__linkme::distributed_slice($crate::remote::REMOTE_CONTEXTS)]
        #[linkme(crate = $crate::remote::__linkme)]
        static __ENTRY: $crate::remote::ContextEntry = $value;
    };
}
#[cfg(all(feature = "remote", not(idealyst_stream_guest), target_arch = "wasm32"))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_table_entry {
    ($kind:ident [] $value:expr) => {};
    (component [$sym:literal $item:literal] $value:expr) => {
        $crate::__remote_table_entry!(@export $sym $item, $crate::remote::host::AppComponent, $value);
    };
    (keyed [$sym:literal $item:literal] $value:expr) => {
        $crate::__remote_table_entry!(@export $sym $item, $crate::remote::host::KeyedEntry, $value);
    };
    (context [$sym:literal $item:literal] $value:expr) => {
        $crate::__remote_table_entry!(@export $sym $item, $crate::remote::ContextEntry, $value);
    };
    (@export $sym:literal $item:literal, $ty:ty, $value:expr) => {
        static __ENTRY: $ty = $value;
        /// A registration export: the generated table names it
        /// (`__remote_table!`).
        #[doc(hidden)]
        #[unsafe(export_name = ::core::concat!($sym, ::core::module_path!(), "::", $item))]
        pub fn __idealyst_table_export() -> &'static $ty {
            &__ENTRY
        }
    };
}

/// Register an app component for bundles to import (app builds).
#[cfg(all(feature = "remote", not(idealyst_stream_guest)))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_app_component {
    // `@table`: see `__remote_key!`.
    (@table $sym:literal $item:literal, $name:expr, $props:ty, $defaults:expr, |$p:ident| $call:expr) => {
        $crate::__remote_app_component!(@entry [$sym $item] $name, $props, $defaults, |$p| $call);
    };
    (@entry [$($sym:literal $item:literal)?] $name:expr, $props:ty, $defaults:expr, |$p:ident| $call:expr) => {
        const _: () = {
            fn __build(
                __in: &mut &[u8],
                __cx: &$crate::remote::host::ImportCx,
            ) -> ::core::result::Result<$crate::remote::__Element, ::std::string::String> {
                #[allow(unused_imports)]
                use $crate::remote::{ViaProps as _, ViaUnsupportedProps as _};
                // The app's own defaults; the bundle sent what its call
                // site set.
                let mut __sent = ::std::vec::Vec::new();
                let $p: $props =
                    (&$crate::remote::Arg::<$props>::new()).receive_props($defaults, __in, __cx, &mut __sent)?;
                #[allow(unused_imports)]
                use $crate::remote::{ViaNothingRequired as _, ViaRequired as _};
                $crate::remote::__require_sent($name, (&$crate::remote::Arg::<$props>::new()).required(), &__sent)?;
                ::core::result::Result::Ok($call)
            }
            fn __props() -> ::std::vec::Vec<(&'static str, ::std::string::String)> {
                #[allow(unused_imports)]
                use $crate::remote::{ViaProps as _, ViaUnsupportedProps as _};
                (&$crate::remote::Arg::<$props>::new()).prop_shapes()
            }
            fn __uncrossable() -> ::std::vec::Vec<::std::string::String> {
                #[allow(unused_imports)]
                use $crate::remote::{ViaProps as _, ViaUnsupportedProps as _};
                let mut __c = $crate::remote::CrossCheck::default();
                (&$crate::remote::Arg::<$props>::new()).check_props(&mut __c);
                __c.into_failures()
            }
            $crate::__remote_table_entry!(component [$($sym $item)?] $crate::remote::host::AppComponent {
                name: $name,
                build: __build,
                props: __props,
                uncrossable: __uncrossable,
            });
        };
    };
    ($name:expr, $props:ty, $defaults:expr, |$p:ident| $call:expr) => {
        $crate::__remote_app_component!(@entry [] $name, $props, $defaults, |$p| $call);
    };
}

/// The bundle-side body of an app component: send the props, import the
/// app's copy by name.
#[cfg(all(feature = "remote", any(idealyst_stream_guest, feature = "remote-loopback")))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_import {
    // Called as a function (`Card(props)`), not through `ui!`: every prop
    // crosses, so the record says so.
    ($name:expr, $props:ty, $value:expr) => {{
        $crate::__remote_component_site!($name, $props, "*\n");
        $crate::__remote_import!($name, $props, $value, ::core::option::Option::None)
    }};
    ($name:expr, $props:ty, $value:expr, $set:expr) => {{
        #[allow(unused_imports)]
        use $crate::remote::{ViaProps as _, ViaUnsupportedProps as _};
        let __crossing = $crate::remote::bundle::__props_begin();
        let mut __out = ::std::vec::Vec::new();
        (&$crate::remote::Arg::<$props>::new()).send_props($value, $set, &mut __out);
        $crate::remote::bundle::import_component($name, __out, __crossing)
    }};
}

/// The record of a remote component the bundle provides (`site::REMOTE`):
/// its parameters, in order, as the mount export decodes them.
#[cfg(all(feature = "remote", any(idealyst_stream_guest, feature = "remote-loopback")))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_mount_site {
    ($name:expr, [$($p:ident : $t:ty),* $(,)?]) => {{
        extern "C" fn __shapes() -> u64 {
            $crate::remote::site::leak($crate::remote::site::lines(&[
                $( (::core::stringify!($p), $crate::__shape_of!($t)) ),*
            ]))
        }
        $crate::remote::site::mark(&const {
            $crate::remote::site::Site::new($crate::remote::site::REMOTE, $name, "", __shapes)
        });
    }};
}

/// Register a remote component the app mounts from a bundle
/// (`host::REMOTE_MOUNTS`): its parameters, in the order it sends them.
#[cfg(all(feature = "remote", not(idealyst_stream_guest), not(target_arch = "wasm32")))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_mount_entry {
    ($name:expr, [$($p:ident : $t:ty),* $(,)?]) => {
        const _: () = {
            fn __params() -> ::std::vec::Vec<(&'static str, ::std::string::String)> {
                ::std::vec![$( (::core::stringify!($p), $crate::__shape_of!($t)) ),*]
            }
            #[$crate::remote::__linkme::distributed_slice($crate::remote::host::REMOTE_MOUNTS)]
            #[linkme(crate = $crate::remote::__linkme)]
            static __ENTRY: $crate::remote::host::RemoteMount =
                $crate::remote::host::RemoteMount { name: $name, params: __params };
        };
    };
}

/// Leave the record of a use of app component `$name` (`site::COMPONENT`):
/// `$joined` is the props the call site sets (`PropSet::JOINED`, or `*\n`
/// for all of them).
#[cfg(all(feature = "remote", any(idealyst_stream_guest, feature = "remote-loopback")))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_component_site {
    ($name:expr, $props:ty, $joined:expr) => {{
        extern "C" fn __shapes() -> u64 {
            #[allow(unused_imports)]
            use $crate::remote::{ViaProps as _, ViaUnsupportedProps as _};
            $crate::remote::site::leak($crate::remote::site::lines(
                &(&$crate::remote::Arg::<$props>::new()).prop_shapes(),
            ))
        }
        $crate::remote::site::mark(&const {
            $crate::remote::site::Site::new($crate::remote::site::COMPONENT, $name, $joined, __shapes)
        });
    }};
}

#[doc(hidden)]
pub use runtime_scene::Element as __Element;
#[doc(hidden)]
pub use linkme as __linkme;

// ---------------------------------------------------------------------------
// Navigator handles as props
// ---------------------------------------------------------------------------
//
// The app's navigator handle crosses as an id into the app's handle table
// (`handles`); the bundle gets a `NavHandle` whose commands cross back as
// `WireNav`, their typed params rebuilt from the url by the navigator. A
// `Ref<StackHandle>`-style prop crosses as the REF: the app reads it when
// the bundle navigates, as native code does — a screen is built before its
// navigator fills the ref, so a value taken at mount would be empty.

impl RemoteProp for crate::prims::NavHandle {
    #[cfg(not(idealyst_stream_guest))]
    fn send(&self, out: &mut Vec<u8>, keep: &mut host::Keep) {
        let (id, guard) = handles::hold_scoped(handles::Held::Nav(self.clone()));
        keep.push(Box::new(guard));
        __send_value(&id, out)
    }
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn receive(input: &mut &[u8]) -> Self {
        handles::nav_proxy(__receive_value(input))
    }
}

impl<H: crate::prims::NavHandleType> RemoteProp for runtime_shared::Ref<H> {
    #[cfg(not(idealyst_stream_guest))]
    fn send(&self, out: &mut Vec<u8>, keep: &mut host::Keep) {
        let r = *self;
        let (id, guard) = handles::hold_scoped(handles::Held::NavRef {
            get: std::rc::Rc::new(move || r.get().map(|h| h.nav_handle().clone())),
            original: std::rc::Rc::new(r),
        });
        keep.push(Box::new(guard));
        __send_value(&id, out)
    }
    /// Filled at once: the bundle's handle forwards to whatever the app's
    /// ref holds when it is used.
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn receive(input: &mut &[u8]) -> Self {
        let r = runtime_shared::Ref::new();
        r.fill(H::from_nav_handle(handles::nav_proxy(__receive_value(input))));
        r
    }
}

/// The app's id for a navigator handle a bundle hands back (to an app
/// component); only handles the bundle received from the app can cross.
#[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
fn nav_id_of(handle: &crate::prims::NavHandle) -> u32 {
    handles::nav_id(handle).unwrap_or_else(|| {
        panic!(
            "remote component: a navigator handle can cross to the app only if it came from the app — \\
             a navigator the remote component mounts itself can't be driven from app components yet"
        )
    })
}

impl ImportArg for crate::prims::NavHandle {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send(self, out: &mut Vec<u8>) {
        __send_value(&nav_id_of(&self), out)
    }
    #[cfg(not(idealyst_stream_guest))]
    fn receive(input: &mut &[u8], _cx: &host::ImportCx) -> Result<Self, String> {
        let id: u32 = __try_receive_value(input)?;
        handles::held_nav(id).ok_or_else(|| format!("navigator handle {id} is no longer held"))
    }
}

impl<H: crate::prims::NavHandleType> ImportArg for runtime_shared::Ref<H> {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    fn send(self, out: &mut Vec<u8>) {
        __send_value(&self.get().map(|h| nav_id_of(h.nav_handle())), out)
    }
    /// The app's own `Ref` when the bundle's came from one; otherwise a ref
    /// holding the navigator handle.
    #[cfg(not(idealyst_stream_guest))]
    fn receive(input: &mut &[u8], _cx: &host::ImportCx) -> Result<Self, String> {
        let r = runtime_shared::Ref::new();
        if let Some(id) = __try_receive_value::<Option<u32>>(input)? {
            if let Some(original) = handles::held_nav_ref(id).and_then(|o| o.downcast_ref::<runtime_shared::Ref<H>>().copied()) {
                return Ok(original);
            }
            let nav = handles::held_nav(id).ok_or_else(|| format!("navigator handle {id} is no longer held"))?;
            r.fill(H::from_nav_handle(nav));
        }
        Ok(r)
    }
}

// ---------------------------------------------------------------------------
// Navigation context, for a navigator a bundle defines
// ---------------------------------------------------------------------------

/// `StackNav` as it crosses to a bundle's navigator layout: its signals as
/// handles into the app's graph, `pop` as an app closure (`handles`).
#[derive(Serialize, Deserialize, Debug)]
pub struct WireStackNav {
    pub active_route: SignalHandle,
    pub active_path: SignalHandle,
    pub query: SignalHandle,
    pub front_path: SignalHandle,
    pub depth: SignalHandle,
    pub can_go_back: SignalHandle,
    pub screen_chrome: SignalHandle,
    pub pop: u32,
    /// The surfaces' slot, a `Held::Element`.
    pub presented: u32,
}

/// A stack's `DefaultDetail`: its route, path and options.
#[derive(Serialize, Deserialize, Debug)]
pub struct WireDefaultDetail {
    pub route: String,
    pub url: String,
    pub push_when_narrowed: bool,
    pub back_leaves: bool,
    pub fold_own_link: bool,
    pub in_fragment: Option<bool>,
}

/// A stack's `Presenter`; `build` takes a [`WirePresented`] and replies a
/// [`Node`].
#[derive(Serialize, Deserialize, Debug)]
pub struct WirePresenter {
    pub build: Cb,
    pub modal: bool,
    pub exit_ms: u32,
}

/// A route's `Presentation`: indexes into the node's `presenters`, and the
/// rank of the narrowest breakpoint that counts as wide.
#[derive(Serialize, Deserialize, Debug)]
pub struct WirePresentation {
    pub route: String,
    pub wide: Option<u32>,
    pub compact: Option<u32>,
    pub from: u8,
    /// `false` keeps the route's own path in the address.
    pub in_fragment: bool,
}

/// `Presented` as it crosses to a bundle's presenter: its signals as
/// handles into the app's graph, its actions as app closures, its outlet as
/// a `Held::Element`. The header is read in the bundle, from `chrome`: the
/// screen options it names live there.
#[derive(Serialize, Deserialize, Debug)]
pub struct WirePresented {
    pub open: SignalHandle,
    pub can_dismiss: SignalHandle,
    pub depth: SignalHandle,
    pub keeps_open: SignalHandle,
    pub chrome: SignalHandle,
    pub dismiss: u32,
    pub back: u32,
    pub outlet: u32,
    pub enter: bool,
}

/// The breakpoints by rank, for [`WirePresentation::from`].
pub(crate) const BREAKPOINTS: [runtime_shared::Breakpoint; 5] = [
    runtime_shared::Breakpoint::Xs,
    runtime_shared::Breakpoint::Sm,
    runtime_shared::Breakpoint::Md,
    runtime_shared::Breakpoint::Lg,
    runtime_shared::Breakpoint::Xl,
];

/// `SwapNav` as it crosses; `on_select` takes a route name.
#[derive(Serialize, Deserialize, Debug)]
pub struct WireSwapNav {
    pub active_route: SignalHandle,
    pub active_path: SignalHandle,
    pub query: SignalHandle,
    pub on_select: u32,
    pub can_go_back: SignalHandle,
    pub back: u32,
}

/// Codecs for the navigation signals' value types.
pub(crate) mod nav_codecs {
    use runtime_shared::primitives::navigator::QueryParams;
    use runtime_world::remote::Codec;

    use super::{from_bytes, to_bytes};

    /// Route names are `&'static str`: interned on decode, one leak per
    /// distinct name (bounded by the app's routes).
    pub fn route() -> Codec<&'static str> {
        fn enc(v: &&'static str, out: &mut Vec<u8>) {
            out.extend_from_slice(&to_bytes(*v))
        }
        fn dec(b: &[u8]) -> Option<&'static str> {
            from_bytes::<String>(b).ok().map(|s| super::intern_static(&s))
        }
        Codec { encode: enc, decode: dec }
    }

    pub fn query() -> Codec<QueryParams> {
        fn enc(v: &QueryParams, out: &mut Vec<u8>) {
            out.extend_from_slice(&to_bytes(&v.to_query_string()))
        }
        fn dec(b: &[u8]) -> Option<QueryParams> {
            from_bytes::<String>(b).ok().map(|s| QueryParams::parse(&s))
        }
        Codec { encode: enc, decode: dec }
    }

    /// `ScreenChrome`: its revision, and its options as the id of the
    /// bundle-held options they are (a screen the bundle built).
    pub fn chrome() -> Codec<crate::prims::ScreenChrome> {
        fn enc(v: &crate::prims::ScreenChrome, out: &mut Vec<u8>) {
            #[cfg(not(idealyst_stream_guest))]
            let options = v.options.as_ref().and_then(|o| super::host::options_id(&**o));
            #[cfg(idealyst_stream_guest)]
            let options: Option<super::Cb> = None;
            out.extend_from_slice(&to_bytes(&(v.rev, options)))
        }
        fn dec(b: &[u8]) -> Option<crate::prims::ScreenChrome> {
            let (rev, options): (u64, Option<super::Cb>) = from_bytes(b).ok()?;
            #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
            let options = options.and_then(super::bundle::screen_options);
            // Decoded only in a bundle; an app build has no options table.
            #[cfg(not(any(idealyst_stream_guest, feature = "remote-loopback")))]
            let options: Option<std::rc::Rc<dyn std::any::Any>> = options.and(None);
            Some(crate::prims::ScreenChrome { rev, options })
        }
        Codec { encode: enc, decode: dec }
    }
}

/// Intern a string for the process's life — one leak per distinct value.
pub(crate) fn intern_static(s: &str) -> &'static str {
    use std::collections::HashSet;
    use std::sync::{Mutex, OnceLock};
    static NAMES: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    let mut names = NAMES.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&n) = names.get(s) {
        return n;
    }
    let n: &'static str = Box::leak(s.to_owned().into_boxed_str());
    names.insert(n);
    n
}

// ---------------------------------------------------------------------------
// Contexts a remote component may inject from the app (`#[remote_context]`)
// ---------------------------------------------------------------------------
//
// A context type marked `#[remote_context]` crosses like a remote
// component's props (`RemoteProp`: signals as handles into the app's graph,
// values as copies). Every marked type registers itself at link time
// (`REMOTE_CONTEXTS`): the app offers each one to bundles under its path
// name (`export_contexts`, when a remote loader is installed), and a bundle
// registers a decoder for each at load (`register_contexts`) — so a plain
// `inject::<Theme>()` in remote code falls back to the app's value when the
// remote tree provides none itself. Unmarked context stays invisible to
// bundles (the kernel's context bridge is an allowlist).
//
// The registry is per build: a native build (the app, and in-process
// tests) uses a link-time slice; `linkme` has no wasm32 support, so in a
// bundle each marked type exports `__idealyst_ctx_<path>` instead, and the
// loader calls every such export at load (remote-host) — the module's own
// export table is the registry.

/// A context type that crosses to remote components: every
/// `#[derive(Remote)]` type (it is offered as context when it is also
/// `Clone`, which `inject` needs).
pub trait RemoteContext: RemoteProp {
    /// `module_path::Name` — the same in the app and the bundle (they
    /// compile the same source, under the same crate name).
    const NAME: &'static str;
}

/// One context type, as registered (by `#[derive(Remote)]`).
pub struct ContextEntry {
    pub name: &'static str,
    /// App side: offer the type to bundles; the guard withdraws it.
    pub export: fn() -> Box<dyn std::any::Any>,
    /// Bundle side: let `inject` fall back to the app's value.
    pub register: fn(),
    /// The type's [shape](shape).
    pub shape: fn() -> String,
}

/// Native builds only; read through [`table::contexts`], which covers
/// wasm32 too.
#[cfg(all(not(idealyst_stream_guest), not(target_arch = "wasm32")))]
#[linkme::distributed_slice]
pub static REMOTE_CONTEXTS: [ContextEntry];

/// The names of the contexts that cross.
#[cfg(not(idealyst_stream_guest))]
pub fn remote_context_names() -> Vec<&'static str> {
    table::contexts().into_iter().map(|e| e.name).collect()
}

/// The prefix of a bundle's per-context registration exports.
pub const CONTEXT_EXPORT_PREFIX: &str = "__idealyst_ctx_";

/// A derived type's context entry, built through a probe: a `Clone` type
/// crosses as context ([`ViaContext`]), any other isn't offered
/// ([`ViaNoContext`]) — `inject` hands out a copy.
#[doc(hidden)]
pub trait ViaContext {
    fn export_context(&self) -> Box<dyn std::any::Any>;
    fn register_context(&self);
}

impl<T: RemoteContext + Clone> ViaContext for Arg<T> {
    fn export_context(&self) -> Box<dyn std::any::Any> {
        __export_context::<T>()
    }
    fn register_context(&self) {
        __register_context::<T>()
    }
}

#[doc(hidden)]
pub trait ViaNoContext {
    fn export_context(&self) -> Box<dyn std::any::Any>;
    fn register_context(&self);
}

impl<T> ViaNoContext for &Arg<T> {
    fn export_context(&self) -> Box<dyn std::any::Any> {
        Box::new(())
    }
    fn register_context(&self) {}
}

#[doc(hidden)]
pub fn __export_context<T: RemoteContext + Clone>() -> Box<dyn std::any::Any> {
    #[cfg(not(idealyst_stream_guest))]
    {
        // Exports a value needed when it was asked for OUTSIDE any scope,
        // one set per distinct encoding (see below).
        let unscoped: std::cell::RefCell<std::collections::HashMap<Vec<u8>, host::Keep>> = Default::default();
        Box::new(runtime_world::remote::export_context(T::NAME, move |out| {
            // The app's value where the bundle asked: the ambient context
            // of the remote component (whose scopes are the app's).
            let Some(value) = runtime_world::inject::<T>() else { return false };
            let mut keep = host::Keep::new();
            let start = out.len();
            value.send(out, &mut keep);
            if runtime_world::in_effect() || runtime_world::in_collector() {
                // The exports its signals needed live as long as the scope
                // (or effect run) that asked — the remote component's.
                runtime_world::on_scope_drop(move || drop(keep));
            } else {
                // Asked from no scope (code running in the world but in no
                // component — an async continuation): `on_scope_drop` would
                // anchor a keepalive at the world root on EVERY ask. Keep one
                // set per distinct value instead, for as long as the app
                // declares the context; a repeat's own guards drop here, and
                // the cached ones (exports are refcounted) stand.
                unscoped.borrow_mut().entry(out[start..].to_vec()).or_insert(keep);
            }
            true
        }))
    }
    #[cfg(idealyst_stream_guest)]
    {
        Box::new(())
    }
}

#[doc(hidden)]
pub fn __register_context<T: RemoteContext + Clone>() {
    #[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
    runtime_world::remote_guest::register_remote_context::<T>(T::NAME, |bytes| {
        let mut input = bytes;
        Some(T::receive(&mut input))
    });
}

/// Register every context type's decoder, in-process (tests
/// running both halves natively). A wasm bundle's are registered by the
/// loader calling its `__idealyst_ctx_*` exports.
#[cfg(feature = "remote-loopback")]
pub fn register_contexts() {
    for e in REMOTE_CONTEXTS.iter() {
        (e.register)()
    }
}

#[cfg(all(feature = "remote", idealyst_stream_guest))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_context_entry {
    // A bundle registers through its own exports, not the app's table.
    (@table $sym:literal $item:literal, $name:ident) => {
        $crate::__remote_context_entry!($name);
    };
    ($name:ident) => {
        impl $crate::remote::RemoteContext for $name {
            const NAME: &'static str = ::core::concat!(::core::module_path!(), "::", ::core::stringify!($name));
        }
        const _: () = {
            /// Called by the loader at load (see `CONTEXT_EXPORT_PREFIX`).
            #[export_name = ::core::concat!("__idealyst_ctx_", ::core::module_path!(), "::", ::core::stringify!($name))]
            extern "C" fn __register() {
                extern "C" fn __shape() -> u64 {
                    $crate::remote::site::leak($crate::__shape_of!($name))
                }
                $crate::remote::site::mark(&const {
                    $crate::remote::site::Site::new(
                        $crate::remote::site::CONTEXT,
                        <$name as $crate::remote::RemoteContext>::NAME,
                        "",
                        __shape,
                    )
                });
                #[allow(unused_imports)]
                use $crate::remote::{ViaContext as _, ViaNoContext as _};
                (&$crate::remote::Arg::<$name>::new()).register_context()
            }
        };
    };
}

#[cfg(all(feature = "remote", not(idealyst_stream_guest)))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_context_entry {
    // `@table`: see `__remote_key!`.
    (@table $sym:literal $item:literal, $name:ident) => {
        $crate::__remote_context_entry!(@entry [$sym $item] $name);
    };
    ($name:ident) => {
        $crate::__remote_context_entry!(@entry [] $name);
    };
    (@entry [$($sym:literal $item:literal)?] $name:ident) => {
        impl $crate::remote::RemoteContext for $name {
            const NAME: &'static str = ::core::concat!(::core::module_path!(), "::", ::core::stringify!($name));
        }
        const _: () = {
            $crate::__remote_table_entry!(context [$($sym $item)?] $crate::remote::ContextEntry {
                name: <$name as $crate::remote::RemoteContext>::NAME,
                export: __export,
                register: __register,
                shape: __shape,
            });
            fn __shape() -> ::std::string::String {
                $crate::__shape_of!($name)
            }
            fn __export() -> ::std::boxed::Box<dyn ::core::any::Any> {
                #[allow(unused_imports)]
                use $crate::remote::{ViaContext as _, ViaNoContext as _};
                (&$crate::remote::Arg::<$name>::new()).export_context()
            }
            fn __register() {
                #[allow(unused_imports)]
                use $crate::remote::{ViaContext as _, ViaNoContext as _};
                (&$crate::remote::Arg::<$name>::new()).register_context()
            }
        };
    };
}

// Code for one side of the boundary, in a macro's expansion: the BUNDLE
// side (a bundle build, or both halves in one process for the codec's
// tests) and the APP side. They follow the VOCABULARY's build, so a crate
// deriving `Remote` needs no cfg of its own — they match the cfgs on the
// `ImportArg` / `RemoteProp` methods exactly.
#[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_bundle_code {
    ($($t:tt)*) => { $($t)* };
}
#[cfg(not(any(idealyst_stream_guest, feature = "remote-loopback")))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_bundle_code {
    ($($t:tt)*) => {};
}
#[cfg(not(idealyst_stream_guest))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_app_code {
    ($($t:tt)*) => { $($t)* };
}
#[cfg(idealyst_stream_guest)]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_app_code {
    ($($t:tt)*) => {};
}

// `#[component(remote)]` in a native app build: run the body in-process
// (`remote-inline`), or mount it from the installed bundle (the default).
// Decided by the VOCABULARY's feature, so the component's crate needs no
// cfg of its own.
#[cfg(feature = "remote-inline")]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_native_body {
    (inline: { $($inline:tt)* } mount: { $($mount:tt)* }) => { $($inline)* };
}
#[cfg(not(feature = "remote-inline"))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_native_body {
    (inline: { $($inline:tt)* } mount: { $($mount:tt)* }) => { $($mount)* };
}

// The `RemoteProp` methods exist per build side; these keep a macro's
// expansion in step with the VOCABULARY's build, not the calling crate's.
#[cfg(not(idealyst_stream_guest))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_send_side {
    ($($t:tt)*) => { $($t)* };
}
#[cfg(idealyst_stream_guest)]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_send_side {
    ($($t:tt)*) => {};
}
#[cfg(any(idealyst_stream_guest, feature = "remote-loopback"))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_receive_side {
    ($($t:tt)*) => { $($t)* };
}
#[cfg(not(any(idealyst_stream_guest, feature = "remote-loopback")))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_receive_side {
    ($($t:tt)*) => {};
}

/// Let an SDK's navigator handle type (`StackHandle`, `SwapHandle`) be a
/// remote component's prop, and be handed from a remote component to an app
/// component, as itself — not only as a `Ref` or a `NavHandle`.
///
/// The impls can't live here as one blanket impl over `NavHandleType`: it
/// would overlap the other `RemoteProp` / `ImportArg` impls (coherence
/// can't rule out `String` implementing `NavHandleType`). And a plain impl
/// written in the SDK crate can't follow the vocabulary's build flags. So
/// the SDK invokes this once per type, and the expansion is gated here.
#[cfg(feature = "remote")]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_nav_handle {
    ($t:ty) => {
        /// Crosses as the navigator handle it wraps.
        impl $crate::remote::RemoteShape for $t {
            fn shape(s: &mut $crate::remote::shape::Shaper) {
                s.push("NavHandle")
            }
        }
        impl $crate::remote::RemoteProp for $t {
            $crate::__remote_send_side! {
                fn send(&self, __out: &mut ::std::vec::Vec<u8>, __keep: &mut $crate::remote::host::Keep) {
                    $crate::remote::RemoteProp::send(<$t as $crate::prims::NavHandleType>::nav_handle(self), __out, __keep)
                }
            }
            $crate::__remote_receive_side! {
                fn receive(__in: &mut &[u8]) -> Self {
                    <$t as $crate::prims::NavHandleType>::from_nav_handle(
                        <$crate::prims::NavHandle as $crate::remote::RemoteProp>::receive(__in),
                    )
                }
            }
        }
        // `ImportArg` runs the other way: sent by the bundle side, received
        // by the app side.
        impl $crate::remote::ImportArg for $t {
            $crate::__remote_receive_side! {
                fn send(self, __out: &mut ::std::vec::Vec<u8>) {
                    $crate::remote::ImportArg::send(
                        <$t as $crate::prims::NavHandleType>::nav_handle(&self).clone(),
                        __out,
                    )
                }
            }
            $crate::__remote_send_side! {
                fn receive(
                    __in: &mut &[u8],
                    __cx: &$crate::remote::host::ImportCx,
                ) -> ::core::result::Result<Self, ::std::string::String> {
                    <$crate::prims::NavHandle as $crate::remote::ImportArg>::receive(__in, __cx)
                        .map(<$t as $crate::prims::NavHandleType>::from_nav_handle)
                }
            }
        }
    };
}
