//! Glyph-only controls carry accessible names, and the pager steppers and
//! field adornment buttons meet the phone tap-target floor.
//!
//! CrewForge (2026-11-03, idea-ui 16.1), pinned here:
//!
//! - **A2** a label-less `Checkbox` (a table row's tick box) had no
//!   accessible name — the robot could not find it, screen readers read
//!   nothing. Same gap on `Radio`.
//! - **A3** the Calendar's step chevrons were unnamed IconButtons.
//! - **A4** `DateInput`'s clear ✕ and calendar glyph were 18pt pressables
//!   with empty names beside a 44pt field.
//! - **A5** `TablePager` / `Pagination` rendered two unnamed 32×32 ‹ ›
//!   buttons at a 390pt phone width.
//!
//! Names are checked the way a robot suite finds them
//! (`Robot::find(Query::label(…))`). Sizes are checked by laying the
//! mounted tree out for real (`host-mock` + `runtime_layout::LayoutTree`,
//! the harness of `table_pager_rows_picker_layout.rs`) at a phone width
//! (`Xs`) and a desktop width (`Lg`): the floor applies on phones and the
//! compact size is unchanged on desktop.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use idea_ui::components::date_input::DateInput;
use idea_ui::date::CivilDate;
use idea_ui::touch::MIN_TOUCH_TARGET_PX;
use idea_ui::{
    install_idea_theme, light_theme, Adornment, Autocomplete, Calendar, Checkbox, ControlSize, Field, FieldAppearance, FieldSize, Textarea,
    Pagination, Radio, RadioGroup, RadioOption, SelectOption, Switch, TablePager,
};
use runtime_core::{signal, ui, Element, Length, Signal, StyleRules, Tokenized};
use runtime_layout::{AvailableSpace, LayoutNode, LayoutTree, Size};
use runtime_shared::touch::hit_slop::{self, HitAt, HitRect, HitSlop, HitSlopTree, SlopCandidate};
use runtime_shared::{TouchPoint, ViewportSize};
use runtime_vocabulary::robot::{ElementKind, Query, Robot};

const PHONE: ViewportSize = ViewportSize { width: 390.0, height: 844.0 };
const DESKTOP: ViewportSize = ViewportSize { width: 1280.0, height: 800.0 };

const GLYPH: runtime_core::IconData = runtime_core::IconData {
    view_box: (24, 24),
    paths: &["M6 6l12 12"],
    fill_rule: runtime_core::FillRule::NonZero,
    filled: false,
};

// --- accessible names -------------------------------------------------------

/// Mount `build` on a fresh recording host with a clean robot registry.
fn mount(build: impl FnOnce() -> Element) -> (host_mock::Harness, runtime_scene::Realized<u32>) {
    Robot::new().reset();
    let h = host_mock::Harness::new();
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        build()
    });
    let realized = h.mount(tree);
    h.flush();
    (h, realized)
}

/// The one live pressable named `name`.
fn named(name: &str) -> runtime_vocabulary::robot::Element {
    let robot = Robot::new();
    let all = robot.find_all(Query::label(name).and(Query::kind(ElementKind::Pressable)));
    assert_eq!(all.len(), 1, "exactly one pressable is named {name:?}, got {all:?}");
    all.into_iter().next().unwrap()
}

#[test]
fn regression_label_less_checkbox_and_radio_are_found_by_name() {
    let (_h, _r) = mount(|| {
        let done = signal(false);
        let air = signal(false);
        ui! {
            view {
                Checkbox(
                    value = done,
                    on_change = Rc::new(move |v| done.set(v)) as Rc<dyn Fn(bool)>,
                    size = ControlSize::Sm,
                    accessibility_label = Some("Mark Update ADP done".to_string()),
                )
                Radio(selected = air, accessibility_label = Some("Ship by air".to_string()))
            }
        }
    });
    let tick = named("Mark Update ADP done");
    Robot::new().click(&tick).expect("the named box is clickable");
    named("Ship by air");
}

#[test]
fn regression_calendar_step_chevrons_are_named_per_zoom() {
    let (h, _r) = mount(|| {
        let picked: Signal<Option<CivilDate>> = signal(None);
        ui! { Calendar(value = picked) }
    });
    named("Previous month");
    named("Next month");
    // The title is the pressable between the two chevrons; pressing it
    // zooms out to a year of months, and the chevrons step years.
    let robot = Robot::new();
    let presses = robot.find_all(Query::kind(ElementKind::Pressable));
    robot.click(&presses[1]).expect("the title zooms out");
    h.flush();
    named("Previous year");
    named("Next year");
    assert!(robot.find(Query::label("Previous month")).is_none(), "the month names are gone at the year zoom");
    let presses = robot.find_all(Query::kind(ElementKind::Pressable));
    robot.click(&presses[1]).expect("the title zooms out again");
    h.flush();
    named("Previous 12 years");
    named("Next 12 years");
}

#[test]
fn regression_date_input_adornments_are_named() {
    let (_h, _r) = mount(|| {
        let date: Signal<Option<CivilDate>> = signal(None);
        ui! { DateInput(value = date, clearable = true) }
    });
    named("Clear date");
    named("Pick a date");
}

