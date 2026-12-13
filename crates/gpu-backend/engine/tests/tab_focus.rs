//! Tab / Shift+Tab focus traversal on the GPU engine (#2876), driven
//! headless through the host's key input: Tab moves among the enabled text
//! fields in tree order and wraps, Shift+Tab goes back, a field tabbed into
//! has its value selected, an app that claims Tab keeps it, and a field
//! below a scroll view's fold is scrolled into view.
//!
//! Requires a usable wgpu adapter (Metal on macOS); with none the tests skip.
//!
//! Run with: `cargo test -p render-wgpu --features headless --test tab_focus`

#![cfg(feature = "headless")]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use render_wgpu::api::{Key, KeyEvent, KeyModifiers};
use render_wgpu::headless::Screenshotter;
use runtime_scene::Element;
use runtime_shared::primitives::key::KeyOutcome;
use runtime_shared::{Color, Length, PointerEvents, StyleRules, Tokenized};
use runtime_vocabulary::glue::primitives::scroll_view::scroll_view;
use runtime_vocabulary::glue::primitives::text_input::{text_input, GlueTextInput};
use runtime_vocabulary::glue::{view, IntoElement};

const W: u32 = 300;
const H: u32 = 200;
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
        width: px(120.0),
        height: px(FIELD_H),
        flex_shrink: Some(Tokenized::Literal(0.0)),
        color: Some(Tokenized::Literal(Color("#000000".into()))),
        ..Default::default()
    }
}

/// A controlled field starting at `initial`, its value mirrored in `value`.
fn field(initial: &str, value: Rc<RefCell<String>>) -> GlueTextInput {
    *value.borrow_mut() = initial.to_string();
    let text = runtime_world::signal(initial.to_string());
    text_input(text, move |v: String| {
        text.set(v.clone());
        *value.borrow_mut() = v;
    })
    .with_style(field_style())
}

fn page(children: Vec<Element>) -> Element {
    view(children)
        .with_style(StyleRules {
            width: Some(Tokenized::Literal(Length::Percent(100.0))),
            height: Some(Tokenized::Literal(Length::Percent(100.0))),
            ..Default::default()
        })
        .into_element()
}

type Values = Vec<Rc<RefCell<String>>>;

fn values(n: usize) -> Values {
    (0..n).map(|_| Rc::default()).collect()
}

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

    /// Press and release `key`; whether the host used the press.
    fn key_with(&mut self, key: Key, text: Option<&str>, modifiers: KeyModifiers) -> bool {
        let down = KeyEvent {
            key,
            text: text.map(str::to_string),
            modifiers,
            pressed: true,
            code: String::new(),
            repeat: false,
        };
        let used = self.shot.host_mut().key(&down);
        self.shot.host_mut().key(&KeyEvent { pressed: false, text: None, ..down });
        self.frame();
        used
    }

    fn tab(&mut self) -> bool {
        self.key_with(Key::Tab, Some("\t"), KeyModifiers::default())
    }

    fn shift_tab(&mut self) -> bool {
        self.key_with(Key::Tab, Some("\t"), KeyModifiers { shift: true, ..Default::default() })
    }

    fn typ(&mut self, s: &str) {
        for c in s.chars() {
            self.key_with(Key::Character, Some(&c.to_string()), KeyModifiers::default());
        }
    }
}

fn snapshot(v: &Values) -> Vec<String> {
    v.iter().map(|s| s.borrow().clone()).collect()
}

