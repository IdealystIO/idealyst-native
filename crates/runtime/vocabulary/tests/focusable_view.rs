//! A focusable `view` (`focusable`, `on_key_down`, `on_key_up`, `on_text`,
//! `on_focus_change`, `ViewHandle::focus` / `blur`; LumiTask #3034).
//!
//! What these pin, against host-mock standing in for the toolkit: the
//! handlers reach `InputOps` only on a focusable view and only when given;
//! a reactive `focusable` re-applies; a dead scope answers
//! `KeyOutcome::Default` and drops text; `on_focus_change` hears only
//! transitions; `text_entry_focused` counts a view with `on_text` and not a
//! keys-only one, and is released when the focused view unmounts; the
//! handle's `focus` / `blur` reach `ViewOps`; and the robot's key dispatch
//! (the path iOS and GTK use, and what every backend's native key path
//! mirrors) runs the view's handler before the app's `on_key` listeners,
//! which still hear a prevented key, delivers an unprevented character as
//! `on_text`, and leaves an overlay open when the view prevents Escape.
//! Each backend's own key and text sources call exactly the handlers fired
//! here.

use std::cell::RefCell;
use std::rc::Rc;

use host_mock::Harness;
use runtime_shared::primitives::key::{KeyEvent, KeyOutcome};
use runtime_shared::{text_entry_focused, TextEvent, TextEventSource};
use runtime_vocabulary::builders::view;

fn harness() -> Harness {
    let h = Harness::new();
    h.record_all();
    h
}

fn has(log: &[String], prefix: &str) -> bool {
    log.iter().any(|l| l.starts_with(prefix))
}

/// Handlers without `focusable` install nothing: the view can't be focused,
/// so they could never fire, and a backend must not make it a tab stop.
#[test]
fn key_handlers_without_focusable_install_nothing() {
    let h = harness();
    let r = h.mount(
        view()
            .on_key_down(|_| KeyOutcome::PreventDefault)
            .on_text(|_| {})
            .on_focus_change(|_| {})
            .build(),
    );
    let log = h.take_log();
    for op in ["set_focusable", "install_key_handlers", "install_text_handler", "install_own_focus_handler"] {
        assert!(!has(&log, op), "{op} without focusable: {log:?}");
    }
    drop(r);
}

/// A plain view gets none of it either.
#[test]
fn a_plain_view_is_not_made_focusable() {
    let h = harness();
    let r = h.mount(view().build());
    assert!(!has(&h.take_log(), "set_focusable"));
    drop(r);
}

#[test]
fn a_focusable_view_hands_its_handlers_to_the_backend() {
    let h = harness();
    let downs: Rc<RefCell<Vec<String>>> = Rc::default();
    let texts: Rc<RefCell<Vec<TextEvent>>> = Rc::default();
    let r = {
        let (downs, texts) = (downs.clone(), texts.clone());
        h.mount(
            view()
                .focusable(true)
                .on_key_down(move |e: &KeyEvent| {
                    downs.borrow_mut().push(e.key.clone());
                    if e.key == "Enter" {
                        KeyOutcome::PreventDefault
                    } else {
                        KeyOutcome::Default
                    }
                })
                .on_text(move |t: &TextEvent| texts.borrow_mut().push(t.clone()))
                .build(),
        )
    };
    let log = h.take_log();
    assert!(log.contains(&"set_focusable n0 true".to_string()), "{log:?}");
    assert!(log.contains(&"install_key_handlers n0 down=true up=false".to_string()), "{log:?}");
    assert!(log.contains(&"install_text_handler n0".to_string()), "{log:?}");

    let (node, down, up) = h.view_key_handlers(0);
    assert_eq!(node, 0);
    assert!(up.is_none(), "no on_key_up, none handed over");
    let down = down.unwrap();
    assert_eq!(down(&KeyEvent::new("Enter")), KeyOutcome::PreventDefault);
    assert_eq!(down(&KeyEvent::new("a")), KeyOutcome::Default);
    assert_eq!(downs.borrow().as_slice(), ["Enter", "a"]);

    let (node, text) = h.view_text_handler(0);
    assert_eq!(node, 0);
    text(&TextEvent::new("日本", TextEventSource::Ime));
    assert_eq!(texts.borrow().as_slice(), [TextEvent::new("日本", TextEventSource::Ime)]);
    drop(r);
}

#[test]
fn a_reactive_focusable_reapplies() {
    let h = harness();
    let on = h.world.enter(|| runtime_world::signal(true));
    let r = h.mount(view().focusable(move || on.get()).on_key_down(|_| KeyOutcome::Default).build());
    assert!(h.take_log().contains(&"set_focusable n0 true".to_string()));
    h.world.enter(|| on.set(false));
    h.flush();
    assert!(h.take_log().contains(&"set_focusable n0 false".to_string()), "a shell that exited stops taking focus");
    drop(r);
}

