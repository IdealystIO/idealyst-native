//! The host half: turn a bundle's [`Node`] into an `Element` of real prims
//! whose closures call the bundle back through a [`Link`].
//!
//! Every decoded closure holds a [`CbRef`]: dropping the last one releases
//! the id, and the bundle frees what it held. The tree is realized by the
//! app's own registry afterwards; nothing downstream knows it is remote.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use runtime_scene::{dyn_element, dyn_guarded, Element};
use runtime_shared::accessibility::{AccessibilityAction, AccessibilityProps, AccessibilityTraits};
use runtime_shared::primitives::key::KeyOutcome;
use runtime_shared::primitives::text_input::BlurOutcome;
use runtime_shared::touch::TouchResponse;
use runtime_shared::{Action, SafeAreaSides, SheetPart, StyleApplication, StyleRules, StyleSheet, VariantSet};
use runtime_world::Value;
use serde::de::DeserializeOwned;
use serde::Serialize;

use super::handles::Held;
use crate::a11y_prop::A11yProp;
use super::*;
use crate::prims::*;
use crate::style_attach::StyleProp;

/// How the host reaches one bundle's callback table. In-process for the
/// codec's tests; over wasm in `remote-host`.
pub trait Link: 'static {
    /// Run callback `cb` with `args`; its encoded reply. `None` when the
    /// bundle can no longer be called — it panicked (trapped) and was
    /// POISONED, or it is gone. Every reply site then falls back to a safe
    /// value (see [`CbRef`]) instead of panicking the app: the bundle's
    /// loader replaces its components with the panic message on the next
    /// flush, so the fallbacks only bridge the calls already in progress.
    fn call(&self, cb: Cb, args: &[u8]) -> Option<Vec<u8>>;
    /// The host dropped one copy of `cb`.
    fn release(&self, cb: Cb);
    /// The bundle sent the app something it can't use (a reply that does
    /// not decode, arguments for the wrong method): it and the app
    /// disagree, so a real transport STOPS it, as for a panic — the app
    /// must not crash on code it did not compile. The caller then answers
    /// its fallback. In one process there is no bundle to stop: a panic.
    fn fail(&self, msg: String) {
        panic!("{msg}")
    }
    /// Which bundle this link reaches, for telling bundles' handles apart
    /// (`handles::handle_call`'s `caller`). `0` for an in-process link.
    fn bundle(&self) -> u64 {
        0
    }
    /// What this bundle's trees may build, when it runs sandboxed
    /// ([`super::sandbox`]). `None`: everything, as for the app's own
    /// bundles.
    fn sandbox(&self) -> Option<Rc<super::sandbox::TreeSandbox>> {
        None
    }
    /// The bundle went over one of its sandbox's quotas (`"callbacks"`): a
    /// real transport stops it, as [`fail`](Self::fail) does, with that
    /// reason.
    fn quota(&self, what: &'static str) {
        self.fail(format!("remote bundle went over its {what} quota"))
    }
}

/// Why a remote tree did not decode.
#[derive(Debug, PartialEq)]
pub enum DecodeError {
    /// The bytes are not a [`Node`].
    Malformed(String),
    /// The bundle uses an app component the app does not export — a bundle
    /// built against a newer app than the one running it.
    MissingImport(String),
    /// The app's component `name` rejected the props the bundle sent.
    BadProps { name: String, reason: String },
    /// The bundle is sandboxed, and its sandbox doesn't let it build app
    /// component `name` ([`super::sandbox::ComponentSet`]).
    Denied(String),
    /// The tree has more nodes than the bundle's sandbox allows in one tree.
    TooLarge { limit: usize },
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DecodeError::Malformed(e) => write!(f, "remote tree does not decode: {e}"),
            DecodeError::MissingImport(n) => {
                write!(f, "the remote component uses app component `{n}`, which this app does not export")
            }
            DecodeError::BadProps { name, reason } => {
                write!(f, "the remote component's props for app component `{name}` do not decode: {reason}")
            }
            DecodeError::Denied(n) => {
                write!(f, "the remote component uses app component `{n}`, which its sandbox doesn't allow")
            }
            DecodeError::TooLarge { limit } => {
                write!(f, "the remote tree has more than {limit} nodes, its sandbox's limit for one tree")
            }
        }
    }
}

impl std::error::Error for DecodeError {}

/// One bundle, as the decoded tree reaches it.
struct Conn {
    link: Rc<dyn Link>,
    /// The bundle's sandbox, read once from the link (`None`: unsandboxed).
    sandbox: Option<Rc<super::sandbox::TreeSandbox>>,
    /// Proxy sheets by bundle sheet id, so every node styled by one bundle
    /// sheet shares one host sheet (and its variant cache).
    sheets: RefCell<HashMap<Cb, Weak<StyleSheet>>>,
}

impl Drop for Conn {
    /// The tree is gone: so are the handles the app held for it, whether
    /// or not the bundle released them (it may keep a handle in a `Ref`
    /// slot that outlives the tree, or have been stopped).
    fn drop(&mut self) {
        let _ = LIVE_TREES.try_with(|n| n.set(n.get() - 1));
        super::handles::purge_dead();
    }
}

/// One received copy of a callback id; released on drop.
struct CbRef {
    id: Cb,
    conn: Rc<Conn>,
    /// The last reply to an argument-less call: what a getter answers once
    /// its bundle can't be called (poisoned) — its last real value, rather
    /// than a made-up one. Argument-less only: a reply to one set of
    /// arguments says nothing about another.
    last: RefCell<Option<Vec<u8>>>,
}

impl Drop for CbRef {
    fn drop(&mut self) {
        if let Some(sandbox) = &self.conn.sandbox {
            sandbox.release_callback();
        }
        self.conn.link.release(self.id);
    }
}

impl CbRef {
    fn new(id: Cb, conn: Rc<Conn>) -> CbRef {
        // A sandboxed bundle's callbacks are counted against its quota: each
        // is a closure the app keeps for it, which its memory limit never
        // sees. Over the quota stops the bundle; the copy is still made, so
        // the count and the releases stay balanced.
        if let Some(sandbox) = &conn.sandbox {
            if !sandbox.hold_callback() {
                conn.link.quota("callbacks");
            }
        }
        CbRef { id, conn, last: RefCell::new(None) }
    }

    /// `None` when the bundle can't be called (see [`Link::call`]).
    fn call(&self, args: &[u8]) -> Option<Vec<u8>> {
        self.conn.link.call(self.id, args)
    }

    /// Call and decode the reply; for an argument-less call to a bundle that
    /// can't be called, the last reply. `None` only when there is neither.
    /// A reply that does not decode is the two sides disagreeing about the
    /// protocol: a bug, so it panics.
    fn get<T: DeserializeOwned>(&self, args: &[u8]) -> Option<T> {
        let bytes = self.get_bytes(args)?;
        match from_bytes(&bytes) {
            Ok(v) => Some(v),
            Err(e) => {
                self.conn.link.fail(format!("remote codec: callback {}'s reply does not decode: {e}", self.id));
                None
            }
        }
    }

    /// [`get`](Self::get), undecoded: for replies their reader decodes
    /// itself (a prop's own `ImportArg`).
    fn get_bytes(&self, args: &[u8]) -> Option<Vec<u8>> {
        match self.call(args) {
            Some(bytes) => {
                if args.is_empty() {
                    *self.last.borrow_mut() = Some(bytes.clone());
                }
                Some(bytes)
            }
            None if args.is_empty() => self.last.borrow().clone(),
            None => None,
        }
    }
}

/// What a `Dyn` hole or keyed row shows when its bundle can't be called:
/// nothing (the loader is about to replace the whole component).
fn nothing() -> Element {
    runtime_scene::fragment(Vec::new())
}

/// Decode a bundle's tree. Errors in the tree itself are reported here;
/// a subtree a `Dyn` hole or keyed row builds LATER is decoded when the
/// host realizes it, and an error there renders as the error's message in
/// the subtree's place — by then there is no caller to hand a `Result` to.
/// Either way, what crossed with the tree is released.
pub fn decode(link: Rc<dyn Link>, bytes: &[u8]) -> Result<Element, DecodeError> {
    let tree: Tree = from_bytes(bytes).map_err(|e| DecodeError::Malformed(e.to_string()))?;
    let sandbox = link.sandbox();
    // Everything mounted inside this tree — the bundle's primitives and the
    // app components it builds — is held to its primitive policy
    // (`crate::sandbox`). Context follows the tree: the trees the bundle
    // builds later (a `Dyn` hole, a keyed row) are inside this one.
    if let Some(sandbox) = &sandbox {
        crate::sandbox::provide(sandbox.prims.clone());
    }
    let conn = Rc::new(Conn { link, sandbox, sheets: RefCell::new(HashMap::new()) });
    LIVE_TREES.with(|n| n.set(n.get() + 1));
    let element = build_tree(&conn, tree)?;
    // The mounted tree owns its connection: the handles the app holds for
    // the bundle (`handles`) live exactly as long as the tree, even one
    // with no callbacks to keep the connection alive (a view with a ref).
    // Unmounting it also drops the handles the app holds for it — not
    // waiting for the connection to drop, which a held handle can keep alive
    // (a navigator's handle reaches its screens' callbacks, and through them
    // this connection: a cycle through the handle table).
    let ((), owned) = runtime_world::collect_owned(|| {
        runtime_world::on_scope_drop(move || {
            let tree: std::rc::Rc<dyn std::any::Any> = conn;
            super::handles::purge_tree(&std::rc::Rc::downgrade(&tree));
            drop(tree);
        })
    });
    Ok(runtime_scene::owned(element, owned))
}