#[test]
fn regression_pagination_and_table_pager_steppers_are_named() {
    let (_h, _r) = mount(|| {
        let page = signal(3usize);
        ui! { Pagination(page = page, total = 20usize, on_change = Rc::new(move |n| page.set(n)) as Rc<dyn Fn(usize)>) }
    });
    named("Previous page");
    named("Next page");

    let (_h, _r) = mount(|| {
        ui! {
            TablePager(
                offset = 0,
                page_size = 25,
                total = 312,
                noun = "projects".to_string(),
                on_offset = Rc::new(|_| {}) as Rc<dyn Fn(usize)>,
                previous_label = "Page précédente".to_string(),
                next_label = "Page suivante".to_string(),
            )
        }
    });
    named("Page précédente");
    named("Page suivante");
}

#[test]
fn autocomplete_chevron_and_labeled_field_adornment_are_named() {
    let (_h, _r) = mount(|| {
        let text = signal(String::new());
        ui! {
            view {
                Autocomplete(value = text, options = vec![SelectOption::new("a", "Apple")])
                Field(value = text, trailing = Adornment::labeled_button(GLYPH, "Show password", || {}))
            }
        }
    });
    named("Show options");
    named("Show password");
}

// --- tap targets ------------------------------------------------------------

const CHAR_ADVANCE: f32 = 8.0;
const LINE_HEIGHT: f32 = 20.0;

/// One-line text measure: `CHAR_ADVANCE` per char, `LINE_HEIGHT` tall.
fn text_measure(content: String) -> runtime_layout::MeasureFn {
    Rc::new(move |known: Size<Option<f32>>, _avail: Size<AvailableSpace>| Size {
        width: known.width.unwrap_or(content.chars().count() as f32 * CHAR_ADVANCE),
        height: known.height.unwrap_or(LINE_HEIGHT),
    })
}

struct Laid {
    h: host_mock::Harness,
    root: u32,
    /// Absolute `(x, y, w, h)` per host-mock node.
    abs: HashMap<u32, (f32, f32, f32, f32)>,
    /// The style each node last received.
    styles: Rc<RefCell<HashMap<u32, StyleRules>>>,
}

impl Laid {
    /// Every pressable, pre-order.
    fn pressables(&self) -> Vec<u32> {
        fn walk(h: &host_mock::Harness, n: u32, out: &mut Vec<u32>) {
            if h.kind_of(n).is_some_and(|k| k.starts_with("pressable")) {
                out.push(n);
            }
            for c in h.children_of(n) {
                walk(h, c, out);
            }
        }
        let mut out = Vec::new();
        walk(&self.h, self.root, &mut out);
        out
    }

    /// The node whose children include `child`.
    fn parent_of(&self, child: u32) -> u32 {
        fn walk(h: &host_mock::Harness, n: u32, child: u32) -> Option<u32> {
            let children = h.children_of(n);
            if children.contains(&child) {
                return Some(n);
            }
            children.into_iter().find_map(|c| walk(h, c, child))
        }
        walk(&self.h, self.root, child).expect("the node is in the tree")
    }

    fn size(&self, n: u32) -> (f32, f32) {
        let (_, _, w, h) = self.abs[&n];
        (w, h)
    }
}

/// Mount `build` at `viewport`, mirror the host tree into a `LayoutTree`
/// with the styles the host received, lay it out in the viewport and
/// return every node's absolute frame.
fn lay_out(viewport: ViewportSize, build: impl FnOnce() -> Element) -> Laid {
    lay_out_padded(viewport, 0.0, build)
}

/// [`lay_out`] with a margin of `pad` around the content, as a screen has:
/// a tap area reaching past the content's edge lands on something.
fn lay_out_padded(viewport: ViewportSize, pad: f32, build: impl FnOnce() -> Element) -> Laid {
    // Seeded before the world exists: its viewport ctx classifies the
    // breakpoint from this value (the native backends' first sample).
    runtime_shared::set_viewport_size(viewport);
    let h = host_mock::Harness::new();
    let styles: Rc<RefCell<HashMap<u32, StyleRules>>> = Rc::default();
    {
        let styles = styles.clone();
        h.set_style_line(move |n, rules| {
            styles.borrow_mut().insert(n, rules.clone());
            format!("apply_style n{n}")
        });
    }
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        build()
    });
    let _realized = h.mount(tree);
    h.flush();
    let roots = h.live_roots();
    assert_eq!(roots.len(), 1, "one mounted root");
    let root = roots[0];

    let mut layout = LayoutTree::new();
    let mut ids: HashMap<u32, LayoutNode> = HashMap::new();
    fn mirror(
        h: &host_mock::Harness,
        styles: &HashMap<u32, StyleRules>,
        layout: &mut LayoutTree,
        ids: &mut HashMap<u32, LayoutNode>,
        node: u32,
        pad: f32,
    ) -> LayoutNode {
        let kind = h.kind_of(node).unwrap_or_default();
        let ln = if kind == "anchor" { layout.new_contents_node() } else { layout.new_node() };
        let mut rules = styles.get(&node).cloned().unwrap_or_default();
        if rules.min_width.is_none() {
            rules.min_width = Some(Tokenized::Literal(Length::Auto));
        }
        if pad > 0.0 {
            let pad = Some(Tokenized::Literal(Length::Px(pad)));
            (rules.padding_top, rules.padding_bottom) = (pad.clone(), pad.clone());
            (rules.padding_left, rules.padding_right) = (pad.clone(), pad);
        }
        layout.set_style(ln, &rules);
        if let Some(content) = kind.strip_prefix("text ") {
            layout.set_measure_fn(ln, text_measure(content.trim_matches('"').to_string()));
        }
        ids.insert(node, ln);
        for child in h.children_of(node) {
            let c = mirror(h, styles, layout, ids, child, 0.0);
            layout.add_child(ln, c);
        }
        ln
    }
    let root_ln = mirror(&h, &styles.borrow(), &mut layout, &mut ids, root, pad);
    layout.compute(root_ln, viewport.width, viewport.height);
    fn absolute(
        h: &host_mock::Harness,
        frames: &HashMap<u32, runtime_layout::Frame>,
        node: u32,
        origin: (f32, f32),
        out: &mut HashMap<u32, (f32, f32, f32, f32)>,
    ) {
        let f = frames[&node];
        let (x, y) = (origin.0 + f.x, origin.1 + f.y);
        out.insert(node, (x, y, f.width, f.height));
        for c in h.children_of(node) {
            absolute(h, frames, c, (x, y), out);
        }
    }
    let frames: HashMap<u32, runtime_layout::Frame> = ids.iter().map(|(n, ln)| (*n, layout.frame_of(*ln))).collect();
    let mut abs = HashMap::new();
    absolute(&h, &frames, root, (0.0, 0.0), &mut abs);
    Laid { h, root, abs, styles }
}

