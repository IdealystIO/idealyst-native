//! The keyboard a phone-preview skin draws follows the focused field's
//! `keyboard` and `return_key`: a digit pad for a number field, `@` for an
//! email field, the return key labelled "Go". Driven through a real
//! `Renderer` and the host's pointer input: the skin records the keys it is
//! asked to draw, and a press on a drawn key types it, so paint and
//! hit-test agree on the layout.
//!
//! Skips without a wgpu adapter, like `headless_screenshot.rs`.
//! Run with: `cargo test -p render-wgpu --features headless --test drawn_keyboard`

#![cfg(feature = "headless")]

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use render_api::{PointerButton, PointerEvent, PointerId};
use render_text::Buffer;
use render_wgpu::headless::Screenshotter;
use render_wgpu::keyboard::{letter, KeyAction, KeySpec, LaidKey, LayoutMetrics};
use render_wgpu::pipeline::Instance as RectInstance;
use render_wgpu::text::StagedText;
use render_wgpu::{NavigatorHeaderChrome, NavigatorHeaderHit, Painter, TextFieldPaint};
use runtime_shared::primitives::text_input::{KeyboardKind, ReturnKey};
use runtime_shared::{Color, ColorScheme, Length, Platform, StyleRules, Tokenized};

/// The keys the skin was last asked to draw: label and rect.
type Drawn = Rc<RefCell<Vec<(&'static str, (f32, f32, f32, f32))>>>;

/// A phone skin with a small text keyboard (two letter rows, backspace,
/// space and return) that records what it draws.
struct Phone(Drawn);

impl Painter for Phone {
    fn platform(&self) -> Platform {
        Platform::Ios
    }

    fn paint_text_field<'a>(
        &self,
        paint: &TextFieldPaint<'a>,
        rects: &mut Vec<RectInstance>,
        texts: &mut Vec<StagedText<'a>>,
    ) {
        render_wgpu::widgets::standard::paint_text_field(paint, rects, texts);
    }

    fn keyboard_rows(&self) -> Vec<Vec<KeySpec>> {
        vec![
            vec![letter('a', "a"), letter('b', "b"), letter('c', "c")],
            vec![letter('d', "d"), KeySpec { label: "⌫", action: KeyAction::Backspace, width_units: 1.0 }],
            vec![
                KeySpec { label: "space", action: KeyAction::Space, width_units: 4.0 },
                KeySpec { label: "return", action: KeyAction::Enter, width_units: 2.0 },
            ],
        ]
    }

    fn keyboard_layout_metrics(&self) -> LayoutMetrics {
        LayoutMetrics { key_gap: 4.0, row_gap: 4.0, side_margin: 4.0, vert_margin: 4.0 }
    }

    fn paint_keyboard<'a>(
        &self,
        _keyboard_rect: (f32, f32, f32, f32),
        laid_keys: &[LaidKey],
        _pressed_label: Option<&'static str>,
        _glyphs: &'a HashMap<&'static str, Buffer>,
        _rects: &mut Vec<RectInstance>,
        _texts: &mut Vec<StagedText<'a>>,
    ) {
        *self.0.borrow_mut() = laid_keys.iter().map(|k| (k.label, (k.x, k.y, k.w, k.h))).collect();
    }

    fn paint_navigator_header<'a, 'b>(
        &self,
        _rect: (f32, f32, f32, f32),
        _chrome: NavigatorHeaderChrome<'a, 'b>,
        _rects: &mut Vec<RectInstance>,
        _texts: &mut Vec<StagedText<'a>>,
        _hit_regions: &mut Vec<NavigatorHeaderHit>,
    ) {
    }
}

struct Fixture {
    shot: Screenshotter,
    drawn: Drawn,
    value: Rc<RefCell<String>>,
    _app: render_wgpu::newcore::NewCoreApp,
}

