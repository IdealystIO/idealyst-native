//! Editing in text inputs and text areas on the GPU host, end to end: keys
//! through `Host::key` and presses through `Host::pointer_*`, a real
//! `Renderer` laying the field out and a recording skin seeing what it is
//! asked to draw (the caret, the selection, where the text went).
//!
//! The skin reports the platform under test, which picks the key
//! conventions: Command on macOS, Control elsewhere.
//!
//! Skips without a wgpu adapter, like `headless_screenshot.rs`.
//! Run with: `cargo test -p render-wgpu --features headless --test text_editing`

#![cfg(feature = "headless")]

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use render_api::{Clipboard, Key, KeyEvent, KeyModifiers, PointerButton, PointerEvent, PointerId};
use render_text::Buffer;
use render_wgpu::headless::Screenshotter;
use render_wgpu::keyboard::{KeySpec, LaidKey, LayoutMetrics};
use render_wgpu::pipeline::Instance as RectInstance;
use render_wgpu::text::StagedText;
use render_wgpu::{NavigatorHeaderChrome, NavigatorHeaderHit, Painter, TextFieldPaint};
use runtime_shared::primitives::key::KeyOutcome;
use runtime_shared::{Color, ColorScheme, Length, Platform, StyleRules, Tokenized};

/// One field as the renderer last handed it to the skin.
#[derive(Clone, Debug, Default)]
struct Drawn {
    /// The buffer's text: the value (or placeholder).
    text: String,
    /// Where the text was staged, absolute.
    origin: (f32, f32),
    /// `[x, top, height]`, local to the buffer.
    caret: [f32; 3],
    selection: Vec<[f32; 4]>,
    text_offset_x: f32,
    text_offset_y: f32,
    /// The x of a caret before each byte index of `text` (at char
    /// boundaries), local to the buffer, and each index's line top.
    carets: HashMap<usize, (f32, f32)>,
    /// The buffer showed the placeholder.
    is_placeholder: bool,
    /// The color the text was staged in.
    color: [f32; 4],
}

struct Rec {
    platform: Platform,
    drawn: Rc<RefCell<Drawn>>,
}

impl Painter for Rec {
    fn platform(&self) -> Platform {
        self.platform
    }