runtime_tls::thread_local! {
    static LIVE_TREES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Decoded trees whose connection is still alive — for leak checks: `0`
/// once every remote tree is unmounted and nothing holds its callbacks.
pub fn live_trees() -> usize {
    LIVE_TREES.with(|n| n.get())
}

/// A tree a bundle built later (a `Dyn` hole, a keyed row, a screen…):
/// one that fails to decode renders as its error, rather than taking the
/// app down.
fn subtree(conn: &Rc<Conn>, bytes: &[u8]) -> Element {
    let built = from_bytes::<Tree>(bytes)
        .map_err(|e| DecodeError::Malformed(e.to_string()))
        .and_then(|tree| build_tree(conn, tree));
    built.unwrap_or_else(|e| decode_failed(&e))
}

/// What a subtree that failed to decode shows.
fn decode_failed(e: &DecodeError) -> Element {
    crate::builders::text().content(format!("⚠ remote component: {e}")).build()
}

runtime_tls::thread_local! {
    /// The copies each tree being built has claimed, innermost last (see
    /// [`build_tree`]).
    static CLAIMS: RefCell<Vec<Claims>> = const { RefCell::new(Vec::new()) };
}

#[derive(Default)]
struct Claims {
    ids: Vec<Cb>,
    scopes: Vec<u32>,
    /// Nodes built so far, for a sandbox's one-tree limit.
    nodes: usize,
}

/// Count one node of the tree being built against its sandbox's limit.
fn count_node(conn: &Conn) -> Result<(), DecodeError> {
    let Some(sandbox) = &conn.sandbox else { return Ok(()) };
    let n = CLAIMS.with(|c| {
        c.borrow_mut().last_mut().map_or(0, |top| {
            top.nodes += 1;
            top.nodes
        })
    });
    if n > sandbox.max_tree_nodes {
        return Err(DecodeError::TooLarge { limit: sandbox.max_tree_nodes });
    }
    Ok(())
}

/// Record that the tree being built took its copy of `id` (it now holds,
/// or has already released, that copy).
fn claim(id: Cb) {
    CLAIMS.with(|c| {
        if let Some(top) = c.borrow_mut().last_mut() {
            top.ids.push(id);
        }
    });
}

/// Build a tree, releasing every copy that crossed with it if it fails.
/// What the failed build had claimed was dropped with its partial result;
/// the rest, past the failure point (or inside props no decoder finished),
/// the app never saw — its share of [`Crossed`] goes back to the bundle
/// here, and its scopes are claimed and dropped.
fn build_tree(conn: &Rc<Conn>, tree: Tree) -> Result<Element, DecodeError> {
    struct Open;
    impl Drop for Open {
        // Popped even if the build panics, so a later build's claims never
        // land in this one's frame.
        fn drop(&mut self) {
            let _ = CLAIMS.try_with(|c| c.borrow_mut().pop());
        }
    }
    CLAIMS.with(|c| c.borrow_mut().push(Claims::default()));
    let open = Open;
    let built = build(conn, tree.node);
    if super::take_intern_exceeded() {
        conn.link.fail(format!(
            "remote codec: the bundle sent more distinct names, icons and asset bytes than the app keeps \
             (the interning budget; see INTERN_BUDGET_BYTES)"
        ));
    }
    let claims = CLAIMS.with(|c| std::mem::take(c.borrow_mut().last_mut().expect("this build's claims")));
    drop(open);
    if built.is_err() {
        abandon(conn, tree.crossed, claims);
    }
    built
}

fn abandon(conn: &Rc<Conn>, crossed: Crossed, claims: Claims) {
    let mut unclaimed: HashMap<Cb, i64> = HashMap::new();
    let fresh = crossed.fresh.into_iter().flat_map(|(first, last)| first..=last);
    for id in fresh {
        *unclaimed.entry(id).or_default() += 1;
    }
    for (id, n) in crossed.again {
        *unclaimed.entry(id).or_default() += i64::from(n);
    }
    for id in claims.ids {
        *unclaimed.entry(id).or_default() -= 1;
    }
    for (id, n) in unclaimed {
        for _ in 0..n {
            conn.link.release(id);
        }
    }
    for scope in crossed.scopes {
        if !claims.scopes.contains(&scope) {
            drop(runtime_world::remote::claim_scope(scope));
        }
    }
}

fn cb(conn: &Rc<Conn>, id: Cb) -> Rc<CbRef> {
    claim(id);
    Rc::new(CbRef::new(id, conn.clone()))
}

fn build(conn: &Rc<Conn>, node: Node) -> Result<Element, DecodeError> {
    count_node(conn)?;
    Ok(match node {
        Node::View {
            common,
            safe_area,
            preserves_focus,
            keeps_keyboard,
            is_container,
            keyboard_avoid,
            on_touch,
            on_wheel,
            on_hover,
            on_focus,
            focusable,
            on_key_down,
            on_key_up,
            on_text,
            on_focus_change,
            on_file_drop,
            on_mount,
            anchor,
            scroll_margin_top,
            children,
        } => {
            let (test_id, style, a11y, fill) = self::common(conn, common);
            runtime_scene::item(
                PrimCell::new(ViewPrim {
                    focusable: focusable.map(|v| Box::new(value(conn, v))),
                    on_key_down: on_key_down.map(|id| Rc::new(handler(conn, id, || KeyOutcome::Default)) as _),
                    on_key_up: on_key_up.map(|id| Rc::new(handler(conn, id, || KeyOutcome::Default)) as _),
                    on_text: on_text.map(|id| Rc::new(handler::<runtime_shared::TextEvent, ()>(conn, id, || ())) as _),
                    on_focus_change: on_focus_change.map(|id| {
                        let h = handler::<bool, ()>(conn, id, || ());
                        Rc::new(move |v: bool| h(&v)) as _
                    }),
                    test_id,
                    style,
                    safe_area: Some(value_with(conn, safe_area, SafeAreaSides, SafeAreaSides::default))
                        .filter(|v| !matches!(v, Value::Const(s) if s.is_empty()))
                        .map(Box::new),
                    on_touch: on_touch.map(|id| Rc::new(handler(conn, id, TouchResponse::default)) as _),
                    on_wheel: on_wheel.map(|id| Box::new(Rc::new(handler(conn, id, TouchResponse::default)) as _)),
                    on_hover: on_hover.map(|id| {
                        let h = handler::<bool, ()>(conn, id, || ());
                        Rc::new(move |v: bool| h(&v)) as _
                    }),
                    on_focus: on_focus.map(|id| {
                        let h = handler::<bool, ()>(conn, id, || ());
                        Rc::new(move |v: bool| h(&v)) as _
                    }),
                    on_file_drop: on_file_drop.map(|id| {
                        let h = handler::<WireFileDrop, TouchResponse>(conn, id, TouchResponse::default);
                        Box::new(Rc::new(move |e: &runtime_shared::file_drop::FileDropEvent| h(&wire_file_drop(e))) as _)
                    }),
                    preserves_focus: Some(value(conn, preserves_focus))
                        .filter(|v| !matches!(v, Value::Const(false)))
                        .map(Box::new),
                    keeps_keyboard,
                    is_container,
                    keyboard_avoid: keyboard_avoid.map(|(behavior, animated)| {
                        Box::new(crate::prims::KeyboardAvoidProp {
                            behavior: value(conn, behavior),
                            animated: value(conn, animated),
                        })
                    }),
                    a11y,
                    ref_fill: fill_handle(conn, fill, Held::View),
                    on_mount: fill_handle(conn, on_mount, Held::View),
                    anchor: (anchor.is_some() || scroll_margin_top.is_some()).then(|| {
                        Box::new(crate::prims::ViewAnchor {
                            name: anchor,
                            scroll_margin_top: scroll_margin_top.map(|v| value(conn, v)),
                        })
                    }),
                }),
                build_all(conn, children)?,
            )
        }
        Node::Pressable { common, on_press, activation, on_hover, on_focus, disabled, a11y_state, preserves_focus, children } => {
            let (test_id, style, a11y, fill) = self::common(conn, common);
            runtime_scene::item(
                PrimCell::new(PressablePrim {
                    test_id,
                    on_press: fire(conn, on_press),
                    activation: value(conn, activation),
                    on_hover: on_hover.map(|id| {
                        let h = handler::<bool, ()>(conn, id, || ());
                        Rc::new(move |v: bool| h(&v)) as _
                    }),
                    on_focus: on_focus.map(|id| {
                        let h = handler::<bool, ()>(conn, id, || ());
                        Rc::new(move |v: bool| h(&v)) as _
                    }),
                    disabled: disabled.map(|v| value(conn, v)),
                    a11y_state: a11y_state.map(|v| {
                        value_with(conn, v, AccessibilityTraits::from_bits_retain, AccessibilityTraits::empty)
                    }),
                    preserves_focus: value(conn, preserves_focus),
                    style,
                    a11y,
                    ref_fill: fill_handle(conn, fill, Held::Pressable),
                }),
                build_all(conn, children)?,
            )
        }
        Node::Text { common, content, selectable, on_link } => {
            let (test_id, style, a11y, fill) = self::common(conn, common);
            runtime_scene::item(
                PrimCell::new(TextPrim {
                    test_id,
                    content: match content {
                        TextContent::Value(v) => TextSourceProp::Value(value(conn, v)),
                        TextContent::Runs(runs) => TextSourceProp::Runs(value(conn, runs)),
                    },
                    style,
                    a11y,
                    ref_fill: fill_handle(conn, fill, Held::Text),
                    selectable: value(conn, selectable),
                    // A link the bundle can't answer for (the connection
                    // dropped) opens, as with no handler.
                    on_link: on_link.map(|id| {
                        let call = handler(conn, id, || runtime_shared::LinkAction::Open);
                        Rc::new(move |target: String| call(&target)) as runtime_shared::LinkHandler
                    }),
                }),
                Vec::new(),
            )
        }
        Node::Button { common, label, on_press, leading_icon, trailing_icon, disabled } => {
            let (test_id, style, a11y, fill) = self::common(conn, common);
            runtime_scene::item(
                PrimCell::new(ButtonPrim {
                    test_id,
                    label: value(conn, label),
                    on_press: action(conn, on_press),
                    leading_icon: leading_icon.map(|i| value_with(conn, i, intern_icon, blank_icon)),
                    trailing_icon: trailing_icon.map(|i| value_with(conn, i, intern_icon, blank_icon)),
                    disabled: disabled.map(|v| value(conn, v)),
                    style,
                    a11y,
                    ref_fill: fill_handle(conn, fill, Held::Button),
                }),
                Vec::new(),
            )
        }
        Node::Image { common, src, alt, on_load, on_error, asset, srcset, loading, fetch_priority, size } => {
            let (test_id, style, a11y, fill) = self::common(conn, common);
            runtime_scene::item(
                PrimCell::new(ImagePrim {
                    test_id,
                    src: value(conn, src),
                    bytes: None,
                    alt: value(conn, alt),
                    on_load: on_load.map(|id| Rc::new(handler::<_, ()>(conn, id, || ())) as _),
                    on_error: on_error.map(|id| {
                        let h = handler::<(), ()>(conn, id, || ());
                        Rc::new(move || h(&())) as _
                    }),
                    asset: asset.map(WireAsset::interned),
                    srcset: srcset.map(|v| value(conn, v)),
                    loading,
                    fetch_priority,
                    size: size.map(|v| value(conn, v)),
                    style,
                    a11y,
                    ref_fill: fill_handle(conn, fill, Held::Image),
                }),
                Vec::new(),
            )
        }
        Node::Icon { common, data, color, stroke, draw_in } => {
            let (test_id, style, a11y, fill) = self::common(conn, common);
            runtime_scene::item(
                PrimCell::new(IconPrim {
                    test_id,
                    data: value_with(conn, data, intern_icon, blank_icon),
                    color: color.map(|v| value_with(conn, v, |c| c, || runtime_shared::Color(String::new()))),
                    stroke: stroke.map(|v| value(conn, v)),
                    draw_in,
                    style,
                    a11y,
                    ref_fill: fill_handle(conn, fill, Held::Icon),
                }),
                Vec::new(),
            )
        }
        Node::Link { common, url, route, external, target, anchor, on_activate, children } => {
            let (test_id, style, a11y, fill) = self::common(conn, common);
            runtime_scene::item(
                PrimCell::new(LinkPrim {
                    test_id,
                    url: value(conn, url),
                    external,
                    target: value(conn, target),
                    on_activate: on_activate.map(|id| fire(conn, id)),
                    route_link: route.map(|name| RouteLink {
                        name: intern(&name),
                        make_params: Rc::new(|| Box::new(ParamsFromUrl) as Box<dyn std::any::Any>),
                    }),
                    anchor: anchor.map(|v| value(conn, v)),
                    style,
                    a11y,
                    ref_fill: fill_handle(conn, fill, Held::Link),
                }),
                build_all(conn, children)?,
            )
        }
        Node::Toggle { common, value: v, on_change, disabled } => {
            let (test_id, style, a11y, fill) = self::common(conn, common);
            let h = handler::<bool, ()>(conn, on_change, || ());
            runtime_scene::item(
                PrimCell::new(TogglePrim {
                    test_id,
                    value: value(conn, v),
                    on_change: Rc::new(move |b: bool| h(&b)),
                    disabled: disabled.map(|d| value(conn, d)),
                    style,
                    a11y,
                    ref_fill: fill_handle(conn, fill, Held::Toggle),
                }),
                Vec::new(),
            )
        }
        Node::Slider { common, value: v, on_change, min, max, step, disabled } => {
            let (test_id, style, a11y, fill) = self::common(conn, common);
            let h = handler::<f32, ()>(conn, on_change, || ());
            runtime_scene::item(
                PrimCell::new(SliderPrim {
                    test_id,
                    value: value(conn, v),
                    on_change: Rc::new(move |x: f32| h(&x)),
                    min: value(conn, min),
                    max: value(conn, max),
                    step: step.map(|v| value(conn, v)),
                    disabled: disabled.map(|d| value(conn, d)),
                    style,
                    a11y,
                    ref_fill: fill_handle(conn, fill, Held::Slider),
                }),
                Vec::new(),
            )
        }
        Node::ActivityIndicator { common, size, color } => {
            let (test_id, style, a11y, fill) = self::common(conn, common);
            runtime_scene::item(
                PrimCell::new(ActivityIndicatorPrim {
                    test_id,
                    size: value_with(conn, size, |s| s, || {
                        runtime_shared::primitives::activity_indicator::ActivityIndicatorSize::Small
                    }),
                    color: color.map(|v| value_with(conn, v, |c| c, || runtime_shared::Color(String::new()))),
                    style,
                    a11y,
                    ref_fill: fill_handle(conn, fill, Held::ActivityIndicator),
                }),
                Vec::new(),
            )
        }
        Node::TextInput { common, value: v, on_change, on_key_down, on_blur, on_focus, on_paste, placeholder, secure, keyboard, content_sensitivity, return_key, placeholder_color, disabled } => {
            let (test_id, style, a11y, fill) = self::common(conn, common);
            let change = handler::<String, ()>(conn, on_change, || ());
            runtime_scene::item(
                PrimCell::new(TextInputPrim {
                    test_id,
                    value: value(conn, v),
                    on_change: Rc::new(move |t: String| change(&t)),
                    on_key_down: on_key_down.map(|id| Rc::new(handler(conn, id, || KeyOutcome::Default)) as _),
                    on_blur: on_blur.map(|id| {
                        let h = handler::<(), BlurOutcome>(conn, id, || BlurOutcome::Allow);
                        Rc::new(move || h(&())) as _
                    }),
                    on_focus: on_focus.map(|id| {
                        let h = handler::<bool, ()>(conn, id, || ());
                        Rc::new(move |f: bool| h(&f)) as _
                    }),
                    on_paste: on_paste.map(|id| paste_handler(conn, id)),
                    placeholder: value(conn, placeholder),
                    secure: value(conn, secure),
                    keyboard: value(conn, keyboard),
                    content_sensitivity: value(conn, content_sensitivity),
                    return_key: value(conn, return_key),
                    placeholder_color: value(conn, placeholder_color),
                    // A bundle's `autofocus` arrives as a `focus()` handle
                    // call after the fill (`bundle::autofocus_fill`), not as
                    // a field — the app mounts it unfocused.
                    autofocus: false,
                    disabled: disabled.map(|d| value(conn, d)),
                    style,
                    a11y,
                    ref_fill: fill_handle(conn, fill, Held::TextInput),
                }),
                Vec::new(),
            )
        }
        Node::TextArea { common, value: v, on_change, on_key_down, on_selection_change, on_paste, placeholder, placeholder_color, wrap, min_rows, max_rows, return_key, disabled } => {
            let (test_id, style, a11y, fill) = self::common(conn, common);
            let change = handler::<String, ()>(conn, on_change, || ());
            runtime_scene::item(
                PrimCell::new(TextAreaPrim {
                    test_id,
                    value: value(conn, v),
                    on_change: Rc::new(move |t: String| change(&t)),
                    on_key_down: on_key_down.map(|id| Rc::new(handler(conn, id, || KeyOutcome::Default)) as _),
                    on_selection_change: on_selection_change.map(|id| {
                        let f = handler::<std::ops::Range<usize>, ()>(conn, id, || ());
                        Rc::new(move |r: std::ops::Range<usize>| f(&r)) as runtime_shared::SelectionChangeHandler
                    }),
                    on_paste: on_paste.map(|id| paste_handler(conn, id)),
                    placeholder: value(conn, placeholder),
                    placeholder_color: value(conn, placeholder_color),
                    wrap: value(conn, wrap),
                    min_rows: min_rows.map(|v| value(conn, v)),
                    max_rows: max_rows.map(|v| value(conn, v)),
                    return_key: value(conn, return_key),
                    autofocus: false,
                    disabled: disabled.map(|d| value(conn, d)),
                    style,
                    a11y,
                    ref_fill: fill_handle(conn, fill, Held::TextArea),
                }),
                Vec::new(),
            )
        }
        Node::ScrollView {
            common,
            axis,
            on_scroll,
            on_end_reached,
            end_reached_threshold,
            safe_area,
            bounces,
            always_bounce,
            scroll_padding_top,
            children,
        } => {
            let (test_id, style, a11y, fill) = self::common(conn, common);
            runtime_scene::item(
                PrimCell::new(ScrollViewPrim {
                    test_id,
                    axis,
                    on_scroll: on_scroll.map(|id| {
                        let h = handler::<(f32, f32), ()>(conn, id, || ());
                        Rc::new(move |x: f32, y: f32| h(&(x, y))) as _
                    }),
                    on_end_reached: on_end_reached.map(|id| fire(conn, id)),
                    end_reached_threshold: value(conn, end_reached_threshold),
                    safe_area: safe_area.map(|v| value_with(conn, v, SafeAreaSides, SafeAreaSides::default)),
                    bounces: bounces.map(|v| value(conn, v)),
                    always_bounce: always_bounce.map(|v| value(conn, v)),
                    scroll_padding_top: scroll_padding_top.map(|v| value(conn, v)),
                    style,
                    a11y,
                    ref_fill: fill_handle(conn, fill, Held::ScrollView),
                }),
                build_all(conn, children)?,
            )
        }
        Node::Repeat { count, row } => {
            let row = render_with::<usize>(conn, row);
            runtime_scene::many(PrimCell::new(RepeatPrim { count, row_builder: Box::new(move |i| row(&i)) }))
        }
        Node::Presence { test_id, a11y: a, fill, child, present, enter, exit } => {
            let (c, child) = (conn.clone(), cb(conn, child));
            let present = cb(conn, present);
            runtime_scene::item(
                PrimCell::new(PresencePrim {
                    test_id: test_id.map(Into::into),
                    child: Box::new(move || child.call(&[]).map_or_else(nothing, |bytes| subtree(&c, &bytes))),
                    present: Rc::new(move || present.get::<bool>(&[]).unwrap_or(false)),
                    enter: enter.map(|v| value_with(conn, v, |a| a, no_anim)),
                    exit: exit.map(|v| value_with(conn, v, |a| a, no_anim)),
                    a11y: a.map(|a| a11y_prop(conn, *a)).unwrap_or_default(),
                    ref_fill: fill_handle(conn, fill, Held::Presence),
                }),
                Vec::new(),
            )
        }
        Node::Portal { target, fill, on_dismiss, on_back, trap_focus, style: st, a11y: a, children } => {
            runtime_scene::item(
                PrimCell::new(PortalPrim {
                    target: portal_target(conn, target),
                    on_dismiss: on_dismiss.map(|id| fire(conn, id)),
                    on_back: on_back.map(|id| fire(conn, id)),
                    trap_focus: value(conn, trap_focus),
                    style: st.map(|st| style(conn, *st)),
                    a11y: a.map(|a| a11y_prop(conn, *a)).unwrap_or_default(),
                    ref_fill: fill_handle(conn, fill, Held::Portal),
                }),
                build_all(conn, children)?,
            )
        }
        Node::Virtualizer {
            common,
            item_count,
            item_key,
            measured,
            item_size,
            render_item,
            item_diff,
            overscan,
            layout,
            lanes,
            main_spacing,
            cross_spacing,
            on_scroll,
            on_end_reached,
            end_reached_threshold,
            safe_area,
            anchor,
            on_start_reached,
            start_reached_threshold,
            start_reached_live,
            on_at_end,
            content_inset_start,
            content_inset_end,
        } => {
            use runtime_shared::primitives::virtualizer::{ItemDiff, ItemSize};
            let (test_id, style, a11y, fill) = self::common(conn, common);
            let count = handler::<(), usize>(conn, item_count, || 0);
            let key = handler::<usize, u64>(conn, item_key, || 0);
            let size: Rc<dyn Fn(usize) -> f32> = {
                let h = handler::<usize, f32>(conn, item_size, || 0.0);
                Rc::new(move |i| h(&i))
            };
            let render = render_with::<usize>(conn, render_item);
            runtime_scene::item(
                PrimCell::new(VirtualizerPrim {
                    item_count: Box::new(move || count(&())),
                    item_key: Box::new(move |i| key(&i)),
                    item_size: if measured { ItemSize::Measured(size) } else { ItemSize::Known(size) },
                    render_item: Rc::new(move |i| render(&i)),
                    item_diff: item_diff.map(|(capture, differs)| {
                        let c = conn.clone();
                        let capture = handler::<usize, Option<Cb>>(conn, capture, || None);
                        let differs = handler::<(Cb, usize), bool>(conn, differs, || false);
                        ItemDiff {
                            capture: Rc::new(move |i| {
                                capture(&i).map(|id| Box::new(ItemRef(CbRef::new(id, c.clone()))) as Box<dyn std::any::Any>)
                            }),
                            differs: Rc::new(move |snap, i| match snap.downcast_ref::<ItemRef>() {
                                Some(snap) => differs(&(snap.0.id, i)),
                                None => true,
                            }),
                        }
                    }),
                    overscan: value(conn, overscan),
                    layout,
                    lanes: lanes.map(|v| {
                        value_with(conn, v, |l| l, || runtime_shared::primitives::virtualizer::Lanes::Fixed(1))
                    }),
                    main_spacing: main_spacing.map(|v| value(conn, v)),
                    cross_spacing: cross_spacing.map(|v| value(conn, v)),
                    start_reached_threshold: start_reached_live.map(|v| value(conn, v)),
                    style,
                    a11y,
                    test_id,
                    ref_fill: fill_handle(conn, fill, Held::Virtualizer),
                    on_scroll: on_scroll.map(|id| {
                        let h = handler::<(f32, f32), ()>(conn, id, || ());
                        Rc::new(move |x: f32, y: f32| h(&(x, y))) as _
                    }),
                    on_end_reached: on_end_reached.map(|id| fire(conn, id)),
                    end_reached_threshold: value(conn, end_reached_threshold),
                    safe_area: safe_area.map(|v| value_with(conn, v, SafeAreaSides, SafeAreaSides::default)),
                    content_inset_start: content_inset_start.map(|v| value(conn, v)),
                    content_inset_end: content_inset_end.map(|v| value(conn, v)),
                    anchor: runtime_shared::primitives::virtualizer_anchor::VirtualizerAnchor {
                        anchor,
                        on_start_reached: on_start_reached.map(|id| fire(conn, id)),
                        start_reached_threshold,
                        on_at_end: on_at_end.map(|id| {
                            let h = handler::<bool, ()>(conn, id, || ());
                            Rc::new(move |v: bool| h(&v)) as _
                        }),
                    },
                }),
                Vec::new(),
            )
        }
        Node::VirtualGrid { common, col_count, row_count, col_width, row_height, cell_key, render_cell, overscan, on_scroll, frozen } => {
            let (_, style, a11y, fill) = self::common(conn, common);
            let cols = handler::<(), usize>(conn, col_count, || 0);
            let rows = handler::<(), usize>(conn, row_count, || 0);
            let cw = handler::<usize, f32>(conn, col_width, || 0.0);
            let rh = handler::<usize, f32>(conn, row_height, || 0.0);
            let key = handler::<(usize, usize), u64>(conn, cell_key, || 0);
            let render = render_with::<(usize, usize)>(conn, render_cell);
            runtime_scene::item(
                PrimCell::new(VirtualGridPrim {
                    col_count: Box::new(move || cols(&())),
                    row_count: Box::new(move || rows(&())),
                    col_width: Rc::new(move |i| cw(&i)),
                    row_height: Rc::new(move |i| rh(&i)),
                    cell_key: Rc::new(move |r, c| key(&(r, c))),
                    render_cell: Rc::new(move |r, c| render(&(r, c))),
                    overscan,
                    style,
                    a11y: (*a11y).clone(),
                    ref_fill: fill_handle(conn, fill, Held::VirtualGrid),
                    on_scroll: on_scroll.map(|id| {
                        let h = handler::<(f32, f32), ()>(conn, id, || ());
                        Rc::new(move |x: f32, y: f32| h(&(x, y))) as _
                    }),
                    frozen,
                    // Remote cells are built bundle-side, position fixed;
                    // the host mounts fresh ones, which renders the same.
                    recycle: None,
                }),
                Vec::new(),
            )
        }
        Node::StackNavigator {
            config,
            layout,
            retention,
            style: st,
            a11y: a,
            on_handle,
            nav_label,
            scroll_restoration,
            presenters,
            presentations,
            default_detail,
            screen_behavior,
        } => {
            let layout = layout.map(|id| {
                let render = render_with::<Option<WireStackNav>>(conn, id);
                Rc::new(move || {
                    // The app's `StackNav` (provided by the navigator around
                    // this call), exported for the bundle's layout to read.
                    let mut keep: Vec<Box<dyn std::any::Any>> = Vec::new();
                    let nav = runtime_world::inject::<StackNav>().map(|n| export_stack_nav(&n, &mut keep));
                    keeping(render(&nav), keep)
                }) as Rc<dyn Fn() -> Element>
            });
            runtime_scene::item(
                PrimCell::new(StackNavigatorPrim {
                    config: nav_config(conn, config),
                    layout,
                    retention,
                    screen_behavior: screen_behavior.map(|id| screen_behaviors(conn, id)),
                    presentations: remote_presentations(conn, presenters, presentations),
                    default_detail: default_detail.map(|d| DefaultDetail {
                        route: intern(&d.route),
                        url: d.url,
                        push_when_narrowed: d.push_when_narrowed,
                        back_leaves: d.back_leaves,
                        fold_own_link: d.fold_own_link,
                        in_fragment: d.in_fragment,
                    }),
                    // The options live in the bundle, and so does the one
                    // reader of the header: the presenter (`WirePresented`).
                    screen_header: None,
                    style: st.map(|s| style(conn, *s)),
                    a11y: a.map(|a| a11y(conn, *a)).unwrap_or_default(),
                    on_handle: fill_handle(conn, on_handle, Held::Nav),
                    nav_label: nav_label.as_deref().map(intern),
                    scroll_restoration,
                }),
                Vec::new(),
            )
        }
        Node::SwapNavigator { config, layout, mount_policy, select_args, style: st, a11y: a, on_handle, nav_label, back_history, scroll_restoration } => {
            let layout = layout.map(|id| {
                let render = render_with::<Option<WireSwapNav>>(conn, id);
                Rc::new(move || {
                    let mut keep: Vec<Box<dyn std::any::Any>> = Vec::new();
                    let nav = runtime_world::inject::<SwapNav>().map(|n| export_swap_nav(&n, &mut keep));
                    keeping(render(&nav), keep)
                }) as Rc<dyn Fn() -> Element>
            });
            let select_args = select_args
                .into_iter()
                .map(|(route, id)| {
                    let (c, h) = (conn.clone(), handler::<(), Option<(String, Cb)>>(conn, id, || None));
                    let args: SelectArgs = Rc::new(move || {
                        h(&()).map(|(url, item)| (url, Box::new(ItemRef(CbRef::new(item, c.clone()))) as Box<dyn std::any::Any>))
                    });
                    (intern(&route), args)
                })
                .collect();
            runtime_scene::item(
                PrimCell::new(SwapNavigatorPrim {
                    config: nav_config(conn, config),
                    layout,
                    mount_policy,
                    select_args,
                    style: st.map(|s| style(conn, *s)),
                    a11y: a.map(|a| a11y(conn, *a)).unwrap_or_default(),
                    on_handle: fill_handle(conn, on_handle, Held::Nav),
                    nav_label: nav_label.as_deref().map(intern),
                    back_history,
                    scroll_restoration,
                }),
                Vec::new(),
            )
        }
        Node::App { id } => match super::handles::held_element(id) {
            Some(build) => build(),
            // The stack that held it is gone, with the surface or layout
            // this tree was for.
            None => nothing(),
        },
        Node::NavigatorOutlet { style: st, a11y: a } => runtime_scene::item(
            PrimCell::new(NavigatorOutletPrim {
                style: st.map(|s| style(conn, *s)),
                a11y: a.map(|a| a11y(conn, *a)).unwrap_or_default(),
                surface: None,
            }),
            Vec::new(),
        ),
        Node::Fragment(children) => runtime_scene::fragment(build_all(conn, children)?),
        Node::Dyn { build } => {
            let (c, b) = (conn.clone(), cb(conn, build));
            dyn_element(move || b.call(&[]).map_or_else(nothing, |bytes| subtree(&c, &bytes)))
        }
        Node::Guarded { changed, build } => {
            let changed = cb(conn, changed);
            let (c, b) = (conn.clone(), cb(conn, build));
            dyn_guarded(
                move || changed.get::<bool>(&[]).unwrap_or(false),
                move || b.call(&[]).map_or_else(nothing, |bytes| subtree(&c, &bytes)),
            )
        }
        Node::Keyed { items, render } => keyed(conn, cb(conn, items), cb(conn, render)),
        Node::Owned { scope, element } => {
            // Claimed first: if its tree fails, dropping it frees the scope.
            CLAIMS.with(|c| {
                if let Some(top) = c.borrow_mut().last_mut() {
                    top.scopes.push(scope);
                }
            });
            let owned = runtime_world::remote::claim_scope(scope);
            runtime_scene::owned(build(conn, *element)?, owned)
        }
        Node::Import { name, props, children } => {
            if conn.sandbox.as_ref().is_some_and(|s| !s.components.contains(&name)) {
                return Err(DecodeError::Denied(name));
            }
            let children = build_all(conn, children)?;
            match IMPORTS.with(|m| m.borrow().get(name.as_str()).cloned()) {
                Some(f) => f(&props, children).map_err(|reason| DecodeError::BadProps { name, reason })?,
                // Every component not marked `remote` is assumed to be in
                // this binary: its `#[component]` registered it.
                None => {
                    let app = app_component(&name).ok_or_else(|| DecodeError::MissingImport(name.clone()))?;
                    let cx = ImportCx(conn.clone());
                    let mut input = &props[..];
                    (app.build)(&mut input, &cx).map_err(|reason| DecodeError::BadProps { name, reason })?
                }
            }
        }
    })
}

fn build_all(conn: &Rc<Conn>, nodes: Vec<Node>) -> Result<Vec<Element>, DecodeError> {
    nodes.into_iter().map(|n| build(conn, n)).collect()
}

/// A keyed row's item as the scene holds it: the bundle keeps the real
/// item. `render` moves the item out of the bundle's entry but leaves the
/// entry, so this copy's release on drop always balances — for a rendered
/// row it frees the emptied entry, for a row the scene dropped unrendered
/// it frees the item itself.
struct ItemRef(CbRef);

/// A bundle's keyed list. Two rows with one key would reach the scene's
/// duplicate-key panic, which is for the app's own code: the app must not
/// crash on a list it did not compile. So the bundle is stopped
/// (`Link::fail`) and the list keeps the first row of each key until the
/// bundle's components are replaced.
fn keyed(conn: &Rc<Conn>, items: Rc<CbRef>, render: Rc<CbRef>) -> Element {
    let c = conn.clone();
    let rc = conn.clone();
    Element::Keyed {
        items: Box::new(move || {
            let rows: Vec<(WireKey, Cb)> = items.get(&[]).unwrap_or_default();
            // Wrapped first, so a dropped duplicate releases its item.
            let rows: Vec<(runtime_scene::Key, ItemRef)> =
                rows.into_iter().map(|(key, id)| (key.into(), ItemRef(CbRef::new(id, c.clone())))).collect();
            let first: Vec<bool> = {
                let mut seen = std::collections::HashSet::with_capacity(rows.len());
                rows.iter().map(|(key, _)| seen.insert(key)).collect()
            };
            if let Some(((key, _), _)) = rows.iter().zip(&first).find(|(_, first)| !**first) {
                c.link.fail(format!("remote codec: keyed list sent duplicate key {key:?}; every item needs a unique key"));
            }
            rows.into_iter()
                .zip(first)
                .filter(|(_, first)| *first)
                .map(|((key, item), _)| (key, Box::new(item) as Box<dyn std::any::Any>))
                .collect()
        }),
        render: Box::new(move |item| {
            let item = item.downcast::<ItemRef>().expect("remote codec: keyed render got a foreign item");
            render.call(&to_bytes(&item.0.id)).map_or_else(nothing, |bytes| subtree(&rc, &bytes))
        }),
    }
}

fn fire(conn: &Rc<Conn>, id: Cb) -> Rc<dyn Fn()> {
    let r = cb(conn, id);
    Rc::new(move || {
        r.call(&[]);
    })
}

fn value<T: DeserializeOwned + Default + 'static>(conn: &Rc<Conn>, v: Val<T>) -> Value<T> {
    value_with(conn, v, |v| v, T::default)
}

