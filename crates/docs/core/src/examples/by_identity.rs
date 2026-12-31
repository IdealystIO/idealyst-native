use std::rc::Rc;

use idealyst::{signal, ByIdentity, Signal};

/// From another crate, and it can't be compared.
pub struct Session;

/// Two are equal only when they are the same session.
pub fn session(open: Rc<Session>) -> Signal<ByIdentity<Session>> {
    signal(ByIdentity::from_ptr(open))
}