    fn paint_text_field<'a>(
        &self,
        paint: &TextFieldPaint<'a>,
        rects: &mut Vec<RectInstance>,
        texts: &mut Vec<StagedText<'a>>,
    ) {
        render_wgpu::widgets::standard::paint_text_field(paint, rects, texts);
        let staged = texts.last().expect("the field's text was staged");
        let text = paint.buffer.text().to_string();
        let carets = text
            .char_indices()
            .map(|(i, _)| i)
            .chain([text.len()])
            .map(|i| {
                let c = paint.buffer.caret_at(i);
                (i, (c.x, c.top))
            })
            .collect();
        *self.drawn.borrow_mut() = Drawn {
            text,
            origin: (staged.x, staged.y),
            caret: paint.caret,
            selection: paint.selection.clone(),
            text_offset_x: paint.text_offset_x,
            text_offset_y: paint.text_offset_y,
            carets,
            is_placeholder: paint.is_placeholder,
            color: staged.color,
        };
    }

    fn keyboard_rows(&self) -> Vec<Vec<KeySpec>> {
        Vec::new()
    }

    fn keyboard_layout_metrics(&self) -> LayoutMetrics {
        LayoutMetrics { key_gap: 0.0, row_gap: 0.0, side_margin: 0.0, vert_margin: 0.0 }
    }

    fn paint_keyboard<'a>(
        &self,
        _keyboard_rect: (f32, f32, f32, f32),
        _laid_keys: &[LaidKey],
        _pressed_label: Option<&'static str>,
        _glyphs: &'a HashMap<&'static str, Buffer>,
        _rects: &mut Vec<RectInstance>,
        _texts: &mut Vec<StagedText<'a>>,
    ) {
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

/// A clipboard standing in for the system's: text, and the names of
/// images (held as bytes) for a field's `on_paste`.
#[derive(Default)]
struct TestClipboard(RefCell<Option<String>>, RefCell<Vec<&'static str>>);

impl Clipboard for TestClipboard {
    fn read_text(&self) -> Option<String> {
        self.0.borrow().clone()
    }
    fn write_text(&self, text: &str) {
        *self.0.borrow_mut() = Some(text.to_string());
    }
    fn read_files(&self) -> Vec<runtime_shared::DroppedFile> {
        self.1
            .borrow()
            .iter()
            .map(|name| runtime_shared::DroppedFile {
                name: name.to_string(),
                mime: "image/png".into(),
                size: Some(1),
                path: None,
                source: Some(Rc::new(runtime_shared::FileBytes(std::sync::Arc::new(vec![0])))),
            })
            .collect()
    }
}

/// A mounted field: the screenshotter, what the skin drew, what the field
/// reported through `on_change`, and how many times its `on_key_down` ran.
struct Fixture {
    shot: Screenshotter,
    drawn: Rc<RefCell<Drawn>>,
    changes: Rc<RefCell<Vec<String>>>,
    /// A text area's handle, filled at mount.
    area: Rc<RefCell<Option<runtime_shared::TextAreaHandle>>>,
    /// Every paste the field's `on_paste` saw: file names and `has_text`.
    pastes: Rc<RefCell<Vec<(Vec<String>, bool)>>>,
    _app: Box<dyn std::any::Any>,
}

#[derive(Clone, Copy)]
enum Kind {
    Input,
    Area,
}

struct Opts {
    kind: Kind,
    platform: Platform,
    value: &'static str,
    width: f32,
    /// The field's `on_key_down` claims these keys.
    claim: &'static [&'static str],
    secure: bool,
    /// Mount the field inside a column instead of as the root, so it takes
    /// its own height rather than the window's.
    boxed: bool,
    /// Give the field an `on_paste` that records each paste and, when
    /// `Some(true)`, skips its text.
    on_paste: Option<bool>,
    /// A text area grows to at most this many rows.
    max_rows: Option<u32>,
}

const MAC_INPUT: Opts = Opts {
    kind: Kind::Input,
    platform: Platform::MacOs,
    value: "",
    width: 300.0,
    claim: &[],
    secure: false,
    boxed: false,
    on_paste: None,
    max_rows: None,
};

fn mount(o: Opts) -> Option<Fixture> {
    let drawn = Rc::new(RefCell::new(Drawn::default()));
    let skin = Rc::new(Rec { platform: o.platform, drawn: drawn.clone() });
    let mut shot = match Screenshotter::with_color_scheme_and_skin(400, 200, ColorScheme::Light, skin) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[text_editing] skipping, no usable wgpu adapter: {e}");
            return None;
        }
    };
    let changes = Rc::new(RefCell::new(Vec::new()));
    let c = changes.clone();
    let area: Rc<RefCell<Option<runtime_shared::TextAreaHandle>>> = Rc::default();
    let fill = area.clone();
    let (kind, value, width, claim, secure, boxed, max_rows) =
        (o.kind, o.value, o.width, o.claim, o.secure, o.boxed, o.max_rows);
    let pastes: Rc<RefCell<Vec<(Vec<String>, bool)>>> = Rc::default();
    let paste_handler = o.on_paste.map(|skip| {
        let pastes = pastes.clone();
        move |e: &runtime_shared::PasteEvent| {
            pastes.borrow_mut().push((e.files.iter().map(|f| f.name.clone()).collect(), e.has_text()));
            if skip {
                e.skip_text();
            }
        }
    });
    let app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || {
        // A controlled field: the value lives in a signal its `on_change`
        // writes, and the framework pushes it back.
        let v = runtime_world::signal(value.to_string());
        let c = c.clone();
        let on_change = move |s: String| {
            c.borrow_mut().push(s.clone());
            v.set(s);
        };
        let on_key = move |e: &runtime_shared::primitives::key::KeyEvent| {
            if claim.contains(&e.key.as_str()) {
                KeyOutcome::PreventDefault
            } else {
                KeyOutcome::Default
            }
        };
        let style = StyleRules {
            width: Some(Tokenized::Literal(Length::Px(width))),
            color: Some(Tokenized::Literal(Color("#000000".into()))),
            ..Default::default()
        };
        let field = match kind {
            Kind::Input => {
                let b = runtime_vocabulary::builders::text_input()
                    .value(v)
                    .on_change(on_change)
                    .on_key_down(on_key)
                    .secure(secure)
                    .style(style);
                match paste_handler.clone() {
                    Some(h) => b.on_paste(h).build(),
                    None => b.build(),
                }
            }
            Kind::Area => {
                let b = runtime_vocabulary::builders::text_area();
                let b = match max_rows {
                    Some(rows) => b.max_rows(rows),
                    None => b,
                };
                let b = b
                    .value(v)
                    .on_change(on_change)
                    .on_key_down(on_key)
                    .on_handle({
                        let fill = fill.clone();
                        move |h| *fill.borrow_mut() = Some(h)
                    })
                    .style(style);
                match paste_handler.clone() {
                    Some(h) => b.on_paste(h).build(),
                    None => b.build(),
                }
            }
        };
        if boxed {
            runtime_vocabulary::view().child(field).build()
        } else {
            field
        }
    });
    shot.capture_rgba();
    Some(Fixture { shot, drawn, changes, area, pastes, _app: Box::new(app) })
}

fn mods(spec: &str) -> KeyModifiers {
    KeyModifiers { shift: spec.contains('S'), ctrl: spec.contains('C'), alt: spec.contains('A'), meta: spec.contains('M') }
}

impl Fixture {
    fn value(&self) -> String {
        self.changes.borrow().last().cloned().unwrap_or_default()
    }

    fn frame(&mut self) {
        self.shot.capture_rgba();
    }

    /// Press and release `key` with modifiers (see [`mods`]), typing
    /// `text` if given, then draw a frame.
    fn press(&mut self, key: Key, text: Option<&str>, code: &str, m: &str) -> bool {
        let down = KeyEvent {
            key,
            text: text.map(String::from),
            modifiers: mods(m),
            pressed: true,
            code: code.to_string(),
            repeat: false,
        };
        let host = self.shot.host_mut();
        let took = host.key(&down);
        host.key(&KeyEvent { pressed: false, text: None, ..down });
        host.modifiers_changed(KeyModifiers::default());
        self.frame();
        took
    }

    fn key(&mut self, key: Key, m: &str) -> bool {
        self.press(key, None, "", m)
    }

    /// A shortcut on a letter key: no text, as the OS delivers a chord.
    fn chord(&mut self, letter: char, m: &str) -> bool {
        self.press(Key::Character, None, &format!("Key{}", letter.to_ascii_uppercase()), m)
    }

    fn typ(&mut self, s: &str) {
        for c in s.chars() {
            let t = c.to_string();
            self.press(Key::Character, Some(&t), "", "");
        }
    }

