//! Input method composition on the GPU engine (#2876), driven headless
//! through the calls a window shell makes for its platform's IME
//! (`Host::ime_preedit`, `Host::ime_commit`; host-winit forwards winit's
//! `Ime::Preedit` / `Ime::Commit`): the marked text is part of the value
//! and `on_change` hears each step, the field's `on_key_down` sees
//! `composing`, keys leave an open composition alone, the composition
//! draws underlined, and focus moving ends it.
//!
//! Requires a usable wgpu adapter (Metal on macOS); with none the tests skip.
//!
//! Run with: `cargo test -p render-wgpu --features headless --test ime`

#![cfg(feature = "headless")]

use std::cell::RefCell;
use std::rc::Rc;

use render_wgpu::api::{Key, KeyEvent, KeyModifiers};
use render_wgpu::headless::Screenshotter;
use runtime_scene::Element;
use runtime_shared::primitives::key::KeyOutcome;
use runtime_shared::{Color, Length, StyleRules, Tokenized};
use runtime_vocabulary::glue::primitives::text_area::text_area;
use runtime_vocabulary::glue::primitives::text_input::text_input;
use runtime_vocabulary::glue::{view, IntoElement};

const W: u32 = 300;
const H: u32 = 200;

fn try_screenshotter() -> Option<Screenshotter> {
    match Screenshotter::new(W, H) {
        Ok(s) => Some(s),
        Err(e) => {
            eprintln!("[headless test] skipping — no usable wgpu adapter: {e}");
            None
        }
    }
}

fn px(v: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Px(v)))
}

fn field_style(height: f32) -> StyleRules {
    StyleRules {
        width: px(200.0),
        height: px(height),
        flex_shrink: Some(Tokenized::Literal(0.0)),
        color: Some(Tokenized::Literal(Color("#000000".into()))),
        background: Some(Tokenized::Literal(Color("#ffffff".into()))),
        ..Default::default()
    }
}

fn page(children: Vec<Element>) -> Element {
    view(children)
        .with_style(StyleRules {
            width: Some(Tokenized::Literal(Length::Percent(100.0))),
            height: Some(Tokenized::Literal(Length::Percent(100.0))),
            background: Some(Tokenized::Literal(Color("#ffffff".into()))),
            ..Default::default()
        })
        .into_element()
}

type Log<T> = Rc<RefCell<Vec<T>>>;

struct Fixture {
    shot: Screenshotter,
    _app: render_wgpu::newcore::NewCoreApp,
}

impl Fixture {
    fn start(build: impl Fn() -> Element + 'static) -> Option<Self> {
        let shot = try_screenshotter()?;
        let app = render_wgpu::newcore::start(shot.backend(), |_| {}, build);
        let mut f = Fixture { shot, _app: app };
        f.frame();
        Some(f)
    }

    fn frame(&mut self) -> Vec<u8> {
        runtime_shared::scheduling::drain_buffered_microtasks();
        self.shot.capture_rgba();
        runtime_shared::scheduling::drain_buffered_microtasks();
        self.shot.capture_rgba()
    }

    fn key(&mut self, key: Key, text: Option<&str>) {
        let down = KeyEvent {
            key,
            text: text.map(str::to_string),
            modifiers: KeyModifiers::default(),
            pressed: true,
            code: String::new(),
            repeat: false,
        };
        self.shot.host_mut().key(&down);
        self.shot.host_mut().key(&KeyEvent { pressed: false, text: None, ..down });
        self.frame();
    }

    fn preedit(&mut self, text: &str) -> bool {
        let took = self.shot.host_mut().ime_preedit(text, None);
        self.frame();
        took
    }

    fn commit(&mut self, text: &str) -> bool {
        let took = self.shot.host_mut().ime_commit(text);
        self.frame();
        took
    }
}

