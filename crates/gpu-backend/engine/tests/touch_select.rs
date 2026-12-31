//! Selecting text by touch on the GPU engine, and the edit menu over it
//! (#3018): fingers through `Host::pointer_*` with a touch id, frames
//! through `Host::tick`, and the menu a phone shell would show read back
//! through `Host::edit_menu` / `Host::run_edit_command`, with a clipboard
//! standing in for the system's.
//!
//! The engine's clock is the framework's installed time source; these
//! tests install a manual one before any host is made, so a long press is
//! held by moving the clock, not by sleeping. Tests share it, so each
//! holds [`CLOCK_LOCK`] while it runs.
//!
//! Needs a wgpu adapter (Metal on macOS); with none the tests skip.
//!
//! Run with: `cargo test -p render-wgpu --features headless --test touch_select`

#![cfg(feature = "headless")]

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use render_api::{Clipboard, PointerButton, PointerEvent, PointerId};
use render_wgpu::headless::Screenshotter;
use render_wgpu::{EditCommand, NativeSkin};
use runtime_scene::Element;
use runtime_shared::{Color, ColorScheme, Length, Platform, StyleRules, Tokenized};
use runtime_vocabulary::glue::primitives::text_input::text_input;
use runtime_vocabulary::glue::IntoElement;

const TEXT: &str = "alpha beta gamma";

/// Vertical middle of the text's first line (20 px text, 24 px line).
const Y: f32 = 12.0;

/// Over the first word, in the read-only text and in the field.
const ON_ALPHA: (f32, f32) = (5.0, Y);
const ON_ALPHA_IN_FIELD: (f32, f32) = (20.0, 16.0);

/// Longer than the engine's long press (500 ms), and than its multi-tap
/// interval, so two taps this far apart are two single taps.
const HOLD_MS: u64 = 600;

static NOW_MICROS: AtomicU64 = AtomicU64::new(1_000_000_000);
static CLOCK_LOCK: Mutex<()> = Mutex::new(());

struct ManualClock;

impl runtime_shared::time::TimeSource for ManualClock {
    fn now_micros(&self) -> u64 {
        NOW_MICROS.load(Ordering::SeqCst)
    }
}

/// Install the manual clock (first install wins, so before any host) and
/// hold the lock that keeps other tests from moving it meanwhile.
fn clock() -> MutexGuard<'static, ()> {
    let guard = CLOCK_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    runtime_shared::time::install_time_source(Box::new(ManualClock));
    guard
}