    /// The absolute point of the caret before byte `index`, mid-line.
    fn point_at(&self, index: usize) -> (f32, f32) {
        let d = self.drawn.borrow();
        let (x, top) = d.carets[&index];
        (d.origin.0 + x, d.origin.1 + top + d.caret[2] * 0.5)
    }

    fn mouse(&mut self, phase: &str, at: (f32, f32)) {
        let ev = PointerEvent { id: PointerId::MOUSE, button: PointerButton::Primary, position: at };
        let host = self.shot.host_mut();
        match phase {
            "down" => host.pointer_down(ev),
            "move" => host.pointer_move(ev),
            _ => host.pointer_up(ev),
        }
        self.frame();
    }

    fn click(&mut self, at: (f32, f32)) {
        self.mouse("down", at);
        self.mouse("up", at);
    }

    /// Focus the field by clicking its end.
    fn focus_end(&mut self) {
        let end = self.drawn.borrow().text.len();
        let at = if self.drawn.borrow().carets.is_empty() { (20.0, 15.0) } else { self.point_at(end) };
        self.click((at.0 + 2.0, at.1));
    }

    /// The selected text, from what the skin was asked to highlight:
    /// the indices whose carets fall inside the drawn rectangles.
    fn highlighted(&self) -> String {
        let d = self.drawn.borrow();
        let mut idx: Vec<usize> = d
            .text
            .char_indices()
            .filter(|(i, c)| {
                let (x, top) = d.carets[i];
                let mid = x + 0.5;
                d.selection.iter().any(|r| mid >= r[0] && mid < r[0] + r[2] && top >= r[1] && top < r[1] + r[3])
                    && !c.is_control()
            })
            .map(|(i, _)| i)
            .collect();
        idx.sort();
        idx.iter().map(|&i| d.text[i..].chars().next().unwrap()).collect()
    }

    fn caret_index(&self) -> usize {
        let d = self.drawn.borrow();
        let mut best = (f32::INFINITY, 0);
        for (&i, &(x, top)) in &d.carets {
            let dist = (x - d.caret[0]).abs() + (top - d.caret[1]).abs() * 10.0;
            if dist < best.0 {
                best = (dist, i);
            }
        }
        best.1
    }
}

// ---- the text area's handle --------------------------------------------

/// Regression for #2903: a text area's `field_ref` did nothing on the GPU
/// host. Focusing it through the handle now takes the keyboard (typed keys
/// land in it without a click), `insert_text` edits it, and `caret_rect`
/// reports where the caret draws.
#[test]
fn regression_text_area_handle_focuses_and_edits() {
    let Some(mut f) = mount(Opts { kind: Kind::Area, value: "ab", ..MAC_INPUT }) else { return };
    let handle = f.area.borrow().clone().expect("the handle is filled at mount");
    assert!(handle.caret_rect().is_some(), "the caret has a rect once the field is drawn");
    handle.focus();
    handle.set_selection(2..2);
    f.typ("c");
    assert_eq!(f.value(), "abc", "keys reach the area the handle focused");
    handle.insert_text("\nd");
    assert_eq!(f.value(), "abc\nd");
    f.frame();
    let caret = handle.caret_rect().expect("caret rect");
    let first = {
        handle.set_selection(0..0);
        f.frame();
        handle.caret_rect().expect("caret rect")
    };
    assert!(caret.y > first.y, "the caret on the second line draws below the first ({caret:?} vs {first:?})");
    handle.blur();
    f.typ("x");
    assert_eq!(f.value(), "abc\nd", "a blurred area takes no keys");
}

// ---- phase 1: editing keys ----------------------------------------------

/// The caret was pinned to the end: a click in the middle of the text
/// still typed at the end.
#[test]
fn regression_typing_lands_at_the_clicked_caret() {
    let Some(mut f) = mount(Opts { value: "helo", ..MAC_INPUT }) else { return };
    let at = f.point_at(3);
    f.click(at);
    f.typ("l");
    assert_eq!(f.value(), "hello");
    assert_eq!(f.caret_index(), 4, "the caret stays after the typed letter through the controlled echo");
}

/// Arrow keys did nothing.
#[test]
fn regression_arrows_and_shift_arrows() {
    let Some(mut f) = mount(Opts { value: "abcd", ..MAC_INPUT }) else { return };
    f.focus_end();
    f.key(Key::ArrowLeft, "");
    f.key(Key::ArrowLeft, "S");
    assert_eq!(f.highlighted(), "c");
    f.typ("X");
    assert_eq!(f.value(), "abXd", "typing replaces the selection");
}

/// Cmd/Ctrl+A did nothing (and Ctrl+A typed nothing either).
#[test]
fn regression_select_all_per_platform() {
    let Some(mut f) = mount(Opts { value: "hello", ..MAC_INPUT }) else { return };
    f.focus_end();
    assert!(!f.chord('a', "C"), "Control+A is not the Mac's select-all");
    f.chord('a', "M");
    assert_eq!(f.highlighted(), "hello");
    f.typ("x");
    assert_eq!(f.value(), "x");

    let Some(mut f) = mount(Opts { value: "hello", platform: Platform::Custom("windows"), ..MAC_INPUT }) else { return };
    f.focus_end();
    f.chord('a', "C");
    assert_eq!(f.highlighted(), "hello");
}

