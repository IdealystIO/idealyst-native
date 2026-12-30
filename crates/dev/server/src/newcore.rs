//! The scene seam for the wire-recording dev backend.
//!
//! Implements [`runtime_scene::Host`] plus the capability traits
//! (`runtime_vocabulary::caps`) on [`WireRecordingBackend`]. Every trait
//! method delegates via UFCS (`WireRecordingBackend::method(self, …)`) to
//! the recorder's inherent methods in `lib.rs`, which own the wire
//! emission — node/style interning, handler-table registration,
//! `SceneModel` mirroring, the `Command` log.
//!
//! **The wire protocol is the compatibility contract.** Replay clients
//! only ever see wire `Command`s; the mock-backend wire-behavior tests
//! (`crates/dev/mock-backend/tests/wire_behavior.rs`) pin it end-to-end:
//! same scene → same reconstructed client tree, over the real codec.
//!
//! # The recorder is ANCHORED — the wire structural contract
//!
//! [`Host::supports_splice`] is **hard-coded `false`** (not delegated):
//! the wire protocol has `Insert` / `InsertMany` / `ClearChildren` ops
//! but **no** `RemoveChild` / positional-insert op — a splice simply
//! cannot be expressed on the wire. Anchored mode keeps every reactive
//! region under a `CreateReactiveAnchor` + `ClearChildren` + re-insert
//! cycle, all of which are wire ops every replay client understands. If
//! the recorder ever wants splice, the protocol must grow those two ops
//! first; flipping this bool without them silently drops structural
//! updates on every client. Regression-pinned by
//! `newcore_recorder_is_anchored`.
//!
//! # Session mounting — [`SceneSession`]
//!
//! [`SceneSession::mount`]: fresh per-session [`World`],
//! `register_builtins` + a registration seam, realize inside
//! `World::enter`, `finish` the single root, one `flush`. Dropping the
//! session runs every cleanup (realized tree first, then the world — same
//! teardown order as `backend_ssr::newcore::render_path`). Event dispatch
//! commits through [`SceneSession::flush`] — world signals have no
//! ambient auto-flush driver on the dev server; the sidecar flushes after
//! every dispatched event / animation tick, then drains the recorder's
//! command log.
//!
//! # Robot + MCP catalog
//!
//! [`install_robot_env`] wires the vocabulary robot registry into the
//! shared TCP bridge for a mounted session (driver env + verb router;
//! see its docs), and the sidecar session thread starts the bridge
//! transport. The catalog side needs no code here: the recipes are
//! static data in `runtime_shared::recipes`, and the generated sidecar
//! wrapper enables `runtime-core/dev` so the emission gate, the `__mcp`
//! anchors, and the bridge's `get_catalog` verb are all live
//! (build-runtime-server pins this).
//!
//! # Known limitation: no node-id reuse across re-mounts
//!
//! The recorder's `mint_node` can reuse wire `NodeId`s across re-renders
//! when `runtime_shared::current_identity()` is set before each
//! `create_*`, but realize does not set ambient identities. Every
//! re-mount therefore mints fresh ids and clients rebuild the scene from
//! the epoch-bumped snapshot — correct, but a full rebuild rather than an
//! incremental patch. The fix belongs in the vocabulary drivers (set
//! ambient identity per mount site), not here.

use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::rc::Rc;

use runtime_shared::accessibility::{AccessibilityProps, LiveRegionPriority, Role};
use runtime_shared::assets::{
    AssetId, AssetSource, AssetTag, SystemFallback, TypefaceFace, TypefaceId,
};
use runtime_shared::primitives;
use runtime_shared::primitives::portal::ViewportRect;
use runtime_shared::{
    Action, Color, ColorScheme, Easing, PageMetadata, SafeAreaSides, StateBits, StyleRules, TokenEntry, Tokenized, VirtualizerCallbacks,
};
use runtime_scene::{realize, Host, Realized, Registry};
use runtime_vocabulary::caps;
use runtime_world::World;

use crate::WireRecordingBackend;

/// Re-exports for generated sidecar wrappers, so they name the recorder's
/// element and registry types without their own `runtime-scene` dep. An
/// app's one `register_scene_extensions<H: AllCaps>` hook is called with
/// a [`SceneRegistry`] here.
pub use runtime_scene::Element as SceneElement;
/// See [`SceneElement`].
pub type SceneRegistry = Registry<WireRecordingBackend>;

// ===========================================================================
// Session mounting
// ===========================================================================

/// A mounted dev session: the per-session [`World`] plus the
/// realized scene, in teardown order (realized drops first — cleanups
/// fire while their world is still alive).
pub struct SceneSession {
    // Field order IS the drop order: `realized` unmounts (scope
    // cleanups, release_* recorder emissions) before `world` — its
    // slots' owner — dies and unregisters from the thread's world
    // table. Same contract as `backend_ssr::newcore::render_path`.
    realized: Realized<wire::NodeId>,
    /// Kept only under `ui-overlay`, and only so a patch can be applied
    /// to this mounted tree. Declared AFTER `realized` so the drop order
    /// above is unchanged.
    #[cfg(feature = "ui-overlay")]
    backend: Rc<RefCell<WireRecordingBackend>>,
    #[cfg(feature = "ui-overlay")]
    registry: Rc<SceneRegistry>,
    world: World,
}