/// A `Value<T>` that crossed as `W`; `fallback` when a stopped bundle's
/// getter has no last value.
fn value_with<W: DeserializeOwned + 'static, T: 'static>(
    conn: &Rc<Conn>,
    v: Val<W>,
    map: fn(W) -> T,
    fallback: fn() -> T,
) -> Value<T> {
    match v {
        Val::Const(v) => Value::Const(map(v)),
        Val::Dyn(id) => {
            let r = cb(conn, id);
            Value::Dyn(Box::new(move || r.get::<W>(&[]).map_or_else(fallback, map)))
        }
    }
}

/// A bundle callback that takes `A` and replies a [`Node`], as a builder:
/// a stopped bundle's builds render nothing.
fn render_with<A: Serialize + 'static>(conn: &Rc<Conn>, id: Cb) -> impl Fn(&A) -> Element {
    let (c, r) = (conn.clone(), cb(conn, id));
    move |a: &A| r.call(&to_bytes(a)).map_or_else(nothing, |bytes| subtree(&c, &bytes))
}

/// An event handler that runs in the bundle: the event crosses encoded,
/// the reply comes back encoded; `fallback` is the reply once the bundle
/// can't be called (it was stopped) — the platform's default behaviour.
fn handler<A: Serialize + 'static, R: DeserializeOwned + 'static>(
    conn: &Rc<Conn>,
    id: Cb,
    fallback: fn() -> R,
) -> impl Fn(&A) -> R {
    let r = cb(conn, id);
    move |event: &A| r.get::<R>(&to_bytes(event)).unwrap_or_else(fallback)
}