/// Copy, cut and paste reached no clipboard; with one installed they go
/// to it.
#[test]
fn regression_clipboard_shortcuts_use_the_installed_clipboard() {
    let Some(mut f) = mount(Opts { value: "copy me", ..MAC_INPUT }) else { return };
    let clip = Rc::new(TestClipboard::default());
    f.shot.host_mut().set_clipboard(clip.clone());
    f.focus_end();
    f.key(Key::ArrowLeft, "SA");
    f.chord('c', "M");
    assert_eq!(clip.read_text().as_deref(), Some("me"));
    f.chord('x', "M");
    assert_eq!(f.value(), "copy ");
    f.key(Key::ArrowLeft, "M");
    f.chord('v', "M");
    assert_eq!(f.value(), "mecopy ");
    clip.write_text("other app ");
    f.chord('v', "M");
    assert_eq!(f.value(), "meother app copy ", "a paste reads what another app put there");
}

/// Without a system clipboard installed, copy and paste still work inside
/// the app.
#[test]
fn copy_and_paste_work_without_a_system_clipboard() {
    let Some(mut f) = mount(Opts { value: "ab", platform: Platform::Custom("linux"), ..MAC_INPUT }) else { return };
    f.focus_end();
    f.chord('a', "C");
    f.chord('c', "C");
    f.key(Key::End, "");
    f.chord('v', "C");
    assert_eq!(f.value(), "abab");
}

/// A screenshot pasted with Cmd+V reached nothing on the GPU host: the
/// field read only the clipboard's text (#2890). It now goes to
/// `on_paste`, and the text beside it still pastes.
#[test]
fn regression_pasted_image_reaches_on_paste_and_text_still_pastes() {
    let Some(mut f) = mount(Opts { on_paste: Some(false), ..MAC_INPUT }) else { return };
    let clip = Rc::new(TestClipboard::default());
    clip.write_text("caption");
    clip.1.borrow_mut().push("Pasted image.png");
    f.shot.host_mut().set_clipboard(clip.clone());
    f.focus_end();
    f.chord('v', "M");
    assert_eq!(*f.pastes.borrow(), vec![(vec!["Pasted image.png".to_string()], true)]);
    assert_eq!(f.value(), "caption", "the text beside the image still pastes");
}

/// `skip_text` keeps a pasted file's name out of a text area, and a
/// text-only paste never reaches `on_paste`.
#[test]
fn on_paste_can_skip_the_text_and_ignores_a_text_only_paste() {
    let Some(mut f) = mount(Opts { kind: Kind::Area, on_paste: Some(true), ..MAC_INPUT }) else { return };
    let clip = Rc::new(TestClipboard::default());
    clip.write_text("report.pdf");
    clip.1.borrow_mut().push("report.pdf");
    f.shot.host_mut().set_clipboard(clip.clone());
    f.focus_end();
    f.chord('v', "M");
    assert_eq!(f.pastes.borrow().len(), 1);
    assert_eq!(f.value(), "", "skip_text kept the name out");
    clip.1.borrow_mut().clear();
    clip.write_text("hi");
    f.chord('v', "M");
    assert_eq!(f.pastes.borrow().len(), 1, "a text-only paste doesn't reach on_paste");
    assert_eq!(f.value(), "hi");
}

/// Undo and redo did nothing.
#[test]
fn regression_undo_and_redo() {
    let Some(mut f) = mount(MAC_INPUT) else { return };
    f.focus_end();
    f.typ("hello");
    f.chord('z', "M");
    assert_eq!(f.value(), "");
    f.chord('z', "SM");
    assert_eq!(f.value(), "hello");
}

/// Word and line movement and deletion did nothing.
#[test]
fn regression_word_and_line_keys() {
    let Some(mut f) = mount(Opts { value: "one two three", ..MAC_INPUT }) else { return };
    f.focus_end();
    f.key(Key::Backspace, "A");
    assert_eq!(f.value(), "one two ");
    f.key(Key::ArrowLeft, "M");
    f.key(Key::Delete, "A");
    assert_eq!(f.value(), " two ");

    let Some(mut f) = mount(Opts { value: "one two", platform: Platform::Custom("windows"), ..MAC_INPUT }) else { return };
    f.focus_end();
    f.key(Key::Home, "");
    f.key(Key::ArrowRight, "C");
    f.key(Key::End, "S");
    assert_eq!(f.highlighted(), "two");
    f.key(Key::Backspace, "C");
    assert_eq!(f.value(), "one ");
}

/// A field's `on_key_down` was never called on the GPU host, so an app
/// could not claim a key (Enter to send) from a field.
#[test]
fn regression_on_key_down_runs_first_and_can_prevent_the_edit() {
    let Some(mut f) = mount(Opts { kind: Kind::Area, value: "hi", claim: &["Enter", "a"], ..MAC_INPUT }) else { return };
    f.focus_end();
    assert!(f.key(Key::Enter, ""), "a claimed key is used up");
    f.press(Key::Character, Some("a"), "KeyA", "");
    assert!(f.changes.borrow().is_empty(), "neither edit happened");
    f.key(Key::Enter, "S");
    assert!(f.changes.borrow().is_empty(), "Shift+Enter is still Enter to the handler");
    f.typ("b");
    assert_eq!(f.value(), "hib", "unclaimed keys still type");
}

/// Enter did nothing in a text area.
#[test]
fn regression_enter_types_a_line_in_a_text_area() {
    let Some(mut f) = mount(Opts { kind: Kind::Area, value: "ab", ..MAC_INPUT }) else { return };
    f.focus_end();
    f.key(Key::Enter, "");
    f.typ("c");
    assert_eq!(f.value(), "ab\nc");
    let d = f.drawn.borrow().clone();
    assert!(d.caret[1] > 0.0, "the caret draws on the second line, not the first: {:?}", d.caret);
}