impl SceneSession {
    /// Mount `app`'s scene on a fresh world against `recorder`,
    /// recording the full initial scene as wire commands (ending in
    /// `Command::Finish`). `register` runs after
    /// [`runtime_vocabulary::register_builtins`] so apps/SDKs can add
    /// their own scene handlers to the same registry.
    pub fn mount(
        recorder: &WireRecordingBackend,
        register: impl FnOnce(&mut SceneRegistry),
        app: impl FnOnce() -> SceneElement,
    ) -> Self {
        let backend = Rc::new(RefCell::new(recorder.clone()));
        // Ambient environment services — platform identity, color
        // scheme, URL opener, full-screen setter, AX announcer — into
        // the thread-locals `platform()` / `open_url()` / `announce()`
        // read. MUST precede the build: a component body may read
        // `platform()` while constructing, and on this path it was
        // never installed at all, so every one of those answered its
        // "no host" default while the same app on web answered
        // properly. Same call `backend-web`'s boot makes, for the same
        // reason.
        //
        // Thread-local, and the sidecar runs one thread per session, so
        // two clients on two platforms stay apart.
        runtime_vocabulary::backend::install_env_services(&backend);
        let mut registry: SceneRegistry = Registry::new();
        runtime_vocabulary::register_builtins(&mut registry);
        register(&mut registry);
        let registry = Rc::new(registry);

        // The client's window size, into the SHARED viewport slot,
        // BEFORE the build.
        //
        // Nothing seeded it on this path, so `viewport_size()` answered
        // `ViewportSize::ZERO` and every breakpoint classified as `Xs`.
        // The app painted its MOBILE layout no matter how wide the
        // browser window was — a one-column CrewForge at 1440px — and
        // `@container` overlays were evaluated against width 0, so they
        // never matched either. It is the single largest visual
        // difference between wire mode and `--local`.
        //
        // Before the build for the same reason `backend-web` does it
        // before its own: the world's `ViewportCtx` seeds from this
        // slot, and a build that reads a breakpoint creates that ctx
        // mid-build.
        if let Some((w, h)) = crate::session_viewport() {
            runtime_shared::set_viewport_size(runtime_shared::ViewportSize::new(w, h));
        }

        let world = World::new();
        let realized = world.enter(|| {
            let element = app();
            let realized = realize(&backend, &registry, element);
            // AFTER the build, never before — an app that installs its
            // own breakpoint table does so inside its root component,
            // and the ctx's bucket memo captures the table at creation.
            // Same ordering `backend-web` documents.
            //
            // Called for its side effect only: it creates this world's
            // `ViewportCtx` if the build did not, and captures it as the
            // one `viewport_ctx()` returns OUTSIDE `World::enter` — which
            // is where the sidecar's `ViewportChanged` handler calls
            // `viewport_ctx().set(size)` on a resize.
            let _ = runtime_vocabulary::viewport::viewport_ctx();
            realized
        });

        // Single-root contract, matching the other scene boots: `finish` marks the mount complete on
        // the wire (`Command::Finish { root }`), which replay clients
        // use to close the initial batch.
        let mut roots = realized.collect_nodes();
        let root = match roots.len() {
            1 => roots.pop().expect("len checked"),
            n => panic!(
                "dev_server::newcore::SceneSession::mount: the app root must contribute \
                 exactly one top-level node (got {n}) — wrap fragment/multi-root trees in \
                 a view"
            ),
        };
        WireRecordingBackend::finish(&mut *backend.borrow_mut(), root);

        // Commit anything staged during mount (write-backs,
        // driver-effect state) — the mount's first flush.
        world.flush();

        Self {
            realized,
            #[cfg(feature = "ui-overlay")]
            backend,
            #[cfg(feature = "ui-overlay")]
            registry,
            world,
        }
    }

    /// The site key of the mounted tree's outermost tagged node.
    ///
    /// A dev server normally gets the key from the patch it was handed;
    /// this is for the case where it needs to ask the tree instead —
    /// tests, and a dev-tools readout of "which sites are on screen".
    #[cfg(feature = "ui-overlay")]
    pub fn overlay_site(&self) -> Option<u64> {
        fn first(live: &runtime_scene::LiveNode<wire::NodeId>) -> Option<u64> {
            match live {
                runtime_scene::LiveNode::Item { origin, children, .. } => origin
                    .as_ref()
                    .map(|o| o.tag.site)
                    .or_else(|| children.iter().find_map(first)),
                runtime_scene::LiveNode::Fragment(children) => children.iter().find_map(first),
                _ => None,
            }
        }
        first(&self.realized.root)
    }

    /// Apply an overlay patch to this mounted scene.
    ///
    /// The dev server APPLIES rather than forwards, and that is the
    /// whole point of doing it here. Every backend call the apply makes
    /// goes through the recorder, which funnels through
    /// `RecorderState::emit` — so the scene mirror updates with it and a
    /// client connecting a second later snapshots the PATCHED tree.
    /// Forwarding `DevToApp::OverlayPatch` to the clients instead would
    /// update the ones already attached and leave the mirror describing
    /// the old text, which is the bug this arrangement exists to avoid.
    ///
    /// Both halves are staged: `stage_key` so every future build of the
    /// site carries the edit (a state-driven rebuild must not revert
    /// it), then `apply_live_to` for the instances already mounted.
    #[cfg(feature = "ui-overlay")]
    pub fn apply_overlay_patch(
        &mut self,
        site: u64,
        edits: &[runtime_template::Edit],
    ) -> runtime_vocabulary::overlay::Outcome {
        runtime_vocabulary::overlay::stage_key(site, edits.to_vec());
        let outcome = self.world.enter(|| {
            runtime_vocabulary::overlay::apply_live_to(
                &self.backend,
                &self.registry,
                site,
                edits,
            )
        });
        self.world.flush();
        outcome
    }

    /// Commit pending reactive work (signal writes from dispatched
    /// events, animation ticks) so the effects they trigger re-fire and
    /// emit their wire deltas into the recorder's log. Call after every
    /// `WireRecordingBackend::dispatch_event` / `dispatch_state` /
    /// `tick_animations`, before draining commands. The dev server has
    /// no ambient flush driver (unlike backend-web's rAF-hooked one) —
    /// the session's message loop IS the driver.
    pub fn flush(&self) {
        self.world.flush();
    }

    /// The session's world — for tests that need `enter` (e.g. to
    /// create signals in the app closure's world context up front).
    pub fn world(&self) -> &World {
        &self.world
    }

    /// Number of realized root nodes (diagnostics).
    pub fn root_count(&self) -> usize {
        self.realized.collect_nodes().len()
    }
}

impl Host for WireRecordingBackend {
    type Node = wire::NodeId;

    fn insert(&mut self, parent: &mut Self::Node, child: Self::Node) {
        WireRecordingBackend::insert(self, parent, child)
    }

    fn insert_many(&mut self, parent: &mut Self::Node, children: Vec<Self::Node>) {
        WireRecordingBackend::insert_many(self, parent, children)
    }

    /// APPEND — the index is deliberately ignored. The wire protocol has no
    /// positional-insert op, and `supports_splice` is hard `false`, so
    /// no driver ever asks for a positional insert on this host: the
    /// only callers are structural paths that already appended. Kept as
    /// an explicit body rather than a trait default so the behavior is
    /// visible next to the `supports_splice` invariant.
    fn insert_at(&mut self, parent: &mut Self::Node, child: Self::Node, _index: usize) {
        WireRecordingBackend::insert(self, parent, child)
    }