/// #2876: Tab did nothing on the GPU host: focus never left the field it
/// was in, and with no field focused no field took it. It must move among
/// the enabled fields in tree order (skipping a disabled one and one under
/// `pointer_events: none`), wrap past the last, go back with Shift+Tab, and
/// select the value of the field it lands in, so typing replaces it.
#[test]
fn regression_gpu_tab_never_moved_focus() {
    let v = values(5);
    let build = {
        let v = v.clone();
        move || {
            page(vec![
                field("a", v[0].clone()).into_element(),
                field("b", v[1].clone()).disabled(true).into_element(),
                view(vec![field("c", v[2].clone()).into_element()])
                    .with_style(StyleRules { pointer_events: Some(PointerEvents::None), ..Default::default() })
                    .into_element(),
                // Nested in a container: still in tree order.
                view(vec![field("d", v[3].clone()).into_element()]).into_element(),
                field("e", v[4].clone()).into_element(),
            ])
        }
    };
    let Some(mut f) = Fixture::start(build) else { return };

    assert!(f.tab(), "Tab with nothing focused focuses the first field");
    f.typ("1");
    assert_eq!(snapshot(&v), ["1", "b", "c", "d", "e"], "the first field took focus with its value selected");

    assert!(f.tab());
    f.typ("4");
    assert_eq!(snapshot(&v)[3], "4", "the disabled field and the inert one were skipped");

    f.tab();
    f.typ("5");
    assert_eq!(snapshot(&v)[4], "5");

    f.tab();
    f.typ("x");
    assert_eq!(snapshot(&v)[0], "x", "Tab past the last field wraps to the first");

    f.shift_tab();
    f.typ("y");
    assert_eq!(snapshot(&v)[4], "y", "Shift+Tab goes back, wrapping past the first");

    f.shift_tab();
    f.typ("z");
    assert_eq!(snapshot(&v), ["x", "b", "c", "z", "y"], "no Tab typed a tab character");
}

/// A field whose `on_key_down` claims Tab keeps focus (an editor that
/// indents), and a Command/Control/Alt chord is a shortcut, not traversal.
#[test]
fn claimed_tab_and_tab_chords_do_not_move_focus() {
    let v = values(2);
    let claimed = Rc::new(Cell::new(0u32));
    let build = {
        let (v, claimed) = (v.clone(), claimed.clone());
        move || {
            let claimed = claimed.clone();
            page(vec![
                field("", v[0].clone())
                    .on_key_down(move |ev| {
                        if ev.key == "Tab" {
                            claimed.set(claimed.get() + 1);
                            KeyOutcome::PreventDefault
                        } else {
                            KeyOutcome::Default
                        }
                    })
                    .into_element(),
                field("", v[1].clone()).into_element(),
            ])
        }
    };
    let Some(mut f) = Fixture::start(build) else { return };
    f.tab();
    assert_eq!(claimed.get(), 0, "Tab from nothing focused reached no field's on_key_down");
    f.tab();
    assert_eq!(claimed.get(), 1, "the field heard Tab and claimed it");
    f.typ("q");
    assert_eq!(snapshot(&v), ["q", ""], "focus stayed in the field that claimed Tab");

    f.key_with(Key::Tab, Some("\t"), KeyModifiers { ctrl: true, ..Default::default() });
    f.typ("r");
    assert_eq!(snapshot(&v)[0], "qr", "Control+Tab is not traversal");
}

/// With no field on screen, Tab is not the host's: the key goes unused.
#[test]
fn tab_with_no_fields_is_unused() {
    let Some(mut f) = Fixture::start(|| page(vec![view(vec![]).into_element()])) else { return };
    assert!(!f.tab());
}

/// A field below a scroll view's fold is scrolled into view when Tab
/// reaches it, the least distance that shows it, as a browser does.
#[test]
fn tab_scrolls_the_field_into_view() {
    const VIEW_H: f32 = 60.0;
    let v = values(6);
    let scrolled = Rc::new(Cell::new(0.0f32));
    let build = {
        let (v, scrolled) = (v.clone(), scrolled.clone());
        move || {
            let scrolled = scrolled.clone();
            let fields: Vec<Element> = v.iter().map(|s| field("", s.clone()).into_element()).collect();
            page(vec![scroll_view(fields)
                .on_scroll(move |_, y| scrolled.set(y))
                .with_style(StyleRules { width: px(200.0), height: px(VIEW_H), ..Default::default() })
                .into_element()])
        }
    };
    let Some(mut f) = Fixture::start(build) else { return };
    f.tab();
    f.tab();
    assert_eq!(scrolled.get(), 0.0, "the second field is in view: no scroll");
    f.tab();
    f.tab();
    // The fourth field spans 72..96: its bottom aligned with the view's.
    assert_eq!(scrolled.get(), 4.0 * FIELD_H - VIEW_H, "the fourth field scrolled up to the bottom edge");
    f.shift_tab();
    f.shift_tab();
    f.shift_tab();
    assert_eq!(scrolled.get(), 0.0, "Shift+Tab back to the first scrolls up to its top");
}