fn advance(ms: u64) {
    NOW_MICROS.fetch_add(ms * 1000, Ordering::SeqCst);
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

fn text_style() -> StyleRules {
    StyleRules {
        color: Some(Tokenized::Literal(Color("#000000".into()))),
        font_size: Some(Tokenized::Literal(Length::Px(20.0))),
        ..Default::default()
    }
}

fn page(child: Element) -> Element {
    runtime_vocabulary::view()
        .style(StyleRules {
            width: Some(Tokenized::Literal(Length::Percent(100.0))),
            height: Some(Tokenized::Literal(Length::Percent(100.0))),
            background: Some(Tokenized::Literal(Color("#ffffff".into()))),
            ..Default::default()
        })
        .child(child)
        .build()
}

fn selectable_text() -> Element {
    page(runtime_vocabulary::builders::text().content(TEXT).selectable(true).style(text_style()).build())
}

fn field(value: Rc<RefCell<String>>) -> impl Fn() -> Element {
    move || {
        let seen = value.clone();
        let v = runtime_world::signal(seen.borrow().clone());
        page(
            text_input(v, move |next: String| {
                v.set(next.clone());
                *seen.borrow_mut() = next;
            })
            .with_style(StyleRules {
                width: Some(Tokenized::Literal(Length::Px(380.0))),
                height: Some(Tokenized::Literal(Length::Px(32.0))),
                ..text_style()
            })
            .into_element(),
        )
    }
}

struct Fixture {
    shot: Screenshotter,
    clip: Rc<TestClipboard>,
    _app: render_wgpu::newcore::NewCoreApp,
}

/// A finger.
const FINGER: PointerId = PointerId(7);

impl Fixture {
    fn mount(build: impl Fn() -> Element + 'static) -> Option<Self> {
        let skin = Rc::new(NativeSkin::new(Platform::MacOs));
        let shot = match Screenshotter::with_color_scheme_and_skin(400, 100, ColorScheme::Light, skin) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("[touch_select] skipping, no usable wgpu adapter: {e}");
                return None;
            }
        };
        let app = render_wgpu::newcore::start(shot.backend(), |_| {}, build);
        let clip = Rc::new(TestClipboard::default());
        let mut f = Fixture { shot, clip: clip.clone(), _app: app };
        f.shot.host_mut().set_clipboard(clip);
        f.frame();
        Some(f)
    }

    fn frame(&mut self) -> Vec<u8> {
        runtime_shared::scheduling::drain_buffered_microtasks();
        self.shot.tick();
        self.shot.capture_rgba();
        runtime_shared::scheduling::drain_buffered_microtasks();
        self.shot.capture_rgba()
    }

    fn pointer(&mut self, id: PointerId, phase: &str, at: (f32, f32)) {
        let ev = PointerEvent { id, button: PointerButton::Primary, position: at };
        let host = self.shot.host_mut();
        match phase {
            "down" => host.pointer_down(ev),
            "move" => host.pointer_move(ev),
            _ => host.pointer_up(ev),
        }
        self.frame();
    }

    fn down(&mut self, at: (f32, f32)) {
        self.pointer(FINGER, "down", at);
    }

    fn move_to(&mut self, at: (f32, f32)) {
        self.pointer(FINGER, "move", at);
    }

    fn up(&mut self, at: (f32, f32)) {
        self.pointer(FINGER, "up", at);
    }

    /// Hold the finger still past the long press, a frame on each side.
    fn hold(&mut self) {
        advance(HOLD_MS);
        self.frame();
    }

    fn long_press(&mut self, at: (f32, f32)) {
        self.down(at);
        self.hold();
        self.up(at);
    }

    fn tap(&mut self, at: (f32, f32)) {
        self.down(at);
        self.up(at);
    }

    fn commands(&mut self) -> Option<Vec<EditCommand>> {
        self.shot.host_mut().edit_menu().map(|m| m.commands)
    }

    /// Copy through the edit menu, and what reached the clipboard.
    fn copied(&mut self) -> Option<String> {
        *self.clip.0.borrow_mut() = None;
        self.shot.host_mut().run_edit_command(EditCommand::Copy);
        self.frame();
        self.clip.read_text()
    }
}

/// #3018: on a touch screen the GPU engine had no way to select: a
/// finger only placed the caret. A long press selects the word under it,
/// and the menu opens once the finger lifts, over the word, with the
/// commands a selection in a field takes.
#[test]
fn regression_gpu_long_press_in_a_field_never_selected() {
    let _clock = clock();
    let value = Rc::new(RefCell::new(TEXT.to_string()));
    let Some(mut f) = Fixture::mount(field(value.clone())) else { return };
    f.down(ON_ALPHA_IN_FIELD);
    advance(HOLD_MS / 2);
    f.frame();
    assert_eq!(f.commands(), None, "no menu before the hold is long enough, nor with the finger down");
    f.hold();
    assert_eq!(f.commands(), None, "the menu waits for the finger to lift");
    f.up(ON_ALPHA_IN_FIELD);
    let menu = f.shot.host_mut().edit_menu().expect("the menu opens as the finger lifts");
    assert_eq!(menu.commands, [EditCommand::Cut, EditCommand::Copy, EditCommand::SelectAll], "no Paste with an empty clipboard");
    let (x, y, w, h) = menu.rect;
    assert!(x >= 0.0 && x < 60.0 && w > 20.0 && w < 80.0 && y >= 0.0 && y + h <= 32.0, "over the first word: {:?}", menu.rect);
    assert_eq!(f.copied().as_deref(), Some("alpha"));
    assert_eq!(f.commands(), None, "Copy closes the menu");
}

/// A finger that moves before the hold is up is scrolling or dragging:
/// nothing is selected and no menu opens.
#[test]
fn a_finger_that_moves_does_not_long_press() {
    let _clock = clock();
    let Some(mut f) = Fixture::mount(selectable_text) else { return };
    f.down(ON_ALPHA);
    f.move_to((ON_ALPHA.0 + 30.0, Y));
    f.hold();
    f.up((ON_ALPHA.0 + 30.0, Y));
    assert_eq!(f.commands(), None);
    assert_eq!(f.copied(), None, "nothing was selected");
}