    /// NO-OP. Same reason as
    /// [`Self::insert_at`]: the wire protocol has no `RemoveChild`, and
    /// anchored regions detach by `ClearChildren` on their anchor
    /// instead. A silent no-op is correct here and wrong on a splicing
    /// host, which is exactly what `supports_splice() == false` asserts.
    fn remove_child(&mut self, _parent: &Self::Node, _child: &Self::Node) {}

    fn clear_children(&mut self, node: &Self::Node) {
        WireRecordingBackend::clear_children(self, node)
    }

    /// Forwarded as `Command::ReleaseSubtree`: the client's node table
    /// holds a backend handle per node it replayed, so a subtree the
    /// scene discards stays alive on the client (on web, as detached
    /// DOM) until the client is told to forget it and to release it in
    /// its own backend.
    fn release_subtree(&mut self, node: &Self::Node) {
        WireRecordingBackend::release_subtree(self, node)
    }

    fn create_anchor(&mut self) -> Self::Node {
        WireRecordingBackend::create_reactive_anchor(self)
    }

    /// Hard `false`, never delegated: the wire
    /// protocol has no `RemoveChild` / positional-insert ops, so a splice cannot
    /// be expressed to replay clients — anchored regions
    /// (`CreateReactiveAnchor` + `ClearChildren` + re-insert) are the
    /// wire's structural contract (module docs, "the recorder is
    /// ANCHORED"). Regression-pinned by `newcore_recorder_is_anchored`.
    fn supports_splice(&self) -> bool {
        false
    }
}

// ===========================================================================
// App environment + lifecycle
// ===========================================================================

impl caps::AppEnvOps for WireRecordingBackend {
    /// Replayed on the dev client, which mounts the real native views.
    const OUTPUT: caps::HostOutput = caps::HostOutput::Recorded;

    fn color_scheme(&self) -> ColorScheme {
        WireRecordingBackend::color_scheme(self)
    }

    /// The CLIENT's platform, not the sidecar's.
    ///
    /// The app runs natively here but is painting a browser (or a
    /// phone shell). Left at the trait default — `Custom("")` — every
    /// `is_apple()` / `is_mobile()` / `is_tv()` predicate answers
    /// `false`, so an author's platform branch silently takes the
    /// wrong arm; and `StackRetention::PlatformDefault` resolves to
    /// `Retain` instead of the `Rebuild` the same app gets on web,
    /// which changes what a back navigation does.
    ///
    /// The value is per session thread, from the client's `Hello`.
    fn platform(&self) -> runtime_shared::host::Platform {
        crate::session_platform()
    }




    fn set_page_metadata(&mut self, meta: &PageMetadata) {
        WireRecordingBackend::set_page_metadata(self, meta)
    }

    fn set_app_background(&mut self, color: &Tokenized<Color>) {
        WireRecordingBackend::set_app_background(self, color)
    }

    fn set_scrollbar_theme(&mut self, thumb: &Tokenized<Color>, track: &Tokenized<Color>) {
        WireRecordingBackend::set_scrollbar_theme(self, thumb, track)
    }

}

impl caps::LifecycleOps for WireRecordingBackend {
    fn finish(&mut self, root: Self::Node) {
        WireRecordingBackend::finish(self, root)
    }

    /// The client lays out, so the work waits for its report
    /// (`Command::ReportLayout` → `AppToDev::LaidOut`).
    fn after_next_layout_pass(f: Box<dyn FnOnce()>) {
        WireRecordingBackend::after_next_layout_pass(f)
    }




}

// ===========================================================================
// View + input + pressable
// ===========================================================================

impl caps::ViewOps for WireRecordingBackend {
    fn create_view(&mut self, a11y: &AccessibilityProps) -> Self::Node {
        WireRecordingBackend::create_view(self, a11y)
    }

    fn make_view_handle(&self, node: &Self::Node) -> runtime_shared::ViewHandle {
        WireRecordingBackend::make_view_handle(self, node)
    }

    fn set_anchor(&mut self, node: &Self::Node, name: &str) {
        WireRecordingBackend::set_anchor(self, node, name)
    }

    fn set_scroll_margin_top(&mut self, node: &Self::Node, px: f32) {
        WireRecordingBackend::set_scroll_margin_top(self, node, px)
    }
}

impl caps::InputOps for WireRecordingBackend {
    fn mark_keeps_keyboard(&mut self, node: &Self::Node) {
        WireRecordingBackend::mark_keeps_keyboard(self, node)
    }

    fn set_preserves_focus(&mut self, node: &Self::Node, preserve: bool) {
        WireRecordingBackend::set_preserves_focus(self, node, preserve)
    }

    fn set_focusable(&mut self, node: &Self::Node, focusable: bool) {
        WireRecordingBackend::set_focusable(self, node, focusable)
    }

    fn install_key_handlers(
        &mut self,
        node: &Self::Node,
        down: Option<primitives::key::KeyDownHandler>,
        up: Option<runtime_shared::KeyUpHandler>,
    ) {
        WireRecordingBackend::install_key_handlers(self, node, down, up)
    }

    fn install_text_handler(&mut self, node: &Self::Node, handler: runtime_shared::TextHandler) {
        WireRecordingBackend::install_text_handler(self, node, handler)
    }

    fn install_own_focus_handler(&mut self, node: &Self::Node, handler: runtime_shared::FocusWithinHandler) {
        WireRecordingBackend::install_own_focus_handler(self, node, handler)
    }
}

impl caps::PressableOps for WireRecordingBackend {
    /// The client already holds the press (`CreatePressable`).
    fn set_pressable_activation(
        &mut self,
        node: &Self::Node,
        _on_press: Rc<dyn Fn()>,
        activation: runtime_shared::PressActivation,
    ) {
        WireRecordingBackend::set_pressable_activation(self, node, activation)
    }

    fn create_pressable(&mut self, on_click: Rc<dyn Fn()>, a11y: &AccessibilityProps) -> Self::Node {
        WireRecordingBackend::create_pressable(self, on_click, a11y)
    }

    fn create_pressable_on_down(&mut self, on_press: Rc<dyn Fn()>, a11y: &AccessibilityProps) -> Self::Node {
        WireRecordingBackend::create_pressable_on_down(self, on_press, a11y)
    }

}

// ===========================================================================
// Text + button
// ===========================================================================

impl caps::TextOps for WireRecordingBackend {
    fn set_text_selectable(&mut self, node: &Self::Node, selectable: bool) {
        WireRecordingBackend::set_text_selectable(self, node, selectable)
    }