/// `on_paste` run in the bundle: the event crosses as a [`WirePaste`],
/// the reply says whether the handler skipped the text (a stopped bundle
/// skips nothing).
fn paste_handler(conn: &Rc<Conn>, id: Cb) -> runtime_shared::PasteHandler {
    let h = handler::<WirePaste, bool>(conn, id, || false);
    Rc::new(move |e: &runtime_shared::PasteEvent| {
        let wire = WirePaste {
            files: e
                .files
                .iter()
                .map(|f| WirePastedFile {
                    name: f.name.clone(),
                    mime: f.mime.clone(),
                    size: f.size,
                    path: f.path.clone(),
                    bytes: f
                        .source
                        .as_ref()
                        .and_then(|s| s.downcast_ref::<runtime_shared::FileBytes>())
                        .map(|b| b.0.as_ref().clone()),
                })
                .collect(),
            has_text: e.has_text(),
        };
        if h(&wire) {
            e.skip_text();
        }
    })
}

fn wire_file_drop(e: &runtime_shared::file_drop::FileDropEvent) -> WireFileDrop {
    use runtime_shared::file_drop::FileDropPhase;
    let phase = match &e.phase {
        FileDropPhase::Entered => WireDropPhase::Entered,
        FileDropPhase::Exited => WireDropPhase::Exited,
        FileDropPhase::Dropped(files) => WireDropPhase::Dropped(
            files
                .iter()
                .map(|f| WireDroppedFile { name: f.name.clone(), mime: f.mime.clone(), size: f.size, path: f.path.clone() })
                .collect(),
        ),
        // `FileDropPhase` is non-exhaustive: a phase added later reaches the
        // bundle as "left", the safe reading for a drag it doesn't know.
        _ => WireDropPhase::Exited,
    };
    WireFileDrop { phase, position: e.position }
}