/// The backend may keep a handler past the view's scope (a toolkit
/// delivering a queued key after unmount): it answers as no handler would.
#[test]
fn a_dead_scope_answers_default_and_drops_text() {
    let h = harness();
    let texts = Rc::new(RefCell::new(0));
    let r = {
        let texts = texts.clone();
        h.mount(
            view()
                .focusable(true)
                .on_key_down(|_| KeyOutcome::PreventDefault)
                .on_text(move |_| *texts.borrow_mut() += 1)
                .build(),
        )
    };
    let (_, down, _) = h.view_key_handlers(0);
    let (_, text) = h.view_text_handler(0);
    drop(r);
    h.flush();
    assert_eq!(down.unwrap()(&KeyEvent::new("Tab")), KeyOutcome::Default);
    text(&TextEvent::new("x", TextEventSource::Typed));
    assert_eq!(*texts.borrow(), 0);
}

#[test]
fn on_focus_change_hears_only_transitions() {
    let h = harness();
    let seen: Rc<RefCell<Vec<bool>>> = Rc::default();
    let r = {
        let seen = seen.clone();
        h.mount(view().focusable(true).on_focus_change(move |f| seen.borrow_mut().push(f)).build())
    };
    let (node, report) = h.own_focus_handler(0);
    assert_eq!(node, 0);
    for f in [true, true, false, false, true] {
        report(f);
    }
    assert_eq!(seen.borrow().as_slice(), [true, false, true]);
    drop(r);
}

/// A terminal (a view with `on_text`) is typing: bare-key app shortcuts
/// stand down while it has focus. Unmounting it while focused releases the
/// claim, since its blur may never be delivered.
#[test]
fn a_text_view_counts_as_typing_until_it_unmounts() {
    let h = harness();
    let r = h.mount(view().focusable(true).on_text(|_| {}).build());
    let (_, report) = h.own_focus_handler(0);
    assert!(!text_entry_focused());
    report(true);
    assert!(text_entry_focused());
    host_mock::take_handle_log();
    runtime_shared::dismiss_keyboard();
    assert_eq!(host_mock::take_handle_log(), ["view_blur n0"], "and is what `dismiss_keyboard` blurs (#4314)");
    report(false);
    assert!(!text_entry_focused());
    report(true);
    drop(r);
    h.flush();
    assert!(!text_entry_focused(), "released with the view");
}

/// A game board hears keys but isn't typing: its `T` shortcut keeps working.
#[test]
fn a_keys_only_view_is_not_typing() {
    let h = harness();
    let r = h.mount(view().focusable(true).on_key_down(|_| KeyOutcome::Default).build());
    // Robot builds always watch focus; without the robot nothing needs it.
    if let Some((_, report)) = h.shared.own_focus_handlers.borrow().first().cloned() {
        report(true);
    }
    assert!(!text_entry_focused());
    drop(r);
}

#[test]
fn the_view_handle_focuses_and_blurs() {
    let h = harness();
    let slot: Rc<RefCell<Option<runtime_shared::ViewHandle>>> = Rc::default();
    let r = {
        let slot = slot.clone();
        h.mount(view().focusable(true).on_handle(move |handle| *slot.borrow_mut() = Some(handle)).build())
    };
    host_mock::take_handle_log();
    let handle = slot.borrow_mut().take().unwrap();
    handle.focus();
    handle.blur();
    assert_eq!(host_mock::take_handle_log(), ["view_focus n0", "view_blur n0"]);
    drop(r);
}

#[cfg(feature = "robot")]
mod robot {
    use super::*;
    use runtime_shared::key_input;
    use runtime_shared::primitives::key::AppKeyEvent;
    use runtime_vocabulary::builders::overlay;
    use runtime_vocabulary::caps::KeyChord;
    use runtime_vocabulary::robot::{Query, Robot};

    struct Term {
        downs: Rc<RefCell<Vec<String>>>,
        ups: Rc<RefCell<Vec<String>>>,
        texts: Rc<RefCell<Vec<TextEvent>>>,
    }