/// A long press on read-only text the reader may select selects its word;
/// its menu offers Copy and Select All, and Select All keeps the menu open
/// over the whole text.
#[test]
fn long_press_selects_a_word_of_read_only_text() {
    let _clock = clock();
    let Some(mut f) = Fixture::mount(selectable_text) else { return };
    f.long_press(ON_ALPHA);
    assert_eq!(f.commands(), Some(vec![EditCommand::Copy, EditCommand::SelectAll]));
    assert!(f.shot.host_mut().run_edit_command(EditCommand::SelectAll));
    f.frame();
    assert!(f.commands().is_some(), "Select All keeps the menu open");
    assert_eq!(f.copied().as_deref(), Some(TEXT));
}

/// Plain text is not selectable by touch either.
#[test]
fn a_long_press_on_plain_text_selects_nothing() {
    let _clock = clock();
    let build = || page(runtime_vocabulary::builders::text().content(TEXT).style(text_style()).build());
    let Some(mut f) = Fixture::mount(build) else { return };
    f.long_press(ON_ALPHA);
    assert_eq!(f.commands(), None);
}

/// Dragging the selection's end handle moves that end while the start
/// stays: the word grows to the whole text, and the menu opens again when
/// the handle is let go. The handle stands at the selection's right edge,
/// which the menu's rect gives.
#[test]
fn dragging_a_handle_moves_that_end() {
    let _clock = clock();
    let Some(mut f) = Fixture::mount(selectable_text) else { return };
    f.long_press(ON_ALPHA);
    let (x, y, w, h) = f.shot.host_mut().edit_menu().expect("a menu over the word").rect;
    let handle = (x + w + 2.0, y + h / 2.0);
    f.down(handle);
    assert_eq!(f.commands(), None, "no menu while the handle is held");
    f.move_to((395.0, handle.1));
    f.up((395.0, handle.1));
    assert!(f.commands().is_some(), "the menu opens over the new selection");
    assert_eq!(f.copied().as_deref(), Some(TEXT), "the end moved to the text's end, the start stayed");
}

/// The handles draw only for a selection made by touch: the same word
/// selected by a mouse double-click draws without them.
#[test]
fn handles_draw_for_a_touch_selection() {
    let _clock = clock();
    let Some(mut f) = Fixture::mount(selectable_text) else { return };
    let mouse = PointerId::MOUSE;
    f.pointer(mouse, "down", ON_ALPHA);
    f.pointer(mouse, "up", ON_ALPHA);
    f.pointer(mouse, "down", ON_ALPHA);
    f.pointer(mouse, "up", ON_ALPHA);
    let by_mouse = f.frame();
    advance(HOLD_MS);
    f.long_press(ON_ALPHA);
    let by_touch = f.frame();
    let changed = by_mouse.chunks_exact(4).zip(by_touch.chunks_exact(4)).filter(|(a, b)| a != b).count();
    assert!(changed > 30, "the touch selection draws its two handles ({changed} pixels differ)");
}

/// A double-tap in a field selects the word under it, with the menu at
/// the release; Cut takes it out and puts it on the clipboard.
#[test]
fn double_tap_in_a_field_selects_a_word_and_cut_takes_it() {
    let _clock = clock();
    let value = Rc::new(RefCell::new(TEXT.to_string()));
    let Some(mut f) = Fixture::mount(field(value.clone())) else { return };
    f.tap(ON_ALPHA_IN_FIELD);
    f.tap(ON_ALPHA_IN_FIELD);
    assert_eq!(f.commands(), Some(vec![EditCommand::Cut, EditCommand::Copy, EditCommand::SelectAll]));
    assert!(f.shot.host_mut().run_edit_command(EditCommand::Cut));
    f.frame();
    assert_eq!(f.clip.read_text().as_deref(), Some("alpha"));
    assert_eq!(value.borrow().as_str(), " beta gamma");
    assert_eq!(f.commands(), None, "Cut closes the menu");
}

