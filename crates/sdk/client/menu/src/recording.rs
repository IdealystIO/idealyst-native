//! The test leg: keeps every spec it is handed, in order.

use std::cell::RefCell;

use crate::MenuBarSpec;

runtime_tls::thread_local! {
    static INSTALLED: RefCell<Vec<MenuBarSpec>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn install(spec: MenuBarSpec) {
    INSTALLED.with(|i| i.borrow_mut().push(spec));
}

/// Run `f` over the specs installed so far.
pub(crate) fn with_installed<R>(f: impl FnOnce(&[MenuBarSpec]) -> R) -> R {
    INSTALLED.with(|i| f(&i.borrow()))
}

pub(crate) fn reset() {
    INSTALLED.with(|i| i.borrow_mut().clear());
}