    /// Asked of the client over the wire; `None` until it answers (see
    /// [`WireRecordingBackend::font_metrics`]).
    fn font_metrics(&self, spec: &runtime_shared::FontSpec) -> Option<runtime_shared::FontMetrics> {
        WireRecordingBackend::font_metrics(self, spec)
    }

    fn create_text(&mut self, content: &str, a11y: &AccessibilityProps) -> Self::Node {
        WireRecordingBackend::create_text(self, content, a11y)
    }

    fn create_selectable_text(&mut self, content: &str, a11y: &AccessibilityProps) -> Self::Node {
        WireRecordingBackend::create_selectable_text(self, content, a11y)
    }



    fn update_text(&mut self, node: &Self::Node, content: &str) {
        WireRecordingBackend::update_text(self, node, content)
    }







    fn make_text_handle(&self, node: &Self::Node) -> runtime_shared::TextHandle {
        WireRecordingBackend::make_text_handle(self, node)
    }
}

impl caps::ButtonOps for WireRecordingBackend {
    fn update_button_icons(&mut self, node: &Self::Node, leading_icon: Option<&primitives::icon::IconData>, trailing_icon: Option<&primitives::icon::IconData>) {
        WireRecordingBackend::update_button_icons(self, node, leading_icon, trailing_icon)
    }

    fn create_button(
        &mut self,
        label: &str,
        on_click: &Action,
        leading_icon: Option<&primitives::icon::IconData>,
        trailing_icon: Option<&primitives::icon::IconData>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WireRecordingBackend::create_button(self, label, on_click, leading_icon, trailing_icon, a11y)
    }

    fn update_button_label(&mut self, node: &Self::Node, label: &str) {
        WireRecordingBackend::update_button_label(self, node, label)
    }

}

// ===========================================================================
// Image + icon + link
// ===========================================================================

impl caps::ImageOps for WireRecordingBackend {
    fn create_image(&mut self, src: &str, alt: Option<&str>, a11y: &AccessibilityProps) -> Self::Node {
        WireRecordingBackend::create_image(self, src, alt, a11y)
    }

    fn update_image_src(&mut self, node: &Self::Node, src: &str) {
        WireRecordingBackend::update_image_src(self, node, src)
    }

    fn update_image_alt(&mut self, node: &Self::Node, alt: Option<&str>) {
        WireRecordingBackend::update_image_alt(self, node, alt)
    }

    fn create_image_hinted(
        &mut self,
        src: &str,
        alt: Option<&str>,
        a11y: &AccessibilityProps,
        hints: &runtime_shared::ImageHints,
    ) -> Self::Node {
        WireRecordingBackend::create_image_hinted(self, src, alt, a11y, hints)
    }

    fn update_image_hints(&mut self, node: &Self::Node, hints: &runtime_shared::ImageHints) {
        WireRecordingBackend::update_image_hints(self, node, hints)
    }

    /// The client's answer, as the client's backend gives it under
    /// `--local`. A browser is the one client that picks `srcset`
    /// candidates itself, and the browser is the client that reports
    /// `native_style_states` (the same split as
    /// [`Self::handles_states_natively`]). For a native client the session
    /// picks by the viewport and display scale the client reports.
    fn picks_image_candidates(&self) -> bool {
        crate::session_native_style_states()
    }



}

impl caps::IconOps for WireRecordingBackend {
    fn create_icon(
        &mut self,
        data: &primitives::icon::IconData,
        color: Option<&Color>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WireRecordingBackend::create_icon(self, data, color, a11y)
    }

    fn update_icon_color(&mut self, node: &Self::Node, color: &Color) {
        WireRecordingBackend::update_icon_color(self, node, color)
    }

    fn update_icon_data(&mut self, node: &Self::Node, data: &primitives::icon::IconData) {
        WireRecordingBackend::update_icon_data(self, node, data)
    }

    fn update_icon_stroke(&mut self, node: &Self::Node, progress: f32) {
        WireRecordingBackend::update_icon_stroke(self, node, progress)
    }

    fn animate_icon_stroke(
        &mut self,
        node: &Self::Node,
        from: f32,
        to: f32,
        duration_ms: u32,
        easing: Easing,
        infinite: bool,
        autoreverses: bool,
    ) {
        WireRecordingBackend::animate_icon_stroke(self, node, from, to, duration_ms, easing, infinite, autoreverses)
    }

}

impl caps::LinkOps for WireRecordingBackend {
    fn update_link_new_tab(&mut self, node: &Self::Node, new_tab: bool) {
        WireRecordingBackend::update_link_new_tab(self, node, new_tab)
    }

    fn create_link(
        &mut self,
        config: primitives::link::LinkConfig,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WireRecordingBackend::create_link(self, config, a11y)
    }

    fn update_link_url(&mut self, node: &Self::Node, url: &str) {
        WireRecordingBackend::update_link_url(self, node, url)
    }

}

// ===========================================================================
// Form widgets
// ===========================================================================

impl caps::TextInputOps for WireRecordingBackend {
    fn update_text_area_placeholder(&mut self, node: &Self::Node, placeholder: Option<&str>) {
        WireRecordingBackend::update_text_area_placeholder(self, node, placeholder)
    }

    fn update_text_area_layout(&mut self, node: &Self::Node, wrap: bool, min_rows: Option<u32>, max_rows: Option<u32>) {
        WireRecordingBackend::update_text_area_layout(self, node, wrap, min_rows, max_rows)
    }

    fn create_text_input(
        &mut self,
        initial_value: &str,
        placeholder: Option<&str>,
        on_change: Rc<dyn Fn(String)>,
        on_key_down: Option<primitives::key::KeyDownHandler>,
        on_blur: Option<primitives::text_input::BlurHandler>,
        secure: bool,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WireRecordingBackend::create_text_input(
            self,
            initial_value,
            placeholder,
            on_change,
            on_key_down,
            on_blur,
            secure,
            a11y,
        )
    }

    fn update_text_input_value(&mut self, node: &Self::Node, value: &str) {
        WireRecordingBackend::update_text_input_value(self, node, value)
    }

    fn update_text_input_secure(&mut self, node: &Self::Node, secure: bool) {
        WireRecordingBackend::update_text_input_secure(self, node, secure)
    }

    fn update_text_input_keyboard(
        &mut self,
        node: &Self::Node,
        keyboard: primitives::text_input::KeyboardKind,
    ) {
        WireRecordingBackend::update_text_input_keyboard(self, node, keyboard)
    }

