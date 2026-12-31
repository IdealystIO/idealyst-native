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
    /// Three selectable paragraphs ([`PARAGRAPHS`]) stacked with a gap
    /// between them, each the page's width, as markdown lays out a chat
    /// message's blocks.
    Paragraphs,
    /// [`MARKDOWN`] rendered by the `markdown` SDK under `user_select: Text`.
    Markdown,
    /// A chat: a composer [`FIELD`] with a selectable message under it.
    Composer,
    /// [`How::Composer`] with a composer whose `on_blur` answers
    /// `BlurOutcome::Keep`.
    KeepingComposer,
    /// A selectable message inside a focusable view.
    FocusableView,
}

/// The composer's height; the message is one line under it.
const FIELD: f32 = 40.0;
/// The composer's text.
const DRAFT: &str = "my draft";
/// Vertical middle of the message under the composer.
const MESSAGE_Y: f32 = FIELD + 12.0;

/// A controlled composer holding [`DRAFT`] above the selectable [`TEXT`].
fn composer(keep: bool) -> Element {
    use runtime_shared::primitives::text_input::BlurOutcome;
    let value = runtime_world::signal(DRAFT.to_string());
    let field = runtime_vocabulary::glue::primitives::text_input::text_input(value, move |v: String| value.set(v))
        .with_style(StyleRules {
            width: Some(Tokenized::Literal(Length::Px(300.0))),
            height: Some(Tokenized::Literal(Length::Px(FIELD))),
            color: Some(Tokenized::Literal(Color("#000000".into()))),
            ..Default::default()
        });
    let field = if keep { field.on_blur(|| BlurOutcome::Keep) } else { field };
    use runtime_vocabulary::glue::IntoElement;
    page_of(vec![field.into_element(), label(true)])
}

fn page_of(children: Vec<Element>) -> Element {
    runtime_vocabulary::view()
        .style(StyleRules {
            width: Some(Tokenized::Literal(Length::Percent(100.0))),
            height: Some(Tokenized::Literal(Length::Percent(100.0))),
            background: Some(Tokenized::Literal(Color("#ffffff".into()))),
            ..Default::default()
        })
        .children(children)
        .build()
}

/// Two paragraphs, as a chat reply in markdown.
const MARKDOWN: &str = "para one\n\npara two";

const PARAGRAPHS: [&str; 3] = ["one two", "three four", "five six"];
/// The space between two paragraphs.
const GAP: f32 = 8.0;
/// Each paragraph's height: one line of the 20 px text.
const LINE: f32 = 24.0;

struct Fixture {
    shot: Screenshotter,
    clip: Rc<TestClipboard>,
    _app: Box<dyn std::any::Any>,
}

fn label(selectable: bool) -> Element {
    label_of(TEXT, selectable)
}

