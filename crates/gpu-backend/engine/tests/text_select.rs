//! Selecting read-only text on the GPU host to copy it (#2876): presses
//! through `Host::pointer_*` and keys through `Host::key`, a real
//! `Renderer` laying the text out, and a clipboard standing in for the
//! system's. What was selected is read back through the copy shortcut.
//!
//! Needs a wgpu adapter (Metal on macOS); with none the tests skip.

#![cfg(feature = "headless")]

use std::cell::RefCell;
use std::rc::Rc;

use render_api::{Clipboard, Key, KeyEvent, KeyModifiers, PointerButton, PointerEvent, PointerId};
use render_wgpu::headless::Screenshotter;
use render_wgpu::NativeSkin;
use runtime_scene::Element;
use runtime_shared::{Color, ColorScheme, Length, Platform, StyleRules, Tokenized, UserSelect};

const TEXT: &str = "alpha beta gamma";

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

/// How the text under test is made selectable, or not.
#[derive(Clone, Copy)]
enum How {
    /// A plain text: not selectable.
    Plain,
    /// `text(selectable = true)`.
    Prop,
    /// A plain text under `user_select: Text`.
    AncestorText,
    /// A selectable text under `user_select: None`: still selectable, its
    /// prop being its own `user-select: text`.
    AncestorNone,
    /// A plain text under `user_select: All`.
    AncestorAll,
}

struct Fixture {
    shot: Screenshotter,
    clip: Rc<TestClipboard>,
    _app: Box<dyn std::any::Any>,
}

fn label(selectable: bool) -> Element {
    runtime_vocabulary::builders::text()
        .content(TEXT)
        .selectable(selectable)
        .style(StyleRules {
            color: Some(Tokenized::Literal(Color("#000000".into()))),
            font_size: Some(Tokenized::Literal(Length::Px(20.0))),
            ..Default::default()
        })
        .build()
}

fn page(user_select: Option<UserSelect>, child: Element) -> Element {
    runtime_vocabulary::view()
        .style(StyleRules {
            width: Some(Tokenized::Literal(Length::Percent(100.0))),
            height: Some(Tokenized::Literal(Length::Percent(100.0))),
            background: Some(Tokenized::Literal(Color("#ffffff".into()))),
            user_select,
            ..Default::default()
        })
        .child(child)
        .build()
}

fn mount(how: How) -> Option<Fixture> {
    let skin = Rc::new(NativeSkin::new(Platform::MacOs));
    let mut shot = match Screenshotter::with_color_scheme_and_skin(400, 100, ColorScheme::Light, skin) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[text_select] skipping, no usable wgpu adapter: {e}");
            return None;
        }
    };
    let app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || match how {
        How::Plain => page(None, label(false)),
        How::Prop => page(None, label(true)),
        How::AncestorText => page(Some(UserSelect::Text), label(false)),
        How::AncestorNone => page(Some(UserSelect::None), label(true)),
        How::AncestorAll => page(Some(UserSelect::All), label(false)),
    });
    let clip = Rc::new(TestClipboard::default());
    shot.host_mut().set_clipboard(clip.clone());
    shot.capture_rgba();
    Some(Fixture { shot, clip, _app: Box::new(app) })
}

impl Fixture {
    fn mouse(&mut self, phase: &str, at: (f32, f32)) {
        let ev = PointerEvent { id: PointerId::MOUSE, button: PointerButton::Primary, position: at };
        let host = self.shot.host_mut();
        match phase {
            "down" => host.pointer_down(ev),
            "move" => host.pointer_move(ev),
            _ => host.pointer_up(ev),
        }
        self.shot.capture_rgba();
    }

    fn drag(&mut self, from: (f32, f32), to: (f32, f32)) {
        self.mouse("down", from);
        self.mouse("move", to);
        self.mouse("up", to);
    }

    fn click(&mut self, at: (f32, f32)) {
        self.mouse("down", at);
        self.mouse("up", at);
    }