fn pagination() -> Element {
    let page = signal(3usize);
    // Wrapped: the Pagination's root is a reactive anchor (layout-transparent).
    ui! {
        view {
            Pagination(page = page, total = 5usize, on_change = Rc::new(move |n| page.set(n)) as Rc<dyn Fn(usize)>)
        }
    }
}

/// A5: the ‹ › steppers are 44 square on a phone and keep the compact 32
/// square on desktop. (The page numbers between them are
/// `regression_3778_pagination_page_numbers_meet_the_phone_tap_target_and_fit`.)
#[test]
fn regression_pagination_steppers_meet_the_phone_tap_target() {
    let phone = lay_out(PHONE, pagination);
    let presses = phone.pressables();
    let (prev, next) = (presses[0], *presses.last().unwrap());
    for n in [prev, next] {
        let (w, h) = phone.size(n);
        assert!(w >= MIN_TOUCH_TARGET_PX && h >= MIN_TOUCH_TARGET_PX, "stepper is {w}×{h} at 390:\n{}", phone.h.tree(phone.root));
    }

    let desktop = lay_out(DESKTOP, pagination);
    let presses = desktop.pressables();
    for n in [presses[0], *presses.last().unwrap()] {
        assert_eq!(desktop.size(n), (32.0, 32.0), "desktop steppers stay compact");
    }
}

fn adorned_field() -> Element {
    let date: Signal<Option<CivilDate>> = signal(None);
    ui! { DateInput(value = date, clearable = true) }
}

/// A4: the DateInput's ✕ and calendar buttons have 44 square tap areas on a
/// phone that don't overlap, and add no height to the field: the field box
/// is its input (floored on a phone, #3778) plus the box's border, on a
/// phone as on desktop.
#[test]
fn regression_field_adornment_buttons_meet_the_phone_tap_target_without_growing_the_field() {
    let phone = lay_out_padded(PHONE, SCREEN_PAD, adorned_field);
    let buttons = phone.pressables();
    assert_eq!(buttons.len(), 2, "the ✕ and the calendar button:\n{}", phone.h.tree(phone.root));
    for &n in &buttons {
        phone.assert_tap_area(n, "DateInput");
    }

    let desktop = lay_out(DESKTOP, adorned_field);
    let desktop_buttons = desktop.pressables();
    for &n in &desktop_buttons {
        let (w, h) = desktop.tap_area(n);
        assert_eq!((w, h), desktop.size(n), "desktop has no tap area past the box");
        assert!(w < MIN_TOUCH_TARGET_PX && h < MIN_TOUCH_TARGET_PX, "desktop keeps the icon-sized button ({w}×{h})");
    }
    let input_height = |laid: &Laid| laid.size(nodes(laid, "text_input")[0]).1;
    for (laid, button) in [(&phone, buttons[0]), (&desktop, desktop_buttons[0])] {
        assert_eq!(
            laid.size(laid.parent_of(button)).1,
            input_height(laid) + 2.0 * FIELD_BORDER,
            "the adornments add nothing to the field box beyond its input and border"
        );
    }
}

impl runtime_shared::touch::hit_slop::HitSlopTree for Laid {
    type Node = u32;

    fn hit_at(&self, p: TouchPoint) -> Option<HitAt<u32>> {
        fn deepest(laid: &Laid, n: u32, p: TouchPoint) -> Option<u32> {
            // Later siblings paint over earlier ones.
            for c in laid.h.children_of(n).into_iter().rev() {
                if let Some(hit) = deepest(laid, c, p) {
                    return Some(hit);
                }
            }
            // An anchor has no box of its own (`display: contents`).
            let boxed = laid.h.kind_of(n).is_some_and(|k| k != "anchor");
            (boxed && laid.rect(n).contains(p)).then_some(n)
        }
        let mut n = deepest(self, self.root, p)?;
        loop {
            if self.is_press_owner(n) {
                return Some(HitAt { owner: Some(n), layer: self.root });
            }
            if n == self.root {
                return Some(HitAt { owner: None, layer: self.root });
            }
            n = self.parent_of(n);
        }
    }

    fn candidates(&self, _: TouchPoint) -> Vec<SlopCandidate<u32>> {
        self.pressables()
            .into_iter()
            .filter_map(|n| {
                let slop = HitSlop::of(self.styles.borrow().get(&n)?)?;
                Some(SlopCandidate { node: n, own: self.rect(n), slop })
            })
            .collect()
    }