/// Bug (#2925): a GPU text area didn't soft-wrap, so a long line ran off
/// its right edge. It wraps at the field's width, grows a row per wrapped
/// line, and the caret moves between the wrapped (visual) lines.
#[test]
fn regression_text_area_long_line_ran_off_the_edge() {
    const LONG: &str = "For your question testing purposes you can dispatch a small box";
    // The field inside its column.
    let height = |f: &Fixture| {
        let backend = f.shot.backend();
        let b = backend.borrow();
        let field = b.root().expect("mounted").borrow().children[0].clone();
        b.layout_frame(&field).height
    };
    let area = |value| Opts { kind: Kind::Area, value, width: 200.0, boxed: true, ..MAC_INPUT };
    let Some(short) = mount(area("ab")) else { return };
    let one_row = height(&short);
    let Some(mut f) = mount(area(LONG)) else { return };
    {
        let d = f.drawn.borrow();
        let tops: std::collections::BTreeSet<i32> = d.carets.values().map(|(_, top)| *top as i32).collect();
        assert!(tops.len() >= 2, "the line wraps onto a second visual line: tops {tops:?}");
        let max_x = d.carets.values().map(|(x, _)| *x).fold(0.0f32, f32::max);
        assert!(max_x <= 200.0, "no caret position runs past the field: {max_x}");
    }
    assert!(height(&f) > one_row + 10.0, "the area grows with the wrapped line ({} vs {one_row})", height(&f));
    f.focus_end();
    let [_, end_top, line] = f.drawn.borrow().caret;
    assert!(end_top > 0.0, "the end of the text is on a lower visual line");
    f.key(Key::ArrowUp, "");
    let up_top = f.drawn.borrow().caret[1];
    assert!((end_top - up_top - line).abs() < 0.5, "ArrowUp moves one visual line up ({end_top} -> {up_top})");
}

/// Bug (#3004): typing into a GPU text area, the caret dropped onto the
/// wrapped second line a few characters before the field grew; until then
/// the second line drew clipped below the field. It grows on the keystroke
/// that wraps.
#[test]
fn regression_text_area_grew_a_few_characters_after_it_wrapped() {
    let height = |f: &Fixture| {
        let backend = f.shot.backend();
        let b = backend.borrow();
        let field = b.root().expect("mounted").borrow().children[0].clone();
        b.layout_frame(&field).height
    };
    let Some(mut f) = mount(Opts { kind: Kind::Area, width: 200.0, boxed: true, ..MAC_INPUT }) else { return };
    f.focus_end();
    let one_row = height(&f);
    for (typed, c) in "For your question testing purposes you can dispatch a small box".chars().enumerate() {
        f.typ(&c.to_string());
        let caret_top = f.drawn.borrow().caret[1];
        if caret_top > 0.0 {
            assert!(
                height(&f) > one_row + 10.0,
                "the caret wrapped onto line 2 after {} characters, and the field grew with it ({} vs {one_row})",
                typed + 1,
                height(&f)
            );
            return;
        }
    }
    panic!("the text never wrapped");
}

/// The field inside its column: its frame, absolute (the column sits at
/// the window's origin).
fn field_frame(f: &Fixture) -> (f32, f32, f32, f32) {
    let backend = f.shot.backend();
    let b = backend.borrow();
    let field = b.root().expect("mounted").borrow().children[0].clone();
    let r = b.layout_frame(&field);
    (r.x, r.y, r.width, r.height)
}

/// Six lines in a text area held at three rows.
const SIX_LINES: &str = "one\ntwo\nthree\nfour\nfive\nsix";

fn capped_area() -> Opts {
    Opts { kind: Kind::Area, value: SIX_LINES, width: 200.0, boxed: true, max_rows: Some(3), ..MAC_INPUT }
}

/// The caret's line, absolute: `(top, bottom)`.
fn caret_line(f: &Fixture) -> (f32, f32) {
    let d = f.drawn.borrow();
    (d.origin.1 + d.caret[1], d.origin.1 + d.caret[1] + d.caret[2])
}

/// Bug (#3273): a GPU text area that grew to its max height stopped
/// growing, but its lines ran on past the bottom edge, clipped: the caret
/// at the end sat out of sight. It scrolls its lines to keep the caret's
/// line inside the box, as a browser's `<textarea>` does.
#[test]
fn regression_capped_text_area_scrolls_its_caret_into_view() {
    let Some(mut f) = mount(capped_area()) else { return };
    let (_, fy, _, fh) = field_frame(&f);
    let row = f.drawn.borrow().caret[2];
    assert!(fh < row * 4.0, "the area stopped growing at three rows: {fh} (row {row})");
    assert_eq!(f.drawn.borrow().text_offset_y, 0.0, "unfocused, it shows its first line");
    // Focus at the start, then move to the end of the last line.
    let start = f.point_at(0);
    f.click((start.0 + 1.0, start.1));
    f.key(Key::ArrowDown, "M");
    assert_eq!(f.caret_index(), SIX_LINES.len(), "the caret went to the end");
    let (top, bottom) = caret_line(&f);
    assert!(f.drawn.borrow().text_offset_y < -row, "the lines scrolled up: {}", f.drawn.borrow().text_offset_y);
    assert!(top >= fy - 0.5 && bottom <= fy + fh + 0.5, "the caret's line {top}..{bottom} is inside the field {fy}..{}", fy + fh);
    // Typing a line more keeps the new line in view.
    f.press(Key::Enter, None, "Enter", "");
    f.typ("seven");
    let (top, bottom) = caret_line(&f);
    assert!(top >= fy - 0.5 && bottom <= fy + fh + 0.5, "the typed line {top}..{bottom} is inside the field");
    // Back to the start: the first line comes back.
    f.key(Key::ArrowUp, "M");
    assert_eq!(f.drawn.borrow().text_offset_y, 0.0, "scrolled back to the top");
}