    fn update_text_input_content_sensitivity(
        &mut self,
        node: &Self::Node,
        sensitivity: primitives::text_input::ContentSensitivity,
    ) {
        WireRecordingBackend::update_text_input_content_sensitivity(self, node, sensitivity)
    }

    fn update_text_input_return_key(&mut self, node: &Self::Node, key: primitives::text_input::ReturnKey) {
        WireRecordingBackend::update_text_input_return_key(self, node, key)
    }

    fn update_text_input_placeholder(&mut self, node: &Self::Node, placeholder: Option<&str>) {
        WireRecordingBackend::update_text_input_placeholder(self, node, placeholder)
    }

    fn update_text_input_placeholder_color(&mut self, node: &Self::Node, color: Option<&runtime_shared::Color>) {
        WireRecordingBackend::update_text_input_placeholder_color(self, node, color)
    }

    fn update_text_area_placeholder_color(&mut self, node: &Self::Node, color: Option<&runtime_shared::Color>) {
        WireRecordingBackend::update_text_area_placeholder_color(self, node, color)
    }

    fn create_text_area(
        &mut self,
        initial_value: &str,
        placeholder: Option<&str>,
        wrap: bool,
        min_rows: Option<u32>,
        max_rows: Option<u32>,
        on_change: Rc<dyn Fn(String)>,
        on_key_down: Option<primitives::key::KeyDownHandler>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WireRecordingBackend::create_text_area(
            self,
            initial_value,
            placeholder,
            wrap,
            min_rows,
            max_rows,
            on_change,
            on_key_down,
            a11y,
        )
    }

    fn update_text_area_value(&mut self, node: &Self::Node, value: &str) {
        WireRecordingBackend::update_text_area_value(self, node, value)
    }


}

impl caps::ToggleOps for WireRecordingBackend {
    fn create_toggle(
        &mut self,
        initial_value: bool,
        on_change: Rc<dyn Fn(bool)>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WireRecordingBackend::create_toggle(self, initial_value, on_change, a11y)
    }

    fn update_toggle_value(&mut self, node: &Self::Node, value: bool) {
        WireRecordingBackend::update_toggle_value(self, node, value)
    }

}

impl caps::SliderOps for WireRecordingBackend {
    fn update_slider_range(&mut self, node: &Self::Node, min: f32, max: f32, step: Option<f32>) {
        WireRecordingBackend::update_slider_range(self, node, min, max, step)
    }

    fn create_slider(
        &mut self,
        initial_value: f32,
        min: f32,
        max: f32,
        step: Option<f32>,
        on_change: Rc<dyn Fn(f32)>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WireRecordingBackend::create_slider(self, initial_value, min, max, step, on_change, a11y)
    }

    fn update_slider_value(&mut self, node: &Self::Node, value: f32) {
        WireRecordingBackend::update_slider_value(self, node, value)
    }

}

impl caps::ActivityIndicatorOps for WireRecordingBackend {
    fn update_activity_indicator_color(&mut self, node: &Self::Node, color: Option<&runtime_shared::Color>) {
        WireRecordingBackend::update_activity_indicator_color(self, node, color)
    }

    fn create_activity_indicator(
        &mut self,
        size: primitives::activity_indicator::ActivityIndicatorSize,
        color: Option<&Color>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WireRecordingBackend::create_activity_indicator(self, size, color, a11y)
    }

    fn update_activity_indicator_size(
        &mut self,
        node: &Self::Node,
        size: primitives::activity_indicator::ActivityIndicatorSize,
    ) {
        WireRecordingBackend::update_activity_indicator_size(self, node, size)
    }

}

// ===========================================================================
// Scroll + safe area + virtualizer
// ===========================================================================

impl caps::ScrollOps for WireRecordingBackend {
    fn observe_scroll_end(&mut self, node: &Self::Node, horizontal: bool, threshold: f32, on_end: Rc<dyn Fn()>) {
        WireRecordingBackend::observe_scroll_end(self, node, horizontal, threshold, on_end)
    }

    fn update_scroll_end_threshold(&mut self, node: &Self::Node, px: f32) {
        WireRecordingBackend::update_scroll_end_threshold(self, node, px)
    }

    fn create_scroll_view(
        &mut self,
        axis: runtime_shared::ScrollAxis,
        on_scroll: Option<Rc<dyn Fn(f32, f32)>>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WireRecordingBackend::create_scroll_view(self, axis, on_scroll, a11y)
    }

    fn set_scroll_padding_top(&mut self, node: &Self::Node, px: f32) {
        WireRecordingBackend::set_scroll_padding_top(self, node, px)
    }

    fn node_scroll(&self, node: &Self::Node) -> (f32, f32) {
        WireRecordingBackend::node_scroll(self, node)
    }

    fn set_node_scroll(&mut self, node: &Self::Node, x: f32, y: f32) {
        WireRecordingBackend::set_node_scroll(self, node, x, y)
    }

    fn make_scroll_view_handle(&self, node: &Self::Node) -> primitives::scroll_view::ScrollViewHandle {
        WireRecordingBackend::make_scroll_view_handle(self, node)
    }
}

impl caps::SafeAreaOps for WireRecordingBackend {
    fn update_keyboard_avoiding(&mut self, node: &Self::Node, avoid: runtime_shared::KeyboardAvoid) {
        WireRecordingBackend::update_keyboard_avoiding(self, node, avoid)
    }

    fn apply_safe_area_padding(&mut self, node: &Self::Node, sides: SafeAreaSides) {
        WireRecordingBackend::apply_safe_area_padding(self, node, sides)
    }

    fn apply_scroll_view_safe_area_inset(&mut self, node: &Self::Node, sides: SafeAreaSides) {
        WireRecordingBackend::apply_scroll_view_safe_area_inset(self, node, sides)
    }

    fn mark_keyboard_avoiding(&mut self, node: &Self::Node, avoid: runtime_shared::KeyboardAvoid) {
        WireRecordingBackend::mark_keyboard_avoiding(self, node, avoid)
    }
}

// No two-axis grid engine on this backend yet; every `GridOps`
// method defaults, so `virtual_grid` reports itself as an
// unsupported primitive instead of silently rendering nothing.
impl caps::GridOps for WireRecordingBackend {}