    fn layer_of(&self, _: &u32) -> Option<u32> {
        Some(self.root)
    }

    fn is_ancestor(&self, a: &u32, n: &u32) -> bool {
        let mut at = *n;
        while at != self.root {
            at = self.parent_of(at);
            if at == *a {
                return true;
            }
        }
        false
    }

    fn clipped_at(&self, _: &u32, _: TouchPoint) -> bool {
        false
    }
}

impl Laid {
    fn rect(&self, n: u32) -> HitRect {
        let (x, y, width, height) = self.abs[&n];
        HitRect { x, y, width, height }
    }

    fn is_press_owner(&self, n: u32) -> bool {
        self.h.kind_of(n).is_some_and(|k| k.starts_with("pressable") || k.starts_with("text_input"))
    }

    /// The view a press at `p` goes to, slop included.
    fn pressed_at(&self, p: TouchPoint) -> Option<u32> {
        match hit_slop::resolve(self, p) {
            Some(slop) => Some(slop.node),
            None => self.hit_at(p).and_then(|at| at.owner),
        }
    }

    /// The width and height of the run of points through `n`'s centre that
    /// press it, measured the way a backend decides a press.
    fn tap_area(&self, n: u32) -> (f32, f32) {
        const STEP: f32 = 0.25;
        let r = self.rect(n);
        let (cx, cy) = (r.x + r.width / 2.0, r.y + r.height / 2.0);
        let run = |dx: f32, dy: f32| {
            let mut i = 0;
            while i < 400 && {
                let d = (i as f32 + 0.5) * STEP;
                self.pressed_at(TouchPoint::new(cx + dx * d, cy + dy * d)) == Some(n)
            } {
                i += 1;
            }
            i as f32 * STEP
        };
        (run(-1.0, 0.0) + run(1.0, 0.0), run(0.0, -1.0) + run(0.0, 1.0))
    }

    fn assert_tap_area(&self, n: u32, what: &str) {
        let (w, h) = self.tap_area(n);
        assert!(
            w >= MIN_TOUCH_TARGET_PX && h >= MIN_TOUCH_TARGET_PX,
            "{what}: tap area is {w}×{h}:\n{}",
            self.h.tree(self.root)
        );
    }

    /// The glyph's distance from the field box's left and right edges.
    fn insets(&self, adornment: u32) -> (f32, f32) {
        // A button draws its glyph as its child; an icon adornment is one.
        let shell = self.rect(self.parent_of(adornment));
        let glyph = self.rect(self.h.children_of(adornment).first().copied().unwrap_or(adornment));
        assert!(glyph.width > 0.0, "the glyph has a size");
        (glyph.x - shell.x, shell.x + shell.width - (glyph.x + glyph.width))
    }

    /// The shell row's children in order: adornments around the input.
    fn shell_parts(&self) -> Vec<u32> {
        self.h.children_of(self.parent_of(nodes(self, "text_input")[0]))
    }
}

/// Room around the field for a tap area to reach into.
const SCREEN_PAD: f32 = 32.0;

fn glyph_button() -> Adornment {
    Adornment::labeled_button(GLYPH, "Clear", || {})
}

/// #4390: a button adornment's 44pt box took row width, centring its glyph
/// 14pt further in than a leading icon's. The glyph sits where an icon
/// would, on either edge and at every size, and the tap area is still 44
/// square without covering the text.
#[test]
fn regression_4390_field_button_glyph_sits_at_the_icons_inset_with_a_44_tap_area() {
    for size in [FieldSize::Sm, FieldSize::Md, FieldSize::Lg] {
        let field = move |leading: Adornment, trailing: Adornment| {
            move || {
                let text = signal(String::new());
                ui! { view { Field(value = text, size = size, leading = leading, trailing = trailing) } }
            }
        };
        let icons = lay_out_padded(PHONE, SCREEN_PAD, field(Adornment::Icon(GLYPH), Adornment::Icon(GLYPH)));
        let parts = icons.shell_parts();
        let (leading_inset, _) = icons.insets(parts[0]);
        let (_, trailing_inset) = icons.insets(parts[2]);
        assert_eq!(leading_inset, trailing_inset, "{size:?}: the two icons are balanced");

        for (leading, trailing) in [
            (Adornment::Icon(GLYPH), glyph_button()),
            (glyph_button(), Adornment::Icon(GLYPH)),
            (glyph_button(), glyph_button()),
        ] {
            let laid = lay_out_padded(PHONE, SCREEN_PAD, field(leading, trailing));
            let parts = laid.shell_parts();
            assert_eq!(parts.len(), 3);
            assert_eq!(laid.insets(parts[0]).0, leading_inset, "{size:?}: leading glyph");
            assert_eq!(laid.insets(parts[2]).1, trailing_inset, "{size:?}: trailing glyph");
            for n in laid.pressables() {
                laid.assert_tap_area(n, &format!("{size:?}"));
            }
            let input = laid.rect(nodes(&laid, "text_input")[0]);
            let cy = input.y + input.height / 2.0;
            for x in [input.x + 0.1, input.x + input.width - 0.1] {
                assert_eq!(
                    laid.pressed_at(TouchPoint::new(x, cy)),
                    Some(nodes(&laid, "text_input")[0]),
                    "{size:?}: the text's edge presses the input"
                );
            }
        }
    }
}