/// Bug (#3273): a wheel over a text area held at its max height didn't
/// scroll its lines. It scrolls them, within the text, and a still caret
/// doesn't pull them back.
#[test]
fn regression_wheel_scrolls_a_capped_text_area() {
    let Some(mut f) = mount(capped_area()) else { return };
    let (fx, fy, fw, fh) = field_frame(&f);
    let over = (fx + fw * 0.5, fy + fh * 0.5);
    let wheel = |f: &mut Fixture, dy: f32| {
        f.shot.host_mut().scroll(render_api::ScrollEvent { position: over, delta: (0.0, dy), phase: render_api::ScrollPhase::Unknown });
        f.frame();
        f.drawn.borrow().text_offset_y
    };
    let start = f.point_at(0);
    f.click((start.0 + 1.0, start.1));
    let moved = wheel(&mut f, 20.0);
    assert!((moved + 20.0).abs() < 0.5, "a 20 px wheel scrolled the lines 20 px: {moved}");
    let row = f.drawn.borrow().caret[2];
    let end = wheel(&mut f, 10_000.0);
    // Six rows of text in a box of three: about three rows to scroll.
    assert!(end < moved && end > -row * 6.0, "a big wheel stops at the last line: {end} (rows of {row}, box {fh})");
    assert_eq!(wheel(&mut f, 0.0), end, "the scroll holds while the caret stays put");
    assert_eq!(wheel(&mut f, -10_000.0), 0.0, "and goes back to the first line");
}

/// The rows (window px, top to bottom) of the field's trailing edge,
/// where the overlay scrollbar's 3 px thumb sits 1 px in, that show the
/// thumb: its 35% black over the white page reads about 166 a channel,
/// darker than the field's pale border curving through that column at
/// its corners (about 200).
fn scrollbar_rows(f: &mut Fixture) -> Vec<u32> {
    let (fx, fy, fw, fh) = field_frame(f);
    let (width, _) = f.shot.size();
    let rgba = f.shot.capture_rgba();
    let column = (fx + fw - 2.5) as u32;
    (fy as u32..(fy + fh) as u32)
        .filter(|&row| {
            let i = ((row * width + column) * 4) as usize;
            rgba[i..i + 3].iter().all(|&c| c < 185)
        })
        .collect()
}

/// Bug (#3277): a GPU text area held at its max height scrolled but drew
/// no scrollbar, where a `<textarea>` shows one. It draws the scroll
/// view's overlay thumb along its trailing edge: at the top unscrolled,
/// at the bottom once its last line is in view, and none while its lines
/// fit.
#[test]
fn regression_capped_text_area_draws_a_scrollbar() {
    let Some(mut fits) = mount(Opts { kind: Kind::Area, value: "ab", width: 200.0, boxed: true, max_rows: Some(3), ..MAC_INPUT }) else {
        return;
    };
    assert!(scrollbar_rows(&mut fits).is_empty(), "lines that fit draw no scrollbar");
    let Some(mut f) = mount(capped_area()) else { return };
    let (fx, fy, fw, fh) = field_frame(&f);
    let top = scrollbar_rows(&mut f);
    assert!(!top.is_empty(), "the overflowing area draws a thumb");
    assert!(top[0] <= fy as u32 + 1 && *top.last().unwrap() < (fy + fh * 0.8) as u32, "at the top: rows {top:?} in {fy}..{}", fy + fh);
    f.shot.host_mut().scroll(render_api::ScrollEvent {
        position: (fx + fw * 0.5, fy + fh * 0.5),
        delta: (0.0, 10_000.0),
        phase: render_api::ScrollPhase::Unknown,
    });
    let bottom = scrollbar_rows(&mut f);
    assert!(
        bottom[0] > top[0] && *bottom.last().unwrap() + 2 >= (fy + fh) as u32,
        "scrolled to the end, the thumb is at the bottom: rows {bottom:?} in {fy}..{}",
        fy + fh
    );
}

/// A wheel over a text area whose lines fit goes on to the scroller
/// around it; nothing in the area moves.
#[test]
fn wheel_over_a_text_area_that_fits_moves_nothing_in_it() {
    let Some(mut f) = mount(Opts { kind: Kind::Area, value: "ab", width: 200.0, boxed: true, max_rows: Some(3), ..MAC_INPUT }) else {
        return;
    };
    let (fx, fy, fw, fh) = field_frame(&f);
    f.shot.host_mut().scroll(render_api::ScrollEvent {
        position: (fx + fw * 0.5, fy + fh * 0.5),
        delta: (0.0, 40.0),
        phase: render_api::ScrollPhase::Unknown,
    });
    f.frame();
    assert_eq!(f.drawn.borrow().text_offset_y, 0.0);
}

