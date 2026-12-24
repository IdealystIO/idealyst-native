//! Live setters (#3943): a prop that changes after mount is written into the
//! node's existing widget. Each section sets a value, changes it and reads
//! the widget back.
//!
//! Before #3943 these trait methods were `unimplemented!()` on this backend,
//! so the first change panicked.
//!
//! Presses are delivered by emitting `pressed` / `released` on the gesture
//! the backend installed, which is where GTK would deliver them.
//!
//! The sections from `live_a11y` on mount a real tree and change a signal,
//! for the props the vocabulary drives through styles and caps rather than
//! through one backend call. `safe_area`, `bounces` and `presence` have no
//! GTK side (the trait defaults), so they have no section.
//!
//! One GTK `#[test]` per binary — GTK initialises on one thread only.

#![cfg(target_os = "linux")]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use backend_linux::{gtk4, newcore, LinuxBackend, LinuxNode};
use gtk4::prelude::*;
use runtime_scene::{Element, Host};
use runtime_shared::accessibility::{AccessibilityProps, AccessibilityTraits, Role};
use runtime_shared::primitives::overlay::BackdropMode;
use runtime_shared::primitives::activity_indicator::ActivityIndicatorSize;
use runtime_shared::primitives::portal::{PortalTarget, ViewportPlacement};
use runtime_shared::primitives::virtualizer::{VirtualLayout, VirtualizerHandle};
use runtime_shared::{
    Color, Length, ListAnchor, PressActivation, ScrollAxis, StyleRules, Tokenized, VirtualizerAnchor,
    VirtualizerCallbacks,
};
use runtime_vocabulary::caps::{
    A11yOps, ActivityIndicatorOps, ButtonOps, ImageOps, InputOps, LifecycleOps, PortalOps, PressableOps, ScrollOps,
    SliderOps, StyleOps, TextInputOps, TextOps, ViewOps, VirtualizerOps,
};
use runtime_vocabulary::glue::{self, primitives::overlay::overlay, IntoElement};
use runtime_world::{signal, Signal};

const WINDOW_W: i32 = 800;
const WINDOW_H: i32 = 600;

fn px(v: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Px(v)))
}

