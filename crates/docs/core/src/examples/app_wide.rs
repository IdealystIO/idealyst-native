use idealyst::{inject, provide, signal, unscope, Signal};

/// How many messages wait to be read, anywhere in the app.
#[derive(Clone, Copy)]
pub struct Unread(pub Signal<u32>);

/// The app's one count. Whichever component asks first makes it, and it stays
/// when that component goes.
pub fn unread() -> Unread {
    inject::<Unread>().unwrap_or_else(|| {
        unscope(|| {
            let unread = Unread(signal(0));
            provide(unread);
            unread
        })
    })
}