/// Bug (#3273): a finger dragging up over a text area held at its max
/// height didn't scroll it. The drag scrolls the lines, and a tap on the
/// area keeps it focused.
#[test]
fn regression_touch_drag_scrolls_a_capped_text_area() {
    let Some(mut f) = mount(capped_area()) else { return };
    let (fx, fy, fw, fh) = field_frame(&f);
    let finger = |f: &mut Fixture, phase: &str, at: (f32, f32)| {
        let ev = PointerEvent { id: PointerId(7), button: PointerButton::Primary, position: at };
        let host = f.shot.host_mut();
        match phase {
            "down" => host.pointer_down(ev),
            "move" => host.pointer_move(ev),
            _ => host.pointer_up(ev),
        }
        f.frame();
    };
    let x = fx + fw * 0.5;
    let low = fy + fh - 4.0;
    // A tap focuses the area and leaves it focused.
    finger(&mut f, "down", (x, low));
    finger(&mut f, "up", (x, low));
    f.typ("Z");
    assert!(f.value().contains('Z'), "the tapped area took the typing: {:?}", f.value());
    f.key(Key::ArrowUp, "M");
    assert_eq!(f.drawn.borrow().text_offset_y, 0.0);
    // A drag up by 30 px scrolls the lines up by 30 px.
    finger(&mut f, "down", (x, low));
    for step in 1..=6 {
        finger(&mut f, "move", (x, low - step as f32 * 5.0));
    }
    finger(&mut f, "up", (x, low - 30.0));
    let off = f.drawn.borrow().text_offset_y;
    assert!(off < -20.0, "the drag scrolled the lines: {off}");
    assert!(f.shot.host_mut().focused_input_layout().is_some(), "the area is still focused after the drag");
}

#[test]
fn up_and_down_move_between_a_text_areas_lines() {
    let Some(mut f) = mount(Opts { kind: Kind::Area, value: "abc\nd", ..MAC_INPUT }) else { return };
    f.focus_end();
    f.key(Key::ArrowUp, "");
    assert_eq!(f.drawn.borrow().caret[1], 0.0, "up to the first line");
    f.typ("X");
    assert_eq!(f.value(), "aXbc\nd", "at the column it left (after 'a')");
}

/// A long input kept its text start in view, so the caret at the end ran
/// past the field's edge.
#[test]
fn regression_long_input_scrolls_to_keep_the_caret_in_view() {
    let long = "the quick brown fox jumps over the lazy dog again and again";
    let Some(mut f) = mount(Opts { value: long, width: 120.0, ..MAC_INPUT }) else { return };
    // The text runs past the field: click inside it, at its start.
    let start = f.point_at(0);
    f.click((start.0 + 1.0, start.1));
    f.key(Key::End, "");
    let d = f.drawn.borrow().clone();
    assert!(d.text_offset_x < -100.0, "the text scrolled left: {}", d.text_offset_x);
    let caret_abs = d.origin.0 + d.caret[0];
    assert!(caret_abs <= 120.0 + 1.0, "the caret is inside the field: {caret_abs}");
    drop(d);
    f.key(Key::Home, "");
    assert_eq!(f.drawn.borrow().text_offset_x, 0.0, "back to the start");
}

#[test]
fn a_password_cannot_be_copied() {
    let Some(mut f) = mount(Opts { value: "secret", secure: true, ..MAC_INPUT }) else { return };
    let clip = Rc::new(TestClipboard::default());
    f.shot.host_mut().set_clipboard(clip.clone());
    f.focus_end();
    f.chord('a', "M");
    f.chord('c', "M");
    assert_eq!(clip.read_text(), None);
}

// ---- phase 2: selecting with the mouse -----------------------------------

/// Dragging across an input selected nothing.
#[test]
fn regression_drag_selects() {
    let Some(mut f) = mount(Opts { value: "hello world", ..MAC_INPUT }) else { return };
    let (from, to) = (f.point_at(6), f.point_at(11));
    f.mouse("down", from);
    f.mouse("move", ((from.0 + to.0) / 2.0, from.1));
    f.mouse("move", to);
    f.mouse("up", to);
    assert_eq!(f.highlighted(), "world");
    f.typ("there");
    assert_eq!(f.value(), "hello there");
}

#[test]
fn regression_double_click_selects_a_word_and_triple_a_line() {
    let Some(mut f) = mount(Opts { kind: Kind::Area, value: "one two\nthree", ..MAC_INPUT }) else { return };
    let at = f.point_at(5);
    f.click(at);
    f.click(at);
    assert_eq!(f.highlighted(), "two");
    f.click(at);
    assert_eq!(f.highlighted(), "one two");
}

#[test]
fn double_click_drag_extends_by_words() {
    let Some(mut f) = mount(Opts { value: "one two three", ..MAC_INPUT }) else { return };
    let (a, b) = (f.point_at(5), f.point_at(10));
    f.click(a);
    f.mouse("down", a);
    f.mouse("move", b);
    f.mouse("up", b);
    assert_eq!(f.highlighted(), "two three");
}

#[test]
fn regression_shift_click_extends_the_selection() {
    let Some(mut f) = mount(Opts { value: "hello world", ..MAC_INPUT }) else { return };
    let (a, b) = (f.point_at(2), f.point_at(8));
    f.click(a);
    f.shot.host_mut().modifiers_changed(mods("S"));
    f.click(b);
    f.shot.host_mut().modifiers_changed(KeyModifiers::default());
    assert_eq!(f.highlighted(), "llo wo");
}

#[test]
fn the_selection_draws_only_while_focused() {
    let Some(mut f) = mount(Opts { value: "hello", ..MAC_INPUT }) else { return };
    f.focus_end();
    f.chord('a', "M");
    assert!(!f.drawn.borrow().selection.is_empty());
    f.key(Key::Escape, "");
    assert!(f.drawn.borrow().selection.is_empty(), "a blurred field shows no selection");
}

