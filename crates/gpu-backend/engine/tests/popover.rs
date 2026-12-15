//! Anchored popovers on the GPU engine, rendered headless: where a popover
//! lands against its anchor, what it paints, and what closes it.
//!
//! The trees are built from the vocabulary's own `anchored_overlay`, the
//! primitive idea-ui's `Menu` / `SubMenu` / `Autocomplete` lower to, so the
//! test needs no component crate.
//!
//! Requires a usable wgpu adapter (Metal on macOS); with none the tests skip.
//!
//! Run with: `cargo test -p render-wgpu --features headless --test popover`

#![cfg(feature = "headless")]

use std::cell::RefCell;
use std::rc::Rc;

use render_wgpu::api::{Key, KeyEvent, KeyModifiers, PointerButton, PointerEvent, PointerId};
use render_wgpu::headless::Screenshotter;
use runtime_scene::Element;
use runtime_shared::primitives::overlay::BackdropMode;
use runtime_shared::primitives::portal::{AnchorTarget, ElementAlign, ElementSide};
use runtime_shared::{Color, Length, Position, Shadow, StyleRules, Tokenized};
use runtime_vocabulary::glue::primitives::text_input::text_input;
use runtime_vocabulary::glue::{anchored_overlay, button, pressable, view, ButtonHandle, IntoElement, PressableHandle, Ref, ViewHandle};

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

fn color(hex: &str) -> Option<Tokenized<Color>> {
    Some(Tokenized::Literal(Color(hex.to_string())))
}

fn sized_box(w: f32, h: f32, bg: &str) -> StyleRules {
    StyleRules { width: px(w), height: px(h), background: color(bg), ..Default::default() }
}

fn pixel(rgba: &[u8], x: u32, y: u32) -> [u8; 3] {
    let i = ((y * W + x) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2]]
}

fn is_red([r, g, b]: [u8; 3]) -> bool {
    r > 200 && g < 60 && b < 60
}

// Geometry: a 40x20 trigger at (20, 20); the menu opens below it, a 100x60
// panel whose first row (100x20) anchors the submenu at its end.
const TRIGGER: (f32, f32) = (20.0, 20.0);
const PANEL_W: f32 = 100.0;
const ROW_H: f32 = 20.0;
const SUB: (f32, f32) = (50.0, 30.0);
const SHADOW_BLUR: f32 = 8.0;

fn shadowed(w: f32, h: f32, bg: &str) -> StyleRules {
    StyleRules {
        shadow: Some(Shadow { x: 0.0, y: 0.0, blur: SHADOW_BLUR, color: Tokenized::Literal(Color("#000000".into())) }),
        ..sized_box(w, h, bg)
    }
}

fn popover(target: AnchorTarget, side: ElementSide, content: Element) -> Element {
    anchored_overlay(target, vec![content])
        .side(side)
        .align(ElementAlign::Start)
        .backdrop(BackdropMode::None)
        .trap_focus(false)
        .into_element()
}

fn page(trigger: Element, menu: Element) -> Element {
    let trigger = view(vec![trigger])
        .with_style(StyleRules {
            position: Some(Position::Absolute),
            left: px(TRIGGER.0),
            top: px(TRIGGER.1),
            ..Default::default()
        })
        .into_element();
    view(vec![trigger, menu])
        .with_style(StyleRules {
            width: Some(Tokenized::Literal(Length::Percent(100.0))),
            height: Some(Tokenized::Literal(Length::Percent(100.0))),
            background: color("#ffffff"),
            ..Default::default()
        })
        .into_element()
}

/// Lumicode's right-click menu: a menu anchored to a pressable (an
/// `IconButton`'s `bind_to`), whose first row is a pressable anchoring an
/// open submenu at its end. The submenu is the red, shadowed box.
fn pressable_menu_with_open_submenu() -> Element {
    let trigger: Ref<PressableHandle> = Ref::new();
    let row: Ref<PressableHandle> = Ref::new();
    let submenu = popover(
        AnchorTarget::from(row),
        ElementSide::End,
        view(vec![]).with_style(shadowed(SUB.0, SUB.1, "#ff0000")).into_element(),
    );
    let panel = view(vec![
        pressable(vec![], || {}).bind(row).with_style(sized_box(PANEL_W, ROW_H, "#dddddd")).into_element(),
        submenu,
    ])
    .with_style(shadowed(PANEL_W, 60.0, "#eeeeee"))
    .into_element();
    page(
        pressable(vec![], || {}).bind(trigger).with_style(sized_box(40.0, 20.0, "#888888")).into_element(),
        popover(AnchorTarget::from(trigger), ElementSide::Below, panel),
    )
}

/// A menu anchored to a `button`: the red, shadowed box.
fn button_menu() -> Element {
    let trigger: Ref<ButtonHandle> = Ref::new();
    page(
        button("Go", || {}).bind(trigger).into_element(),
        popover(
            AnchorTarget::from(trigger),
            ElementSide::Below,
            view(vec![]).with_style(shadowed(SUB.0, SUB.1, "#ff0000")).into_element(),
        ),
    )
}