/// A second tap on a focused field's caret opens the menu there with
/// Paste (the clipboard holds text) and Select All; a third closes it.
/// Paste puts the clipboard's text in at the caret.
#[test]
fn tapping_the_caret_again_offers_paste() {
    let _clock = clock();
    let value = Rc::new(RefCell::new(TEXT.to_string()));
    let Some(mut f) = Fixture::mount(field(value.clone())) else { return };
    f.clip.write_text("X");
    f.tap(ON_ALPHA_IN_FIELD);
    assert_eq!(f.commands(), None, "the tap that focuses only places the caret");
    advance(HOLD_MS);
    f.tap(ON_ALPHA_IN_FIELD);
    assert_eq!(f.commands(), Some(vec![EditCommand::Paste, EditCommand::SelectAll]));
    advance(HOLD_MS);
    f.tap(ON_ALPHA_IN_FIELD);
    assert_eq!(f.commands(), None, "another tap on the caret closes it");
    advance(HOLD_MS);
    f.tap(ON_ALPHA_IN_FIELD);
    assert!(f.shot.host_mut().run_edit_command(EditCommand::Paste));
    f.frame();
    assert_eq!(value.borrow().matches('X').count(), 1, "pasted once: {:?}", value.borrow());
}

/// Typing ends the menu, as a key on a phone's keyboard does.
#[test]
fn typing_closes_the_menu() {
    let _clock = clock();
    let value = Rc::new(RefCell::new(TEXT.to_string()));
    let Some(mut f) = Fixture::mount(field(value.clone())) else { return };
    f.long_press(ON_ALPHA_IN_FIELD);
    assert!(f.commands().is_some());
    let key = render_api::KeyEvent {
        key: render_api::Key::Character,
        text: Some("z".into()),
        modifiers: Default::default(),
        pressed: true,
        code: "KeyZ".into(),
        repeat: false,
    };
    f.shot.host_mut().key(&key);
    f.frame();
    assert_eq!(f.commands(), None);
    assert_eq!(value.borrow().as_str(), "z beta gamma", "the key replaced the selected word");
}

/// The OS closing its menu (Android's Back) stops the engine asking for
/// it; the selection stays.
#[test]
fn the_platform_dismissing_the_menu_keeps_the_selection() {
    let _clock = clock();
    let Some(mut f) = Fixture::mount(selectable_text) else { return };
    f.long_press(ON_ALPHA);
    f.shot.host_mut().edit_menu_dismissed();
    assert_eq!(f.commands(), None);
    assert_eq!(f.copied().as_deref(), Some("alpha"));
}

/// LumiTask #4363 by touch: a long press on read-only text while a field
/// is focused takes focus from the field, so the menu and its Copy act on
/// the text.
#[test]
fn regression_4363_long_press_on_read_only_text_takes_focus_from_a_field() {
    let _clock = clock();
    let build = || {
        let v = runtime_world::signal("draft".to_string());
        runtime_vocabulary::view()
            .style(StyleRules {
                width: Some(Tokenized::Literal(Length::Percent(100.0))),
                height: Some(Tokenized::Literal(Length::Percent(100.0))),
                ..Default::default()
            })
            .children(vec![
                text_input(v, move |next: String| v.set(next))
                    .with_style(StyleRules {
                        width: Some(Tokenized::Literal(Length::Px(380.0))),
                        height: Some(Tokenized::Literal(Length::Px(32.0))),
                        ..text_style()
                    })
                    .into_element(),
                runtime_vocabulary::builders::text().content(TEXT).selectable(true).style(text_style()).build(),
            ])
            .build()
    };
    let Some(mut f) = Fixture::mount(build) else { return };
    f.down(ON_ALPHA_IN_FIELD);
    f.up(ON_ALPHA_IN_FIELD);
    assert!(f.shot.host_mut().focused_input_layout().is_some(), "the field takes focus");
    f.long_press((ON_ALPHA.0, 32.0 + Y));
    assert!(f.shot.host_mut().focused_input_layout().is_none(), "the long press takes it away");
    assert_eq!(f.commands(), Some(vec![EditCommand::Copy, EditCommand::SelectAll]));
    assert_eq!(f.copied().as_deref(), Some("alpha"));
}