    /// Press Cmd + `letter` (the macOS shortcut modifier).
    fn chord(&mut self, letter: char) -> bool {
        let down = KeyEvent {
            key: Key::Character,
            text: None,
            modifiers: KeyModifiers { meta: true, ..Default::default() },
            pressed: true,
            code: format!("Key{}", letter.to_ascii_uppercase()),
            repeat: false,
        };
        let host = self.shot.host_mut();
        let took = host.key(&down);
        host.key(&KeyEvent { pressed: false, ..down });
        host.modifiers_changed(KeyModifiers::default());
        took
    }

    /// Copy, and what reached the clipboard.
    fn copied(&mut self) -> Option<String> {
        *self.clip.0.borrow_mut() = None;
        self.chord('c');
        self.clip.read_text()
    }
}

/// Vertical middle of the text's first line.
const Y: f32 = 12.0;

#[test]
fn dragging_across_selectable_text_selects_and_copies_it() {
    let Some(mut f) = mount(How::Prop) else { return };
    f.drag((0.5, Y), (390.0, Y));
    assert_eq!(f.copied().as_deref(), Some(TEXT), "a drag past the end selects it all");
    f.drag((0.5, Y), (30.0, Y));
    let part = f.copied().expect("a partial drag selects something");
    assert!(!part.is_empty() && TEXT.starts_with(&part) && part.len() < TEXT.len(), "a prefix, got {part:?}");
}

#[test]
fn double_click_selects_a_word_and_triple_click_the_paragraph() {
    let Some(mut f) = mount(How::Prop) else { return };
    f.click((5.0, Y));
    f.click((5.0, Y));
    assert_eq!(f.copied().as_deref(), Some("alpha"));
    f.click((5.0, Y));
    assert_eq!(f.copied().as_deref(), Some(TEXT));
}

#[test]
fn select_all_takes_the_whole_text_once_something_is_selected() {
    let Some(mut f) = mount(How::Prop) else { return };
    f.drag((0.5, Y), (30.0, Y));
    assert!(f.chord('a'), "Cmd+A acts on the selection");
    assert_eq!(f.copied().as_deref(), Some(TEXT));
}

#[test]
fn a_press_elsewhere_clears_the_selection() {
    let Some(mut f) = mount(How::Prop) else { return };
    f.drag((0.5, Y), (390.0, Y));
    f.click((200.0, 80.0));
    assert_eq!(f.copied(), None, "nothing is left to copy");
}

#[test]
fn plain_text_is_not_selectable() {
    let Some(mut f) = mount(How::Plain) else { return };
    f.drag((0.5, Y), (390.0, Y));
    assert_eq!(f.copied(), None);
}

#[test]
fn user_select_on_an_ancestor_decides() {
    let Some(mut f) = mount(How::AncestorText) else { return };
    f.drag((0.5, Y), (390.0, Y));
    assert_eq!(f.copied().as_deref(), Some(TEXT), "user_select: Text makes a plain text selectable");

    let Some(mut f) = mount(How::AncestorNone) else { return };
    f.drag((0.5, Y), (390.0, Y));
    assert_eq!(
        f.copied().as_deref(),
        Some(TEXT),
        "the selectable prop is the text's own user-select: text, so a none ancestor doesn't stop it (as on web)"
    );

    let Some(mut f) = mount(How::AncestorAll) else { return };
    f.click((40.0, Y));
    assert_eq!(f.copied().as_deref(), Some(TEXT), "user_select: All selects the whole text on a click");
}

/// The selection is drawn under the glyphs in the skin's selection color.
#[test]
fn the_selection_draws() {
    let Some(mut f) = mount(How::Prop) else { return };
    let blueish = |rgba: &[u8]| {
        rgba.chunks_exact(4).filter(|p| p[2] > 200 && p[0] < 230 && (p[2] as i32 - p[0] as i32) > 20).count()
    };
    let before = blueish(&f.shot.capture_rgba());
    f.drag((0.5, Y), (390.0, Y));
    let after = blueish(&f.shot.capture_rgba());
    assert!(after > before + 200, "a highlight appears under the selection ({before} -> {after} tinted pixels)");
}