/// #4390: two buttons in one slot, on either edge, keep 44pt tap areas side
/// by side on a phone, in a `Field` and in a `Textarea`; an icon between
/// buttons changes nothing for the button after it.
#[test]
fn regression_4390_grouped_buttons_keep_separate_44_tap_areas() {
    for size in [FieldSize::Sm, FieldSize::Md, FieldSize::Lg] {
        let group = || Adornment::Group(vec![glyph_button(), glyph_button()]);
        let field = lay_out_padded(PHONE, SCREEN_PAD, move || {
            let text = signal(String::new());
            ui! { view { Field(value = text, size = size, leading = group(), trailing = group()) } }
        });
        let area = lay_out_padded(PHONE, SCREEN_PAD, move || {
            let text = signal(String::new());
            ui! { view { Textarea(value = text, size = size, leading = group(), trailing = group()) } }
        });
        for (what, laid) in [("Field", field), ("Textarea", area)] {
            let buttons = laid.pressables();
            assert_eq!(buttons.len(), 4, "{what}");
            for n in buttons {
                laid.assert_tap_area(n, &format!("{what} {size:?}"));
            }
        }
    }
    let mixed = lay_out(PHONE, || {
        let text = signal(String::new());
        let group = Adornment::Group(vec![glyph_button(), Adornment::Icon(GLYPH), glyph_button()]);
        ui! { view { Field(value = text, trailing = group) } }
    });
    let styles = mixed.styles.borrow();
    for n in mixed.pressables() {
        assert_eq!(styles[&n].margin_left, None, "no button follows a button");
    }
}

/// #4384: `Field(clearable)` draws its ✕ only while there is text, names it,
/// reports the empty value through `on_change`, and keeps the same input
/// throughout.
#[test]
fn field_clearable_shows_a_named_x_that_clears_through_on_change() {
    let made: Rc<Cell<Option<Signal<String>>>> = Rc::default();
    let make = made.clone();
    let reported: Rc<RefCell<Vec<String>>> = Rc::default();
    let log = reported.clone();
    let (h, _r) = mount(move || {
        let text = signal(String::new());
        make.set(Some(text));
        ui! {
            view {
                Field(
                    value = text,
                    on_change = Rc::new(move |v: String| {
                        log.borrow_mut().push(v.clone());
                        text.set(v);
                    }) as Rc<dyn Fn(String)>,
                    clearable = true,
                )
            }
        }
    });
    let text = made.get().expect("built");
    let robot = Robot::new();
    let clear = || Robot::new().find(Query::label("Clear").and(Query::kind(ElementKind::Pressable)));
    let input = robot.find(Query::kind(ElementKind::TextInput)).expect("the input");
    assert!(clear().is_none(), "no ✕ on an empty field");

    h.world.enter(|| text.set("bolt".to_string()));
    h.flush();
    let x = clear().expect("the ✕ shows with text");
    h.world.enter(|| text.set("bolts".to_string()));
    h.flush();
    assert_eq!(clear().expect("still shown").id, x.id, "typing keeps the same button");

    robot.click(&clear().unwrap()).expect("the ✕ presses");
    h.flush();
    assert_eq!(*reported.borrow(), vec![String::new()], "cleared through on_change");
    assert!(clear().is_none(), "and the ✕ goes with the text");
    assert_eq!(robot.find(Query::kind(ElementKind::TextInput)).expect("the input").id, input.id);
}

/// The ✕ sits where a trailing icon would with a 44 pt tap area, keeps the
/// input's focus, and shares the row with a trailing button without
/// overlapping it, at every size.
#[test]
fn field_clearable_x_takes_the_icons_inset_and_a_44_tap_area() {
    for size in [FieldSize::Sm, FieldSize::Md, FieldSize::Lg] {
        let field = move |typed: &'static str, clearable: bool, trailing: Adornment| {
            move || {
                let text = signal(typed.to_string());
                ui! { view { Field(value = text, size = size, clearable = clearable, trailing = trailing) } }
            }
        };
        let icon = lay_out_padded(PHONE, SCREEN_PAD, field("x", false, Adornment::Icon(GLYPH)));
        let inset = icon.insets(icon.shell_parts()[1]).1;

        let alone = lay_out_padded(PHONE, SCREEN_PAD, field("x", true, Adornment::None));
        let x = alone.pressables()[0];
        assert_eq!(alone.insets(x).1, inset, "{size:?}: the ✕ at the icon's inset");
        alone.assert_tap_area(x, &format!("{size:?} ✕"));

        let both = lay_out_padded(PHONE, SCREEN_PAD, field("x", true, glyph_button()));
        let buttons = both.pressables();
        assert_eq!(buttons.len(), 2, "{size:?}: the ✕, then the author's button");
        assert_eq!(both.insets(buttons[1]).1, inset, "{size:?}: the trailing button stays at the edge");
        for n in buttons {
            both.assert_tap_area(n, &format!("{size:?} ✕ beside a button"));
        }

        // Empty: the trailing button does not move, and no ✕ is drawn.
        let empty = lay_out_padded(PHONE, SCREEN_PAD, field("", true, glyph_button()));
        let buttons = empty.pressables();
        assert_eq!(buttons.len(), 1, "{size:?}");
        assert_eq!(empty.insets(buttons[0]).1, inset, "{size:?}");
    }
}

