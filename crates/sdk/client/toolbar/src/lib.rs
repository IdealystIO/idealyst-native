//! Third-party `Toolbar` SDK for the idealyst framework.
//!
//! Provides a `Toolbar` primitive that puts a toolbar in the main window's
//! chrome — `NSToolbar` in the title bar on macOS, a `GtkHeaderBar` as the
//! titlebar on GTK4, a Common-Controls toolbar docked at the top of the
//! client area on Windows. It reaches the window through
//! `runtime_shared::host::main_window`, not the backend, so it works on
//! every desktop host that records one: the AppKit, Win32 and GTK hosts and
//! the GPU host (macOS and Windows). Everywhere else (phones, web,
//! terminal) nothing is drawn and the `items` closure never runs.
//!
//! That posture follows the project's mobile-first philosophy: toolbar /
//! menu chrome belongs in third-party SDKs, not the host capability set.
//!
//! # Usage
//!
//! ```ignore
//! // App bootstrap: the boot entry's registration closure IS the seam.
//! host_appkit::newcore::run_with(
//!     app,
//!     host_appkit::RunOptions::default(),
//!     |registry| toolbar::register(registry),
//! )?;
//!
//! // Inside a `ui!` block, at the top of the root column. `.into()` lifts
//! // each `ToolbarButton` builder into the enum so `vec![]` accepts mixed
//! // kinds (buttons + spacers).
//! let count = signal(0_i32);
//! ui! {
//!     view {
//!         { toolbar::Toolbar(toolbar::ToolbarProps {
//!             items: Box::new(move || vec![
//!                 toolbar::ToolbarItem::button("Save")
//!                     .icon("square.and.arrow.down")
//!                     .on_click(move || count.set(count.get() + 1))
//!                     .into(),
//!                 toolbar::ToolbarItem::flexible_space(),
//!                 toolbar::ToolbarItem::button("Reload")
//!                     .on_click(|| log::info!("reload"))
//!                     .into(),
//!             ]),
//!             ..Default::default()
//!         }) }
//!         // ... rest of the app
//!     }
//! }
//! ```
//!
//! # In the tree
//!
//! The primitive mounts an empty view. On macOS and GTK the toolbar is
//! drawn outside the content (the window shrinks its content to make
//! room), so the view has no height. On Windows the toolbar covers the top
//! of the client area, so the view takes the toolbar's height: mount the
//! `Toolbar` first in the root column and the content starts below it.
//!
//! # Handlers
//!
//! Each `on_click` runs on the UI thread, and the signal writes it makes
//! commit as soon as it returns (the SDK asks the backend to flush through
//! `runtime_shared::host::request_flush`).
//!
//! An UNREGISTERED payload panics at realize (the scene contract), so a
//! missed `register` fails loud.
#![deny(missing_docs)]

// Core-free item model (ToolbarItem/ToolbarButton + builders), shared by
// the platform legs.
mod items;

// The platform legs. Each finds the main window itself and exposes the same
// five functions (`attach`, `apply`, `set_visible`, `reserved_height`,
// `detach`) over its own `Native` toolbar type.
#[cfg(test)]
#[path = "recording.rs"]
mod backend;
#[cfg(all(not(test), target_os = "macos"))]
#[path = "macos.rs"]
mod backend;
// Built in tests too, for the pure item translation's tests.
#[cfg(all(test, target_os = "macos"))]
#[path = "macos.rs"]
#[allow(dead_code)]
mod macos_leg;
#[cfg(all(not(test), target_os = "windows"))]
#[path = "windows.rs"]
mod backend;
#[cfg(all(not(test), target_os = "linux"))]
#[path = "linux.rs"]
mod backend;
#[cfg(all(not(test), not(any(target_os = "macos", target_os = "windows", target_os = "linux"))))]
#[path = "unsupported.rs"]
mod backend;

use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

use runtime_scene::{item, Element, MountCx, Registry};
use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::{Length, Ref, StyleRules, Tokenized};
use runtime_vocabulary::glue::IntoElement;
use runtime_vocabulary::style_attach::{attach_style, on_teardown, IntoStyleProp, StyleProp, StyleServices};

pub use crate::items::{ToolbarButton, ToolbarItem};

// ============================================================================
// Public API surface
// ============================================================================