/// Two frames: the first places the menu, which the submenu's anchor reads;
/// a settled frame is what a user sees. `POPOVER_DUMP=1` writes it to the
/// temp dir.
fn settled(shot: &mut Screenshotter, name: &str) -> Vec<u8> {
    shot.capture_rgba();
    let rgba = shot.capture_rgba();
    if std::env::var_os("POPOVER_DUMP").is_some() {
        let png = render_wgpu::capture::encode_png(rgba.clone(), W, H).expect("png");
        std::fs::write(std::env::temp_dir().join(format!("{name}.png")), png).expect("dump");
    }
    rgba
}

/// The red box sits at `at` (its top-left), nothing red at the window's
/// top left, and its shadow darkens the white page just past its right edge.
fn assert_red_box_with_shadow(rgba: &[u8], at: (f32, f32)) {
    let center = ((at.0 + SUB.0 / 2.0) as u32, (at.1 + SUB.1 / 2.0) as u32);
    assert!(is_red(pixel(rgba, center.0, center.1)), "the box beside its anchor, got {:?}", pixel(rgba, center.0, center.1));
    assert!(!is_red(pixel(rgba, 5, 5)), "nothing red at the top left");
    let [r, g, b] = pixel(rgba, (at.0 + SUB.0 + 2.0) as u32, center.1);
    assert!(r < 250 && g < 250 && b < 250, "its shadow is painted, got {:?}", [r, g, b]);
}

/// LumiTask #2989: a menu attached to a context menu painted at the top
/// left of the window, with no drop shadow. A pressable's (and a button's)
/// handle measured as a zero rect on the GPU engine, so every popover
/// anchored to one (idea-ui's `IconButton(bind_to)`, a `SubMenu`'s row) was
/// placed against (0, 0). The menu must open below its trigger and the
/// submenu beside its row, each with its shadow.
#[test]
fn regression_gpu_menu_anchored_to_a_pressable_painted_top_left_without_shadow() {
    let Some(mut shot) = try_screenshotter() else { return };
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, pressable_menu_with_open_submenu);
    let rgba = settled(&mut shot, "popover_pressable_submenu");
    // The menu opens below the 20-tall trigger: its row spans y 40..60 and
    // the submenu opens at its end, x = 20 + 100.
    assert_red_box_with_shadow(&rgba, (TRIGGER.0 + PANEL_W, TRIGGER.1 + 20.0));
    // The menu's own panel, below its trigger: its unshaded second half.
    let [r, g, b] = pixel(&rgba, (TRIGGER.0 + 50.0) as u32, (TRIGGER.1 + 20.0 + ROW_H + 20.0) as u32);
    assert!(r == g && g == b && (0xe0..0xf8).contains(&r), "the menu panel under its trigger, got {:?}", [r, g, b]);
}

/// LumiTask #2989, for a `button` anchor: its handle had the same zero rect.
#[test]
fn regression_gpu_menu_anchored_to_a_button_painted_top_left() {
    let Some(mut shot) = try_screenshotter() else { return };
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, button_menu);
    let rgba = settled(&mut shot, "popover_button");
    fn find(n: &render_wgpu::WgpuNode) -> Option<render_wgpu::WgpuNode> {
        if matches!(n.borrow().kind, render_wgpu::NodeKind::Button { .. }) {
            return Some(n.clone());
        }
        n.borrow().children.iter().find_map(find)
    }
    let backend = shot.backend();
    let b = backend.borrow();
    let button = b.layout_frame(&find(&b.root().expect("root")).expect("the button"));
    assert_red_box_with_shadow(&rgba, (TRIGGER.0, TRIGGER.1 + button.height));
}

// ---------------------------------------------------------------------------
// Outside-press dismissal
// ---------------------------------------------------------------------------

const FIELD: (f32, f32, f32, f32) = (20.0, 20.0, 120.0, 24.0);

/// What the combobox fixture reports back to the test.
#[derive(Default)]
struct Combobox {
    open: std::cell::Cell<Option<runtime_world::Signal<bool>>>,
    picks: std::cell::Cell<u32>,
    value: RefCell<String>,
}

/// idea-ui's `Autocomplete` in primitives: its field's focus opens the
/// suggestions popover and its blur closes it; the popover's panel is
/// focus-preserving and holds a pressable row.
fn combobox(state: Rc<Combobox>) -> Element {
    let open = runtime_world::signal(false);
    state.open.set(Some(open));
    let wrapper: Ref<ViewHandle> = Ref::new();
    let field = {
        let state = state.clone();
        // Controlled, as the combobox's query is.
        let query = runtime_world::signal(String::new());
        text_input(query, move |v: String| {
            query.set(v.clone());
            *state.value.borrow_mut() = v;
        })
            .on_focus(move |focused| open.set(focused))
            .with_style(StyleRules {
                width: px(FIELD.2),
                height: px(FIELD.3),
                color: color("#000000"),
                ..Default::default()
            })
            .into_element()
    };
    let suggestions = runtime_scene::dyn_keyed(
        move || open.get(),
        move |&shown| {
            if !shown {
                return view(vec![]).into_element();
            }
            let state = state.clone();
            let row = pressable(vec![], move || state.picks.set(state.picks.get() + 1))
                .with_style(sized_box(FIELD.2, ROW_H, "#dddddd"))
                .into_element();
            let panel = view(vec![row])
                .preserves_focus(true)
                .with_style(sized_box(FIELD.2, 60.0, "#eeeeee"))
                .into_element();
            popover(AnchorTarget::from(wrapper), ElementSide::Below, panel)
        },
    );
    page(view(vec![field]).bind(wrapper).into_element(), suggestions)
}

