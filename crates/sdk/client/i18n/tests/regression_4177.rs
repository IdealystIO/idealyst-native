//! Regression (#4177): a message function made a `Reactive`, which is a slot
//! in the ambient world, so calling one where no world is entered (an event
//! handler, a request continuation, a timer, boot code) panicked with
//! `idealyst[created-outside-build]`.
//!
//! Every test runs on its own thread: the crate remembers the last world it
//! saw per thread, and which one that is decides what these read.

use std::rc::Rc;

use runtime_vocabulary::backend::World;

mod t {
    i18n::i18n! {
        locales: { En = "en" (default), Fr = "fr" }

        cancel { En: "Cancel", Fr: "Annuler" }
        saved(name) { En: "Saved {name}", Fr: "{name} enregistré" }
    }
}

fn on_a_fresh_thread(f: impl FnOnce() + Send + 'static) {
    if let Err(panic) = std::thread::spawn(f).join() {
        std::panic::resume_unwind(panic);
    }
}

#[test]
fn regression_4177_a_message_reads_outside_a_world() {
    on_a_fresh_thread(|| {
        let world = World::new();
        world.enter(|| assert_eq!(t::cancel().get(), "Cancel"));
        assert_eq!(t::cancel().get(), "Cancel");
    });
}

/// A handler is made in the build and runs after it, with no world entered.
/// It reads the locale the app shows.
#[test]
fn regression_4177_a_handler_reads_a_message_in_the_current_locale() {
    on_a_fresh_thread(|| {
        let world = World::new();
        let on_save: Rc<dyn Fn(&str) -> String> = world.enter(|| {
            let _ = t::cancel().get();
            let handler: Rc<dyn Fn(&str) -> String> = Rc::new(|name| t::saved(name).get());
            handler
        });
        assert_eq!(on_save("draft"), "Saved draft");

        t::set_locale(t::Locale::Fr);
        world.flush();
        assert_eq!(on_save("draft"), "draft enregistré");
    });
}

/// An app whose first message is a toast from a handler, and boot code that
/// fills a labels set before mounting: nothing read a locale in a world yet.
#[test]
fn regression_4177_the_first_read_needs_no_world_at_all() {
    on_a_fresh_thread(|| {
        assert_eq!(t::cancel().get(), "Cancel");
        t::set_locale(t::Locale::Fr);
        assert_eq!(t::cancel().get(), "Annuler");
        // The world made next starts at the same locale.
        World::new().enter(|| assert_eq!(t::cancel().get(), "Annuler"));
    });
}

/// A server thread between requests: the last world this thread saw is gone,
/// and reading its locale signal would panic as a stale handle.
#[test]
fn regression_4177_a_read_after_the_last_world_dropped() {
    on_a_fresh_thread(|| {
        let world = World::new();
        world.enter(|| {
            t::set_locale(t::Locale::Fr);
            let _ = t::cancel().get();
        });
        drop(world);
        assert_eq!(t::cancel().get(), "Annuler");
        t::set_locale(t::Locale::En);
        assert_eq!(t::cancel().get(), "Cancel");
    });
}
