//! A focusable `view` on the terminal backend (LumiTask #3034): a click on
//! it (or on a button inside it) focuses it, its `on_key_down` /
//! `on_key_up` run before the app's keys, an unprevented character becomes
//! `on_text` (`Typed`), a bracketed paste becomes `Paste`, and
//! `on_focus_change`, `text_entry_focused`, `ViewHandle::focus` / `blur`
//! and a live `focusable` follow the backend's one focus slot.
//!
//! Mounted through `newcore::start` with the real vocabulary, so the caps
//! wiring (`InputOps`, the own-focus dedup, the flush after each handler)
//! is what's under test, not a hand-built node.

use std::cell::RefCell;
use std::rc::Rc;

use backend_terminal::{ClickOutcome, TerminalBackend, TerminalKey};
use runtime_shared::primitives::key::{AppKeyEvent, KeyEvent, KeyOutcome, KeyPhase};
use runtime_shared::{key_input, text_entry_focused, Length, StyleRules, TextEvent, TextEventSource, Tokenized, ViewHandle};

mod test_scheduler {
    use runtime_shared::scheduling::{ScheduleHandle, Scheduler};
    use std::cell::RefCell;
    use std::collections::VecDeque;

    thread_local! {
        static QUEUE: RefCell<VecDeque<Box<dyn FnOnce() + 'static>>> = RefCell::new(VecDeque::new());
    }

    struct NoopHandle;
    impl ScheduleHandle for NoopHandle {
        fn cancel(&mut self) {}
    }

    struct QueueScheduler;
    impl Scheduler for QueueScheduler {
        fn schedule_microtask(&self, f: Box<dyn FnOnce() + 'static>) {
            QUEUE.with(|q| q.borrow_mut().push_back(f));
        }
        fn after_animation_frame(&self, _f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
            Box::new(NoopHandle)
        }
        fn after_ms(&self, _delay_ms: i32, _f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
            Box::new(NoopHandle)
        }
        fn raf_loop(&self, _f: Box<dyn FnMut() + 'static>) -> Box<dyn ScheduleHandle> {
            Box::new(NoopHandle)
        }
    }

    pub fn ensure_installed() {
        if !runtime_shared::scheduling::is_scheduler_installed() {
            runtime_shared::scheduling::install_scheduler(Box::new(QueueScheduler));
        }
    }

    /// Drain-until-empty, as host-terminal's tick does.
    pub fn drain() {
        while let Some(task) = QUEUE.with(|q| q.borrow_mut().pop_front()) {
            task();
        }
    }
}

use test_scheduler::drain;

fn sized(w: f32, h: f32) -> StyleRules {
    StyleRules {
        width: Some(Tokenized::Literal(Length::Px(w))),
        height: Some(Tokenized::Literal(Length::Px(h))),
        ..Default::default()
    }
}

/// What the view's handlers saw.
#[derive(Default)]
struct Seen {
    downs: Vec<String>,
    ups: Vec<String>,
    texts: Vec<TextEvent>,
    focus: Vec<bool>,
    presses: u32,
    /// The text input's `on_change` values.
    typed: Vec<String>,
}

struct Scene {
    backend: Rc<RefCell<TerminalBackend>>,
    app: backend_terminal::newcore::NewCoreApp,
    seen: Rc<RefCell<Seen>>,
    handle: Rc<RefCell<Option<ViewHandle>>>,
    focusable: runtime_world::Signal<bool>,
}