/// Author-supplied props for a `Toolbar` instance. Carried inside the
/// scene item payload and read back by the registered handler.
///
/// `items` is reactive: while a native toolbar is drawn, the handler
/// rebuilds its item list whenever the signals the closure read change.
pub struct ToolbarProps {
    /// Reactive item list. Re-evaluated whenever its captured signals
    /// change; the result replaces the toolbar's items.
    pub items: Box<dyn Fn() -> Vec<ToolbarItem>>,
    /// Whether the toolbar is visible initially. Reactive visibility
    /// (driven by a signal) goes through `ToolbarHandle::set_visible`
    /// from an effect in the app — kept off the props struct to
    /// avoid two ways of doing the same thing.
    pub visible: bool,
}

impl Default for ToolbarProps {
    fn default() -> Self {
        Self {
            items: Box::new(Vec::new),
            visible: true,
        }
    }
}

// ============================================================================
// Handle + ops trait
// ============================================================================

/// Typed handle to a mounted `Toolbar`. Filled at mount time when the
/// author chained [`ToolbarBind::bind`]; user code receives the handle
/// through `Ref::with`.
#[derive(Clone)]
pub struct ToolbarHandle {
    node: Rc<dyn Any>,
    ops: &'static dyn ToolbarOps,
}

/// Pointer identity on the NODE — a `ToolbarHandle` names one mounted `Toolbar`, so
/// clones of it are equal and handles onto two different `Toolbar`s never are.
/// Exactly the shape (and reasoning) of `form::FormHandle`'s impl.
///
/// `node` is a type-erased native element behind `Rc<dyn Any>`: the address
/// is all there is to compare, and it is the right thing to compare. `ops`
/// is excluded deliberately — it is the backend's single `&'static` vtable,
/// identical for every handle on a target, so it says nothing about WHICH
/// `Toolbar` this is.
///
/// Needed because `Signal<T>` is bounded on `T: PartialEq` at creation and
/// `get`, not just on the guarded `set`; an author stashing the bound handle
/// in state cannot add the impl themselves (orphan rule).
impl PartialEq for ToolbarHandle {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.node, &other.node)
    }
}

impl Eq for ToolbarHandle {}

impl ToolbarHandle {
    /// Wrap a type-erased native toolbar + the ops that drive it.
    /// Called by the handler's ref fill after the toolbar mounts; you
    /// don't construct this directly.
    pub fn new(node: Rc<dyn Any>, ops: &'static dyn ToolbarOps) -> Self {
        Self { node, ops }
    }

    /// Show or hide the toolbar (`NSToolbar.setVisible:` on macOS, the
    /// header bar's visibility on GTK, the control's on Windows, where the
    /// space it reserves in the tree stays). No-op where none is drawn.
    pub fn set_visible(&self, visible: bool) {
        self.ops.set_visible(&*self.node, visible);
    }
}

/// Imperative-ops dispatch behind a [`ToolbarHandle`].
pub trait ToolbarOps: Sync {
    /// Show or hide the native toolbar represented by `node`. An impl
    /// downcasts `node` to its native type; the default is a silent no-op.
    fn set_visible(&self, _node: &dyn Any, _visible: bool) {}
}

/// Ops for a handle onto a toolbar that was never drawn (no main window).
/// Every method is a silent no-op.
pub struct UnsupportedOps;
impl ToolbarOps for UnsupportedOps {}

/// Ops for a handle onto a drawn toolbar: the node is the platform leg's
/// `Native` toolbar.
struct ChromeOps;
impl ToolbarOps for ChromeOps {
    fn set_visible(&self, node: &dyn Any, visible: bool) {
        if let Some(native) = node.downcast_ref::<backend::Native>() {
            backend::set_visible(native, visible);
        }
    }
}

// ============================================================================
// Payload + builder — the `.with_style(…)` / `.bind(…)` chain then
// element coercion.
// ============================================================================

/// Scene payload for the `Toolbar` item. Single-take slots (the
/// vocabulary `PrimCell` discipline, inlined): the scene hands the
/// handler a shared `&Rc<Self>`, but the style/ref-fill must move at
/// mount.
pub(crate) struct ToolbarPrim {
    pub(crate) props: Rc<ToolbarProps>,
    pub(crate) style: RefCell<Option<StyleProp>>,
    pub(crate) ref_fill: RefCell<Option<RefFill>>,
}

/// Fills the author's `Ref` with the mounted handle's node.
type RefFill = Box<dyn FnOnce(Rc<dyn Any>)>;

/// Author-side builder returned by [`Toolbar`].
pub struct ToolbarBound {
    props: Rc<ToolbarProps>,
    style: Option<StyleProp>,
    ref_fill: Option<RefFill>,
}

/// Build a `Toolbar` primitive.
///
/// PascalCase intentionally — matches first-party primitive cadence
/// inside a `ui!` block. Interpolate as `{ toolbar::Toolbar(props) }`.
#[allow(non_snake_case)]
pub fn Toolbar(props: ToolbarProps) -> ToolbarBound {
    ToolbarBound {
        props: Rc::new(props),
        style: None,
        ref_fill: None,
    }
}