// ---- the Robot -------------------------------------------------------------

/// The Robot's key verb had no native path on the GPU host: its fallback
/// appended to the value as if the caret were at the end. It now goes
/// through `Host::key`, shortcuts included.
#[test]
fn regression_robot_keys_reach_the_field_through_the_host() {
    use runtime_vocabulary::caps::{IntrospectionOps, KeyChord};
    let Some(mut f) = mount(Opts { value: "abc", ..MAC_INPUT }) else { return };
    f.focus_end();
    let backend = f.shot.backend();
    let inject = |spec: &str| {
        let press = KeyChord::parse(spec).unwrap().resolve(backend.borrow().shortcut_modifier_is_meta());
        // The injection goes to whatever holds focus; any node names the window.
        let node = backend.borrow().root().expect("mounted");
        let injection = backend.borrow().native_key(&node, &press).expect("the GPU host injects keys");
        injection().unwrap();
    };
    inject("ControlOrMeta+a");
    f.shot.tick();
    f.frame();
    assert_eq!(f.highlighted(), "abc");
    inject("x");
    f.shot.tick();
    assert_eq!(f.value(), "x");
}

/// A field whose placeholder text and ink come from signals, as idea-ui's
/// `Field` passes a reactive placeholder and the theme's placeholder ink.
struct PlaceholderFixture {
    shot: Screenshotter,
    drawn: Rc<RefCell<Drawn>>,
    text: runtime_world::Signal<Option<String>>,
    ink: runtime_world::Signal<Option<Color>>,
    _app: Box<dyn std::any::Any>,
}

fn mount_placeholder(kind: Kind) -> Option<PlaceholderFixture> {
    let drawn = Rc::new(RefCell::new(Drawn::default()));
    let skin = Rc::new(Rec { platform: Platform::MacOs, drawn: drawn.clone() });
    let mut shot = match Screenshotter::with_color_scheme_and_skin(400, 200, ColorScheme::Light, skin) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[text_editing] skipping, no usable wgpu adapter: {e}");
            return None;
        }
    };
    let slots: Rc<RefCell<Option<(runtime_world::Signal<Option<String>>, runtime_world::Signal<Option<Color>>)>>> =
        Rc::default();
    let fill = slots.clone();
    let app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || {
        let text = runtime_world::signal(Some("Search".to_string()));
        let ink = runtime_world::signal(Some(Color("#ff0000".into())));
        *fill.borrow_mut() = Some((text, ink));
        let style = StyleRules {
            width: Some(Tokenized::Literal(Length::Px(300.0))),
            color: Some(Tokenized::Literal(Color("#000000".into()))),
            ..Default::default()
        };
        match kind {
            Kind::Input => runtime_vocabulary::builders::text_input()
                .placeholder_dyn(move || text.get())
                .placeholder_color_dyn(move || ink.get())
                .style(style)
                .build(),
            Kind::Area => runtime_vocabulary::builders::text_area()
                .placeholder("Notes")
                .placeholder_color_dyn(move || ink.get())
                .style(style)
                .build(),
        }
    });
    shot.capture_rgba();
    let (text, ink) = slots.borrow_mut().take().expect("the build ran");
    Some(PlaceholderFixture { shot, drawn, text, ink, _app: Box::new(app) })
}

impl PlaceholderFixture {
    /// Commit the signal writes, then draw a frame.
    fn frame(&mut self) {
        render_wgpu::newcore::flush_sync();
        self.shot.capture_rgba();
    }
}

const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
const BLUE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

/// A live placeholder never updated on the GPU engine
/// (`update_text_input_placeholder` was the trait's no-op), so a `Field`
/// whose placeholder follows the app's state kept the first one. An empty
/// field now draws the new text at once, and clearing it draws nothing.
#[test]
fn regression_gpu_live_placeholder_never_updated() {
    let Some(mut f) = mount_placeholder(Kind::Input) else { return };
    assert_eq!(f.drawn.borrow().text, "Search");
    f.text.set(Some("Find a task".into()));
    f.frame();
    assert_eq!(f.drawn.borrow().text, "Find a task", "the new placeholder draws");
    assert!(f.drawn.borrow().is_placeholder);
    f.text.set(None);
    f.frame();
    assert_eq!(f.drawn.borrow().text, "", "a cleared placeholder draws nothing");
}

/// The theme's placeholder ink was ignored on the GPU engine
/// (`update_text_input_placeholder_color` and
/// `update_text_area_placeholder_color` were no-ops): every skin drew its
/// own gray. The field now draws its placeholder in the ink the app gives,
/// follows a change, and goes back to the skin's own when it is cleared.
#[test]
fn regression_gpu_placeholder_ink_ignored() {
    for kind in [Kind::Input, Kind::Area] {
        let Some(mut f) = mount_placeholder(kind) else { return };
        assert!(f.drawn.borrow().is_placeholder);
        assert_eq!(f.drawn.borrow().color, RED, "the app's placeholder ink");
        f.ink.set(Some(Color("#0000ff".into())));
        f.frame();
        assert_eq!(f.drawn.borrow().color, BLUE, "a live ink follows");
        f.ink.set(None);
        f.frame();
        let skin_own = f.drawn.borrow().color;
        assert!(skin_own != BLUE && skin_own[3] < 1.0, "cleared: the skin's faded text color, got {skin_own:?}");
    }
}