    /// ade's terminal: it prevents the keys it translates (Enter, arrows,
    /// Ctrl+letters, Escape, Tab) and takes printable text from `on_text`.
    fn terminal() -> (runtime_vocabulary::builders::ViewBuilder, Term) {
        let term = Term { downs: Rc::default(), ups: Rc::default(), texts: Rc::default() };
        let (downs, ups, texts) = (term.downs.clone(), term.ups.clone(), term.texts.clone());
        let b = view()
            .test_id("term")
            .focusable(true)
            .on_key_down(move |e: &KeyEvent| {
                downs.borrow_mut().push(e.key.clone());
                if e.key.chars().count() > 1 || e.ctrl {
                    KeyOutcome::PreventDefault
                } else {
                    KeyOutcome::Default
                }
            })
            .on_key_up(move |e: &KeyEvent| {
                ups.borrow_mut().push(e.key.clone());
                KeyOutcome::Default
            })
            .on_text(move |t: &TextEvent| texts.borrow_mut().push(t.clone()));
        (b, term)
    }

    fn typed(s: &str) -> TextEvent {
        TextEvent::new(s, TextEventSource::Typed)
    }

    #[test]
    fn dispatch_runs_the_view_then_the_app_and_types_what_it_left() {
        let robot = Robot::new();
        robot.reset();
        key_input::reset_for_tests();
        let h = Harness::new();
        let (b, term) = terminal();
        let _r = h.mount(b.build());
        let app: Rc<RefCell<Vec<String>>> = Rc::default();
        let _listener = {
            let app = app.clone();
            key_input::add_listener(move |e: &AppKeyEvent| {
                if e.is_press() {
                    app.borrow_mut().push(e.key.clone());
                }
                KeyOutcome::Default
            })
        };
        let el = robot.find(Query::test_id("term")).unwrap();
        for k in ["l", "s", "Enter", "Control+c"] {
            robot.press_key(Some(&el), &KeyChord::parse(k).unwrap()).unwrap();
        }
        assert_eq!(term.downs.borrow().as_slice(), ["l", "s", "Enter", "c"]);
        assert_eq!(term.ups.borrow().as_slice(), ["l", "s", "Enter", "c"], "each release reaches on_key_up");
        assert_eq!(app.borrow().as_slice(), ["l", "s", "Enter", "c"], "the app hears prevented keys too");
        assert_eq!(term.texts.borrow().as_slice(), [typed("l"), typed("s")], "only unprevented characters are text");

        robot.type_text(&el, "echo hi").unwrap();
        assert_eq!(term.texts.borrow().last(), Some(&typed("echo hi")), "type_text arrives as one text event");
        robot.reset();
    }

    /// vi in a terminal inside a modal: the view's Escape is its own, so the
    /// modal stays open. Unprevented, Escape closes it as from a field.
    #[test]
    fn a_view_that_prevents_escape_keeps_the_overlay_open() {
        let robot = Robot::new();
        robot.reset();
        key_input::reset_for_tests();
        let h = Harness::new();
        let open = h.world.enter(|| runtime_world::signal(true));
        let takes_escape = Rc::new(std::cell::Cell::new(true));
        let _r = {
            let takes = takes_escape.clone();
            h.mount(
                view()
                    .child(
                        overlay()
                            .on_dismiss(move || open.set(false))
                            .child(
                                view()
                                    .test_id("vi")
                                    .focusable(true)
                                    .on_key_down(move |e: &KeyEvent| {
                                        if e.key == "Escape" && takes.get() {
                                            KeyOutcome::PreventDefault
                                        } else {
                                            KeyOutcome::Default
                                        }
                                    })
                                    .build(),
                            )
                            .build(),
                    )
                    .build(),
            )
        };
        let vi = robot.find(Query::test_id("vi")).unwrap();
        robot.press_key(Some(&vi), &KeyChord::parse("Escape").unwrap()).unwrap();
        h.flush();
        assert!(h.world.enter(|| open.get()), "the view took Escape");
        takes_escape.set(false);
        robot.press_key(Some(&vi), &KeyChord::parse("Escape").unwrap()).unwrap();
        h.flush();
        assert!(!h.world.enter(|| open.get()), "an Escape it leaves closes the overlay");
        robot.reset();
    }

    /// REGRESSION (#3034, ade's terminal): a view couldn't take focus, so
    /// ade kept a hidden 1×1 `text_area` inside its terminal just to hold
    /// it. A press on a focusable view now focuses the view itself.
    #[test]
    fn regression_a_press_focuses_a_focusable_view_without_a_hidden_field() {
        let robot = Robot::new();
        robot.reset();
        let h = Harness::new();
        let (b, _term) = terminal();
        let _r = h.mount(b.build());
        host_mock::take_handle_log();
        let el = robot.find(Query::test_id("term")).unwrap();
        robot.click(&el).unwrap();
        assert_eq!(host_mock::take_handle_log(), ["view_focus n0"], "the click focuses the view's own node");
        let (_, report) = h.own_focus_handler(0);
        report(true);
        assert_eq!(robot.state(&el).unwrap().unwrap().focused, Some(true));
        robot.reset();
    }
}
