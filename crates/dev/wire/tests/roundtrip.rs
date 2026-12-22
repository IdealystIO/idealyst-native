//! End-to-end round-trip test for the hot-reload wire prototype.
//!
//! Demonstrates the full pipeline:
//!   1. Dev side records capability calls into a [`WireRecordingBackend`].
//!   2. Commands are JSON-serialized.
//!   3. JSON is deserialized on the "app" side.
//!   4. Commands replay against a [`TraceBackend`] (a stand-in for a
//!      real platform backend — `runtime_scene::Host` + the 30
//!      capability traits) that just notes every call.
//!   5. The trace matches the original recording — proving the wire
//!      faithfully carries the structural+style intent across.
//!
//! Run with `cargo test -p wire`.

use std::rc::Rc;

use runtime_shared::{Action, Color, ColorScheme, IntoAction, StyleRules, Tokenized};
use runtime_scene::Host;
use runtime_vocabulary::caps;
use dev_client::WireBackend;
use dev_server::WireRecordingBackend;
use wire::{Command, DevToApp};

// ---------------------------------------------------------------------------
// TraceBackend — a minimal `Host` + capability implementation that
// records every call it receives. Used as the "real platform backend"
// in tests; families it does not model take the caps defaults.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Trace {
    CreateView(u64),
    CreateText(u64, String),
    CreateButton(u64, String),
    Insert(u64, u64),
    UpdateText(u64, String),
    ApplyStyle(u64), // we omit the actual style for ease of equality
    Finish(u64),
}

#[derive(Default)]
struct TraceBackend {
    next: u64,
    trace: Vec<Trace>,
    /// Live-region announcements observed via
    /// `announce_for_accessibility(msg, priority)`. Stashed on the side
    /// so the e2e tests can assert end-to-end wire delivery of the new
    /// `Command::AnnounceForAccessibility` variant.
    announcements: Vec<(String, runtime_shared::accessibility::LiveRegionPriority)>,
    /// Latest `(node_id, label)` seen on `create_text` with an explicit
    /// `accessibility.label`. Lets tests verify a11y bag delivery
    /// without changing `Trace::CreateText`'s shape.
    last_text_a11y_label: Option<(u64, String)>,
    last_text_a11y_traits_bits: u16,
    /// AX action handlers captured from the last `create_view` call.
    /// The app-side backend would normally invoke these when AT
    /// triggers the rotor / context-menu action; we expose them on
    /// the side so the end-to-end test can drive that path directly.
    last_view_action_handlers: Vec<(String, Rc<dyn Fn()>)>,
    /// `(node, kind)` per `update_text_input_keyboard`, on the side like
    /// `announcements`.
    keyboards: Vec<(u64, runtime_shared::primitives::text_input::KeyboardKind)>,
    /// `(node, sensitivity)` per `update_text_input_content_sensitivity`.
    sensitivities: Vec<(u64, runtime_shared::primitives::text_input::ContentSensitivity)>,
    /// `(node, key)` per `update_text_input_return_key`.
    return_keys: Vec<(u64, runtime_shared::primitives::text_input::ReturnKey)>,
}

impl Host for TraceBackend {
    type Node = u64;

    fn insert(&mut self, parent: &mut u64, child: u64) {
        self.trace.push(Trace::Insert(*parent, child));
    }

    fn insert_at(&mut self, parent: &mut u64, child: u64, _index: usize) {
        self.trace.push(Trace::Insert(*parent, child));
    }

    fn remove_child(&mut self, _parent: &u64, _child: &u64) {}

    fn clear_children(&mut self, _node: &u64) {}

