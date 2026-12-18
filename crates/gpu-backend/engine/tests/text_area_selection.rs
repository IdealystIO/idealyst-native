//! A text area's `on_selection_change` on the GPU engine: typing, arrow
//! keys, Shift-selection, a press, the handle's `set_selection` and a value
//! the app writes each report the new byte range, once.
//!
//! Requires a usable wgpu adapter (Metal on macOS); with none the tests skip.
//!
//! Run with: `cargo test -p render-wgpu --features headless --test text_area_selection`

#![cfg(feature = "headless")]

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use render_wgpu::api::{Key, KeyEvent, KeyModifiers, PointerButton, PointerEvent, PointerId};
use render_wgpu::headless::Screenshotter;
use runtime_shared::primitives::text_area::TextAreaHandle;
use runtime_shared::{Color, Length, StyleRules, Tokenized};

type Heard = Rc<RefCell<Vec<Range<usize>>>>;

struct Fixture {
    shot: Screenshotter,
    heard: Heard,
    handle: Rc<RefCell<Option<TextAreaHandle>>>,
    value: Rc<RefCell<Option<runtime_world::Signal<String>>>>,
    _app: render_wgpu::newcore::NewCoreApp,
}

impl Fixture {
    fn start(initial: &'static str) -> Option<Self> {
        let shot = match Screenshotter::new(300, 200) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("[text_area_selection] skipping, no usable wgpu adapter: {e}");
                return None;
            }
        };
        let heard: Heard = Rc::default();
        let handle: Rc<RefCell<Option<TextAreaHandle>>> = Rc::default();
        let value: Rc<RefCell<Option<runtime_world::Signal<String>>>> = Rc::default();
        let app = {
            let (heard, handle, value) = (heard.clone(), handle.clone(), value.clone());
            render_wgpu::newcore::start(shot.backend(), |_| {}, move || {
                let v = runtime_world::signal(initial.to_string());
                *value.borrow_mut() = Some(v);
                let (heard, handle) = (heard.clone(), handle.clone());
                runtime_vocabulary::builders::text_area()
                    .value(v)
                    .on_change(move |s: String| v.set(s))
                    .on_selection_change(move |r| heard.borrow_mut().push(r))
                    .on_handle(move |h| *handle.borrow_mut() = Some(h))
                    .style(StyleRules {
                        width: Some(Tokenized::Literal(Length::Px(200.0))),
                        height: Some(Tokenized::Literal(Length::Px(80.0))),
                        color: Some(Tokenized::Literal(Color("#000000".into()))),
                        ..Default::default()
                    })
                    .build()
            })
        };
        let mut f = Fixture { shot, heard, handle, value, _app: app };
        f.frame();
        Some(f)
    }

    fn frame(&mut self) {
        for _ in 0..2 {
            runtime_shared::scheduling::drain_buffered_microtasks();
            self.shot.capture_rgba();
        }
    }

    fn take(&self) -> Vec<Range<usize>> {
        std::mem::take(&mut *self.heard.borrow_mut())
    }

    fn click(&mut self, at: (f32, f32)) {
        let ev = PointerEvent { id: PointerId::MOUSE, button: PointerButton::Primary, position: at };
        self.shot.host_mut().pointer_down(ev);
        self.shot.host_mut().pointer_up(ev);
        self.frame();
    }

    fn key(&mut self, key: Key, text: Option<&str>, shift: bool) {
        let down = KeyEvent {
            key,
            text: text.map(str::to_string),
            modifiers: KeyModifiers { shift, ..KeyModifiers::default() },
            pressed: true,
            code: String::new(),
            repeat: false,
        };
        self.shot.host_mut().key(&down);
        self.shot.host_mut().key(&KeyEvent { pressed: false, text: None, ..down });
        self.frame();
    }

    fn handle(&self) -> TextAreaHandle {
        self.handle.borrow().clone().expect("handle filled at mount")
    }
}

/// `set_text_area_selection_listener` was the trait's no-op on the GPU
/// engine, so a text area's `on_selection_change` never fired.
#[test]
fn regression_gpu_text_area_on_selection_change_never_fired() {
    let Some(mut f) = Fixture::start("") else { return };
    assert_eq!(f.take(), vec![], "nothing reported at mount");

    f.click((20.0, 20.0));
    f.key(Key::Character, Some("a"), false);
    f.key(Key::Character, Some("é"), false);
    assert_eq!(f.take(), vec![1..1, 3..3], "each typed character moves the caret (bytes: é is two)");

    f.key(Key::ArrowLeft, None, false);
    assert_eq!(f.take(), vec![1..1], "an arrow key");
    f.key(Key::ArrowRight, None, true);
    assert_eq!(f.take(), vec![1..3], "Shift extends the selection");

    f.handle().set_selection(0..1);
    assert_eq!(f.take(), vec![0..1], "a programmatic set_selection, at once");
    f.handle().set_selection(0..1);
    assert_eq!(f.take(), vec![], "the same range is not reported again");

    f.value.borrow().expect("built").set("hello".to_string());
    f.frame();
    assert_eq!(f.take(), vec![5..5], "a value the app writes leaves the caret at its end");
}