impl ToolbarBound {
    /// Attach the author style — lands on the in-tree view (empty, and on
    /// Windows as tall as the toolbar; not a Toolbar idiom, but the channel
    /// exists for parity with other primitives).
    pub fn with_style(mut self, style: impl IntoStyleProp) -> Self {
        self.style = Some(style.into_style_prop());
        self
    }
}

/// Adds `.bind(r)` so `use toolbar::prelude::*` brings the imperative
/// binding into scope.
pub trait ToolbarBind {
    /// Bind a `Ref<ToolbarHandle>` for imperative access (e.g.
    /// `r.with(|h| h.set_visible(false))`). The ref fills once the
    /// toolbar mounts.
    fn bind(self, r: Ref<ToolbarHandle>) -> Self;
}

impl ToolbarBind for ToolbarBound {
    fn bind(mut self, r: Ref<ToolbarHandle>) -> Self {
        self.ref_fill = Some(Box::new(move |node| {
            let ops: &'static dyn ToolbarOps = if node.is::<backend::Native>() { &ChromeOps } else { &UnsupportedOps };
            runtime_vocabulary::glue::fill_ref_while_mounted(r, ToolbarHandle::new(node, ops));
        }));
        self
    }
}

impl IntoElement for ToolbarBound {
    fn into_element(self) -> Element {
        item(
            ToolbarPrim {
                props: self.props,
                style: RefCell::new(self.style),
                ref_fill: RefCell::new(self.ref_fill),
            },
            Vec::new(),
        )
    }
}

/// Element coercion for the constructor form.
impl From<ToolbarBound> for Element {
    fn from(b: ToolbarBound) -> Element {
        b.into_element()
    }
}

/// One-stop import for the author-facing names.
pub mod prelude {
    pub use super::{
        Toolbar, ToolbarBind, ToolbarButton, ToolbarHandle, ToolbarItem, ToolbarProps,
    };
}

// ============================================================================
// Handler + registration seam
// ============================================================================