/// Rows 0-2: a 20×3 focusable view whose row 0 is a button. Row 3: a
/// text input. Below: the plain root. `with_text` gives the view an
/// `on_text`; without it the view takes keys only.
fn scene(with_text: bool) -> Scene {
    test_scheduler::ensure_installed();
    let backend = Rc::new(RefCell::new(TerminalBackend::new()));
    backend_terminal::install_global_self(Rc::downgrade(&backend));
    backend.borrow_mut().set_viewport(30, 10);
    let seen: Rc<RefCell<Seen>> = Rc::default();
    let handle: Rc<RefCell<Option<ViewHandle>>> = Rc::default();
    let signals: Rc<RefCell<Option<runtime_world::Signal<bool>>>> = Rc::default();
    let app = {
        let (seen, handle, signals) = (seen.clone(), handle.clone(), signals.clone());
        backend_terminal::newcore::start(backend.clone(), |_| {}, move || {
            use runtime_vocabulary::builders::{button, text_input, view};
            let focusable = runtime_world::signal(true);
            *signals.borrow_mut() = Some(focusable);
            let (s1, s2, s3, s4, s5, s6) =
                (seen.clone(), seen.clone(), seen.clone(), seen.clone(), seen.clone(), seen.clone());
            let mut term = view()
                .style(sized(20.0, 3.0))
                .focusable(move || focusable.get())
                .on_key_down(move |e: &KeyEvent| {
                    s1.borrow_mut().downs.push(e.key.clone());
                    if e.key == "Enter" {
                        KeyOutcome::PreventDefault
                    } else {
                        KeyOutcome::Default
                    }
                })
                .on_key_up(move |e: &KeyEvent| {
                    s2.borrow_mut().ups.push(e.key.clone());
                    KeyOutcome::Default
                })
                .on_focus_change(move |f| s3.borrow_mut().focus.push(f))
                .on_handle(move |h| *handle.borrow_mut() = Some(h))
                .child(button().label("ok").on_press(move || s5.borrow_mut().presses += 1));
            if with_text {
                term = term.on_text(move |t: &TextEvent| s4.borrow_mut().texts.push(t.clone()));
            }
            view().child(term).child(text_input().on_change(move |v| s6.borrow_mut().typed.push(v))).build()
        })
    };
    drain();
    backend.borrow_mut().render_to_grid();
    let focusable = signals.borrow_mut().take().unwrap();
    Scene { backend, app, seen, handle, focusable }
}

impl Scene {
    fn click(&self, col: u16, row: u16) -> ClickOutcome {
        let outcome = self.backend.borrow_mut().dispatch_click(col, row);
        if let ClickOutcome::HandlerFired(h) = &outcome {
            h();
        }
        drain();
        outcome
    }

    fn key(&self, key: TerminalKey) -> bool {
        let taken = TerminalBackend::dispatch_key_in(&self.backend, &key);
        drain();
        taken
    }

    fn paste(&self, text: &str) -> bool {
        let taken = TerminalBackend::dispatch_paste_in(&self.backend, text);
        drain();
        taken
    }

    fn handle(&self) -> ViewHandle {
        self.handle.borrow().clone().expect("view handle")
    }
}

fn ctrl(key: &str) -> TerminalKey {
    TerminalKey { ctrl: true, ..TerminalKey::press(key) }
}

#[test]
fn a_click_focuses_the_view_and_keys_reach_its_handlers() {
    let s = scene(true);
    assert!(matches!(s.click(5, 1), ClickOutcome::FocusedInput));
    assert_eq!(s.seen.borrow().focus, [true]);
    assert!(text_entry_focused(), "a focused view with on_text counts as typing");

    assert!(s.key(TerminalKey::press("a")), "an unprevented character is taken as text");
    assert!(!s.key(TerminalKey::press("a").released()), "a release is never consumed");
    assert!(s.key(TerminalKey::press("Enter")), "the view prevented Enter");
    assert!(!s.key(ctrl("c")), "a Ctrl chord is not text, and nothing took it");
    assert!(!s.key(TerminalKey::press("ArrowUp")), "a named key is not text");

    let seen = s.seen.borrow();
    assert_eq!(seen.downs, ["a", "Enter", "c", "ArrowUp"]);
    assert_eq!(seen.ups, ["a"]);
    assert_eq!(seen.texts, [TextEvent::new("a", TextEventSource::Typed)], "only the unprevented plain character");
    drop(seen);
    s.app.stop();
}

/// The app's key listeners hear every key after the view, including one
/// the view prevented; a key a listener prevents never becomes text.
#[test]
fn app_keys_hear_the_view_keys_and_can_claim_text() {
    let s = scene(true);
    let heard: Rc<RefCell<Vec<(KeyPhase, String)>>> = Rc::default();
    let listener = {
        let heard = heard.clone();
        key_input::add_listener(move |e: &AppKeyEvent| {
            heard.borrow_mut().push((e.phase, e.key.clone()));
            if e.key == "x" {
                KeyOutcome::PreventDefault
            } else {
                KeyOutcome::Default
            }
        })
    };
    drain();
    s.click(5, 1);
    s.key(TerminalKey::press("Enter"));
    s.key(TerminalKey::press("x"));
    s.key(TerminalKey::press("y"));
    assert_eq!(
        heard.borrow().as_slice(),
        [(KeyPhase::Down, "Enter".to_string()), (KeyPhase::Down, "x".to_string()), (KeyPhase::Down, "y".to_string())]
    );
    assert_eq!(s.seen.borrow().downs, ["Enter", "x", "y"], "the view hears first");
    assert_eq!(s.seen.borrow().texts, [TextEvent::new("y", TextEventSource::Typed)]);
    drop(listener);
    s.app.stop();
}