/// A trailing button that `trailing_when` hides leaves no margin behind: the
/// ✕ then sits at the edge.
#[test]
fn field_clearable_x_takes_the_edge_while_the_trailing_button_is_hidden() {
    let field = |shown: bool| {
        move || {
            let text = signal("x".to_string());
            let when: Rc<dyn Fn() -> bool> = Rc::new(move || shown);
            let trailing = glyph_button();
            ui! { view { Field(value = text, clearable = true, trailing = trailing, trailing_when = Some(when)) } }
        }
    };
    let hidden = lay_out_padded(PHONE, SCREEN_PAD, field(false));
    let shown = lay_out_padded(PHONE, SCREEN_PAD, field(true));
    let x = hidden.pressables()[0];
    assert_eq!(hidden.styles.borrow()[&x].margin_right, None);
    assert!(shown.styles.borrow()[&shown.pressables()[0]].margin_right.is_some());
}

#[test]
fn field_clearable_x_is_disabled_with_the_field_and_absent_by_default() {
    let made: Rc<Cell<Option<Signal<String>>>> = Rc::default();
    let make = made.clone();
    let (h, _r) = mount(move || {
        let text = signal("bolt".to_string());
        make.set(Some(text));
        ui! {
            view {
                Field(
                    value = text,
                    on_change = Rc::new(move |v: String| text.set(v)) as Rc<dyn Fn(String)>,
                    clearable = true,
                    disabled = true,
                )
            }
        }
    });
    // A press on a disabled control is refused by the host or the gate;
    // either way the text stays.
    let _ = Robot::new().click(&named("Clear"));
    h.flush();
    let text = made.get().expect("built");
    assert_eq!(h.world.enter(|| text.get()), "bolt", "a read-only field can't be cleared");

    let (_h, _r) = mount(|| {
        let text = signal("bolt".to_string());
        ui! { view { Field(value = text) } }
    });
    assert!(Robot::new().find(Query::label("Clear")).is_none());
}

/// The field box's border width (Field's `input` slot), each side.
const FIELD_BORDER: f32 = 1.0;

// --- LumiTask #3778 ----------------------------------------------------------
//
// The arena's design-judgment calibration measured, in headless Chromium at
// 390: Field inputs 35 tall, Switch 22, Pagination page numbers 32 and
// SidebarItem 34 (idea-ui-layout's `sidebar_item_meets_the_phone_tap_target`),
// all under the 44 phone floor.

/// Every node whose host kind starts with `prefix`, pre-order.
fn nodes(laid: &Laid, prefix: &str) -> Vec<u32> {
    fn walk(h: &host_mock::Harness, n: u32, prefix: &str, out: &mut Vec<u32>) {
        if h.kind_of(n).is_some_and(|k| k.starts_with(prefix)) {
            out.push(n);
        }
        for c in h.children_of(n) {
            walk(h, c, prefix, out);
        }
    }
    let mut out = Vec::new();
    walk(&laid.h, laid.root, prefix, &mut out);
    out
}

/// A plain field, an adorned one and an inline one, in that order.
fn three_fields() -> Element {
    let text = signal(String::new());
    ui! {
        view {
            Field(value = text, label = Some("Store name".to_string()))
            Field(value = text, label = Some("Search".to_string()), leading = Adornment::Icon(GLYPH))
            Field(value = text, variant = FieldAppearance::Inline)
        }
    }
}

/// A Field's input is at least 44 tall on a phone and its natural height
/// on desktop, plain or inside an adorned field's row (which is then the
/// input plus its border). An inline field keeps its line's height on a
/// phone.
#[test]
fn regression_3778_field_inputs_meet_the_phone_tap_target() {
    let phone = lay_out(PHONE, three_fields);
    let desktop = lay_out(DESKTOP, three_fields);
    let inputs = |laid: &Laid| {
        let found = nodes(laid, "text_input");
        assert_eq!(found.len(), 3, "three inputs:\n{}", laid.h.tree(laid.root));
        found
    };
    let (p, d) = (inputs(&phone), inputs(&desktop));

    let (_, plain) = phone.size(p[0]);
    assert!(plain >= MIN_TOUCH_TARGET_PX, "plain input is {plain} tall at 390:\n{}", phone.h.tree(phone.root));
    let (_, plain_desktop) = desktop.size(d[0]);
    assert!(plain_desktop < MIN_TOUCH_TARGET_PX, "desktop keeps the natural {plain_desktop}");

    let (_, inner) = phone.size(p[1]);
    assert!(inner >= MIN_TOUCH_TARGET_PX, "adorned input is {inner} tall at 390:\n{}", phone.h.tree(phone.root));
    assert_eq!(phone.size(phone.parent_of(p[1])).1, inner + 2.0 * FIELD_BORDER, "the row is the input plus its border");
    assert_eq!(desktop.size(desktop.parent_of(d[1])).1, plain_desktop, "desktop: as tall as the plain field");

    assert_eq!(phone.size(p[2]).1, desktop.size(d[2]).1, "an inline field keeps its line's height on a phone");
    assert!(phone.size(p[2]).1 < MIN_TOUCH_TARGET_PX);
}

fn labelled_switch() -> Element {
    let on = signal(false);
    ui! {
        view {
            Switch(
                value = on,
                on_change = Rc::new(move |v| on.set(v)) as Rc<dyn Fn(bool)>,
                label = Some("Ship internationally".to_string()),
            )
        }
    }
}