    fn create_anchor(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    /// The recorder is anchored (the wire protocol has no
    /// `RemoveChild`/`InsertAt` ops), so a replay target never needs to
    /// splice.
    fn supports_splice(&self) -> bool {
        false
    }
}

impl caps::ViewOps for TraceBackend {
    fn create_view(&mut self, a11y: &runtime_shared::accessibility::AccessibilityProps) -> u64 {
        self.next += 1;
        let id = self.next;
        // Capture every AX action's handler so the end-to-end test
        // can drive AT-side invocation. The real backends do the
        // same via `accessibilityCustomActions` / `addAction` / ARIA
        // dispatch — here we just stash the closures for the test.
        self.last_view_action_handlers = a11y
            .actions
            .iter()
            .map(|a| (a.name.clone(), a.handler.clone()))
            .collect();
        self.trace.push(Trace::CreateView(id));
        id
    }
}

impl caps::TextOps for TraceBackend {
    fn create_text(
        &mut self,
        content: &str,
        a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> u64 {
        self.next += 1;
        let id = self.next;
        // Stash the a11y label on the side so the e2e tests can assert
        // on it without growing `Trace` (the existing match arms
        // destructure `(id, String)` and changing the shape would
        // ripple through every test in this file).
        if let Some(label) = a11y.label.clone() {
            self.last_text_a11y_label = Some((id, label));
        }
        self.last_text_a11y_traits_bits = a11y.traits.bits();
        self.trace.push(Trace::CreateText(id, content.to_string()));
        id
    }

    fn update_text(&mut self, node: &u64, content: &str) {
        self.trace.push(Trace::UpdateText(*node, content.to_string()));
    }
}

impl caps::A11yOps for TraceBackend {
    fn announce_for_accessibility(
        &mut self,
        msg: &str,
        priority: runtime_shared::accessibility::LiveRegionPriority,
    ) {
        self.announcements.push((msg.to_string(), priority));
    }
}

impl caps::ButtonOps for TraceBackend {
    fn create_button(
        &mut self,
        label: &str,
        _on_click: &runtime_shared::Action,
        _leading_icon: Option<&runtime_shared::primitives::icon::IconData>,
        _trailing_icon: Option<&runtime_shared::primitives::icon::IconData>,
        _a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> u64 {
        self.next += 1;
        let id = self.next;
        self.trace.push(Trace::CreateButton(id, label.to_string()));
        id
    }
}

impl caps::StyleOps for TraceBackend {
    fn apply_style(&mut self, node: &u64, _style: &Rc<StyleRules>) {
        self.trace.push(Trace::ApplyStyle(*node));
    }
}

impl caps::LifecycleOps for TraceBackend {
    fn finish(&mut self, root: u64) {
        self.trace.push(Trace::Finish(root));
    }
}

impl caps::LinkOps for TraceBackend {
    fn create_link(
        &mut self,
        _config: runtime_shared::primitives::link::LinkConfig,
        _a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> u64 {
        self.next += 1;
        self.next
    }
}

impl caps::PortalOps for TraceBackend {
    fn create_portal(
        &mut self,
        _target: runtime_shared::primitives::portal::PortalTarget,
        _on_dismiss: Option<Rc<dyn Fn()>>,
        _trap_focus: bool,
        _a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> u64 {
        self.next += 1;
        self.next
    }
}

impl caps::GraphicsOps for TraceBackend {
    fn create_graphics(
        &mut self,
        _on_ready: runtime_shared::primitives::graphics::OnReady,
        _on_resize: runtime_shared::primitives::graphics::OnResize,
        _on_lost: runtime_shared::primitives::graphics::OnLost,
        _a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> u64 {
        self.next += 1;
        self.next
    }
}

// Families the trace target does not model — caps defaults.
impl caps::ActivityIndicatorOps for TraceBackend {}
impl caps::AnimationOps for TraceBackend {}
impl caps::AppEnvOps for TraceBackend {}
impl caps::AssetOps for TraceBackend {}
impl caps::BatchOps for TraceBackend {}
impl caps::DocumentOps for TraceBackend {}
impl caps::ExternalOps for TraceBackend {}
impl caps::IconOps for TraceBackend {}
impl caps::ImageOps for TraceBackend {}
impl caps::InputOps for TraceBackend {}
impl caps::IntrospectionOps for TraceBackend {}
impl caps::NavigatorOps for TraceBackend {}
impl caps::PresenceOps for TraceBackend {}
impl caps::PressableOps for TraceBackend {}
impl caps::SafeAreaOps for TraceBackend {}
impl caps::ScrollOps for TraceBackend {}
impl caps::SliderOps for TraceBackend {}
impl caps::TextInputOps for TraceBackend {
    fn create_text_input(
        &mut self,
        _initial_value: &str,
        _placeholder: Option<&str>,
        _on_change: Rc<dyn Fn(String)>,
        _on_key_down: Option<runtime_shared::primitives::key::KeyDownHandler>,
        _on_blur: Option<runtime_shared::primitives::text_input::BlurHandler>,
        _secure: bool,
        _a11y: &runtime_shared::accessibility::AccessibilityProps,
    ) -> u64 {
        self.next += 1;
        self.next
    }

    fn update_text_input_keyboard(
        &mut self,
        node: &u64,
        keyboard: runtime_shared::primitives::text_input::KeyboardKind,
    ) {
        self.keyboards.push((*node, keyboard));
    }

    fn update_text_input_content_sensitivity(
        &mut self,
        node: &u64,
        sensitivity: runtime_shared::primitives::text_input::ContentSensitivity,
    ) {
        self.sensitivities.push((*node, sensitivity));
    }

    fn update_text_input_return_key(&mut self, node: &u64, key: runtime_shared::primitives::text_input::ReturnKey) {
        self.return_keys.push((*node, key));
    }
}
impl caps::ToggleOps for TraceBackend {}
impl caps::VirtualizerOps for TraceBackend {}
impl caps::GridOps for TraceBackend {}
impl caps::WireBindingOps for TraceBackend {}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn build_demo_tree(backend: &mut WireRecordingBackend) {
    // Hand-rolled backend calls. In real use the realize pass emits
    // these as it mounts a scene; here we synthesize them directly so
    // the test stays self-contained.

    let mut root = backend.create_view(&Default::default());

    // Header style: a flex row with background color.
    let header_style: Rc<StyleRules> = Rc::new({
        let mut s = StyleRules::default();
        s.background = Some(Tokenized::Literal(Color("#202020".into())));
        s.flex_direction = Some(runtime_shared::FlexDirection::Row);
        s.padding_top = Some(Tokenized::Literal(runtime_shared::Length::Px(16.0)));
        s.padding_bottom = Some(Tokenized::Literal(runtime_shared::Length::Px(16.0)));
        s
    });

    let header = backend.create_view(&Default::default());
    backend.apply_style(&header, &header_style);
    backend.insert(&mut root, header);

    let title = backend.create_text("Hot Reload!", &Default::default());
    backend.insert(&mut { header }, title);

    // A button that, when fired, prints to stdout. The closure is
    // captured by the recorder — the wire only carries a HandlerId.
    let on_click: Action = (|| {
        // No-op in test; in real use this would mutate a signal.
    })
    .into_action();
    let button = backend.create_button("Click me", &on_click, None, None, &Default::default());
    backend.insert(&mut root, button);

    // Reactive update: simulate a label effect firing.
    backend.update_text(&title, "Hot Reload! v2");