impl caps::VirtualizerOps for WireRecordingBackend {
    fn update_virtualizer_layout(&mut self, node: &Self::Node, overscan: f32, layout: primitives::virtualizer::VirtualLayout) {
        WireRecordingBackend::update_virtualizer_layout(self, node, overscan, layout)
    }

    fn update_virtualizer_start_threshold(&mut self, node: &Self::Node, px: f32) {
        WireRecordingBackend::update_virtualizer_start_threshold(self, node, px)
    }

    fn create_virtualizer(
        &mut self,
        callbacks: VirtualizerCallbacks<Self::Node>,
        overscan: f32,
        layout: primitives::virtualizer::VirtualLayout,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WireRecordingBackend::create_virtualizer(self, callbacks, overscan, layout, a11y)
    }

    fn virtualizer_data_changed(&mut self, node: &Self::Node) {
        WireRecordingBackend::virtualizer_data_changed(self, node)
    }

    fn release_virtualizer(&mut self, node: &Self::Node) {
        WireRecordingBackend::release_virtualizer(self, node)
    }

    fn configure_virtualizer_anchor(
        &mut self,
        node: &Self::Node,
        anchor: primitives::virtualizer_anchor::VirtualizerAnchor,
    ) {
        WireRecordingBackend::configure_virtualizer_anchor(self, node, anchor)
    }

    fn set_virtualizer_content_inset(&mut self, node: &Self::Node, inset: primitives::virtualizer::ContentInset) {
        WireRecordingBackend::set_virtualizer_content_inset(self, node, inset)
    }

    fn make_virtualizer_handle(&self, node: &Self::Node) -> primitives::virtualizer::VirtualizerHandle {
        WireRecordingBackend::make_virtualizer_handle(self, node)
    }
}

// ===========================================================================
// Graphics + portal + presence + navigator
// ===========================================================================

impl caps::GraphicsOps for WireRecordingBackend {
    fn create_graphics(
        &mut self,
        on_ready: primitives::graphics::OnReady,
        on_resize: primitives::graphics::OnResize,
        on_lost: primitives::graphics::OnLost,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WireRecordingBackend::create_graphics(self, on_ready, on_resize, on_lost, a11y)
    }

    fn release_graphics(&mut self, node: &Self::Node) {
        WireRecordingBackend::release_graphics(self, node)
    }

}

impl caps::PortalOps for WireRecordingBackend {
    fn update_portal_target(&mut self, node: &Self::Node, target: primitives::portal::PortalTarget) {
        WireRecordingBackend::update_portal_target(self, node, target)
    }

    fn update_portal_trap_focus(&mut self, node: &Self::Node, trap_focus: bool) {
        WireRecordingBackend::update_portal_trap_focus(self, node, trap_focus)
    }

    fn create_portal(
        &mut self,
        target: primitives::portal::PortalTarget,
        on_dismiss: Option<Rc<dyn Fn()>>,
        trap_focus: bool,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WireRecordingBackend::create_portal(self, target, on_dismiss, trap_focus, a11y)
    }

    fn release_portal(&mut self, node: &Self::Node) {
        WireRecordingBackend::release_portal(self, node)
    }

    fn set_portal_hidden(&mut self, node: &Self::Node, hidden: bool) {
        WireRecordingBackend::set_portal_hidden(self, node, hidden)
    }

}

impl caps::PresenceOps for WireRecordingBackend {

    fn apply_presence(
        &mut self,
        node: &Self::Node,
        state: primitives::presence::PresenceState,
        transition: Option<(u32, Easing)>,
    ) {
        WireRecordingBackend::apply_presence(self, node, state, transition)
    }

}

impl caps::NavigatorOps for WireRecordingBackend {




}

// ===========================================================================
// External + document
// ===========================================================================

impl caps::ExternalOps for WireRecordingBackend {
    fn create_external(
        &mut self,
        type_id: TypeId,
        type_name: &'static str,
        payload: &Rc<dyn Any>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WireRecordingBackend::create_external(self, type_id, type_name, payload, a11y)
    }

    fn release_external(&mut self, node: &Self::Node) {
        WireRecordingBackend::release_external(self, node)
    }

}

impl caps::DocumentOps for WireRecordingBackend {




    fn register_raw_css(&mut self, css: &str) {
        WireRecordingBackend::register_raw_css(self, css)
    }
}

// ===========================================================================
// Style + assets
// ===========================================================================

impl caps::StyleOps for WireRecordingBackend {
    /// The theme's document-root font, to the browser.
    ///
    /// Without this override the cap took its trait no-op: the theme
    /// published its family inside the sidecar and nothing carried it
    /// across. Statically-sheeted text still looked right (the font
    /// folds into `StyleRules.font_family` on that path) while every
    /// reactively-styled node fell back to the browser default — so a
    /// wire-mode page rendered in two fonts at once.
    fn apply_default_text_font(&mut self, font: Option<&runtime_shared::FontFamily>) {
        WireRecordingBackend::apply_default_text_font(self, font)
    }

    fn apply_style(&mut self, node: &Self::Node, style: &Rc<StyleRules>) {
        WireRecordingBackend::apply_style(self, node, style)
    }



    fn apply_styled_states(
        &mut self,
        node: &Self::Node,
        base: &Rc<StyleRules>,
        overlays: &[(StateBits, Rc<StyleRules>)],
    ) {
        WireRecordingBackend::apply_styled_states(self, node, base, overlays)
    }

    /// The CLIENT's answer, not the recorder's. A browser client's CSS
    /// switches `:hover` / `:active` / `:focus-visible`, `@media` and
    /// `@container` itself and its `attach_states` is a deliberate no-op,
    /// so answering `false` for it took the event-driven path with
    /// nothing ever reporting a state: no hover, press or focus styling
    /// in wire mode, and container overlays frozen at width 0. Answering
    /// `true` hands the recorder every overlay
    /// ([`Self::apply_styled_variants`]) for the client to switch, as
    /// that backend does under `--local`. A native client answers
    /// `false` and keeps the `AttachStates` / `StateChanged` loop.
    fn handles_states_natively(&self) -> bool {
        crate::session_native_style_states()
    }

    /// The same split as [`Self::handles_states_natively`]: a CSS client
    /// keeps viewport units and lowers them itself; for a native client
    /// the server resolves them against the session's viewport, which the
    /// client reports on resize, as the native backends do locally.
    fn resolves_viewport_units_itself(&self) -> bool {
        crate::session_native_style_states()
    }