/// A labelled Switch's row (which flips it on a tap) is at least 44 square
/// on a phone; the track stays 38 × 22 at every width.
#[test]
fn regression_3778_switch_row_meets_the_phone_tap_target() {
    let phone = lay_out(PHONE, labelled_switch);
    let track = phone.pressables()[0];
    assert_eq!(phone.size(track), (38.0, 22.0), "the track is unchanged");
    let (w, h) = phone.size(phone.parent_of(track));
    assert!(w >= MIN_TOUCH_TARGET_PX && h >= MIN_TOUCH_TARGET_PX, "row is {w}×{h} at 390:\n{}", phone.h.tree(phone.root));

    let desktop = lay_out(DESKTOP, labelled_switch);
    let track = desktop.pressables()[0];
    assert_eq!(desktop.size(track), (38.0, 22.0));
    assert!(desktop.size(desktop.parent_of(track)).1 < MIN_TOUCH_TARGET_PX, "the floor is released at Lg");
}

fn long_pagination() -> Element {
    let page = signal(10usize);
    ui! {
        view {
            Pagination(page = page, total = 20usize, on_change = Rc::new(move |n| page.set(n)) as Rc<dyn Fn(usize)>)
        }
    }
}

/// Every page number and stepper is at least 44 square on a phone, and the
/// phone window (‹ 1 … 10 … 20 ›) keeps the row inside a 390 phone's
/// content width. Desktop keeps the 32 cells and the wider window
/// (‹ 1 … 9 10 11 … 20 ›).
#[test]
fn regression_3778_pagination_page_numbers_meet_the_phone_tap_target_and_fit() {
    /// A 390 phone less a 16 px page margin each side.
    const CONTENT_WIDTH: f32 = 390.0 - 2.0 * 16.0;
    let phone = lay_out(PHONE, long_pagination);
    let presses = phone.pressables();
    assert_eq!(presses.len(), 5, "‹ 1 10 20 ›:\n{}", phone.h.tree(phone.root));
    for &n in &presses {
        let (w, h) = phone.size(n);
        assert!(w >= MIN_TOUCH_TARGET_PX && h >= MIN_TOUCH_TARGET_PX, "cell is {w}×{h} at 390:\n{}", phone.h.tree(phone.root));
    }
    let (x, _, _, _) = phone.abs[&presses[0]];
    let (x_end, _, w_end, _) = phone.abs[presses.last().unwrap()];
    assert!(x_end + w_end - x <= CONTENT_WIDTH, "row spans {} px", x_end + w_end - x);

    let desktop = lay_out(DESKTOP, long_pagination);
    let presses = desktop.pressables();
    assert_eq!(presses.len(), 7, "‹ 1 9 10 11 20 ›");
    for &n in &presses {
        assert_eq!(desktop.size(n).1, 32.0, "desktop cells stay compact");
    }
}

fn radio_group() -> Element {
    let picked = signal("camera".to_string());
    ui! {
        view {
            RadioGroup(
                value = picked,
                on_change = Rc::new(move |id: String| picked.set(id)) as Rc<dyn Fn(String)>,
                options = vec![
                    RadioOption::new("camera", "Camera"),
                    RadioOption::new("library", "Library"),
                    RadioOption::new("either", "Either"),
                ],
            )
        }
    }
}

/// CrewForge want_49e63639: a RadioGroup's options sat 28 apart at 390, under
/// the 44 phone target. Each labelled row (the node carrying the tap) now meets
/// the floor with no dead strip between rows; the ring stays 20; from `Md` up
/// the row hugs the ring and the group keeps its gap.
#[test]
fn regression_radio_rows_meet_the_phone_tap_target() {
    let phone = lay_out(PHONE, radio_group);
    let rings = phone.pressables();
    assert_eq!(rings.len(), 3, "{}", phone.h.tree(phone.root));
    let row_of = |laid: &Laid, ring: u32| laid.parent_of(ring);
    for &ring in &rings {
        assert_eq!(phone.size(ring), (20.0, 20.0), "the ring is unchanged");
        let (_, row_h) = phone.size(row_of(&phone, ring));
        assert!(row_h >= MIN_TOUCH_TARGET_PX, "row is {row_h} tall at 390:\n{}", phone.h.tree(phone.root));
    }
    let top = |laid: &Laid, n: u32| laid.abs[&n].1;
    let first = row_of(&phone, rings[0]);
    let second = row_of(&phone, rings[1]);
    assert_eq!(top(&phone, first) + phone.size(first).1, top(&phone, second), "phone rows touch: no dead strip");

    let desktop = lay_out(DESKTOP, radio_group);
    let rings = desktop.pressables();
    let first = row_of(&desktop, rings[0]);
    let second = row_of(&desktop, rings[1]);
    assert!(desktop.size(first).1 < MIN_TOUCH_TARGET_PX, "the floor is released at Lg");
    assert!(top(&desktop, second) - (top(&desktop, first) + desktop.size(first).1) > 0.0, "desktop keeps the gap");
    assert_eq!(desktop.size(rings[0]), (20.0, 20.0));
}

fn labelled_checkbox() -> Element {
    let on = signal(false);
    ui! {
        view {
            Checkbox(
                value = on,
                on_change = Rc::new(move |v| on.set(v)) as Rc<dyn Fn(bool)>,
                label = Some("Include archived".to_string()),
            )
        }
    }
}

/// The same floor on a labelled Checkbox row; the box stays 20.
#[test]
fn regression_checkbox_rows_meet_the_phone_tap_target() {
    let phone = lay_out(PHONE, labelled_checkbox);
    let tick = phone.pressables()[0];
    assert_eq!(phone.size(tick), (20.0, 20.0), "the box is unchanged");
    let row = phone.parent_of(tick);
    assert!(phone.size(row).1 >= MIN_TOUCH_TARGET_PX, "row at 390:\n{}", phone.h.tree(phone.root));

    let desktop = lay_out(DESKTOP, labelled_checkbox);
    let tick = desktop.pressables()[0];
    let row = desktop.parent_of(tick);
    assert!(desktop.size(row).1 < MIN_TOUCH_TARGET_PX, "the floor is released at Lg");
}