struct ComboboxFixture {
    shot: Screenshotter,
    state: Rc<Combobox>,
    _app: render_wgpu::newcore::NewCoreApp,
}

impl ComboboxFixture {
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

    fn typ(&mut self, s: &str) {
        for c in s.chars() {
            let down = KeyEvent {
                key: Key::Character,
                text: Some(c.to_string()),
                modifiers: KeyModifiers::default(),
                pressed: true,
                code: String::new(),
                repeat: false,
            };
            self.shot.host_mut().key(&down);
            self.shot.host_mut().key(&KeyEvent { pressed: false, text: None, ..down });
        }
        self.frame();
    }

    fn open(&self) -> bool {
        let open = self.state.open.take().expect("mounted");
        self.state.open.set(Some(open));
        open.get()
    }
}

/// LumiTask #2990: an Autocomplete's popover never closed on a click
/// outside it on the GPU engine. The engine never told a text field it
/// gained or lost focus (`set_text_input_focus_handler` was the no-op
/// default), so the combobox, which closes on its field's blur, never
/// heard one; and a press on plain page did not blur the field at all.
/// A press outside must close it, a press on its focus-preserving panel
/// must not, and the field must keep working after.
#[test]
fn regression_gpu_autocomplete_popover_ignored_a_press_outside() {
    let Some(shot) = try_screenshotter() else { return };
    let state = Rc::new(Combobox::default());
    let app = {
        let state = state.clone();
        render_wgpu::newcore::start(shot.backend(), |_| {}, move || combobox(state))
    };
    let mut f = ComboboxFixture { shot, state, _app: app };
    f.frame();
    assert!(!f.open(), "closed until the field is focused");

    let field = (FIELD.0 + FIELD.2 / 2.0, FIELD.1 + FIELD.3 / 2.0);
    f.click(field);
    assert!(f.open(), "focusing the field opens the popover");
    f.typ("ab");
    assert_eq!(*f.state.value.borrow(), "ab");

    // The popover opens below the field; its row is its first 20 px.
    f.click((FIELD.0 + 10.0, FIELD.1 + FIELD.3 + ROW_H / 2.0));
    assert_eq!(f.state.picks.get(), 1, "the row took the press");
    assert!(f.open(), "a press inside the focus-preserving popover keeps it open");

    f.click((250.0, 170.0));
    assert!(!f.open(), "a press outside closes the popover");

    // Away from the first click, which a quick second one there would
    // make a double-click selecting the word.
    f.click((field.0 + 40.0, field.1));
    assert!(f.open(), "the field still opens it");
    f.typ("c");
    assert_eq!(*f.state.value.borrow(), "abc", "and still takes typing");
}

/// A menu stays mounted while it fades. Its trigger can move before closing,
/// then return an empty box during layout and disappear entirely on unmount.
#[test]
fn regression_exiting_menu_keeps_last_rect_when_trigger_disappears() {
    use runtime_shared::primitives::portal::ViewportRect;
    use std::cell::Cell;

    let Some(mut shot) = try_screenshotter() else { return };
    let trigger = ViewportRect { x: 40.0, y: 30.0, width: 40.0, height: 20.0 };
    let rect = Rc::new(Cell::new(Some(trigger)));
    let measure = rect.clone();
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || {
        let target = AnchorTarget::from_fn(move || measure.get());
        page(
            view(vec![]).into_element(),
            popover(
                target,
                ElementSide::Below,
                view(vec![]).with_style(sized_box(SUB.0, SUB.1, "#ff0000")).into_element(),
            ),
        )
    });
    assert!(is_red(pixel(&shot.capture_rgba(), 55, 65)));
    rect.set(Some(ViewportRect { x: 150.0, ..trigger }));
    let moved = shot.capture_rgba();
    assert!(is_red(pixel(&moved, 165, 65)));
    for missing in [Some(ViewportRect::default()), None] {
        rect.set(missing);
        let frame = shot.capture_rgba();
        assert!(is_red(pixel(&frame, 165, 65)), "menu jumped on {missing:?}");
        assert!(!is_red(pixel(&frame, 15, 15)));
    }
    rect.set(Some(trigger));
    assert!(is_red(pixel(&shot.capture_rgba(), 55, 65)));
}