    /// The CLIENT's answer, as above: a browser client's text inherits its
    /// colour and font through CSS, so nothing is sent for a style-less one.
    fn keeps_own_text_defaults(&self) -> bool {
        crate::session_native_style_states()
    }

    fn apply_styled_variants(
        &mut self,
        node: &Self::Node,
        base: &Rc<StyleRules>,
        state_overlays: &[(StateBits, Rc<StyleRules>)],
        breakpoint_overlays: &[(runtime_shared::Breakpoint, Rc<StyleRules>)],
        container_overlays: &[(f32, Rc<StyleRules>)],
    ) {
        WireRecordingBackend::apply_styled_variants(
            self,
            node,
            base,
            state_overlays,
            breakpoint_overlays,
            container_overlays,
        )
    }

    fn mark_container(&mut self, node: &Self::Node) {
        WireRecordingBackend::mark_container(self, node)
    }





    fn register_stylesheet(&mut self, rules: &[Rc<StyleRules>]) {
        WireRecordingBackend::register_stylesheet(self, rules)
    }

    fn unregister_stylesheet(&mut self, rules: &[Rc<StyleRules>]) {
        WireRecordingBackend::unregister_stylesheet(self, rules)
    }

    fn install_tokens(&mut self, tokens: &[TokenEntry]) {
        WireRecordingBackend::install_tokens(self, tokens)
    }

    fn update_tokens(&mut self, tokens: &[TokenEntry]) {
        WireRecordingBackend::update_tokens(self, tokens)
    }

    fn on_node_unstyled(&mut self, node: &Self::Node) {
        WireRecordingBackend::on_node_unstyled(self, node)
    }

    fn attach_states(&mut self, node: &Self::Node, setter: Rc<dyn Fn(StateBits, bool)>) {
        WireRecordingBackend::attach_states(self, node, setter)
    }

    fn set_disabled(&mut self, node: &Self::Node, disabled: bool) {
        WireRecordingBackend::set_disabled(self, node, disabled)
    }





}

impl caps::AssetOps for WireRecordingBackend {
    fn register_asset(&mut self, id: AssetId, kind: AssetTag, source: &AssetSource) {
        WireRecordingBackend::register_asset(self, id, kind, source)
    }

    fn unregister_asset(&mut self, id: AssetId, kind: AssetTag) {
        WireRecordingBackend::unregister_asset(self, id, kind)
    }

    fn register_typeface(
        &mut self,
        id: TypefaceId,
        family_name: &str,
        faces: &[TypefaceFace],
        fallback: SystemFallback,
    ) {
        WireRecordingBackend::register_typeface(self, id, family_name, faces, fallback)
    }

    fn unregister_typeface(&mut self, id: TypefaceId) {
        WireRecordingBackend::unregister_typeface(self, id)
    }
}

// ===========================================================================
// A11y + animation + introspection
// ===========================================================================

impl caps::A11yOps for WireRecordingBackend {
    fn update_accessibility(
        &mut self,
        node: &Self::Node,
        a11y: &AccessibilityProps,
        inferred_role: Option<Role>,
    ) {
        WireRecordingBackend::update_accessibility(self, node, a11y, inferred_role)
    }

    fn announce_for_accessibility(&mut self, msg: &str, priority: LiveRegionPriority) {
        WireRecordingBackend::announce_for_accessibility(self, msg, priority)
    }

}

impl caps::AnimationOps for WireRecordingBackend {

}

impl caps::IntrospectionOps for WireRecordingBackend {
    /// The client's last reported frame (anchors and scroll views).
    fn absolute_frame(&self, node: &Self::Node) -> Option<ViewportRect> {
        WireRecordingBackend::absolute_frame(self, node)
    }

    fn device_frame(&self, node: &Self::Node) -> Option<ViewportRect> {
        WireRecordingBackend::device_frame(self, node)
    }





}

// ===========================================================================
// Batch + wire bindings
// ===========================================================================

impl caps::BatchOps for WireRecordingBackend {


}

impl caps::WireBindingOps for WireRecordingBackend {








}

// ---------------------------------------------------------------------------
// Robot env for a scene session
// ---------------------------------------------------------------------------

/// Install the vocabulary Robot driver env + the shared bridge's verb
/// router for a mounted [`SceneSession`]. One function used by BOTH the
/// sidecar session thread (`sidecar::run_session_thread_newcore`) and
/// the integration tests, so the tested wiring IS the shipped wiring.
///
/// - **Driver env**: queries run with the session's world entered
///   (label closures read world signals), actions settle through
///   `SceneSession::flush` so a verb's staged writes commit before its
///   reply — the same contract `backend_web::robot_transport` installs
///   for web boots.
/// - **Verb router**: the shared TCP bridge's built-in element verbs
///   read `runtime_shared::robot`'s own registry, which a scene session
///   never fills (`find_element` would answer `null`, silently blinding
///   drivers). The router forwards verbs the vocabulary bridge owns to
///   `runtime_vocabulary::robot::bridge::invoke_command`
///   (wire-identical responses) and falls back — keyed on the exact
///   `unknown command:` marker so real verb errors are never masked —
///   for the registry-independent verbs the shared bridge serves:
///   `get_catalog` (the MCP catalog), `get_logs`, and custom commands
///   (the sidecar's `screenshot`).
/// - **Async verb router**: the actions that wait until the app has
///   settled (`route_settling`) answer later, through the bridge's
///   held-open reply.
///
/// The holder is `Rc<RefCell<Option<SceneSession>>>` so the closures
/// track the CURRENT session across Rerender remounts; a `None` window
/// (mid-remount) degrades to plain (un-entered) query execution.
pub fn install_robot_env(session: &Rc<RefCell<Option<SceneSession>>>) {
    let env_session = session.clone();
    let settle_session = session.clone();
    runtime_vocabulary::robot::install_driver_env(
        move |f| match env_session.borrow().as_ref() {
            Some(s) => {
                s.world.enter(|| f());
            }
            None => f(),
        },
        move || {
            if let Some(s) = settle_session.borrow().as_ref() {
                s.flush();
            }
        },
    );
    runtime_shared::robot::bridge::install_verb_router(|cmd, args| {
        match runtime_vocabulary::robot::bridge::invoke_command(cmd, args) {
            Err(e) if e.starts_with("unknown command:") => None,
            other => Some(other),
        }
    });
    // The actions that wait until the app has settled answer later.
    runtime_shared::robot::bridge::install_async_verb_router(|cmd, args, reply| {
        runtime_vocabulary::robot::bridge::route_settling(
            cmd,
            args,
            reply,
            runtime_shared::robot::bridge::CommandReply::send,
        )
    });
}