/// An icon with nothing to draw: a live icon's value once the bundle
/// can't be called.
fn blank_icon() -> runtime_shared::primitives::icon::IconData {
    runtime_shared::primitives::icon::IconData {
        view_box: (0, 0),
        paths: &[],
        fill_rule: runtime_shared::primitives::icon::FillRule::NonZero,
        filled: false,
    }
}

fn action(conn: &Rc<Conn>, a: WireAction) -> Action {
    let initial = runtime_shared::__serde_json::from_str(&a.initial).unwrap_or_else(|e| {
        conn.link.fail(format!("remote codec: action `{}`'s initial values: {e}", a.method));
        Default::default()
    });
    Action {
        method: intern(&a.method),
        inputs: a.inputs,
        initial,
        output: a.output,
        fire: fire(conn, a.fire),
    }
}

fn common(conn: &Rc<Conn>, c: Common) -> (Option<crate::TestId>, Option<StyleProp>, A11yProp, Option<Cb>) {
    (
        c.test_id.map(Into::into),
        c.style.map(|s| style(conn, *s)),
        c.a11y.map_or_else(Default::default, |a| a11y_prop(conn, *a)),
        c.fill,
    )
}

/// A prim's `ref_fill`, decoded: when the backend fills the ref, hold the
/// real handle for the bundle (`handles::hold`) and send the bundle its id.
/// The bundle's fill callback is released with this closure — after the
/// call, or unrun if the prim never mounts.
fn fill_handle<H: 'static>(
    conn: &Rc<Conn>,
    fill: Option<Cb>,
    wrap: fn(H) -> super::handles::Held,
) -> Option<Box<dyn FnOnce(H)>> {
    let (c, r, bundle) = (Rc::downgrade(conn), cb(conn, fill?), conn.link.bundle());
    Some(Box::new(move |h: H| {
        let tree: std::rc::Weak<dyn std::any::Any> = c;
        let id = super::handles::hold(wrap(h), tree, bundle);
        // The id, then which handle calls this app answers — so a bundle
        // newer than the app doesn't send one it can't decode.
        r.call(&to_bytes(&(id, super::handles::HANDLE_CALL_LEVEL)));
    }))
}

