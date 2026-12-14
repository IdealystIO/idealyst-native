//! A focusable `view` on the GPU engine (#3034), driven headless through
//! the calls a shell makes: `Host::pointer_down` / `pointer_up`,
//! `Host::key`, `Host::ime_preedit` / `ime_commit`. The view takes the
//! focus slot a text field uses: a press focuses it, it is a Tab stop, its
//! `on_key_down` / `on_key_up` run before the app's keys, an unprevented
//! character becomes `on_text` (`Typed`), an input method's commit
//! becomes `Ime`, and the platform's paste shortcut becomes `Paste`.
//!
//! Requires a usable wgpu adapter (Metal on macOS); with none the tests skip.
//!
//! Run with: `cargo test -p render-wgpu --features headless --test focusable_view`

#![cfg(feature = "headless")]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use render_api::{Clipboard, PointerButton, PointerEvent, PointerId};
use render_wgpu::api::{Key, KeyEvent, KeyModifiers};
use render_wgpu::headless::Screenshotter;
use runtime_shared::primitives::key::KeyOutcome;
use runtime_shared::{Color, Length, StyleRules, TextEventSource, Tokenized};
use runtime_vocabulary::glue::primitives::text_input::text_input;
use runtime_vocabulary::glue::{view, IntoElement, Ref, ViewHandle};
use runtime_world::{signal, Signal};

const W: u32 = 300;
const H: u32 = 200;
/// Inside the text field (`y` 0..40) and inside the focusable view
/// (`y` 50..150).
const ON_FIELD: (f32, f32) = (20.0, 20.0);
const ON_VIEW: (f32, f32) = (100.0, 100.0);

fn px(v: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Px(v)))
}

fn sized(w: f32, h: f32) -> StyleRules {
    StyleRules {
        width: px(w),
        height: px(h),
        flex_shrink: Some(Tokenized::Literal(0.0)),
        background: Some(Tokenized::Literal(Color("#ffffff".into()))),
        ..Default::default()
    }
}

#[derive(Default)]
struct Log {
    keys: RefCell<Vec<String>>,
    ups: RefCell<Vec<String>>,
    texts: RefCell<Vec<(String, TextEventSource)>>,
    focus: RefCell<Vec<bool>>,
}

#[derive(Default)]
struct TestClipboard(RefCell<Option<String>>);

impl Clipboard for TestClipboard {
    fn read_text(&self) -> Option<String> {
        self.0.borrow().clone()
    }
    fn write_text(&self, text: &str) {
        *self.0.borrow_mut() = Some(text.to_string());
    }
}

struct Fixture {
    shot: Screenshotter,
    _app: render_wgpu::newcore::NewCoreApp,
    log: Rc<Log>,
    view: Ref<ViewHandle>,
    focusable: Signal<bool>,
}