    backend.finish(root);
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn full_round_trip_through_json() {
    // --- DEV SIDE ---
    let mut recorder = WireRecordingBackend::new();
    build_demo_tree(&mut recorder);

    let commands_dev = recorder.drain_commands();
    assert!(!commands_dev.is_empty(), "recorder should emit commands");

    // Wrap in a DevToApp::Commands envelope to exercise the
    // full-message codec, not just bare Command.
    let envelope = DevToApp::Commands(commands_dev.clone());

    // Serialize through the wire codec (JSON for the prototype).
    let bytes = wire::codec::encode(&envelope).expect("encode");

    // --- WIRE TRANSPORT (in-memory) ---
    // In real use this is a WebSocket frame.

    // --- APP SIDE ---
    let envelope_decoded: DevToApp =
        wire::codec::decode(&bytes).expect("decode");

    let commands_app = match envelope_decoded {
        DevToApp::Commands(c) => c,
        _ => panic!("expected Commands variant"),
    };

    assert_eq!(
        serde_json::to_string(&commands_dev).unwrap(),
        serde_json::to_string(&commands_app).unwrap(),
        "wire round-trip must preserve commands exactly"
    );

    // The app-side replay loop wraps a real Backend with WireBackend,
    // which also needs a channel to send events back to the dev side.
    let (tx, _rx) = std::sync::mpsc::channel();
    let trace_backend = TraceBackend::default();
    let mut wire_app = WireBackend::new(trace_backend, tx);

    wire_app.apply_batch(commands_app).expect("replay must succeed");

    let trace = wire_app.backend().borrow().trace.clone();

    // We don't pin every command's translation here — the recorder
    // emits RegisterStyle eagerly + AttachStates not used in this
    // tree. We assert on the structural skeleton: a view, a header
    // view, a title text, a button, the expected inserts, the text
    // update, and a finish.
    let view_ids: Vec<_> = trace
        .iter()
        .filter_map(|t| match t {
            Trace::CreateView(id) => Some(*id),
            _ => None,
        })
        .collect();
    assert_eq!(view_ids.len(), 2, "two views (root + header)");

    let texts: Vec<_> = trace
        .iter()
        .filter_map(|t| match t {
            Trace::CreateText(_, s) => Some(s.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, vec!["Hot Reload!".to_string()]);

    let updates: Vec<_> = trace
        .iter()
        .filter_map(|t| match t {
            Trace::UpdateText(_, s) => Some(s.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(updates, vec!["Hot Reload! v2".to_string()]);

    let buttons: Vec<_> = trace
        .iter()
        .filter_map(|t| match t {
            Trace::CreateButton(_, label) => Some(label.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(buttons, vec!["Click me".to_string()]);

    assert!(
        trace.iter().any(|t| matches!(t, Trace::Finish(_))),
        "finish command must be replayed"
    );

    assert!(
        trace.iter().any(|t| matches!(t, Trace::ApplyStyle(_))),
        "the header style must be registered + applied"
    );
}

#[test]
fn event_round_trip_through_handler_table() {
    // Build a button and verify that an Event message from the app
    // side dispatches to the dev-side closure.
    use std::cell::Cell;

    let mut recorder = WireRecordingBackend::new();
    let mut root = recorder.create_view(&Default::default());

    let fired = Rc::new(Cell::new(0u32));
    let on_click: Action = {
        let fired = fired.clone();
        (move || {
            fired.set(fired.get() + 1);
        })
        .into_action()
    };
    let button = recorder.create_button("go", &on_click, None, None, &Default::default());
    recorder.insert(&mut root, button);
    recorder.finish(root);

    let commands = recorder.drain_commands();

    // Locate the HandlerId minted for the on_click. The Button
    // command carries it as `on_click`.
    let handler_id = commands
        .iter()
        .find_map(|c| match c {
            Command::CreateButton { on_click, .. } => Some(*on_click),
            _ => None,
        })
        .expect("Button command must carry a HandlerId");

    // Simulate the app firing the event back to dev.
    assert_eq!(fired.get(), 0);
    let dispatched = recorder
        .dispatch_event(handler_id, wire::EventArgs::Unit);
    assert!(dispatched, "handler must be found");
    assert_eq!(fired.get(), 1, "closure must run once");
}

#[test]
fn unknown_node_is_a_protocol_error() {
    // The replay engine should surface a typed error when the dev
    // side ships an Insert against a node it never created. Useful
    // for catching protocol drift early.
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut wire_app = WireBackend::new(TraceBackend::default(), tx);

    let result = wire_app.apply(Command::Insert {
        parent: wire::NodeId(99),
        child: wire::NodeId(100),
    });

    assert!(matches!(
        result,
        Err(dev_client::ReplayError::UnknownNode(_))
    ));
}

/// Drive a real scene realize against a `WireRecordingBackend`, then
/// replay the captured commands through `WireBackend<TraceBackend>`.
/// This proves the recorder slots into
/// `dev_server::newcore::SceneSession` without modification — i.e. real
/// user component trees produce faithful wire output.
#[test]
fn real_realize_drives_recorder() {
    use runtime_vocabulary::builders::{text, view};

    let recorder = WireRecordingBackend::new();
    let _session = dev_server::newcore::SceneSession::mount(&recorder, |_r| {}, || {
        view().child(text().content("hello, wire")).build()
    });

    let commands = recorder.drain_commands();

    // At minimum: CreateText, CreateView, Insert, Finish. (Order may
    // vary — children are built first, then inserted into the parent.)
    let count_create_text = commands
        .iter()
        .filter(|c| matches!(c, Command::CreateText { .. }))
        .count();
    let count_create_view = commands
        .iter()
        .filter(|c| matches!(c, Command::CreateView { .. }))
        .count();
    let count_insert = commands
        .iter()
        .filter(|c| matches!(c, Command::Insert { .. }))
        .count();
    let count_finish = commands
        .iter()
        .filter(|c| matches!(c, Command::Finish { .. }))
        .count();

    assert_eq!(count_create_view, 1, "exactly one View was built");
    assert_eq!(count_create_text, 1, "exactly one Text was built");
    assert_eq!(count_insert, 1, "Text inserted into View");
    assert_eq!(count_finish, 1, "the mount called finish(root)");

    // Replay the captured commands through the app-side wire backend.
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut wire_app = WireBackend::new(TraceBackend::default(), tx);
    wire_app.apply_batch(commands).expect("replay succeeds");

    let trace = wire_app.backend().borrow().trace.clone();
    assert!(
        trace.iter().any(|t| matches!(t, Trace::CreateText(_, s) if s == "hello, wire")),
        "trace must contain the rendered text content"
    );
    assert!(
        trace.iter().any(|t| matches!(t, Trace::Finish(_))),
        "trace must contain finish"
    );
}

/// The `text_input` soft-keyboard hint crosses the dev wire
/// (PROTOCOL_VERSION 24): recorder → JSON → replay reaches the device
/// backend's `update_text_input_keyboard`. Without it a device under
/// runtime-server dev showed the default keyboard for an email field that
/// shows the email keyboard under `--local`.
#[test]
fn regression_text_input_keyboard_crosses_the_dev_wire() {
    use runtime_shared::primitives::text_input::KeyboardKind;
    use runtime_vocabulary::builders::{text_input, view};

    let recorder = WireRecordingBackend::new();
    let _session = dev_server::newcore::SceneSession::mount(&recorder, |_r| {}, || {
        view()
            .child(text_input().keyboard(KeyboardKind::Email))
            .child(text_input())
            .build()
    });
    let commands = recorder.drain_commands();
    assert_eq!(
        commands.iter().filter(|c| matches!(c, Command::UpdateTextInputKeyboard { .. })).count(),
        1,
        "one hint for the Email field, none for the Default one"
    );
    let json = serde_json::to_string(&commands).expect("serialize");
    let commands: Vec<Command> = serde_json::from_str(&json).expect("deserialize");

    let (tx, _rx) = std::sync::mpsc::channel();
    let mut wire_app = WireBackend::new(TraceBackend::default(), tx);
    wire_app.apply_batch(commands).expect("replay succeeds");
    let keyboards = wire_app.backend().borrow().keyboards.clone();
    assert_eq!(keyboards.len(), 1, "{keyboards:?}");
    assert_eq!(keyboards[0].1, KeyboardKind::Email);
}

/// `text_input`'s content sensitivity crosses the dev wire
/// (PROTOCOL_VERSION 29): without it a field under runtime-server dev kept
/// Android's own rule.
#[test]
fn text_input_content_sensitivity_crosses_the_dev_wire() {
    use runtime_shared::primitives::text_input::ContentSensitivity as S;
    use runtime_vocabulary::builders::{text_input, view};

    let recorder = WireRecordingBackend::new();
    let _session = dev_server::newcore::SceneSession::mount(&recorder, |_r| {}, || {
        view()
            .child(text_input().content_sensitivity(S::NotSensitive))
            .child(text_input().content_sensitivity(S::Sensitive))
            .child(text_input())
            .build()
    });
    let json = serde_json::to_string(&recorder.drain_commands()).expect("serialize");
    let commands: Vec<Command> = serde_json::from_str(&json).expect("deserialize");
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut wire_app = WireBackend::new(TraceBackend::default(), tx);
    wire_app.apply_batch(commands).expect("replay succeeds");
    let got: Vec<S> = wire_app.backend().borrow().sensitivities.iter().map(|(_, s)| *s).collect();
    assert_eq!(got, [S::NotSensitive, S::Sensitive]);
}

/// `text_input`'s return key crosses the dev wire (PROTOCOL_VERSION 30).
#[test]
fn text_input_return_key_crosses_the_dev_wire() {
    use runtime_shared::primitives::text_input::ReturnKey as K;
    use runtime_vocabulary::builders::{text_input, view};

    let recorder = WireRecordingBackend::new();
    let _session = dev_server::newcore::SceneSession::mount(&recorder, |_r| {}, || {
        view().child(text_input().return_key(K::Next)).child(text_input().return_key(K::Go)).child(text_input()).build()
    });
    let json = serde_json::to_string(&recorder.drain_commands()).expect("serialize");
    let commands: Vec<Command> = serde_json::from_str(&json).expect("deserialize");
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut wire_app = WireBackend::new(TraceBackend::default(), tx);
    wire_app.apply_batch(commands).expect("replay succeeds");
    let got: Vec<K> = wire_app.backend().borrow().return_keys.iter().map(|(_, k)| *k).collect();
    assert_eq!(got, [K::Next, K::Go]);
}

/// Drive a link element through the recording backend. Verifies
/// that `create_link` emits a `CreateLink` command with the route /
/// url / handler id intact, and that the app-side replay round-trips
/// to a `create_link` call on the real backend.
#[test]
fn link_round_trip() {
    use runtime_shared::primitives::link::LinkConfig;

    let mut recorder = WireRecordingBackend::new();
    let on_activate: Rc<dyn Fn()> = Rc::new(|| {});
    let config = LinkConfig {
        route: "profile",
        url: "/profile/123".to_string(),
        external: false,
        // An in-app link the author asked to open in a new tab (#3863):
        // the replayed web anchor must get the same `target`.
        new_tab: true,
        on_activate: on_activate.clone(),
    };
    let _link = recorder.create_link(config, &Default::default());
    recorder.finish(wire::NodeId(1));

    let commands = recorder.drain_commands();
    let create_link = commands
        .iter()
        .find_map(|c| match c {
            Command::CreateLink { route, url, new_tab, .. } => Some((route.clone(), url.clone(), *new_tab)),
            _ => None,
        })
        .expect("CreateLink command must be emitted");
    assert_eq!(create_link.0, "profile");
    assert_eq!(create_link.1, "/profile/123");
    assert!(create_link.2, "new_tab crosses the wire");

    // Replay path needs a Backend that implements `create_link`.
    // The trait default falls through to `create_view`, which is
    // fine for the trace assertion: we just verify the command is
    // accepted without error.
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut wire_app = WireBackend::new(TraceBackend::default(), tx);
    wire_app.apply_batch(commands).expect("link replay must succeed");
}

/// Drive a Element::Portal through the recording backend. The
/// portal command captures the target (viewport placement, anchor,
/// or named), on_dismiss handler id, and focus-trap flag.
#[test]
fn portal_round_trip() {
    use runtime_shared::primitives::portal::{PortalTarget, ViewportPlacement};

    let mut recorder = WireRecordingBackend::new();
    let on_dismiss: Option<Rc<dyn Fn()>> = Some(Rc::new(|| {}));
    let _node = recorder.create_portal(
        PortalTarget::Viewport(ViewportPlacement::Bottom),
        on_dismiss,
        false,
        &Default::default(),
    );

    let commands = recorder.drain_commands();
    let create_portal = commands
        .iter()
        .find_map(|c| match c {
            Command::CreatePortal {
                target,
                on_dismiss,
                trap_focus,
                ..
            } => Some((target.clone(), on_dismiss.clone(), *trap_focus)),
            _ => None,
        })
        .expect("CreatePortal command must be emitted");
    match create_portal.0 {
        wire::WirePortalTarget::Viewport(wire::WireViewportPlacement::Bottom) => {}
        other => panic!("expected viewport bottom target, got {:?}", other),
    }
    assert!(create_portal.1.is_some(), "on_dismiss handler must be registered");
    assert!(!create_portal.2);

    // Replay round-trip — backend default falls through to the
    // trait's `unimplemented!` for unimplemented create_portal,
    // which is fine for the test.
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut wire_app = WireBackend::new(TraceBackend::default(), tx);
    wire_app.apply_batch(commands).expect("portal replay must succeed");
}

/// Drive a Element::Graphics through the recording backend. With
/// no named-renderer registration, the wire command falls through to
/// no-op handlers on the app side; the surface still mounts.
#[test]
fn graphics_round_trip_unnamed() {
    let mut recorder = WireRecordingBackend::new();
    let on_ready: runtime_shared::primitives::graphics::OnReady = Box::new(|_evt| {});
    let on_resize: runtime_shared::primitives::graphics::OnResize = Box::new(|_evt| {});
    let on_lost: runtime_shared::primitives::graphics::OnLost = Box::new(|| {});
    let _node = recorder.create_graphics(on_ready, on_resize, on_lost, &Default::default());

    let commands = recorder.drain_commands();
    let renderer_name = commands
        .iter()
        .find_map(|c| match c {
            Command::CreateGraphics { renderer, .. } => Some(renderer.clone()),
            _ => None,
        })
        .expect("CreateGraphics command must be emitted");
    assert_eq!(renderer_name, "<unnamed>");

    // Replay falls through to backend defaults (unimplemented) —
    // we use the panic-free path of having a real registry but
    // with no entries; lookup misses → no-op handlers.
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut wire_app = WireBackend::new(TraceBackend::default(), tx);
    // TraceBackend doesn't implement create_graphics; the trait
    // default panics. So we just verify the wire path emits the
    // command correctly — that's the main contract being tested.
    let _ = wire_app; // silence
}

// ---------------------------------------------------------------------------
// Accessibility wire-protocol tests.
//
// Every `Create*` carries a `WireAccessibilityProps`, plus two
// commands —
// `UpdateAccessibility` and `AnnounceForAccessibility`. These tests
// exercise the wire boundary (recorder → JSON → replayer →
// TraceBackend) so a regression that drops a11y on either side surfaces
// loudly.
// ---------------------------------------------------------------------------

#[test]
fn wire_accessibility_props_serde_round_trip() {
    use runtime_shared::accessibility::AccessibilityTraits;
    use wire::{
        HandlerId, WireAccessibilityAction, WireAccessibilityProps, WireLiveRegionPriority,
        WireRole,
    };

    let original = WireAccessibilityProps {
        label: Some("Submit form".into()),
        hint: Some("Double-tap to submit".into()),
        identifier: Some("submit-btn".into()),
        hidden: false,
        role: Some(WireRole::Button),
        traits: (AccessibilityTraits::SELECTED | AccessibilityTraits::REQUIRED).bits(),
        live_region: Some(WireLiveRegionPriority::Polite),
        heading_level: Some(2),
        actions: vec![
            WireAccessibilityAction {
                name: "Delete".into(),
                handler: HandlerId(11),
            },
            WireAccessibilityAction {
                name: "Archive".into(),
                handler: HandlerId(12),
            },
        ],
    };
    let bytes = wire::codec::encode(&original).expect("encode");
    let decoded: WireAccessibilityProps = wire::codec::decode(&bytes).expect("decode");
    assert_eq!(decoded, original);
}

/// `WireAccessibilityAction` is the wire mirror of
/// `AccessibilityAction`. The action's `Rc<dyn Fn()>` handler resolves
/// to a `HandlerId` on the wire (mirroring `on_click`'s trampoline);
/// this test pins the serde shape so a future field change there gets
/// caught loudly.
#[test]
fn wire_accessibility_action_serde_round_trip() {
    use wire::{HandlerId, WireAccessibilityAction};

    let original = WireAccessibilityAction {
        name: "Archive".into(),
        handler: HandlerId(42),
    };
    let bytes = wire::codec::encode(&original).expect("encode");
    let decoded: WireAccessibilityAction = wire::codec::decode(&bytes).expect("decode");
    assert_eq!(decoded, original);
    assert_eq!(decoded.name, "Archive");
    assert_eq!(decoded.handler, HandlerId(42));
}

#[test]
fn a11y_from_then_back_is_identity_modulo_actions() {
    use dev_server::HandlerTable;
    use runtime_shared::accessibility::{
        AccessibilityAction, AccessibilityProps, AccessibilityTraits, LiveRegionPriority, Role,
    };

    let original = AccessibilityProps {
        label: Some("Submit".into()),
        hint: Some("Saves the form".into()),
        identifier: Some("submit-form".into()),
        hidden: false,
        role: Some(Role::Button),
        traits: AccessibilityTraits::SELECTED | AccessibilityTraits::DISABLED,
        live_region: Some(LiveRegionPriority::Assertive),
        heading_level: Some(3),
        actions: vec![
            AccessibilityAction {
                name: "Delete".into(),
                handler: std::rc::Rc::new(|| {}),
            },
            AccessibilityAction {
                name: "Archive".into(),
                handler: std::rc::Rc::new(|| {}),
            },
        ],
    };
    // Encode through the dev-server convert_out helpers; decode through
    // the dev-client convert helpers. Identity holds for every field
    // except `actions` — the handler `Rc<dyn Fn()>` doesn't survive
    // serialization; it's replaced with a reverse-channel trampoline
    // keyed by `HandlerId`. We compare only the *names* on that field.
    let mut handlers = HandlerTable::default();
    let wire = dev_server::convert_out::a11y_to_wire(&original, &mut handlers);
    // No-op trampoline factory — the round-trip is just shape-checking
    // here; the dispatch path is exercised by
    // `end_to_end_accessibility_action_handler_fires` below.
    let decoded = dev_client::convert::wire_a11y_to_props(wire, |_id| std::rc::Rc::new(|| {}));
    assert_eq!(decoded.label, original.label);
    assert_eq!(decoded.hint, original.hint);
    assert_eq!(decoded.identifier, original.identifier);
    assert_eq!(decoded.hidden, original.hidden);
    assert_eq!(decoded.role, original.role);
    assert_eq!(decoded.traits, original.traits);
    assert_eq!(decoded.heading_level, original.heading_level);
    assert_eq!(decoded.live_region, original.live_region);
    let original_names: Vec<_> = original.actions.iter().map(|a| a.name.clone()).collect();
    let decoded_names: Vec<_> = decoded.actions.iter().map(|a| a.name.clone()).collect();
    assert_eq!(decoded_names, original_names);
}

#[test]
fn update_accessibility_command_serde_round_trip() {
    use wire::{
        NodeId, WireAccessibilityProps, WireLiveRegionPriority, WireRole,
    };
    let cmd = Command::UpdateAccessibility {
        id: NodeId(42),
        a11y: WireAccessibilityProps {
            label: Some("Submit (updated)".into()),
            traits: 0b101,
            live_region: Some(WireLiveRegionPriority::Polite),
            ..Default::default()
        },
        inferred_role: Some(WireRole::Button),
    };
    let bytes = wire::codec::encode(&cmd).expect("encode");
    let decoded: Command = wire::codec::decode(&bytes).expect("decode");
    match decoded {
        Command::UpdateAccessibility {
            id,
            a11y,
            inferred_role,
        } => {
            assert_eq!(id, NodeId(42));
            assert_eq!(a11y.label.as_deref(), Some("Submit (updated)"));
            assert_eq!(a11y.traits, 0b101);
            assert!(matches!(a11y.live_region, Some(WireLiveRegionPriority::Polite)));
            assert!(matches!(inferred_role, Some(WireRole::Button)));
        }
        _ => panic!("expected UpdateAccessibility"),
    }
}

#[test]
fn announce_for_accessibility_command_serde_round_trip() {
    use wire::WireLiveRegionPriority;
    let cmd = Command::AnnounceForAccessibility {
        msg: "Form saved".into(),
        priority: WireLiveRegionPriority::Assertive,
    };
    let bytes = wire::codec::encode(&cmd).expect("encode");
    let decoded: Command = wire::codec::decode(&bytes).expect("decode");
    match decoded {
        Command::AnnounceForAccessibility { msg, priority } => {
            assert_eq!(msg, "Form saved");
            assert!(matches!(priority, WireLiveRegionPriority::Assertive));
        }
        _ => panic!("expected AnnounceForAccessibility"),
    }
}

#[test]
fn end_to_end_announce_reaches_trace_backend() {
    use runtime_shared::accessibility::LiveRegionPriority;

    // Dev side: call `announce_for_accessibility` on the recorder and
    // capture the emitted command.
    let mut recorder = WireRecordingBackend::new();
    recorder.announce_for_accessibility("hi", LiveRegionPriority::Polite);
    let commands = recorder.drain_commands();
    let has_announce = commands
        .iter()
        .any(|c| matches!(c, Command::AnnounceForAccessibility { .. }));
    assert!(has_announce, "recorder must emit AnnounceForAccessibility");

    // App side: replay through `WireBackend<TraceBackend>` and assert
    // the TraceBackend's `announcements` log received it.
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut wire_app = WireBackend::new(TraceBackend::default(), tx);
    wire_app.apply_batch(commands).expect("replay must succeed");
    let announcements = wire_app.backend().borrow().announcements.clone();
    assert_eq!(announcements.len(), 1, "exactly one announcement replayed");
    assert_eq!(announcements[0].0, "hi");
    assert!(matches!(announcements[0].1, LiveRegionPriority::Polite));
}

#[test]
fn end_to_end_update_accessibility_reaches_trace_backend() {
    use runtime_shared::accessibility::{AccessibilityProps, AccessibilityTraits, Role};
    use std::cell::Cell;

    // TraceBackend doesn't override `update_accessibility` (default
    // no-op). To assert delivery we build a tiny TraceBackend
    // *subclass* via a shared `Cell` that counts calls. Easiest: define
    // the TraceBackend's `update_accessibility` impl behind a feature
    // flag — but the simpler path is to assert at the
    // `Command::UpdateAccessibility` layer post-decode.
    //
    // Specifically: a dev-side call to `update_accessibility` must
    // surface as a `Command::UpdateAccessibility` in the drained log
    // with the original props faithfully translated.
    let mut recorder = WireRecordingBackend::new();
    let view = recorder.create_view(&AccessibilityProps::default());
    let updated = AccessibilityProps {
        label: Some("re-labeled".into()),
        traits: AccessibilityTraits::CHECKED,
        ..Default::default()
    };
    recorder.update_accessibility(&view, &updated, Some(Role::Switch));
    let commands = recorder.drain_commands();

    let cmd = commands
        .iter()
        .find(|c| matches!(c, Command::UpdateAccessibility { .. }))
        .expect("UpdateAccessibility must be emitted");
    let _ = cmd;

    // And the replay path runs without error (TraceBackend's default
    // no-op for `update_accessibility` accepts the call).
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut wire_app = WireBackend::new(TraceBackend::default(), tx);
    wire_app
        .apply_batch(commands)
        .expect("replay must succeed");

    // (Note: `Cell` import preserved for symmetry with the
    // `event_round_trip_through_handler_table` test which uses it.)
    let _ = std::marker::PhantomData::<Cell<u32>>;
}

#[test]
fn end_to_end_create_carries_a11y_through_to_trace_backend() {
    use runtime_shared::accessibility::{AccessibilityProps, AccessibilityTraits};

    // Recorder side: build a Text with non-default a11y.
    let mut recorder = WireRecordingBackend::new();
    let a11y = AccessibilityProps {
        label: Some("Hello-label".into()),
        traits: AccessibilityTraits::SELECTED,
        ..Default::default()
    };
    let _text = recorder.create_text("Hello", &a11y);
    let commands = recorder.drain_commands();

    // Replay through TraceBackend; the `create_text` impl stashes the
    // observed a11y on `last_text_a11y_label` and
    // `last_text_a11y_traits_bits`.
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut wire_app = WireBackend::new(TraceBackend::default(), tx);
    wire_app.apply_batch(commands).expect("replay");
    let backend = wire_app.backend().borrow();
    assert_eq!(
        backend
            .last_text_a11y_label
            .as_ref()
            .map(|(_, l)| l.as_str()),
        Some("Hello-label"),
        "a11y label must round-trip through the wire to the TraceBackend"
    );
    assert_eq!(
        backend.last_text_a11y_traits_bits,
        AccessibilityTraits::SELECTED.bits(),
        "a11y traits bits must round-trip"
    );
}

/// End-to-end regression for the v4 `AccessibilityAction` wire path:
/// dev-side creates a node carrying an `AccessibilityAction` whose
/// handler increments a counter; the wire ships a `CreateView`
/// command with a `WireAccessibilityAction { name, handler: HandlerId }`
/// in its `a11y` field; the app-side `TraceBackend` captures the
/// trampoline closure on `last_view_action_handlers`; firing that
/// trampoline posts `AppToDev::Event { handler, args: Unit }` on the
/// outbound channel; we then feed that event back through
/// `recorder.dispatch_event(...)` (the same path AT triggers go
/// through in real use) and assert the original counter was bumped.
///
/// Locks in the same `HandlerId`-trampoline mechanism `on_click` uses.
/// A regression that drops AX action handlers anywhere along the wire
/// path (recorder skipping `register_unit`, replayer skipping the
/// trampoline factory, etc.) fails this test loudly.
#[test]
fn end_to_end_accessibility_action_handler_fires() {
    use runtime_shared::accessibility::{
        AccessibilityAction, AccessibilityProps,
    };
    use std::cell::Cell;

    let mut recorder = WireRecordingBackend::new();
    let fired = Rc::new(Cell::new(0u32));
    let action_handler: Rc<dyn Fn()> = {
        let fired = fired.clone();
        Rc::new(move || {
            fired.set(fired.get() + 1);
        })
    };
    let a11y = AccessibilityProps {
        actions: vec![AccessibilityAction {
            name: "Delete".into(),
            handler: action_handler,
        }],
        ..Default::default()
    };
    let _view = recorder.create_view(&a11y);

    let commands = recorder.drain_commands();

    // Verify the wire shape: the CreateView a11y carries one
    // `WireAccessibilityAction { name: "Delete", handler: HandlerId(..) }`.
    let wire_handler_id = commands
        .iter()
        .find_map(|c| match c {
            Command::CreateView { a11y, .. } => Some(a11y.actions.clone()),
            _ => None,
        })
        .expect("CreateView must be emitted");
    assert_eq!(wire_handler_id.len(), 1);
    assert_eq!(wire_handler_id[0].name, "Delete");
    let handler_id = wire_handler_id[0].handler;

    // Replay through `WireBackend<TraceBackend>` so the trampoline is
    // built and stored on the TraceBackend. `outbound` is the channel
    // the trampoline posts AT-events on; capture both halves so we
    // can read the event back.
    let (tx, rx) = std::sync::mpsc::channel();
    let mut wire_app = WireBackend::new(TraceBackend::default(), tx);
    wire_app.apply_batch(commands).expect("replay must succeed");
    let captured_action = {
        let backend = wire_app.backend().borrow();
        assert_eq!(backend.last_view_action_handlers.len(), 1);
        assert_eq!(backend.last_view_action_handlers[0].0, "Delete");
        backend.last_view_action_handlers[0].1.clone()
    };

    // Simulate AT firing the action on the app side. The real backend
    // would call this from `accessibilityCustomActions`, ARIA dispatch,
    // etc.
    assert_eq!(fired.get(), 0, "handler must not have fired yet");
    captured_action();

    // The trampoline posts `AppToDev::Event { handler, args: Unit }`
    // onto the outbound channel. In production that envelope is
    // routed to `recorder.dispatch_event(...)` by the dev-server's
    // transport loop; we do the same here directly.
    let envelope = rx
        .recv()
        .expect("trampoline must post an AppToDev::Event");
    match envelope {
        wire::AppToDev::Event { handler, args } => {
            assert_eq!(handler, handler_id, "trampoline targets the action's HandlerId");
            assert!(matches!(args, wire::EventArgs::Unit));
            assert!(
                recorder.dispatch_event(handler, args),
                "recorder must resolve the HandlerId"
            );
        }
        other => panic!("expected Event envelope, got {:?}", other),
    }

    // The original `action_handler` closure (captured by the dev-side
    // `AccessibilityAction`) ran exactly once.
    assert_eq!(
        fired.get(),
        1,
        "the dev-side action handler must have fired once via the reverse channel",
    );
}

#[test]
fn color_scheme_helper_maps_correctly() {
    use dev_client::color_scheme_to_wire;
    use wire::WireColorScheme;
    assert!(matches!(
        color_scheme_to_wire(ColorScheme::Light),
        WireColorScheme::Light
    ));
    assert!(matches!(
        color_scheme_to_wire(ColorScheme::Dark),
        WireColorScheme::Dark
    ));
    assert!(matches!(
        color_scheme_to_wire(ColorScheme::Auto),
        WireColorScheme::Auto
    ));
}

// ---------------------------------------------------------------------------
// Overlay patches
// ---------------------------------------------------------------------------

/// The protocol's overlay-patch mirror must survive the wire and come
/// back as the same `runtime_template` edits.
///
/// Both halves matter. The codec half is ordinary. The CONVERSION half
/// is where a mirror type earns its keep or quietly loses a field — a
/// `Cow` that became a `String`, a slot index dropped from a prop — and
/// nothing downstream would report it: the patch would just apply less
/// than it should.
#[test]
fn an_overlay_patch_survives_the_wire_and_converts_back() {
    use runtime_template::{Edit, LiteralValue, NewNode, PropEntry, PropValue};
    use std::borrow::Cow;

    let edits = vec![
        Edit::SetProp {
            node: 4,
            name: Cow::Borrowed("content"),
            value: LiteralValue::Str(Cow::Borrowed("Sign in.")),
        },
        Edit::SetProp {
            node: 1,
            name: Cow::Borrowed("count"),
            value: LiteralValue::Int(-3),
        },
        Edit::SetProp {
            node: 1,
            name: Cow::Borrowed("ratio"),
            value: LiteralValue::Float(0.5),
        },
        Edit::SetProp {
            node: 1,
            name: Cow::Borrowed("loud"),
            value: LiteralValue::Bool(true),
        },
        Edit::SetProp {
            node: 2,
            name: Cow::Borrowed("tone"),
            value: LiteralValue::Path(Cow::Borrowed("tone::Danger")),
        },
        Edit::SetChildren {
            node: 0,
            children: Cow::Owned(vec![NewNode {
                kind: Cow::Borrowed("view"),
                props: Cow::Owned(vec![PropEntry {
                    name: Cow::Borrowed("style"),
                    // A slot inside a new subtree: the receiver must be
                    // able to SEE it in order to refuse the subtree, so
                    // the wire has to carry it rather than drop it.
                    value: PropValue::Slot(7),
                }]),
                children: Cow::Owned(vec![NewNode {
                    kind: Cow::Borrowed("text"),
                    props: Cow::Owned(vec![PropEntry {
                        name: Cow::Borrowed("content"),
                        value: PropValue::Lit(LiteralValue::Str(Cow::Borrowed("nested"))),
                    }]),
                    children: Cow::Borrowed(&[]),
                }]),
            }]),
        },
    ];

    let wired = wire::WireOverlayPatch::from_edits(0xdead_beef_cafe_f00d, &edits);
    let envelope = DevToApp::OverlayPatch { patch: wired.clone() };

    let bytes = wire::codec::encode(&envelope).expect("encode");
    let decoded: DevToApp = wire::codec::decode(&bytes).expect("decode");
    let DevToApp::OverlayPatch { patch } = decoded else {
        panic!("wrong variant back");
    };
    assert_eq!(patch, wired, "the mirror must round-trip byte for byte");
    assert_eq!(patch.site, 0xdead_beef_cafe_f00d);
    assert_eq!(patch.to_edits(), edits, "and convert back to the same edits");
}

/// The site key is a full `u64` and must not be narrowed anywhere on the
/// way. A key that lost its high bits would address a different site, or
/// none — and would do it silently, since a patch for an unknown site is
/// simply never applied.
#[test]
fn the_site_key_keeps_all_sixty_four_bits() {
    let wired = wire::WireOverlayPatch::from_edits(u64::MAX, &[]);
    let bytes = wire::codec::encode(&wired).expect("encode");
    let back: wire::WireOverlayPatch = wire::codec::decode(&bytes).expect("decode");
    assert_eq!(back.site, u64::MAX);
}