/// The mount handler, one for every host: an empty view in the tree, and
/// the native toolbar on the main window when the platform leg finds one.
fn mount_toolbar<H>(cx: &mut MountCx<'_, H>, prim: &Rc<ToolbarPrim>, _children: Vec<Element>) -> H::Node
where
    H: StyleServices,
{
    let backend = cx.backend().clone();
    let node = backend.borrow_mut().create_view(&AccessibilityProps::default());
    let native = backend::attach(prim.props.visible);
    if let Some(native) = &native {
        // Reactive items: runs now (realize has the world entered) and on
        // every change of a signal the author's `items` read; dies with the
        // enclosing subtree. Its `Native` capture keeps the toolbar alive.
        let (n, props) = (native.clone(), prim.props.clone());
        runtime_world::effect(move || backend::apply(&n, flushing((props.items)())));
        let height = backend::reserved_height(native);
        if height > 0.0 {
            let rules = StyleRules { height: Some(Tokenized::Literal(Length::Px(height))), ..StyleRules::default() };
            backend.borrow_mut().apply_style(&node, &Rc::new(rules));
        }
        let n = native.clone();
        on_teardown(move || backend::detach(&n));
    }
    if let Some(style) = prim.style.borrow_mut().take() {
        attach_style(&backend, &node, style);
    }
    if let Some(fill) = prim.ref_fill.borrow_mut().take() {
        let handle_node: Rc<dyn Any> = match native {
            Some(native) => Rc::new(native),
            None => Rc::new(()),
        };
        fill(handle_node);
    }
    node
}

/// `items` with every `on_click` followed by a flush. Toolbar clicks reach
/// the SDK from the platform (AppKit target-action, `WM_COMMAND`, GTK's
/// `clicked`), outside the backend's own event handling, so without the
/// flush a signal written in the handler would stay staged until some
/// later event.
fn flushing(items: Vec<ToolbarItem>) -> Vec<ToolbarItem> {
    items
        .into_iter()
        .map(|item| match item {
            ToolbarItem::Button(mut button) => {
                button.on_click = button.on_click.map(|cb| -> Rc<dyn Fn()> {
                    Rc::new(move || {
                        cb();
                        runtime_shared::host::request_flush();
                    })
                });
                ToolbarItem::Button(button)
            }
            other => other,
        })
        .collect()
}

/// Register the toolbar payload handler on a scene registry. Pass this as
/// the boot registration seam (`host_appkit::newcore::run_with(build,
/// opts, |registry| toolbar::register(registry))`, or any other boot
/// entry's). One handler serves every host: it finds the window through
/// `runtime_shared::host::main_window` when it mounts.
pub fn register<H>(registry: &mut Registry<H>)
where
    H: StyleServices + 'static,
{
    registry.register::<ToolbarPrim, _>(mount_toolbar::<H>);
}

#[cfg(test)]
mod tests {
    use super::*;
    use host_mock::Harness;
    use runtime_world::signal;
    use std::cell::Cell;

    runtime_tls::thread_local! {
        static FLUSHES: Cell<u32> = const { Cell::new(0) };
    }

    fn count_flush() {
        FLUSHES.with(|f| f.set(f.get() + 1));
    }

    fn labels(items: &[ToolbarItem]) -> Vec<String> {
        items
            .iter()
            .map(|i| match i {
                ToolbarItem::Button(b) => b.label.clone(),
                _ => "-".into(),
            })
            .collect()
    }

    fn harness() -> Harness {
        let h = Harness::with_registry(register);
        h.set_style_line(|n, s| format!("apply_style n{n} height={:?}", s.height));
        h
    }

    /// With a main window: the toolbar is drawn, follows its items, its
    /// clicks flush, the tree reserves its height, the handle drives it, and
    /// unmounting takes it off the window.
    #[test]
    fn a_toolbar_on_the_main_window_follows_items_flushes_clicks_and_detaches() {
        backend::set_window(true);
        runtime_shared::backend::install_flush_request(Some(count_flush));
        let h = harness();
        let clicks = Rc::new(Cell::new(0));
        let r: Ref<ToolbarHandle> = Ref::new();
        let (show, realized) = {
            let clicks = clicks.clone();
            let show = h.world.enter(|| signal(false));
            let el = Toolbar(ToolbarProps {
                items: Box::new(move || {
                    let clicks = clicks.clone();
                    let mut items = vec![ToolbarItem::button("Save").on_click(move || clicks.set(clicks.get() + 1)).into()];
                    if show.get() {
                        items.push(ToolbarItem::separator());
                        items.push(ToolbarItem::button("Reload").into());
                    }
                    items
                }),
                visible: true,
            })
            .bind(r)
            .into_element();
            (show, h.mount(el))
        };
        let drawn = backend::attached();
        assert_eq!(drawn.len(), 1, "one toolbar on the window");
        let rec = drawn[0].0.clone();
        assert_eq!(rec.items.borrow().iter().map(|i| labels(i)).collect::<Vec<_>>(), vec![vec!["Save"]]);
        assert!(
            h.ops().iter().any(|l| l == "apply_style n0 height=Some(Literal(Px(28.0)))"),
            "the view reserves the toolbar's height: {:?}",
            h.ops()
        );

        h.world.enter(|| show.set(true));
        h.flush();
        assert_eq!(labels(rec.items.borrow().last().unwrap()), vec!["Save", "-", "Reload"], "items followed the signal");

        let save = match &rec.items.borrow().last().unwrap()[0] {
            ToolbarItem::Button(b) => b.on_click.clone().expect("Save has a handler"),
            _ => unreachable!(),
        };
        save();
        assert_eq!((clicks.get(), FLUSHES.with(Cell::get)), (1, 1), "the handler ran, then the flush");

        r.with(|handle| handle.set_visible(false)).expect("bound at mount");
        assert!(!rec.visible.get(), "the handle reaches the drawn toolbar");

        assert!(!rec.detached.get());
        drop(realized);
        assert!(rec.detached.get(), "unmounting takes the toolbar off the window");
        runtime_shared::backend::install_flush_request(None);
    }

    /// Without a main window nothing is drawn, the items never run, and the
    /// tree gets an empty view with no height.
    #[test]
    fn without_a_main_window_nothing_is_drawn_and_items_never_run() {
        backend::set_window(false);
        let h = harness();
        let runs = Rc::new(Cell::new(0));
        let runs_in = runs.clone();
        let r: Ref<ToolbarHandle> = Ref::new();
        let el = Toolbar(ToolbarProps {
            items: Box::new(move || {
                runs_in.set(runs_in.get() + 1);
                Vec::new()
            }),
            visible: true,
        })
        .bind(r)
        .into_element();
        let _realized = h.mount(el);
        assert!(backend::attached().is_empty());
        assert_eq!(runs.get(), 0);
        assert_eq!(h.ops(), vec!["create n0 view".to_string()]);
        assert_eq!(r.with(|handle| handle.set_visible(false)), Some(()), "bound, and a no-op");
    }
}