/// A button inside the view fires and focuses the view; a click outside
/// blurs it; a click on the text input moves focus there.
#[test]
fn clicks_inside_keep_focus_and_outside_blur() {
    let s = scene(true);
    assert!(matches!(s.click(1, 0), ClickOutcome::HandlerFired(_)));
    assert_eq!(s.seen.borrow().presses, 1);
    assert_eq!(s.seen.borrow().focus, [true], "a press on a button inside focuses the view");
    s.click(1, 0);
    assert_eq!(s.seen.borrow().focus, [true], "still focused: no repeat");

    s.click(5, 8);
    assert_eq!(s.seen.borrow().focus, [true, false], "a click on the plain root blurs");
    assert!(!text_entry_focused());

    s.click(5, 1);
    assert!(matches!(s.click(1, 3), ClickOutcome::FocusedInput), "the text input row");
    assert_eq!(s.seen.borrow().focus, [true, false, true, false]);
    s.key(TerminalKey::press("q"));
    assert_eq!(s.seen.borrow().typed, ["q"], "keys now edit the input");
    assert_eq!(s.seen.borrow().texts, [], "and not the view");
    s.app.stop();
}

/// Regression for the host's paste path: without bracketed paste a paste
/// arrived as one key per character (each `q` a quit, each line break an
/// Enter). A paste now reaches the focused view whole, and a focused text
/// input inserts it on one line.
#[test]
fn regression_terminal_paste_reaches_the_view_whole() {
    let s = scene(true);
    assert!(!s.paste("nothing focused"), "a paste with nothing focused is dropped");
    s.click(5, 1);
    assert!(s.paste("ls -la\nquit"));
    assert_eq!(s.seen.borrow().texts, [TextEvent::new("ls -la\nquit", TextEventSource::Paste)]);
    assert!(s.seen.borrow().downs.is_empty(), "no keys for a paste");

    s.click(1, 3);
    assert!(s.paste("one\ntwo"));
    assert_eq!(s.seen.borrow().typed, ["onetwo"], "a one-line input drops the line break");
    s.app.stop();
}

#[test]
fn the_handle_focuses_and_blurs_and_focusable_off_drops_focus() {
    let s = scene(true);
    s.handle().focus();
    drain();
    assert_eq!(s.seen.borrow().focus, [true]);
    assert!(s.key(TerminalKey::press("z")));
    s.handle().blur();
    drain();
    assert_eq!(s.seen.borrow().focus, [true, false]);
    assert!(!s.key(TerminalKey::press("w")), "blurred: the view hears nothing");
    assert_eq!(s.seen.borrow().downs, ["z"]);

    s.handle().focus();
    drain();
    // A write from outside a handler commits on the next flush.
    s.focusable.set(false);
    backend_terminal::newcore::schedule_flush();
    drain();
    assert_eq!(s.seen.borrow().focus, [true, false, true, false], "focusable off drops focus");
    s.handle().focus();
    drain();
    assert_eq!(s.seen.borrow().focus.len(), 4, "focus() on a view that isn't focusable does nothing");
    assert!(!matches!(s.click(5, 1), ClickOutcome::FocusedInput), "nor does a click");
    s.app.stop();
}

/// A view without `on_text` hears keys but takes no text: an unprevented
/// key is not consumed (it goes on to the host's `on_key`), a paste is not
/// taken, and it doesn't count as typing.
#[test]
fn a_keys_only_view_takes_no_text() {
    let s = scene(false);
    s.click(5, 1);
    assert!(!text_entry_focused());
    assert!(!s.key(TerminalKey::press("a")));
    assert!(s.key(TerminalKey::press("Enter")));
    assert!(!s.paste("hi"));
    assert_eq!(s.seen.borrow().downs, ["a", "Enter"]);
    assert!(s.seen.borrow().texts.is_empty());
    s.app.stop();
}