/// CrewForge want_85401295: a Checkbox read as unchecked to assistive tech and
/// Playwright whatever it drew. Checkbox, Radio and Switch report their state
/// live, on the pressable, through a value change from outside and a press.
#[test]
fn regression_checkbox_radio_and_switch_report_their_checked_state() {
    let values: Rc<RefCell<Option<[Signal<bool>; 3]>>> = Rc::default();
    let out = values.clone();
    let (h, _r) = mount(move || {
        let (tick, dot, flip) = (signal(true), signal(false), signal(true));
        *out.borrow_mut() = Some([tick, dot, flip]);
        ui! {
            view {
                Checkbox(
                    value = tick,
                    on_change = Rc::new(move |v| tick.set(v)) as Rc<dyn Fn(bool)>,
                    test_id = Some("tick"),
                )
                Radio(selected = dot, test_id = Some("dot"))
                Switch(
                    value = flip,
                    on_change = Rc::new(move |v| flip.set(v)) as Rc<dyn Fn(bool)>,
                    test_id = Some("flip"),
                )
            }
        }
    });
    let [tick, dot, flip] = values.borrow().expect("built");
    let robot = Robot::new();
    let checked = |id: &str| {
        let el = robot.find(Query::test_id(id)).expect("registered");
        robot.state(&el).expect("live").expect("a pressable reports state").checked
    };
    assert_eq!(checked("tick"), Some(true));
    assert_eq!(checked("dot"), Some(false), "an authored role with no CHECKED reads unchecked, not unknown");
    assert_eq!(checked("flip"), Some(true));

    tick.set(false);
    dot.set(true);
    flip.set(false);
    h.flush();
    assert_eq!(checked("tick"), Some(false));
    assert_eq!(checked("dot"), Some(true));
    assert_eq!(checked("flip"), Some(false));

    let el = robot.find(Query::test_id("tick")).unwrap();
    robot.click(&el).expect("the box presses");
    h.flush();
    assert_eq!(checked("tick"), Some(true), "a press updates it too");
}

/// A parent box over a partly selected set reads as mixed, not checked.
#[test]
fn indeterminate_checkbox_reports_neither_checked_nor_unchecked() {
    let partly: Rc<RefCell<Option<Signal<bool>>>> = Rc::default();
    let out = partly.clone();
    let (h, _r) = mount(move || {
        let mixed = signal(true);
        *out.borrow_mut() = Some(mixed);
        let on = signal(true);
        ui! {
            view {
                Checkbox(
                    value = on,
                    indeterminate = mixed,
                    accessibility_label = Some("All rows".to_string()),
                )
            }
        }
    });
    let traits = |h: &host_mock::Harness| h.a11y_by_label("All rows").expect("named").traits;
    assert!(traits(&h).contains(runtime_core::accessibility::AccessibilityTraits::MIXED));
    partly.borrow().unwrap().set(false);
    h.flush();
    let now = traits(&h);
    assert!(!now.contains(runtime_core::accessibility::AccessibilityTraits::MIXED));
    assert!(now.contains(runtime_core::accessibility::AccessibilityTraits::CHECKED));
}

/// IconButton's `selected` drew the accent fill but told assistive tech
/// nothing, so a screen reader could not hear that a toggle glyph (a
/// toolbar tool, a PageHeader toggle action) was on. It is a toggle button
/// (#2788): `PRESSED` / `UNPRESSED`, which web writes as `aria-pressed`, off
/// as well as on. The state is live: it follows the signal without
/// rebuilding the button.
#[test]
fn regression_icon_button_selected_reaches_assistive_tech() {
    use idea_ui::IconButton;
    use runtime_core::accessibility::AccessibilityTraits as T;

    let slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::default();
    let out = slot.clone();
    let (h, _r) = mount(move || {
        let on = signal(true);
        *out.borrow_mut() = Some(on);
        ui! {
            view {
                IconButton(icon = Some(GLYPH), label = Some("Pen".to_string()), selected = on)
                IconButton(icon = Some(GLYPH), label = Some("Eraser".to_string()))
                IconButton(icon = Some(GLYPH), label = Some("Lock".to_string()), selected = true, disabled = true)
            }
        }
    });
    let traits = |h: &host_mock::Harness, name: &str| h.a11y_by_label(name).expect("named").traits;
    assert!(traits(&h, "Pen").contains(T::PRESSED), "a selected toggle says it is on");
    assert!(!traits(&h, "Pen").contains(T::SELECTED), "SELECTED is for tabs and rows, not a button");
    let plain = traits(&h, "Eraser");
    assert!(!plain.intersects(T::PRESSED | T::UNPRESSED), "a plain button is not a toggle");
    // Disabled reaches the host through its own `set_disabled`, not the bag;
    // it must not cost the pressed state.
    assert!(traits(&h, "Lock").contains(T::PRESSED), "a disabled toggle still says it is on");

    slot.borrow().unwrap().set(false);
    h.flush();
    let off = traits(&h, "Pen");
    assert!(!off.contains(T::PRESSED) && off.contains(T::UNPRESSED), "deselecting says off");
    slot.borrow().unwrap().set(true);
    h.flush();
    let on = traits(&h, "Pen");
    assert!(on.contains(T::PRESSED) && !on.contains(T::UNPRESSED), "and reselecting says on again");
}
