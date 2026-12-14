//! What the GPU hosts' web views share, whatever the OS: the engine's
//! flush, and the hand-off of a built view to the mount that asked for it.
//!
//! A GPU render backend builds a payload's platform view through the
//! factory this crate registers (`render_api::native_view`) from inside
//! `create_external`, so the mount handler never sees the view. The
//! factory parks it here, keyed by the payload's props, and the mount
//! takes it as the node a bound handle's ops reach ([`take_built`]).

use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

use crate::WebViewProps;

runtime_tls::thread_local! {
    /// The engine's flush, for [`flush`]: the platform callbacks take a
    /// `fn()`.
    static FLUSH: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
    /// The view the factory built last, keyed by its props, until the
    /// mount that asked for it takes it.
    static BUILT: RefCell<Option<(*const WebViewProps, Rc<dyn Any>)>> = RefCell::new(None);
}

/// Keep the engine's flush (the factory's `NativeViewCx::flush`) for
/// [`flush`]. (Android keeps its flush per view.)
#[cfg_attr(target_os = "android", allow(dead_code))]
pub(crate) fn set_flush(f: Rc<dyn Fn()>) {
    FLUSH.with(|slot| *slot.borrow_mut() = Some(f));
}

/// Run the engine's flush: commits what an author callback wrote.
#[cfg_attr(target_os = "android", allow(dead_code))]
pub(crate) fn flush() {
    let f = FLUSH.with(|f| f.borrow().clone());
    if let Some(f) = f {
        f();
    }
}

/// The factory built `leaf` for `props`.
pub(crate) fn built(props: &Rc<WebViewProps>, leaf: Rc<dyn Any>) {
    BUILT.with(|b| *b.borrow_mut() = Some((Rc::as_ptr(props), leaf)));
}

/// The view just built for `props`, if the engine built one while
/// mounting it: the node a bound handle's ops reach.
pub(crate) fn take_built(props: &Rc<WebViewProps>) -> Option<Rc<dyn Any>> {
    let built = BUILT.with(|b| b.borrow_mut().take())?;
    (built.0 == Rc::as_ptr(props)).then_some(built.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A view built for one payload is never handed to another's mount.
    #[test]
    fn a_built_view_goes_to_its_own_mount_only() {
        let mine = Rc::new(WebViewProps::default());
        let other = Rc::new(WebViewProps::default());
        built(&mine, Rc::new(7u8));
        assert!(take_built(&other).is_none());
        built(&mine, Rc::new(7u8));
        assert_eq!(take_built(&mine).and_then(|l| l.downcast::<u8>().ok()).as_deref(), Some(&7));
        assert!(take_built(&mine).is_none(), "taken once");
    }
}