/// Tear down what [`install_robot_env`] installed (session shutdown /
/// tests that boot repeatedly on one thread).
pub fn clear_robot_env() {
    runtime_shared::robot::bridge::clear_verb_router();
    runtime_shared::robot::bridge::clear_async_verb_router();
    runtime_vocabulary::robot::clear_driver_env();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The generated sidecar hands `run_newcore` the app's ONE hook,
    /// `register_scene_extensions<H: AllCaps>`; that only compiles if the
    /// generic hook coerces to the recorder's `fn(&mut SceneRegistry)`.
    /// The recorder also reports `HostOutput::Recorded`, which is what an
    /// SDK reads to know the device mounts the real view.
    #[test]
    fn the_one_hook_coerces_to_the_recorder_seam() {
        fn register_scene_extensions<H: runtime_vocabulary::AllCaps + 'static>(_r: &mut Registry<H>) {}
        let seam: fn(&mut SceneRegistry) = register_scene_extensions;
        let mut registry = SceneRegistry::new();
        seam(&mut registry);
        assert_eq!(
            <WireRecordingBackend as caps::AppEnvOps>::OUTPUT,
            caps::HostOutput::Recorded
        );
    }

    /// REGRESSION: the recorder's `Host::supports_splice` must be
    /// `false` — the wire protocol has no `RemoveChild` / positional-insert ops,
    /// so a splice can't be expressed to replay clients (module docs,
    /// "the recorder is ANCHORED"). The assertion is a literal, not a
    /// delegation: nothing upstream can flip it by accident.
    #[test]
    fn newcore_recorder_is_anchored() {
        let b = WireRecordingBackend::new();
        assert!(
            !Host::supports_splice(&b),
            "the wire recorder must stay anchored: the protocol cannot express splices"
        );
    }

    /// REGRESSION: `Host::insert_at` APPENDS (index ignored) and
    /// `Host::remove_child` is a no-op — pins that these explicit bodies
    /// behave the way the wire protocol requires (no positional-insert
    /// op, no remove-child op) rather than silently acquiring some other
    /// default.
    #[test]
    fn newcore_recorder_insert_at_appends_and_remove_child_is_inert() {
        let mut b = WireRecordingBackend::new();
        let mut parent = WireRecordingBackend::create_view(&mut b, &AccessibilityProps::default());
        let a = WireRecordingBackend::create_text(&mut b, "a", &AccessibilityProps::default());
        let c = WireRecordingBackend::create_text(&mut b, "b", &AccessibilityProps::default());
        b.drain_commands();

        Host::insert_at(&mut b, &mut parent, a, 0);
        Host::insert_at(&mut b, &mut parent, c, 0);
        Host::remove_child(&mut b, &parent, &a);

        let cmds = b.drain_commands();
        let inserts: Vec<_> = cmds
            .iter()
            .filter_map(|c| match c {
                wire::Command::Insert { parent, child } => Some((*parent, *child)),
                _ => None,
            })
            .collect();
        assert_eq!(
            inserts,
            vec![(parent, a), (parent, c)],
            "insert_at must append in call order, ignoring the index"
        );
        assert!(
            !cmds.iter().any(|c| !matches!(c, wire::Command::Insert { .. })),
            "remove_child must emit nothing: the wire protocol has no RemoveChild op \
             (got {cmds:?})"
        );
    }
}

#[cfg(test)]
mod env_parity_tests {
    use super::*;

    /// The sidecar runs the app headlessly, so nothing had ever seeded
    /// the shared viewport slot: `viewport_size()` answered
    /// `ViewportSize::ZERO` and every breakpoint classified as `Xs`.
    /// The app painted its MOBILE layout at every browser width — a
    /// one-column CrewForge in a 1440px window — and `@container`
    /// overlays evaluated against width 0 never matched.
    ///
    /// It is the largest single visual difference between wire mode and
    /// `--local`, and it is invisible in a log: the tree is correct, it
    /// is just the wrong tree.
    #[test]
    fn regression_a_sessions_viewport_reaches_the_shared_slot() {
        // A fresh thread, because the slot and the session viewport are
        // both thread-locals and other tests in this binary set them.
        std::thread::spawn(|| {
            let read = || runtime_shared::viewport_size().get();
            assert_eq!(read(), runtime_shared::ViewportSize::ZERO,
                "a session thread starts with no viewport");
            crate::set_session_viewport(1440.0, 900.0);
            let (w, h) = crate::session_viewport().expect("the session reported one");
            runtime_shared::set_viewport_size(runtime_shared::ViewportSize::new(w, h));

            let size = read();
            assert_eq!((size.width, size.height), (1440.0, 900.0));
            assert_ne!(
                size,
                runtime_shared::ViewportSize::ZERO,
                "a zero viewport classifies every breakpoint as Xs"
            );
        })
        .join()
        .unwrap();
    }

    /// Two sessions on one sidecar must not see each other's window
    /// size — the slot is per thread, and the sidecar runs one thread
    /// per session.
    #[test]
    fn two_sessions_do_not_share_a_viewport() {
        let a = std::thread::spawn(|| {
            crate::set_session_viewport(400.0, 800.0);
            crate::session_viewport()
        });
        let b = std::thread::spawn(|| {
            crate::set_session_viewport(1920.0, 1080.0);
            crate::session_viewport()
        });
        assert_eq!(a.join().unwrap(), Some((400.0, 800.0)));
        assert_eq!(b.join().unwrap(), Some((1920.0, 1080.0)));
    }

    /// The recorder answers for the CLIENT. Left at the trait default
    /// `Custom("")`, every `is_apple()` / `is_mobile()` / `is_tv()`
    /// predicate answers `false` and an author's platform branch takes
    /// the wrong arm silently.
    #[test]
    fn regression_the_recorder_reports_the_clients_platform() {
        std::thread::spawn(|| {
            crate::set_session_platform(runtime_shared::host::Platform::Web);
            let b = WireRecordingBackend::new();
            assert_eq!(caps::AppEnvOps::platform(&b), runtime_shared::host::Platform::Web);
            assert_ne!(
                caps::AppEnvOps::platform(&b),
                runtime_shared::host::Platform::Custom(""),
                "the default is the value whose predicates all answer false"
            );
        })
        .join()
        .unwrap();
    }
}