/// Callback `id` of the tree `conn` (a handle table entry's tree).
pub(crate) fn callback_for(conn: &Rc<dyn std::any::Any>, id: Cb) -> CallbackRef {
    let conn = conn.clone().downcast::<Conn>().unwrap_or_else(|_| panic!("remote codec: a handle's tree is not a Conn"));
    CallbackRef(cb(&conn, id))
}

/// [`a11y`] for a prim, whose props may be live: each change replaces the
/// bag, keeping the actions it crossed with.
fn a11y_prop(conn: &Rc<Conn>, mut a: A11y) -> A11yProp {
    let live = a.live.take();
    let mut prop = A11yProp::from(a11y(conn, a));
    if let Some(id) = live {
        let r = cb(conn, id);
        let fallback = prop.base.clone();
        prop.set(
            Value::Dyn(Box::new(move || {
                r.get::<A11y>(&[]).map_or_else(|| fallback.clone(), plain_a11y)
            })),
            |props, mut now| {
                now.actions = std::mem::take(&mut props.actions);
                *props = now;
            },
        );
    }
    prop
}

/// The wire bag without its actions.
fn plain_a11y(a: A11y) -> AccessibilityProps {
    AccessibilityProps {
        label: a.label,
        hint: a.hint,
        role: a.role,
        traits: AccessibilityTraits::from_bits_retain(a.traits),
        hidden: a.hidden,
        live_region: a.live_region,
        actions: Vec::new(),
        identifier: a.identifier,
        heading_level: a.heading_level,
    }
}

/// The transition a stopped bundle's live `enter` / `exit` falls back to:
/// none.
fn no_anim() -> runtime_shared::primitives::presence::PresenceAnim {
    runtime_shared::primitives::presence::PresenceAnim {
        state: runtime_shared::primitives::presence::PresenceState::rest(),
        duration_ms: 0,
        easing: runtime_shared::Easing::Linear,
    }
}

/// A portal target, fixed or re-read from the bundle's getter. Each anchor
/// target owns its `rect` callback.
fn portal_target(
    conn: &Rc<Conn>,
    target: Val<WirePortalTarget>,
) -> Value<runtime_shared::primitives::portal::PortalTarget> {
    use runtime_shared::primitives::portal::{PortalTarget, ViewportPlacement};
    fn decode(conn: &Rc<Conn>, target: WirePortalTarget) -> PortalTarget {
        match target {
            WirePortalTarget::Viewport(v) => PortalTarget::Viewport(v),
            WirePortalTarget::Named(n) => PortalTarget::Named(intern(&n)),
            WirePortalTarget::Anchor { rect, side, align, offset, collision_insets: [top, right, bottom, left] } => {
                let rect = handler::<(), Option<runtime_shared::primitives::portal::ViewportRect>>(conn, rect, || None);
                PortalTarget::Anchor {
                    target: runtime_shared::primitives::portal::AnchorTarget::from_fn(move || rect(&())),
                    side,
                    align,
                    offset,
                    collision_insets: runtime_shared::EdgeInsets { top, right, bottom, left },
                }
            }
        }
    }
    match target {
        Val::Const(t) => Value::Const(decode(conn, t)),
        Val::Dyn(id) => {
            let (c, r) = (conn.clone(), cb(conn, id));
            Value::Dyn(Box::new(move || match r.get::<WirePortalTarget>(&[]) {
                Some(t) => decode(&c, t),
                // A stopped bundle: the portal is about to go with it.
                None => PortalTarget::Viewport(ViewportPlacement::Center),
            }))
        }
    }
}

fn a11y(conn: &Rc<Conn>, a: A11y) -> AccessibilityProps {
    AccessibilityProps {
        label: a.label,
        hint: a.hint,
        role: a.role,
        traits: AccessibilityTraits::from_bits_retain(a.traits),
        hidden: a.hidden,
        live_region: a.live_region,
        actions: a.actions.into_iter().map(|(name, id)| AccessibilityAction { name, handler: fire(conn, id) }).collect(),
        identifier: a.identifier,
        heading_level: a.heading_level,
    }
}

fn style(conn: &Rc<Conn>, s: Style) -> StyleProp {
    match s {
        Style::Rules(rules) => StyleProp::Static(Rc::new(rules)),
        Style::Dynamic(id) => {
            let r = cb(conn, id);
            StyleProp::Dynamic(Box::new(move || Rc::new(r.get::<StyleRules>(&[]).unwrap_or_default())))
        }
        Style::Sheet(app) => StyleProp::Sheet(Box::new(application(conn, app))),
        Style::SheetDynamic(id) => {
            let (c, r) = (conn.clone(), cb(conn, id));
            StyleProp::SheetDynamic(Box::new(move || match r.get::<App>(&[]) {
                Some(app) => application(&c, app),
                None => StyleApplication::new(Rc::new(StyleSheet::new(|_| StyleRules::default()))),
            }))
        }
    }
}

fn application(conn: &Rc<Conn>, app: App) -> StyleApplication {
    let mut out = StyleApplication::new(sheet(conn, app.sheet));
    out.variants = app.variants;
    if let Some(rules) = app.overrides {
        out = out.with_overrides(rules);
    }
    if let Some(rules) = app.inline {
        out = out.with_inline(rules);
    }
    if let Some((key, id)) = app.computed {
        let r = cb(conn, id);
        out = out.with_computed(key, move || r.get::<StyleRules>(&[]).unwrap_or_default());
    }
    out
}

/// The host proxy for bundle sheet `r.id`: the live one if the host still
/// holds it (this crossing's copy of the id is released at once — the
/// proxy already holds one), else a new proxy that owns this copy.
fn sheet(conn: &Rc<Conn>, r: SheetRef) -> Rc<StyleSheet> {
    if let Some(live) = conn.sheets.borrow().get(&r.id).and_then(Weak::upgrade) {
        claim(r.id);
        conn.link.release(r.id);
        return live;
    }
    let eval = cb(conn, r.id);
    let sheet = Rc::new(StyleSheet::from_shape(
        &r.shape,
        Rc::new(move |part: &SheetPart, variants: &VariantSet| {
            eval.get::<StyleRules>(&to_bytes(&(part, variants))).unwrap_or_default()
        }),
    ));
    conn.sheets.borrow_mut().insert(r.id, Rc::downgrade(&sheet));
    sheet
}

/// A route name, interned (`NavCommand` / `RouteLink` names are
/// `&'static str`).
pub(crate) fn intern_name(s: &str) -> &'static str {
    intern(s)
}

// ---------------------------------------------------------------------------
// App components exported to bundles
// ---------------------------------------------------------------------------

type ImportFn = Rc<dyn Fn(&[u8], Vec<Element>) -> Result<Element, String>>;

runtime_tls::thread_local! {
    static IMPORTS: RefCell<HashMap<String, ImportFn>> = RefCell::new(HashMap::new());
}

/// Export app component `name` to bundles: a bundle's
/// `remote::bundle::import(name, &props, children)` builds `render(props,
/// children)` here. Props cross serialized, so `P` must decode from what
/// the bundle's props type serializes to — in practice one shared type.
pub fn register_import<P: DeserializeOwned + 'static>(
    name: &str,
    render: impl Fn(P, Vec<Element>) -> Element + 'static,
) {
    let f: ImportFn = Rc::new(move |bytes, children| {
        let props: P = from_bytes(bytes).map_err(|e| e.to_string())?;
        Ok(render(props, children))
    });
    IMPORTS.with(|m| m.borrow_mut().insert(name.to_owned(), f));
}