impl Fixture {
    /// An autofocused field with `keyboard` and `return_key`, so the
    /// keyboard is up from the first frame.
    fn start(keyboard: KeyboardKind, return_key: ReturnKey) -> Option<Self> {
        let drawn: Drawn = Rc::default();
        let skin = Rc::new(Phone(drawn.clone()));
        let shot = match Screenshotter::with_color_scheme_and_skin(320, 640, ColorScheme::Light, skin) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("[drawn_keyboard] skipping, no usable wgpu adapter: {e}");
                return None;
            }
        };
        let value = Rc::new(RefCell::new(String::new()));
        let sink = value.clone();
        let app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || {
            let v = runtime_world::signal(String::new());
            let sink = sink.clone();
            runtime_vocabulary::builders::text_input()
                .value(v)
                .on_change(move |s: String| {
                    *sink.borrow_mut() = s.clone();
                    v.set(s);
                })
                .keyboard(keyboard)
                .return_key(return_key)
                .autofocus(true)
                .style(StyleRules {
                    width: Some(Tokenized::Literal(Length::Px(200.0))),
                    color: Some(Tokenized::Literal(Color("#000000".into()))),
                    ..Default::default()
                })
                .build()
        });
        let mut f = Fixture { shot, drawn, value, _app: app };
        f.frame();
        Some(f)
    }

    fn frame(&mut self) {
        for _ in 0..2 {
            runtime_shared::scheduling::drain_buffered_microtasks();
            self.shot.capture_rgba();
        }
    }

    fn labels(&self) -> Vec<&'static str> {
        self.drawn.borrow().iter().map(|(l, _)| *l).collect()
    }

    /// Press the drawn key labelled `label`, at its centre.
    fn tap(&mut self, label: &str) {
        let (x, y, w, h) = self
            .drawn
            .borrow()
            .iter()
            .find(|(l, _)| *l == label)
            .unwrap_or_else(|| panic!("no key {label:?} drawn"))
            .1;
        let ev = PointerEvent { id: PointerId::MOUSE, button: PointerButton::Primary, position: (x + w / 2.0, y + h / 2.0) };
        self.shot.host_mut().pointer_down(ev);
        self.shot.host_mut().pointer_up(ev);
        self.frame();
    }
}

/// The preview skins' drawn keyboard was always the text keyboard with a
/// "return" key, whatever the field's `keyboard` / `return_key`.
#[test]
fn regression_drawn_keyboard_ignored_keyboard_kind_and_return_key() {
    let Some(mut f) = Fixture::start(KeyboardKind::Email, ReturnKey::Go) else { return };
    let labels = f.labels();
    assert!(labels.contains(&"@") && labels.contains(&"."), "an email keyboard has @ and .: {labels:?}");
    assert!(labels.contains(&"Go") && !labels.contains(&"return"), "the return key says Go: {labels:?}");
    f.tap("a");
    f.tap("@");
    f.tap("b");
    f.tap(".");
    f.tap("c");
    assert_eq!(*f.value.borrow(), "a@b.c", "the drawn keys type what they show");
}

#[test]
fn a_number_field_draws_and_types_on_a_digit_pad() {
    let Some(mut f) = Fixture::start(KeyboardKind::Number, ReturnKey::Default) else { return };
    let labels = f.labels();
    for d in ["0", "1", "5", "9", "⌫", "return"] {
        assert!(labels.contains(&d), "{d} on the pad: {labels:?}");
    }
    assert!(!labels.contains(&"a"), "no letters on a digit pad: {labels:?}");
    f.tap("4");
    f.tap("2");
    f.tap("⌫");
    f.tap("7");
    assert_eq!(*f.value.borrow(), "47");
}

#[test]
fn a_url_field_draws_slash_and_dot_in_place_of_the_space_bar() {
    let Some(f) = Fixture::start(KeyboardKind::Url, ReturnKey::Default) else { return };
    let labels = f.labels();
    assert!(labels.contains(&"/") && labels.contains(&"."), "{labels:?}");
    assert!(!labels.contains(&"space"), "an address has no spaces: {labels:?}");
}