fn settle() {
    let ctx = gtk4::glib::MainContext::default();
    for _ in 0..20 {
        for _ in 0..200 {
            ctx.iteration(false);
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn gesture(widget: &gtk4::Widget, name: &str) -> gtk4::GestureClick {
    widget
        .observe_controllers()
        .snapshot()
        .into_iter()
        .filter_map(|o| o.downcast::<gtk4::EventController>().ok())
        .find(|c| c.name().as_deref() == Some(name))
        .and_then(|c| c.downcast::<gtk4::GestureClick>().ok())
        .unwrap_or_else(|| panic!("no {name} gesture"))
}

fn find<T: IsA<gtk4::Widget>>(root: &gtk4::Widget) -> Option<T> {
    if let Ok(w) = root.clone().downcast::<T>() {
        return Some(w);
    }
    let mut child = root.first_child();
    while let Some(c) = child {
        if let Some(w) = find::<T>(&c) {
            return Some(w);
        }
        child = c.next_sibling();
    }
    None
}

/// Press at the centre of `target` as the region's capture gesture sees it.
fn press_in(region: &LinuxNode, target: &gtk4::Widget) {
    let centre = gtk4::graphene::Point::new(target.width() as f32 / 2.0, target.height() as f32 / 2.0);
    let at = target.compute_point(region.widget(), &centre).expect("target inside the region");
    gesture(region.widget(), "idealyst-preserve-focus")
        .emit_by_name::<()>("pressed", &[&1i32, &(at.x() as f64), &(at.y() as f64)]);
}

/// Run a layout pass, as the host loop does on each tick, and let it land.
fn relayout(stage: &Stage) {
    stage.backend.borrow().pump();
    settle();
}

struct Stage {
    backend: Rc<RefCell<LinuxBackend>>,
    window: gtk4::Window,
    root: LinuxNode,
}

impl Stage {
    fn add(&mut self, node: &LinuxNode, style: StyleRules) {
        self.backend.borrow_mut().apply_style(node, &Rc::new(style));
        self.backend.borrow_mut().insert(&mut self.root, node.clone());
    }
}

fn stage() -> Stage {
    let window = gtk4::Window::new();
    window.set_default_size(WINDOW_W, WINDOW_H);
    let backend = Rc::new(RefCell::new(LinuxBackend::new(window.clone())));
    backend.borrow_mut().set_self_ref(Rc::downgrade(&backend));
    let root = backend.borrow_mut().create_view(&AccessibilityProps::default());
    // `finish` parents the root and installs its layout callback; a root
    // already parented gets none and every frame stays zero.
    backend.borrow_mut().finish(root.clone());
    window.present();
    Stage { backend, window, root }
}

fn pressable_activation_switches_in_place(stage: &mut Stage) {
    let a11y = AccessibilityProps::default();
    let fired = Rc::new(Cell::new(0));
    let count = fired.clone();
    let on_press: Rc<dyn Fn()> = Rc::new(move || count.set(count.get() + 1));
    let node = stage.backend.borrow_mut().create_pressable(on_press.clone(), &a11y);
    let click = gesture(node.widget(), "idealyst-press");
    let down = || click.emit_by_name::<()>("pressed", &[&1i32, &1.0f64, &1.0f64]);
    let up = || click.emit_by_name::<()>("released", &[&1i32, &1.0f64, &1.0f64]);

    down();
    assert_eq!(fired.get(), 0, "release mode: nothing on the press");
    up();
    assert_eq!(fired.get(), 1);

    stage.backend.borrow_mut().set_pressable_activation(&node, on_press.clone(), PressActivation::Down);
    down();
    assert_eq!(fired.get(), 2, "down mode fires on the press");
    up();
    assert_eq!(fired.get(), 2, "and not again on the release");

    stage.backend.borrow_mut().set_pressable_activation(&node, on_press, PressActivation::Release);
    down();
    up();
    assert_eq!(fired.get(), 3);
}

/// REGRESSION (#3943 review): the mode was read again at the release, so a
/// down-mode press whose handler switched the pressable to release mode fired
/// a second time when the button came up.
fn regression_a_press_that_switches_activation_fires_once(stage: &mut Stage) {
    let fired = Rc::new(Cell::new(0));
    let me: Rc<RefCell<Option<LinuxNode>>> = Rc::default();
    let on_press: Rc<dyn Fn()> = {
        let (fired, me, backend) = (fired.clone(), me.clone(), stage.backend.clone());
        Rc::new(move || {
            fired.set(fired.get() + 1);
            let node = me.borrow().clone().expect("mounted");
            backend.borrow_mut().set_pressable_activation(&node, Rc::new(|| {}), PressActivation::Release);
        })
    };
    let node = stage.backend.borrow_mut().create_pressable_on_down(on_press, &AccessibilityProps::default());
    *me.borrow_mut() = Some(node.clone());
    let click = gesture(node.widget(), "idealyst-press");
    click.emit_by_name::<()>("pressed", &[&1i32, &1.0f64, &1.0f64]);
    click.emit_by_name::<()>("released", &[&1i32, &1.0f64, &1.0f64]);
    assert_eq!(fired.get(), 1, "one press is one action");
}

fn text_selectable_toggles_the_label(stage: &mut Stage) {
    let a11y = AccessibilityProps::default();
    let text = stage.backend.borrow_mut().create_text("plain", &a11y);
    let label = text.widget().clone().downcast::<gtk4::Label>().expect("a label");
    assert!(!label.is_selectable());
    stage.backend.borrow_mut().set_text_selectable(&text, true);
    assert!(label.is_selectable());
    stage.backend.borrow_mut().set_text_selectable(&text, false);
    assert!(!label.is_selectable());

    let selectable = stage.backend.borrow_mut().create_selectable_text("pick me", &a11y);
    assert!(selectable.widget().clone().downcast::<gtk4::Label>().unwrap().is_selectable());
}

fn preserves_focus_stops_presses_taking_focus(stage: &mut Stage) {
    let a11y = AccessibilityProps::default();
    let mut region = stage.backend.borrow_mut().create_view(&a11y);
    let button = stage.backend.borrow_mut().create_button(
        "option",
        &runtime_shared::IntoAction::into_action(|| {}),
        None,
        None,
        &a11y,
    );
    let field =
        stage.backend.borrow_mut().create_text_input("", None, Rc::new(|_| {}), None, None, false, &a11y);
    for child in [&button, &field] {
        stage.backend.borrow_mut().apply_style(child, &Rc::new(StyleRules { width: px(200.0), ..Default::default() }));
        stage.backend.borrow_mut().insert(&mut region, child.clone());
    }
    stage.add(&region, StyleRules { width: px(200.0), ..Default::default() });
    relayout(stage);

    let button_w = button.widget().clone();
    let entry: gtk4::Entry = field.widget().clone().downcast().expect("an entry");
    assert!(button_w.gets_focus_on_click(), "a GtkButton takes focus on click by default");

    stage.backend.borrow_mut().mark_preserves_focus(&region);
    press_in(&region, &button_w);
    assert!(!button_w.gets_focus_on_click(), "a press in the region moves no focus");
    press_in(&region, entry.upcast_ref());
    assert!(entry.gets_focus_on_click(), "a field in the region can still be clicked into");

    stage.backend.borrow_mut().set_preserves_focus(&region, false);
    assert!(button_w.gets_focus_on_click(), "unmarking restores the widgets");
    assert!(region
        .widget()
        .observe_controllers()
        .snapshot()
        .into_iter()
        .filter_map(|o| o.downcast::<gtk4::EventController>().ok())
        .all(|c| c.name().as_deref() != Some("idealyst-preserve-focus")));

    stage.backend.borrow_mut().set_preserves_focus(&region, true);
    press_in(&region, &button_w);
    assert!(!button_w.gets_focus_on_click(), "and can be turned on again");
}

fn scroll_end_threshold_moves_the_zone(stage: &mut Stage) {
    let a11y = AccessibilityProps::default();
    let scroller = stage.backend.borrow_mut().create_scroll_view(ScrollAxis::Vertical, None, &a11y);
    let reached = Rc::new(Cell::new(0));
    let count = reached.clone();
    stage.backend.borrow_mut().observe_scroll_end(&scroller, false, 10.0, Rc::new(move || count.set(count.get() + 1)));
    let adj = scroller.widget().clone().downcast::<gtk4::ScrolledWindow>().unwrap().vadjustment();
    // Detached, so the adjustment is ours: 1000 of content, 100 visible.
    adj.configure(0.0, 0.0, 1000.0, 1.0, 10.0, 100.0);
    adj.set_value(800.0);
    settle();
    assert_eq!(reached.get(), 0, "100 from the end is outside a zone of 10");

    stage.backend.borrow_mut().update_scroll_end_threshold(&scroller, 200.0);
    adj.set_value(801.0);
    settle();
    assert_eq!(reached.get(), 1, "inside the new zone");
}

fn text_area_placeholder_and_layout(stage: &mut Stage) {
    let a11y = AccessibilityProps::default();
    let area = stage.backend.borrow_mut().create_text_area(
        "",
        None,
        true,
        Some(1),
        None,
        Rc::new(|_| {}),
        None,
        &a11y,
    );
    stage.add(&area, StyleRules { width: px(200.0), ..Default::default() });
    relayout(stage);
    let scrolled: gtk4::ScrolledWindow = area.widget().clone().downcast().unwrap();
    let view: gtk4::TextView = find(area.widget()).expect("a text view");
    let height = || stage.backend.borrow().node_frame(area.id()).expect("framed").3;
    let one_row = height();

    stage.backend.borrow_mut().update_text_area_placeholder(&area, Some("hint"));
    let label: gtk4::Label = find(view.upcast_ref()).expect("a placeholder label");
    assert_eq!(label.text(), "hint");
    assert!(label.is_visible(), "an empty area shows it");
    stage.backend.borrow_mut().update_text_area_placeholder(&area, Some("other"));
    assert_eq!(label.text(), "other");
    stage.backend.borrow_mut().update_text_area_placeholder(&area, None);
    assert_eq!(label.text(), "", "no hint left to draw");

    stage.backend.borrow_mut().update_text_area_layout(&area, true, Some(5), None);
    relayout(stage);
    assert!(height() > one_row * 3.0, "five rows: {} vs {one_row}", height());

    stage.backend.borrow_mut().update_text_area_layout(&area, false, None, None);
    relayout(stage);
    assert_eq!(view.wrap_mode(), gtk4::WrapMode::None);
    assert_eq!(scrolled.hscrollbar_policy(), gtk4::PolicyType::Automatic);

    stage.backend.borrow_mut().update_text_area_layout(&area, true, Some(1), None);
    relayout(stage);
    assert_eq!(view.wrap_mode(), gtk4::WrapMode::WordChar);
    assert_eq!(scrolled.hscrollbar_policy(), gtk4::PolicyType::Never);
    assert_eq!(height(), one_row);
}

fn slider_range_changes_in_place(stage: &mut Stage) {
    let a11y = AccessibilityProps::default();
    let reported = Rc::new(Cell::new(0));
    let count = reported.clone();
    let slider = stage.backend.borrow_mut().create_slider(
        0.5,
        0.0,
        1.0,
        None,
        Rc::new(move |_| count.set(count.get() + 1)),
        &a11y,
    );
    let scale: gtk4::Scale = slider.widget().clone().downcast().unwrap();

    stage.backend.borrow_mut().update_slider_range(&slider, 10.0, 20.0, Some(2.0));
    let adj = scale.adjustment();
    assert_eq!((adj.lower(), adj.upper(), adj.step_increment()), (10.0, 20.0, 2.0));
    assert_eq!(scale.digits(), 0);
    assert_eq!(reported.get(), 0, "clamping the value is not the user's change");
    stage.backend.borrow_mut().update_slider_value(&slider, 14.0);
    assert_eq!(scale.value(), 14.0);
}

fn spinner_color_follows_its_prop(stage: &mut Stage) {
    let a11y = AccessibilityProps::default();
    let red = Color("#ff0000".into());
    let spinner = stage.backend.borrow_mut().create_activity_indicator(ActivityIndicatorSize::Small, None, &a11y);
    stage.add(
        &spinner,
        StyleRules { color: Some(Tokenized::Literal(Color("#00ff00".into()))), ..Default::default() },
    );
    let rgb = |w: &gtk4::Widget| {
        settle();
        let c = w.color();
        [c.red(), c.green(), c.blue()]
    };
    let widget = spinner.widget().clone();
    assert_eq!(rgb(&widget), [0.0, 1.0, 0.0], "the style's colour");
    stage.backend.borrow_mut().update_activity_indicator_color(&spinner, Some(&red));
    assert_eq!(rgb(&widget), [1.0, 0.0, 0.0], "the prop's colour");
    stage.backend.borrow_mut().update_activity_indicator_color(&spinner, None);
    assert_eq!(rgb(&widget), [0.0, 1.0, 0.0], "back to the style's");
}

fn portal_target_and_trap_focus(stage: &mut Stage) {
    let a11y = AccessibilityProps::default();
    let mut portal = stage.backend.borrow_mut().create_portal(
        PortalTarget::Viewport(ViewportPlacement::Center),
        None,
        false,
        &a11y,
    );
    let content = stage.backend.borrow_mut().create_view(&a11y);
    stage.backend.borrow_mut().apply_style(
        &content,
        &Rc::new(StyleRules { width: px(100.0), height: px(100.0), ..Default::default() }),
    );
    stage.backend.borrow_mut().insert(&mut portal, content.clone());
    settle();
    let top = |s: &Stage| s.backend.borrow().node_frame(content.id()).expect("framed").1;
    let centred = top(stage);
    assert!(centred > 0.0, "centred content sits below the top: {centred}");

    stage
        .backend
        .borrow_mut()
        .update_portal_target(&portal, PortalTarget::Viewport(ViewportPlacement::Top));
    settle();
    assert_eq!(top(stage), 0.0, "placed again");

    assert!(!portal.widget().is_focusable());
    stage.backend.borrow_mut().update_portal_trap_focus(&portal, true);
    assert!(portal.widget().is_focusable());
    stage.backend.borrow_mut().update_portal_trap_focus(&portal, false);
    assert!(!portal.widget().is_focusable());
    stage.backend.borrow_mut().release_portal(&portal);
}

fn virtualizer_layout_and_start_threshold() {
    const ROW: f32 = 50.0;
    let mut stage = stage();
    let rows: Rc<RefCell<Vec<(usize, LinuxNode)>>> = Rc::default();
    let callbacks = VirtualizerCallbacks {
        item_count: Rc::new(|| 40),
        item_key: Rc::new(|i| i as u64),
        item_size: Rc::new(|_| ROW),
        measure_sizes: false,
        mount_item: {
            let (backend, rows) = (stage.backend.clone(), rows.clone());
            Rc::new(move |i| {
                let row = backend.borrow_mut().create_view(&AccessibilityProps::default());
                rows.borrow_mut().push((i, row.clone()));
                (row, i as u64 + 1)
            })
        },
        release_item: Rc::new(|_| {}),
        set_measured_size: Rc::new(|_, _| {}),
        on_scroll: None,
        item_changed: None,
    };
    let layout = VirtualLayout::default();
    let list = stage.backend.borrow_mut().create_virtualizer(callbacks, 0.0, layout, &AccessibilityProps::default());
    let started = Rc::new(Cell::new(0));
    let count = started.clone();
    stage.backend.borrow_mut().configure_virtualizer_anchor(
        &list,
        VirtualizerAnchor {
            anchor: ListAnchor::Start,
            on_start_reached: Some(Rc::new(move || count.set(count.get() + 1))),
            start_reached_threshold: 0.0,
            ..Default::default()
        },
    );
    let handle: VirtualizerHandle = stage.backend.borrow().make_virtualizer_handle(&list);
    stage.add(&list, StyleRules { width: px(300.0), height: px(300.0), ..Default::default() });
    relayout(&stage);

    let highest = || rows.borrow().iter().map(|(i, _)| *i).max().expect("rows mounted");
    let slot_y = |i: usize| {
        let id = rows.borrow().iter().rev().find(|(j, _)| *j == i).expect("mounted").1.id();
        stage.backend.borrow().node_frame(id).expect("framed").1
    };
    let narrow = highest();
    assert_eq!(slot_y(1), ROW);

    let wider = VirtualLayout { main_spacing: 10.0, ..layout };
    stage.backend.borrow_mut().update_virtualizer_layout(&list, 1.0, wider);
    relayout(&stage);
    assert_eq!(slot_y(1), ROW + 10.0, "rows are spaced again");
    assert!(highest() > narrow, "a larger overscan mounts more rows");

    handle.scroll_to(0.0, 500.0);
    relayout(&stage);
    let before = started.get();
    stage.backend.borrow_mut().update_virtualizer_start_threshold(&list, 600.0);
    handle.scroll_to(0.0, 490.0);
    relayout(&stage);
    assert_eq!(started.get(), before + 1, "490 from the start is inside a zone of 600");
    stage.window.close();
}

/// A tree mounted the way an app's is.
struct Mounted {
    window: gtk4::Window,
    app: newcore::NewCoreApp,
    backend: Rc<RefCell<LinuxBackend>>,
}

impl Mounted {
    /// Change signals the way a handler does, then commit and lay out.
    fn write(&self, f: impl FnOnce()) {
        self.app.world().enter(f);
        self.app.world().flush();
        self.backend.borrow().pump();
        settle();
    }

    fn close(self) {
        self.app.stop();
        self.window.close();
    }

    /// Whether a click at `(x, y)` in the window reaches `page`.
    fn reaches(&self, page: &gtk4::Widget, x: f64, y: f64) -> bool {
        self.window.pick(x, y, gtk4::PickFlags::DEFAULT).is_some_and(|w| &w == page)
    }
}

fn mounted(build: impl FnOnce() -> Element) -> Mounted {
    let window = gtk4::Window::new();
    window.set_default_size(WINDOW_W, WINDOW_H);
    let backend = Rc::new(RefCell::new(LinuxBackend::new(window.clone())));
    backend.borrow_mut().set_self_ref(Rc::downgrade(&backend));
    let app = newcore::start(backend.clone(), |_| {}, build);
    window.present();
    let mounted = Mounted { window, app, backend };
    mounted.write(|| {});
    mounted
}

fn live_a11y() {
    use gtk4::{AccessibleProperty, AccessibleState};
    let handle: Rc<Cell<Option<Signal<u8>>>> = Rc::default();
    let out = handle.clone();
    // `AccessibilityProps` has no equality, so a signal picks which.
    let props_at = |step: u8| match step {
        1 => AccessibilityProps {
            label: Some("Bold".into()),
            hint: Some("Makes text bold".into()),
            traits: AccessibilityTraits::PRESSED,
            ..Default::default()
        },
        _ => AccessibilityProps::default(),
    };
    let m = mounted(move || {
        let step = signal(0u8);
        out.set(Some(step));
        let view = glue::view(vec![]).accessibility(move || props_at(step.get()));
        glue::view(vec![view.into_element()]).into_element()
    });
    let step = handle.get().expect("built");
    let view = m.window.child().and_then(|root| root.first_child()).expect("the view");
    // GTK reads no accessible value back, only whether one is set.
    let set = || {
        (
            gtk4::test_accessible_has_property(&view, AccessibleProperty::Label),
            gtk4::test_accessible_has_property(&view, AccessibleProperty::Description),
            gtk4::test_accessible_has_state(&view, AccessibleState::Pressed),
        )
    };
    assert_eq!(set(), (false, false, false));
    m.write(|| step.set(1));
    assert_eq!(set(), (true, true, true));
    m.write(|| step.set(2));
    assert!(!set().2, "the pressed state is reset");
    m.close();
}

/// Whether `widget`'s accessible string property reads `expected`. GTK has no
/// getter, but its test API compares against a value.
fn accessible_reads(widget: &gtk4::Widget, property: gtk4::AccessibleProperty, expected: &str) -> bool {
    use gtk4::glib::translate::{IntoGlib, ToGlibPtr};
    let accessible = widget.upcast_ref::<gtk4::Accessible>();
    let expected = std::ffi::CString::new(expected).expect("no NUL");
    // SAFETY: a string property takes one `const char*`; a non-null return
    // is a newly allocated mismatch message.
    unsafe {
        let mismatch = gtk4::ffi::gtk_test_accessible_check_property(
            accessible.to_glib_none().0,
            property.into_glib(),
            expected.as_ptr(),
        );
        let matches = mismatch.is_null();
        gtk4::glib::ffi::g_free(mismatch.cast());
        matches
    }
}

/// REGRESSION (#4034): a cleared live label or hint was never written, so the
/// widget kept the old text for screen readers.
fn regression_cleared_live_a11y_restores_default_4034(stage: &mut Stage) {
    use gtk4::AccessibleProperty::{Description, Label};
    let none = AccessibilityProps::default();
    let authored = AccessibilityProps {
        label: Some("Card".into()),
        hint: Some("Opens the card".into()),
        role: Some(Role::Checkbox),
        ..Default::default()
    };
    let update = |node: &LinuxNode, props: &AccessibilityProps| {
        stage.backend.borrow_mut().update_accessibility(node, props, None);
    };
    let has = |node: &LinuxNode| {
        (
            gtk4::test_accessible_has_property(node.widget(), Label),
            gtk4::test_accessible_has_property(node.widget(), Description),
        )
    };

    let view = stage.backend.borrow_mut().create_view(&none);
    let role = view.widget().accessible_role();
    assert_eq!(has(&view), (false, false));
    update(&view, &authored);
    assert!(accessible_reads(view.widget(), Label, "Card"));
    assert!(accessible_reads(view.widget(), Description, "Opens the card"));
    update(&view, &none);
    assert_eq!(has(&view), (false, false), "the cleared label and hint are reset");
    // GTK fixes `accessible-role` at construction, so a live role never
    // lands and clearing it has nothing to restore.
    assert_eq!(view.widget().accessible_role(), role);

    // A `GtkLabel` names itself after its text, which is its default.
    let text = stage.backend.borrow_mut().create_text("words", &none);
    assert!(accessible_reads(text.widget(), Label, "words"));
    update(&text, &authored);
    update(&text, &none);
    assert!(accessible_reads(text.widget(), Label, "words"), "the text names the label again");

    // A `GtkPicture` describes itself with its alt text.
    let image = stage.backend.borrow_mut().create_image("", Some("A cat"), &none);
    update(&image, &authored);
    update(&image, &none);
    assert!(accessible_reads(image.widget(), Description, "A cat"), "the alt describes the picture again");

    // A widget this module never wrote keeps what GTK gave it.
    update(&text, &none);
    assert!(accessible_reads(text.widget(), Label, "words"));
}

fn live_overlay_backdrop_and_click_through() {
    let handles: Rc<Cell<Option<(Signal<BackdropMode>, Signal<bool>)>>> = Rc::default();
    let out = handles.clone();
    let m = mounted(move || {
        let backdrop = signal(BackdropMode::None);
        let through = signal(false);
        out.set(Some((backdrop, through)));
        let sized = |w: f32, h: f32| Rc::new(StyleRules { width: px(w), height: px(h), ..Default::default() });
        let page = glue::view(vec![]).with_style(sized(WINDOW_W as f32, WINDOW_H as f32)).into_element();
        let card = glue::view(vec![]).with_style(sized(100.0, 100.0)).into_element();
        let overlay = overlay(vec![card]).backdrop(backdrop).click_through(through).into_element();
        glue::view(vec![page, overlay]).with_style(sized(WINDOW_W as f32, WINDOW_H as f32)).into_element()
    });
    let (backdrop, through) = handles.get().expect("built");
    // An attached portal wraps the window's child in a `GtkOverlay`.
    let child = m.window.child().expect("the app root");
    let root = child.downcast_ref::<gtk4::Overlay>().and_then(|o| o.child()).unwrap_or(child);
    let page = root.first_child().expect("the page");
    // The centre of the window is the card, its corner is not.
    let at_card = || m.reaches(&page, WINDOW_W as f64 / 2.0, WINDOW_H as f64 / 2.0);
    let at_corner = || m.reaches(&page, 10.0, 10.0);
    assert!(!at_card(), "the card takes its own clicks");
    assert!(at_corner(), "no backdrop: the page stays interactive");

    m.write(|| backdrop.set(BackdropMode::Opaque));
    assert!(!at_corner(), "a live backdrop covers the window");
    m.write(|| backdrop.set(BackdropMode::None));
    assert!(at_corner());

    m.write(|| through.set(true));
    assert!(at_card(), "a live click_through lets the click past");
    m.write(|| through.set(false));
    assert!(!at_card());
    m.close();
}

#[test]
fn live_setters_write_into_the_existing_widgets() {
    if gtk4::init().is_err() {
        eprintln!("SKIP: no display / GTK init failed");
        return;
    }
    let mut s = stage();

    pressable_activation_switches_in_place(&mut s);
    regression_a_press_that_switches_activation_fires_once(&mut s);
    text_selectable_toggles_the_label(&mut s);
    preserves_focus_stops_presses_taking_focus(&mut s);
    scroll_end_threshold_moves_the_zone(&mut s);
    text_area_placeholder_and_layout(&mut s);
    slider_range_changes_in_place(&mut s);
    spinner_color_follows_its_prop(&mut s);
    portal_target_and_trap_focus(&mut s);
    regression_cleared_live_a11y_restores_default_4034(&mut s);
    s.window.close();
    virtualizer_layout_and_start_threshold();
    live_a11y();
    live_overlay_backdrop_and_click_through();
}