/// The names of the app components exported to bundles.
pub fn exported_imports() -> Vec<String> {
    IMPORTS.with(|m| m.borrow().keys().cloned().collect())
}

/// Encode a value the way the codec does — for a host building props to
/// hand a bundle's mount export.
pub fn encode_value<T: Serialize + ?Sized>(v: &T) -> Vec<u8> {
    to_bytes(v)
}

// ---------------------------------------------------------------------------
// `#[component(remote)]` on the app side
// ---------------------------------------------------------------------------

/// What a remote component's props keep alive for as long as it is mounted
/// (the export guards of signals it was handed).
pub type Keep = Vec<Box<dyn std::any::Any>>;

/// Where `#[component(remote)]` components come from: the app installs one
/// (`remote_host::remote::install`) before mounting any.
pub trait Loader: 'static {
    /// A number that changes when the bundle is replaced. Read TRACKED by
    /// every mounted remote component, so a reload remounts them.
    fn generation(&self) -> u64;
    /// The generation `component`'s mount follows: a loader holding several
    /// bundles bumps only the one a replaced bundle served, so replacing
    /// one bundle leaves the others' components (and their state) alone.
    /// Read TRACKED, like [`generation`](Self::generation).
    fn generation_of(&self, component: &str) -> u64 {
        let _ = component;
        self.generation()
    }
    /// Mount component `component` (its `#[component(remote)]` fn, as
    /// `module_path::Name`) with its encoded props. An `Err` is shown in the
    /// component's place.
    fn mount(&self, component: &str, args: &[u8]) -> Result<Element, String>;
}

runtime_tls::thread_local! {
    static LOADER: RefCell<Option<Rc<dyn Loader>>> = const { RefCell::new(None) };
}

/// Install the app's remote component loader.
pub fn install_loader(loader: Rc<dyn Loader>) {
    LOADER.with(|l| *l.borrow_mut() = Some(loader));
    export_contexts();
}

runtime_tls::thread_local! {
    static EXPORTED_CONTEXTS: RefCell<Option<Vec<Box<dyn std::any::Any>>>> = const { RefCell::new(None) };
}

/// Offer every `#[remote_context]` type to bundles (once per thread; the
/// remote loader's install does it). Undeclared context stays invisible.
pub fn export_contexts() {
    EXPORTED_CONTEXTS.with(|e| {
        let mut e = e.borrow_mut();
        if e.is_none() {
            *e = Some(super::table::contexts().into_iter().map(|c| (c.export)()).collect());
        }
    });
}

/// The context types changed (a component table installed on wasm32): if
/// they were already offered, withdraw the old set and offer the new one.
#[cfg(target_arch = "wasm32")]
pub(crate) fn reexport_contexts() {
    let old = EXPORTED_CONTEXTS.with(|e| e.borrow_mut().take());
    if old.is_some() {
        drop(old);
        export_contexts();
    }
}

/// The app-side body of a `#[component(remote)]` component (macro-emitted):
/// send the props, then mount the component from the installed loader —
/// again whenever the loader's bundle is replaced.
#[doc(hidden)]
pub fn __mount_remote(
    component: &'static str,
    path: &'static str,
    send: impl FnOnce(&mut Vec<u8>, &mut Keep),
) -> Element {
    let mut args = Vec::new();
    let mut keep = Keep::new();
    send(&mut args, &mut keep);
    // The exports live exactly as long as this component's scope.
    runtime_world::on_scope_drop(move || drop(keep));
    let loader = LOADER.with(|l| l.borrow().clone()).unwrap_or_else(|| {
        panic!(
            "remote component `{component}` mounted, but this app installed no remote loader \
             (`remote_host::remote::install`)"
        )
    });
    let select = loader.clone();
    runtime_scene::dyn_keyed(
        move || select.generation_of(path),
        move |_| match loader.mount(path, &args) {
            Ok(element) => element,
            Err(msg) => crate::builders::text().content(format!("⚠ remote component `{component}`: {msg}")).build(),
        },
    )
}

// ---------------------------------------------------------------------------
// The app's components, as bundles import them
// ---------------------------------------------------------------------------

/// One app component bundles may use: every `#[component]` not marked
/// `remote` registers one in a native app build with `remote` on
/// (`crate::__remote_app_component!`).
pub struct AppComponent {
    /// `module_path::Name` — what the bundle's stub asks for.
    pub name: &'static str,
    /// Decode the props (`ImportArg`) and build the component.
    pub build: fn(&mut &[u8], &ImportCx) -> Result<Element, String>,
    /// Each prop's name and [shape](super::shape).
    pub props: fn() -> Vec<(&'static str, String)>,
    /// What in its props can't cross from a bundle ([`super::CrossCheck`]):
    /// empty when every prop type crosses.
    pub uncrossable: fn() -> Vec<String>,
}

/// Filled at link time: no startup work, and nothing in apps without
/// `remote`. Native builds only; read through [`super::table`], which
/// covers wasm32 too.
#[cfg(not(target_arch = "wasm32"))]
#[linkme::distributed_slice]
pub static APP_COMPONENTS: [AppComponent];

fn app_component(name: &str) -> Option<&'static AppComponent> {
    super::table::app_component(name)
}

/// A remote component the app mounts from a bundle: every
/// `#[component(remote)]` in a native app build registers one
/// (`crate::__remote_mount_entry!`).
pub struct RemoteMount {
    /// `module_path::Name` — the bundle's mount export.
    pub name: &'static str,
    /// Each parameter's name and [shape](super::shape), in the order the
    /// app sends them.
    pub params: fn() -> Vec<(&'static str, String)>,
}

/// Native builds only (see [`super::table::remote_mounts`]).
#[cfg(not(target_arch = "wasm32"))]
#[linkme::distributed_slice]
pub static REMOTE_MOUNTS: [RemoteMount];

/// The names of the app components bundles may import.
pub fn app_component_names() -> Vec<&'static str> {
    super::table::app_components().into_iter().map(|c| c.name).collect()
}

/// Every app component with a prop type that can't cross from a bundle,
/// and what can't. A prop that can't cross only fails when a bundle sets
/// it, so a test asserting this is empty (for a component library's
/// prefix) is what catches a new prop type before a bundle does.
pub fn uncrossable_app_props() -> Vec<(&'static str, Vec<String>)> {
    let mut out: Vec<_> = super::table::app_components()
        .into_iter()
        .filter_map(|c| {
            let failed = (c.uncrossable)();
            (!failed.is_empty()).then_some((c.name, failed))
        })
        .collect();
    out.sort_by_key(|(name, _)| *name);
    out
}

/// What an imported component's props decode against: the bundle they came
/// from.
#[derive(Clone)]
pub struct ImportCx(Rc<Conn>);

impl ImportCx {
    pub(crate) fn build(&self, node: Node) -> Result<Element, String> {
        build(&self.0, node).map_err(|e| e.to_string())
    }
    /// A tree the bundle replied later (a render slot's): see [`subtree`].
    pub(crate) fn subtree(&self, bytes: &[u8]) -> Element {
        subtree(&self.0, bytes)
    }
    /// See [`Link::fail`].
    pub(crate) fn fail(&self, msg: String) {
        self.0.link.fail(msg)
    }
    pub(crate) fn callback(&self, id: Cb) -> CallbackRef {
        CallbackRef(cb(&self.0, id))
    }
    /// A bundle's paste handler, as the primitives' `on_paste` decodes it.
    pub(crate) fn paste_handler(&self, id: Cb) -> runtime_shared::PasteHandler {
        paste_handler(&self.0, id)
    }
    pub(crate) fn sheet(&self, r: SheetRef) -> Rc<StyleSheet> {
        sheet(&self.0, r)
    }
    /// Hold `held` for this bundle's tree (it dies with the tree); its id.
    pub(crate) fn hold(&self, held: super::handles::Held) -> u32 {
        let tree: std::rc::Weak<dyn std::any::Any> = Rc::downgrade(&self.0) as std::rc::Weak<Conn>;
        super::handles::hold(held, tree, self.0.link.bundle())
    }
}

/// A bundle callback a decoded prop holds.
pub(crate) struct CallbackRef(Rc<CbRef>);

impl CallbackRef {
    /// `None` when the bundle can't be called (poisoned or gone).
    pub(crate) fn call(&self, args: &[u8]) -> Option<Vec<u8>> {
        self.0.call(args)
    }
    /// See `CbRef::get_bytes`.
    pub(crate) fn get_bytes(&self, args: &[u8]) -> Option<Vec<u8>> {
        self.0.get_bytes(args)
    }
}

// ---------------------------------------------------------------------------
// Values the app defines natively, crossing by key
// ---------------------------------------------------------------------------

/// One value a bundle may name by key (`__remote_key!`): a tone, a
/// variant — something the app's code defines, with behavior, so it can't
/// cross as data. The bundle sends the key; the app rebuilds its own.
pub struct KeyedEntry {
    pub ty: fn() -> std::any::TypeId,
    pub key: fn() -> &'static str,
    pub make: fn() -> Box<dyn std::any::Any>,
}

/// Every `__remote_key!` in the app. Filled at link time; native builds
/// only (see [`super::table::keyed`]).
#[cfg(not(target_arch = "wasm32"))]
#[linkme::distributed_slice]
pub static KEYED: [KeyedEntry];