/// #2876: the GPU host had no input method path at all, so a Japanese or
/// Chinese conversion (or a dead key's accent) could not reach a field.
/// The preedit is part of the value as it changes, `on_key_down` sees
/// `composing` while it is open, an Enter the IME sends then leaves the
/// field alone, and the commit replaces it.
#[test]
fn regression_gpu_ime_composition_never_reached_a_field() {
    let changes: Log<String> = Rc::default();
    let keys: Log<(String, bool)> = Rc::default();
    let build = {
        let (changes, keys) = (changes.clone(), keys.clone());
        move || {
            let (changes, keys) = (changes.clone(), keys.clone());
            let value = runtime_world::signal("ab".to_string());
            page(vec![text_area(value, move |v: String| {
                value.set(v.clone());
                changes.borrow_mut().push(v);
            })
            .on_key_down(move |ev| {
                keys.borrow_mut().push((ev.key.clone(), ev.composing));
                KeyOutcome::Default
            })
            .with_style(field_style(80.0))
            .into_element()])
        }
    };
    let Some(mut f) = Fixture::start(build) else { return };
    assert!(!f.preedit("x"), "no field focused: nothing takes the preedit");

    f.key(Key::Tab, Some("\t"));
    assert!(f.preedit("か"));
    assert!(f.preedit("かな"));
    assert_eq!(*changes.borrow(), ["abか", "abかな"], "on_change hears each step of the composition");

    f.key(Key::Enter, Some("\r"));
    assert_eq!(keys.borrow().last(), Some(&("Enter".to_string(), true)), "on_key_down sees the composition open");
    assert_eq!(changes.borrow().len(), 2, "an Enter during the composition typed no line break");

    assert!(f.preedit(""));
    assert!(f.commit("仮名"));
    assert_eq!(changes.borrow().last().map(String::as_str), Some("ab仮名"), "the commit replaced the composition");

    f.key(Key::Enter, Some("\r"));
    assert_eq!(keys.borrow().last(), Some(&("Enter".to_string(), false)), "closed after the commit");
    assert_eq!(changes.borrow().last().map(String::as_str), Some("ab仮名\n"), "Enter types again");
}

/// The shell turns the IME on only for a field that takes one (not a
/// password), and places its candidate window by the drawn caret.
#[test]
fn ime_is_wanted_by_plain_fields_with_a_caret_area() {
    let build = || {
        let a = runtime_world::signal(String::new());
        let b = runtime_world::signal(String::new());
        page(vec![
            text_input(a, move |v: String| a.set(v)).with_style(field_style(24.0)).into_element(),
            text_input(b, move |v: String| b.set(v)).secure(true).with_style(field_style(24.0)).into_element(),
        ])
    };
    let Some(mut f) = Fixture::start(build) else { return };
    assert!(!f.shot.host_mut().ime_wanted(), "nothing focused");
    f.key(Key::Tab, Some("\t"));
    assert!(f.shot.host_mut().ime_wanted(), "a plain text input takes an IME");
    let (x, y, _w, h) = f.shot.host_mut().ime_cursor_area().expect("the caret drew");
    assert!(x >= 0.0 && x < 200.0 && y >= 0.0 && y < 24.0 && h > 0.0, "inside the first field: {x},{y},{h}");
    f.key(Key::Tab, Some("\t"));
    assert!(!f.shot.host_mut().ime_wanted(), "a password field turns it off");
}

/// The open composition draws underlined: the same text drawn while
/// composing and after its commit differs only by the underline. Moving
/// focus away ends the composition, keeping its text.
#[test]
fn composition_draws_underlined_and_ends_on_blur() {
    let first: Rc<RefCell<String>> = Rc::default();
    let build = {
        let first = first.clone();
        move || {
            let first = first.clone();
            let a = runtime_world::signal(String::new());
            let b = runtime_world::signal(String::new());
            page(vec![
                text_input(a, move |v: String| {
                    a.set(v.clone());
                    *first.borrow_mut() = v;
                })
                .with_style(field_style(24.0))
                .into_element(),
                text_input(b, move |v: String| b.set(v)).with_style(field_style(24.0)).into_element(),
            ])
        }
    };
    let Some(mut f) = Fixture::start(build) else { return };
    f.key(Key::Tab, Some("\t"));
    f.preedit("WWW");
    let composing = f.frame();
    f.preedit("");
    f.commit("WWW");
    let committed = f.frame();
    assert_eq!(*first.borrow(), "WWW");
    assert_ne!(composing, committed, "the composition's underline was drawn");

    f.preedit("x");
    f.key(Key::Tab, Some("\t"));
    f.preedit("y");
    assert_eq!(*first.borrow(), "WWWx", "the composition ended on blur: the next one went to the other field");
}
