//! The test leg: a toolbar is drawn whenever [`set_window`] says there is a
//! window, and every call is recorded.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::ToolbarItem;

/// One recorded toolbar.
#[derive(Clone)]
pub(crate) struct Native(pub(crate) Rc<Recorded>);

/// What the platform was told about one toolbar.
#[derive(Default)]
pub(crate) struct Recorded {
    pub(crate) items: RefCell<Vec<Vec<ToolbarItem>>>,
    pub(crate) visible: Cell<bool>,
    pub(crate) detached: Cell<bool>,
}

runtime_tls::thread_local! {
    static WINDOW: Cell<bool> = const { Cell::new(false) };
    static ATTACHED: RefCell<Vec<Native>> = const { RefCell::new(Vec::new()) };
}

/// Whether a main window exists to draw on.
pub(crate) fn set_window(window: bool) {
    WINDOW.with(|w| w.set(window));
    ATTACHED.with(|a| a.borrow_mut().clear());
}

/// The toolbars drawn so far.
pub(crate) fn attached() -> Vec<Native> {
    ATTACHED.with(|a| a.borrow().clone())
}

pub(crate) fn attach(visible: bool) -> Option<Native> {
    if !WINDOW.with(Cell::get) {
        return None;
    }
    let native = Native(Rc::new(Recorded { visible: Cell::new(visible), ..Recorded::default() }));
    ATTACHED.with(|a| a.borrow_mut().push(native.clone()));
    Some(native)
}

pub(crate) fn apply(native: &Native, items: Vec<ToolbarItem>) {
    native.0.items.borrow_mut().push(items);
}

pub(crate) fn set_visible(native: &Native, visible: bool) {
    native.0.visible.set(visible);
}

/// Windows' answer, so the tests see the tree reserve the space.
pub(crate) fn reserved_height(_native: &Native) -> f32 {
    28.0
}

pub(crate) fn detach(native: &Native) {
    native.0.detached.set(true);
}