impl Fixture {
    /// A text field above a focusable view (with `on_text` when `text`).
    /// The view prevents `x`.
    fn start(text: bool) -> Option<Self> {
        let shot = match Screenshotter::new(W, H) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("[headless test] skipping — no usable wgpu adapter: {e}");
                return None;
            }
        };
        let log = Rc::new(Log::default());
        let r: Ref<ViewHandle> = Ref::new();
        let slot: Rc<Cell<Option<Signal<bool>>>> = Rc::default();
        let app = {
            let (log, slot) = (log.clone(), slot.clone());
            render_wgpu::newcore::start(shot.backend(), |_| {}, move || {
                let focusable = signal(true);
                slot.set(Some(focusable));
                let (l1, l2, l3, l4) = (log.clone(), log.clone(), log.clone(), log.clone());
                let mut term = view(vec![])
                    .with_style(StyleRules { margin_top: px(10.0), ..sized(200.0, 100.0) })
                    .focusable(focusable)
                    .on_key_down(move |ev| {
                        l1.keys.borrow_mut().push(ev.key.clone());
                        if ev.key == "x" { KeyOutcome::PreventDefault } else { KeyOutcome::Default }
                    })
                    .on_key_up(move |ev| {
                        l2.ups.borrow_mut().push(ev.key.clone());
                        KeyOutcome::Default
                    })
                    .on_focus_change(move |f| l3.focus.borrow_mut().push(f))
                    .bind(r);
                if text {
                    term = term.on_text(move |ev| l4.texts.borrow_mut().push((ev.text.clone(), ev.source)));
                }
                let value = signal(String::new());
                let field = text_input(value, move |v: String| value.set(v)).with_style(sized(200.0, 40.0));
                view(vec![field.into_element(), term.into_element()])
                    .with_style(StyleRules {
                        width: Some(Tokenized::Literal(Length::Percent(100.0))),
                        height: Some(Tokenized::Literal(Length::Percent(100.0))),
                        ..Default::default()
                    })
                    .into_element()
            })
        };
        let mut f = Fixture { shot, _app: app, log, view: r, focusable: slot.get().expect("build ran") };
        f.frame();
        Some(f)
    }

    fn frame(&mut self) {
        runtime_shared::scheduling::drain_buffered_microtasks();
        self.shot.capture_rgba();
        runtime_shared::scheduling::drain_buffered_microtasks();
        self.shot.capture_rgba();
    }

    fn click(&mut self, at: (f32, f32)) {
        let ev = PointerEvent { id: PointerId::MOUSE, button: PointerButton::Primary, position: at };
        self.shot.host_mut().pointer_down(ev);
        self.shot.host_mut().pointer_up(ev);
        self.frame();
    }

    fn key_with(&mut self, key: Key, text: Option<&str>, modifiers: KeyModifiers) {
        // A shell sends the physical key's `code` with both halves; the
        // release has no text, so its key name comes from the code.
        let code = match text {
            Some(t) if t.len() == 1 && t.chars().all(|c| c.is_ascii_alphabetic()) => format!("Key{}", t.to_ascii_uppercase()),
            _ => String::new(),
        };
        let down = KeyEvent { key, text: text.map(str::to_string), modifiers, pressed: true, code, repeat: false };
        self.shot.host_mut().key(&down);
        self.shot.host_mut().key(&KeyEvent { pressed: false, text: None, ..down });
        self.frame();
    }

    fn key(&mut self, key: Key, text: Option<&str>) {
        self.key_with(key, text, KeyModifiers::default());
    }

    fn texts(&self) -> Vec<(String, TextEventSource)> {
        self.log.texts.borrow().clone()
    }
}

/// REGRESSION (ade's terminal, #3034): a press on a view could not give it
/// keyboard focus, so a terminal kept a hidden text field to hear keys. A
/// press on a focusable view focuses it with nothing else in the tree, its
/// handlers hear the keys, and an unprevented character is its text.
#[test]
fn regression_press_focuses_a_focusable_view_and_its_keys_become_text() {
    let Some(mut f) = Fixture::start(true) else { return };
    f.click(ON_VIEW);
    assert_eq!(*f.log.focus.borrow(), [true], "a press focuses the view");
    assert!(f.shot.host_mut().ime_wanted(), "a text view takes an input method");
    assert!(f.shot.host_mut().focused_input_layout().is_some(), "and wants the keyboard");

    f.key(Key::Character, Some("a"));
    f.key(Key::Character, Some("x"));
    f.key(Key::Enter, Some("\r"));
    f.key(Key::ArrowUp, None);
    assert_eq!(*f.log.keys.borrow(), ["a", "x", "Enter", "ArrowUp"]);
    assert_eq!(*f.log.ups.borrow(), ["a", "x", "Enter", "ArrowUp"], "releases reach on_key_up");
    assert_eq!(f.texts(), [("a".to_string(), TextEventSource::Typed)], "only the unprevented character is text");

    // A press inside the focused view keeps it focused.
    f.click(ON_VIEW);
    assert_eq!(*f.log.focus.borrow(), [true]);
    // A press on the field moves focus there.
    f.click(ON_FIELD);
    assert_eq!(*f.log.focus.borrow(), [true, false]);
}

