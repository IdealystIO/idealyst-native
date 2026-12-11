//! Keyboard focus on the GPU engine, driven headless through the host's
//! pointer and key input: a container's focus-within `on_focus`, and a text
//! field's cancelable `on_blur`.
//!
//! Requires a usable wgpu adapter (Metal on macOS); with none the tests skip.
//!
//! Run with: `cargo test -p render-wgpu --features headless --test focus`

#![cfg(feature = "headless")]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use render_wgpu::api::{Key, KeyEvent, KeyModifiers, PointerButton, PointerEvent, PointerId};
use render_wgpu::headless::Screenshotter;
use runtime_scene::Element;
use runtime_shared::primitives::text_input::BlurOutcome;
use runtime_shared::{Color, Length, StyleRules, Tokenized};
use runtime_vocabulary::glue::primitives::text_input::{text_input, GlueTextInput};
use runtime_vocabulary::glue::{view, IntoElement};

const W: u32 = 300;
const H: u32 = 200;
const FIELD_W: f32 = 120.0;
const FIELD_H: f32 = 24.0;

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

fn field_style() -> StyleRules {
    StyleRules {
        width: px(FIELD_W),
        height: px(FIELD_H),
        color: Some(Tokenized::Literal(Color("#000000".into()))),
        ..Default::default()
    }
}

/// A controlled field whose typed text lands in `value`.
fn field(value: Rc<RefCell<String>>) -> GlueTextInput {
    let query = runtime_world::signal(String::new());
    text_input(query, move |v: String| {
        query.set(v.clone());
        *value.borrow_mut() = v;
    })
    .with_style(field_style())
}

/// The page: fields stacked in a column, one `FIELD_H` row each, from the
/// top left. The rest of the window is plain page.
fn page(children: Vec<Element>, on_focus: Option<Box<dyn Fn(bool)>>) -> Element {
    let page = view(children).with_style(StyleRules {
        width: Some(Tokenized::Literal(Length::Percent(100.0))),
        height: Some(Tokenized::Literal(Length::Percent(100.0))),
        background: Some(Tokenized::Literal(Color("#ffffff".into()))),
        ..Default::default()
    });
    match on_focus {
        Some(h) => page.on_focus(h).into_element(),
        None => page.into_element(),
    }
}

/// The centre of the field in row `row`.
fn row(row: usize) -> (f32, f32) {
    (FIELD_W / 2.0, FIELD_H * row as f32 + FIELD_H / 2.0)
}

const OUTSIDE: (f32, f32) = (250.0, 170.0);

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

    fn typ(&mut self, s: &str) {
        for c in s.chars() {
            self.key(Key::Character, Some(&c.to_string()));
        }
    }
}

type Log = Rc<RefCell<Vec<(&'static str, bool)>>>;

fn recorder(log: &Log, name: &'static str) -> impl Fn(bool) + 'static {
    let log = log.clone();
    move |focused| log.borrow_mut().push((name, focused))
}

fn take(log: &Log) -> Vec<(&'static str, bool)> {
    std::mem::take(&mut *log.borrow_mut())
}

/// LumiTask #2993: a `view`'s focus-within `on_focus` never ran on the GPU
/// engine (it had no `install_focus_handler`). A container must hear
/// focus entering its subtree and leaving it, and nothing for a move
/// between two fields inside it.
#[test]
fn regression_gpu_view_on_focus_within_never_fired() {
    let log: Log = Rc::default();
    let build = {
        let log = log.clone();
        move || {
            let sink = Rc::new(RefCell::new(String::new()));
            // Rows 0 and 1 in group A, row 2 in group B.
            let a = view(vec![
                field(sink.clone()).into_element(),
                field(sink.clone()).into_element(),
            ])
            .on_focus(recorder(&log, "a"))
            .into_element();
            let b = view(vec![field(sink.clone()).into_element()]).on_focus(recorder(&log, "b")).into_element();
            page(vec![a, b], Some(Box::new(recorder(&log, "page"))))
        }
    };
    let Some(mut f) = Fixture::start(build) else { return };
    assert_eq!(take(&log), vec![], "nothing focused at mount");

    f.click(row(0));
    assert_eq!(take(&log), vec![("page", true), ("a", true)], "focus entered the page and group A");

    f.click(row(1));
    assert_eq!(take(&log), vec![], "a move inside group A is not a transition for it or the page");

    f.click(row(2));
    assert_eq!(take(&log), vec![("a", false), ("b", true)], "focus left A and entered B");

    f.click(OUTSIDE);
    assert_eq!(take(&log), vec![("b", false), ("page", false)], "a press outside left B and the page");
}

/// LumiTask #2993: a text field's cancelable `on_blur` was ignored on the
/// GPU engine, so focus left even when the handler answered
/// `BlurOutcome::Keep`. A `Keep` must hold focus (and the caret: typing
/// still lands in the field) through a press outside and Escape; an
/// `Allow` lets it go.
#[test]
fn regression_gpu_text_input_on_blur_veto_ignored() {
    let log: Log = Rc::default();
    let value = Rc::new(RefCell::new(String::new()));
    let outcome = Rc::new(Cell::new(BlurOutcome::Keep));
    let asked = Rc::new(Cell::new(0u32));
    let build = {
        let (log, value, outcome, asked) = (log.clone(), value.clone(), outcome.clone(), asked.clone());
        move || {
            let (outcome, asked) = (outcome.clone(), asked.clone());
            let input = field(value.clone())
                .on_focus(recorder(&log, "field"))
                .on_blur(move || {
                    asked.set(asked.get() + 1);
                    outcome.get()
                })
                .into_element();
            page(vec![view(vec![input]).on_focus(recorder(&log, "group")).into_element()], None)
        }
    };
    let Some(mut f) = Fixture::start(build) else { return };

    f.click(row(0));
    f.typ("a");
    assert_eq!(take(&log), vec![("field", true), ("group", true)]);

    f.click(OUTSIDE);
    assert_eq!(asked.get(), 1, "a press outside asks the field's on_blur");
    assert_eq!(take(&log), vec![], "Keep: no blur reported");
    f.typ("b");
    assert_eq!(*value.borrow(), "ab", "Keep: the field keeps focus and its caret");

    f.key(Key::Escape, None);
    assert_eq!(asked.get(), 2, "Escape asks too");
    f.typ("c");
    assert_eq!(*value.borrow(), "abc", "Keep holds through Escape");

    outcome.set(BlurOutcome::Allow);
    f.click(OUTSIDE);
    assert_eq!(asked.get(), 3);
    assert_eq!(take(&log), vec![("field", false), ("group", false)], "Allow: the blur goes through");
    f.typ("d");
    assert_eq!(*value.borrow(), "abc", "the field no longer takes typing");
}