fn label_of(content: &str, selectable: bool) -> Element {
    runtime_vocabulary::builders::text()
        .content(content)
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
    let register = move |registry: &mut _| {
        if matches!(how, How::Markdown) {
            markdown::register(registry);
        }
    };
    let app = render_wgpu::newcore::start(shot.backend(), register, move || match how {
        How::Markdown => page(Some(UserSelect::Text), {
            use runtime_vocabulary::glue::IntoElement;
            markdown::markdown(MARKDOWN.to_string()).into_element()
        }),
        How::Composer => composer(false),
        How::KeepingComposer => composer(true),
        How::FocusableView => {
            use runtime_vocabulary::glue::IntoElement;
            runtime_vocabulary::glue::view(vec![label(true)])
                .focusable(true)
                .with_style(StyleRules {
                    width: Some(Tokenized::Literal(Length::Percent(100.0))),
                    height: Some(Tokenized::Literal(Length::Percent(100.0))),
                    background: Some(Tokenized::Literal(Color("#ffffff".into()))),
                    ..Default::default()
                })
                .into_element()
        }
        How::Plain => page(None, label(false)),
        How::Prop => page(None, label(true)),
        How::AncestorText => page(Some(UserSelect::Text), label(false)),
        How::AncestorNone => page(Some(UserSelect::None), label(true)),
        How::AncestorAll => page(Some(UserSelect::All), label(false)),
        How::Paragraphs => runtime_vocabulary::view()
            .style(StyleRules {
                width: Some(Tokenized::Literal(Length::Percent(100.0))),
                height: Some(Tokenized::Literal(Length::Percent(100.0))),
                background: Some(Tokenized::Literal(Color("#ffffff".into()))),
                gap: Some(Tokenized::Literal(Length::Px(GAP))),
                ..Default::default()
            })
            .children(
                PARAGRAPHS
                    .iter()
                    .map(|p| {
                        runtime_vocabulary::builders::text()
                            .content(*p)
                            .selectable(true)
                            .style(StyleRules {
                                color: Some(Tokenized::Literal(Color("#000000".into()))),
                                font_size: Some(Tokenized::Literal(Length::Px(20.0))),
                                height: Some(Tokenized::Literal(Length::Px(LINE))),
                                ..Default::default()
                            })
                            .build()
                    })
                    .collect::<Vec<_>>(),
            )
            .build(),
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

/// The vertical middle of paragraph `i`.
fn para_y(i: usize) -> f32 {
    i as f32 * (LINE + GAP) + LINE / 2.0
}

/// #2876: a selection could not leave the text it started in, so copying
/// a chat message (markdown builds one text per block) took one
/// paragraph at a time. A drag down across paragraphs selects every one
/// between its ends, in either direction, and copies them joined by line
/// breaks.
#[test]
fn regression_gpu_selection_could_not_cross_texts() {
    let Some(mut f) = mount(How::Paragraphs) else { return };
    let (y0, y1, y2) = (para_y(0), para_y(1), para_y(2));
    f.drag((0.5, y0), (390.0, y2));
    assert_eq!(f.copied().as_deref(), Some("one two\nthree four\nfive six"), "down across all three");
    f.drag((390.0, y2), (0.5, y0));
    assert_eq!(f.copied().as_deref(), Some("one two\nthree four\nfive six"), "and back up");
    f.drag((0.5, y1), (390.0, y1));
    assert_eq!(f.copied().as_deref(), Some("three four"), "a drag inside one paragraph keeps to it");
    // From partway through the first to partway through the last.
    f.drag((30.0, y0), (30.0, y2));
    let part = f.copied().expect("a selection");
    let lines: Vec<&str> = part.split('\n').collect();
    assert_eq!(lines.len(), 3, "three parts, got {part:?}");
    assert!("one two".ends_with(lines[0]) && lines[0].len() < 7, "the first paragraph's tail, got {:?}", lines[0]);
    assert_eq!(lines[1], "three four", "the middle paragraph whole");
    assert!("five six".starts_with(lines[2]) && !lines[2].is_empty() && lines[2].len() < 8, "the last one's head, got {:?}", lines[2]);
}

/// A drag that ends in the gap between two paragraphs selects to the
/// start of the next one, as a browser does, and Cmd+A then takes every
/// selectable text.
#[test]
fn a_drag_into_the_gap_and_select_all_across_texts() {
    let Some(mut f) = mount(How::Paragraphs) else { return };
    f.drag((0.5, para_y(0)), (390.0, LINE + GAP / 2.0));
    assert_eq!(f.copied().as_deref(), Some("one two"), "the gap selects up to the second paragraph's start");
    assert!(f.chord('a'));
    assert_eq!(f.copied().as_deref(), Some("one two\nthree four\nfive six"));
}

/// Every paragraph a selection covers draws its highlight, the middle
/// one whole.
#[test]
fn a_selection_across_texts_draws_in_each() {
    let Some(mut f) = mount(How::Paragraphs) else { return };
    let blueish_rows = |rgba: &[u8], y: f32| {
        let row = (y as usize) * 400 * 4;
        rgba[row..row + 400 * 4].chunks_exact(4).filter(|p| p[2] > 200 && p[0] < 230 && (p[2] as i32 - p[0] as i32) > 20).count()
    };
    let (y0, y1, y2) = (para_y(0), para_y(1), para_y(2));
    f.drag((0.5, y0), (390.0, y2));
    let rgba = f.shot.capture_rgba();
    for (i, y) in [y0, y1, y2].into_iter().enumerate() {
        assert!(blueish_rows(&rgba, y) > 20, "paragraph {i} is highlighted");
    }
}

/// #3185, as reported: under `user_select: Text`, a drag from the first
/// paragraph of real `markdown` output to below the last (the reply's
/// end) selects both paragraphs, and copying joins them by a line break.
#[test]
fn regression_3185_a_drag_selects_across_markdown_paragraphs() {
    let Some(mut f) = mount(How::Markdown) else { return };
    f.drag((0.5, 4.0), (390.0, 96.0));
    assert_eq!(f.copied().as_deref(), Some("para one\npara two"));
}

/// Focus the composer by clicking it.
fn focus_composer(f: &mut Fixture) {
    f.click((20.0, FIELD / 2.0));
    assert!(f.shot.host_mut().focused_input_layout().is_some(), "the composer takes focus");
}

/// Drag across the whole message under the composer.
fn select_message(f: &mut Fixture) {
    f.drag((0.5, MESSAGE_Y), (390.0, MESSAGE_Y));
}

/// LumiTask #4363: with a text field focused, ⌘C on a read-only selection
/// went to the field, which had nothing selected, so nothing was copied.
/// The selection takes focus from the field, as on web and AppKit.
#[test]
fn regression_4363_copy_with_a_field_focused_takes_the_read_only_selection() {
    let Some(mut f) = mount(How::Composer) else { return };
    focus_composer(&mut f);
    select_message(&mut f);
    assert!(f.shot.host_mut().focused_input_layout().is_none(), "the field loses focus");
    assert_eq!(f.copied().as_deref(), Some(TEXT));
    assert!(f.chord('a'), "Cmd+A acts on the read-only selection");
    assert_eq!(f.copied().as_deref(), Some(TEXT));
}

#[test]
fn regression_4363_a_field_focused_again_copies_its_own_selection() {
    let Some(mut f) = mount(How::Composer) else { return };
    focus_composer(&mut f);
    select_message(&mut f);
    focus_composer(&mut f);
    f.chord('a');
    assert_eq!(f.copied().as_deref(), Some(DRAFT));
}

/// Focus that reaches the field with no press on it (Tab here) makes its
/// selection the current one.
#[test]
fn regression_4363_tabbing_into_a_field_drops_the_read_only_selection() {
    let Some(mut f) = mount(How::Composer) else { return };
    select_message(&mut f);
    f.shot.host_mut().key(&KeyEvent {
        key: Key::Tab,
        text: None,
        modifiers: KeyModifiers::default(),
        pressed: true,
        code: "Tab".into(),
        repeat: false,
    });
    f.shot.capture_rgba();
    assert_eq!(f.copied().as_deref(), Some(DRAFT), "Tab selects the single-line field's text");
}

/// A field that keeps its focus still loses the copy shortcut to the newer
/// read-only selection, until its own selection changes.
#[test]
fn regression_4363_a_field_that_keeps_focus_yields_copy_to_the_newer_selection() {
    let Some(mut f) = mount(How::KeepingComposer) else { return };
    focus_composer(&mut f);
    f.chord('a');
    select_message(&mut f);
    assert!(f.shot.host_mut().focused_input_layout().is_some(), "on_blur kept focus");
    assert_eq!(f.copied().as_deref(), Some(TEXT));
    f.chord('a');
    assert_eq!(f.copied().as_deref(), Some(DRAFT), "Cmd+A stays the field's, and is newer");
}

/// A focused view keeps focus while its text is selected; the shortcuts
/// still reach the selection.
#[test]
fn regression_4363_copy_in_a_focused_view_takes_its_selected_text() {
    let Some(mut f) = mount(How::FocusableView) else { return };
    f.drag((0.5, Y), (390.0, Y));
    assert_eq!(f.copied().as_deref(), Some(TEXT));
    assert!(f.chord('a'));
    assert_eq!(f.copied().as_deref(), Some(TEXT));
}