/// The app's `T` registered under `key`, if any.
pub fn by_key<T: 'static>(key: &str) -> Option<T> {
    let make = super::table::keyed_make(std::any::TypeId::of::<T>(), key)?;
    Some(*make().downcast::<T>().expect("a keyed entry builds the type it is registered under"))
}

// ---------------------------------------------------------------------------
// Navigators a bundle defines
// ---------------------------------------------------------------------------

/// A bundle screen's chrome options, held bundle-side.
struct OptionsRef(CbRef);

/// The bundle's id for chrome options it built (`nav_codecs::chrome`).
pub(crate) fn options_id(options: &dyn std::any::Any) -> Option<Cb> {
    options.downcast_ref::<OptionsRef>().map(|o| o.0.id)
}

/// A bundle navigator's screens: their typed params are items held in the
/// bundle (`ItemRef` here), made by its `from_segments` and consumed by its
/// `build`.
fn nav_config(conn: &Rc<Conn>, w: WireNavConfig) -> NavConfig {
    let mut screens = HashMap::new();
    for e in w.screens {
        let (c1, c2) = (conn.clone(), conn.clone());
        let build = cb(conn, e.build);
        let from = handler::<HashMap<String, String>, Option<Cb>>(conn, e.from_segments, || None);
        let name = intern(&e.name);
        screens.insert(
            name,
            NavScreenEntry {
                path: intern(&e.path),
                order: e.order,
                build: Rc::new(move |params: Box<dyn std::any::Any>| {
                    // The item (if any) is released after the call, which
                    // consumed it bundle-side.
                    let (wire, item) = match params.downcast::<ItemRef>() {
                        Ok(item) => (WireParams::Item(item.0.id), Some(item)),
                        Err(params) if params.is::<()>() => (WireParams::Unit, None),
                        Err(_) => panic!("remote navigator: screen `{name}` was given params the bundle didn't make"),
                    };
                    let reply = build.call(&to_bytes(&wire));
                    drop(item);
                    match reply {
                        Some(bytes) => match from_bytes::<WireScreen>(&bytes) {
                            Ok(ws) => Screen {
                                element: build_tree(&c1, ws.element).unwrap_or_else(|e| decode_failed(&e)),
                                options: ws.options.map(|id| Rc::new(OptionsRef(CbRef::new(id, c1.clone()))) as Rc<dyn std::any::Any>),
                            },
                            Err(e) => Screen::new(decode_failed(&DecodeError::Malformed(e.to_string()))),
                        },
                        None => Screen::new(nothing()),
                    }
                }),
                from_segments: Rc::new(move |segs: &HashMap<String, String>| {
                    from(segs).map(|id| Box::new(ItemRef(CbRef::new(id, c2.clone()))) as Box<dyn std::any::Any>)
                }),
            },
        );
    }
    NavConfig { initial: intern(&w.initial), initial_path: intern(&w.initial_path), screens }
}

/// A bundle stack's screen behavior: its screens' options live there, so it
/// is asked by their id.
fn screen_behaviors(conn: &Rc<Conn>, id: Cb) -> Rc<dyn Fn(&dyn std::any::Any) -> ScreenBehavior> {
    let ask = handler::<Option<Cb>, Option<(bool, bool)>>(conn, id, || None);
    Rc::new(move |options| match ask(&options_id(options)) {
        Some((back_enabled, fullscreen)) => ScreenBehavior { back_enabled, fullscreen },
        None => ScreenBehavior::default(),
    })
}

/// A bundle stack's presentations, its surfaces drawn by the bundle. A
/// presenter shared by routes there is one presenter here.
fn remote_presentations(
    conn: &Rc<Conn>,
    presenters: Vec<WirePresenter>,
    presentations: Vec<WirePresentation>,
) -> HashMap<&'static str, Presentation> {
    let presenters: Vec<Presenter> = presenters
        .into_iter()
        .map(|w| {
            let render = render_with::<WirePresented>(conn, w.build);
            Presenter::new(move |p: Presented| {
                let mut keep: Vec<Box<dyn std::any::Any>> = Vec::new();
                let wire = export_presented(&p, &mut keep);
                keeping(render(&wire), keep)
            })
            .modal(w.modal)
            .exit_ms(w.exit_ms)
        })
        .collect();
    let at = |index: Option<u32>| index.and_then(|i| presenters.get(i as usize).cloned());
    presentations
        .into_iter()
        .map(|w| {
            let mut presentation = match at(w.wide) {
                Some(wide) => Presentation::adaptive(wide),
                None => Presentation::push(),
            };
            if let Some(compact) = at(w.compact) {
                presentation = presentation.compact(compact);
            }
            if let Some(from) = BREAKPOINTS.get(w.from as usize) {
                presentation = presentation.wide_from(*from);
            }
            if !w.in_fragment {
                presentation = presentation.in_fragment(false);
            }
            (intern(&w.route), presentation)
        })
        .collect()
}

fn export_presented(p: &Presented, keep: &mut Vec<Box<dyn std::any::Any>>) -> WirePresented {
    // The surface hands out read-only signals and a header reader; what
    // crosses is a signal mirroring each.
    fn mirror<T: Clone + PartialEq + 'static>(read: impl Fn() -> T + 'static) -> runtime_world::Signal<T> {
        let signal = runtime_world::signal(runtime_world::untrack(&read));
        let _mirror = runtime_world::effect(move || signal.set(read()));
        signal
    }
    let (open, can_dismiss, depth, keeps_open) = (p.open, p.can_dismiss, p.depth, p.keeps_open);
    let (dismiss, back, screen, chrome) = (p.dismiss.clone(), p.back.clone(), p.clone(), p.clone());
    let (outlet, guard) = super::handles::hold_scoped(Held::Element(Rc::new(move || screen.outlet())));
    keep.push(Box::new(guard));
    WirePresented {
        open: export_handle(mirror(move || open.get()), signal_codec::<bool>(), keep),
        can_dismiss: export_handle(mirror(move || can_dismiss.get()), signal_codec::<bool>(), keep),
        depth: export_handle(mirror(move || depth.get()), signal_codec::<usize>(), keep),
        keeps_open: export_handle(mirror(move || keeps_open.get()), signal_codec::<bool>(), keep),
        chrome: export_handle(mirror(move || chrome.chrome()), nav_codecs::chrome(), keep),
        dismiss: export_action(dismiss, keep),
        back: export_action(back, keep),
        outlet,
        enter: p.enter,
    }
}

/// An app action a bundle may call.
fn export_action(f: Rc<dyn Fn()>, keep: &mut Vec<Box<dyn std::any::Any>>) -> u32 {
    export_call(
        Rc::new(move |_: &[u8]| {
            f();
            Ok(Vec::new())
        }),
        keep,
    )
}

/// `element`, owning `keep` (export guards) for as long as it is mounted.
fn keeping(element: Element, keep: Vec<Box<dyn std::any::Any>>) -> Element {
    let ((), owned) = runtime_world::collect_owned(|| runtime_world::on_scope_drop(move || drop(keep)));
    runtime_scene::owned(element, owned)
}

fn export_handle<T: PartialEq + 'static>(
    s: runtime_world::Signal<T>,
    codec: runtime_world::remote::Codec<T>,
    keep: &mut Vec<Box<dyn std::any::Any>>,
) -> SignalHandle {
    let (h, guard) = runtime_world::remote::export_signal(s, codec);
    keep.push(Box::new(guard));
    h
}

fn export_call(f: Rc<dyn Fn(&[u8]) -> Result<Vec<u8>, String>>, keep: &mut Vec<Box<dyn std::any::Any>>) -> u32 {
    let (id, guard) = super::handles::hold_scoped(Held::Call(f));
    keep.push(Box::new(guard));
    id
}

fn export_stack_nav(n: &StackNav, keep: &mut Vec<Box<dyn std::any::Any>>) -> WireStackNav {
    let pop = n.pop.clone();
    let (presented, guard) = super::handles::hold_scoped(Held::Element(n.presented.clone()));
    keep.push(Box::new(guard));
    WireStackNav {
        presented,
        active_route: export_handle(n.active_route, nav_codecs::route(), keep),
        active_path: export_handle(n.active_path, signal_codec::<String>(), keep),
        query: export_handle(n.query, nav_codecs::query(), keep),
        front_path: export_handle(n.front_path, signal_codec::<String>(), keep),
        depth: export_handle(n.depth, signal_codec::<usize>(), keep),
        can_go_back: export_handle(n.can_go_back, signal_codec::<bool>(), keep),
        screen_chrome: export_handle(n.screen_chrome, nav_codecs::chrome(), keep),
        pop: export_action(pop, keep),
    }
}

fn export_swap_nav(n: &SwapNav, keep: &mut Vec<Box<dyn std::any::Any>>) -> WireSwapNav {
    let select = n.on_select.clone();
    let back = n.back.clone();
    WireSwapNav {
        can_go_back: export_handle(n.can_go_back, signal_codec::<bool>(), keep),
        back: export_call(
            Rc::new(move |_: &[u8]| {
                back();
                Ok(Vec::new())
            }),
            keep,
        ),
        active_route: export_handle(n.active_route, nav_codecs::route(), keep),
        active_path: export_handle(n.active_path, signal_codec::<String>(), keep),
        query: export_handle(n.query, nav_codecs::query(), keep),
        on_select: export_call(
            Rc::new(move |args: &[u8]| {
                let route: String =
                    from_bytes(args).map_err(|e| format!("remote codec: a route name does not decode: {e}"))?;
                select(intern(&route));
                Ok(Vec::new())
            }),
            keep,
        ),
    }
}