/// An input method's commit is one `Ime` event; its composition is taken
/// and not shown (commit-only).
#[test]
fn ime_commit_reaches_on_text_and_preedit_is_swallowed() {
    let Some(mut f) = Fixture::start(true) else { return };
    f.click(ON_VIEW);
    assert!(f.shot.host_mut().ime_preedit("に", None), "the view takes the composition");
    assert!(f.texts().is_empty(), "a composition is not text");
    assert!(f.shot.host_mut().ime_commit("日本"));
    f.frame();
    assert_eq!(f.texts(), [("日本".to_string(), TextEventSource::Ime)]);
}

/// The platform's paste shortcut reads the clipboard into `on_text`.
#[test]
fn paste_shortcut_reaches_on_text() {
    let Some(mut f) = Fixture::start(true) else { return };
    let clip = Rc::new(TestClipboard::default());
    clip.write_text("ls -la\n");
    f.shot.host_mut().set_clipboard(clip);
    f.click(ON_VIEW);
    // Exactly one of these is the platform's shortcut; the other is a
    // chord that types nothing.
    f.key_with(Key::Character, Some("v"), KeyModifiers { ctrl: true, ..Default::default() });
    f.key_with(Key::Character, Some("v"), KeyModifiers { meta: true, ..Default::default() });
    assert_eq!(f.texts(), [("ls -la\n".to_string(), TextEventSource::Paste)]);
}

/// The view is a Tab stop after the field; a Tab it prevents stays.
#[test]
fn focusable_view_is_a_tab_stop_and_a_prevented_tab_stays() {
    let Some(mut f) = Fixture::start(false) else { return };
    f.click(ON_FIELD);
    f.key(Key::Tab, None);
    assert_eq!(*f.log.focus.borrow(), [true], "Tab from the field lands on the view");
    assert!(!f.shot.host_mut().ime_wanted(), "a keys-only view takes no input method");
    assert!(f.shot.host_mut().focused_input_layout().is_none(), "nor raises a keyboard");
    f.key(Key::Character, Some("q"));
    assert!(f.texts().is_empty(), "no on_text: no text");
    f.key(Key::Tab, None);
    assert_eq!(*f.log.focus.borrow(), [true, false], "an unprevented Tab moves on");
}

/// `ViewHandle::focus` / `blur` move focus from code, and turning
/// `focusable` off drops a held focus.
#[test]
fn handle_focus_blur_and_focusable_off() {
    let Some(mut f) = Fixture::start(true) else { return };
    f.view.with(|h| h.focus());
    f.frame();
    assert_eq!(*f.log.focus.borrow(), [true]);
    f.view.with(|h| h.blur());
    f.frame();
    assert_eq!(*f.log.focus.borrow(), [true, false]);
    f.view.with(|h| h.focus());
    f.frame();
    f.focusable.set(false);
    f.frame();
    f.key(Key::Character, Some("a"));
    assert_eq!(*f.log.focus.borrow(), [true, false, true, false], "focusable off drops focus");
    assert!(f.log.keys.borrow().is_empty(), "and the view hears no more keys");
    f.view.with(|h| h.focus());
    f.frame();
    assert_eq!(f.log.focus.borrow().len(), 4, "focus() on a view that isn't focusable does nothing");
}

/// `Host::paste_text` (a browser's `paste` event, from the web canvas
/// host) reaches a focused view's `on_text` as `Paste`; with nothing
/// focused nothing takes it.
#[test]
fn paste_text_reaches_a_focused_view() {
    let Some(mut f) = Fixture::start(true) else { return };
    assert!(!f.shot.host_mut().paste_text("nothing focused"));
    f.click(ON_VIEW);
    assert!(f.shot.host_mut().paste_text("echo hi\n"));
    assert!(!f.shot.host_mut().paste_text(""), "an empty paste is nothing");
    f.frame();
    assert_eq!(f.texts(), [("echo hi\n".to_string(), TextEventSource::Paste)]);
}
