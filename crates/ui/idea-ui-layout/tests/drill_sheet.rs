//! LumiTask #4316: `DrillSheet` keeps one height across its levels, pushes
//! a pane over the root like a stack, gives each level a header row, and
//! pins an optional footer under them.
//!
//! host-mock's tweens don't tick, so the slide is read off what the backend
//! is given (each layer's transform and its transition) and off the timers
//! that take a layer away. The browser playing it is
//! `backend-web/src/drill_sheet_tests.rs`.

mod common;

use std::rc::Rc;

use common::{lay_out, Laid};
use host_mock::pump;
use idea_ui::{tone, variant, Button, Typography};
use idea_ui_layout::{
    install_layout_labels, DrillCx, DrillHeight, DrillSheet, LayoutLabels, SheetPushRow, DRILL_SHEET_HEIGHT_FRACTION,
};
use runtime_core::{
    rx, signal, ui, DisplayKind, Easing, Element, Length, PointerEvents, Signal, Transform, Transition,
};
use runtime_shared::app_state::{set_overrides, Overrides};

const W: f32 = 390.0;
const H: f32 = 800.0;
/// Close to an iOS navigation push (LumiTask #4365).
const SLIDE: Transition = Transition { duration_ms: 350, easing: Easing::CubicBezier(0.32, 0.72, 0.0, 1.0) };

/// What a test sets; the rest is the sheet every test opens: a short root
/// titled "Filters" and a pane of forty rows.
struct Case {
    title: &'static str,
    height: DrillHeight,
    fraction: f32,
    footer: bool,
    back_label: Option<String>,
    start: Option<usize>,
}

impl Default for Case {
    fn default() -> Self {
        Self {
            title: "Filters",
            height: DrillHeight::Fixed,
            fraction: DRILL_SHEET_HEIGHT_FRACTION,
            footer: true,
            back_label: None,
            start: None,
        }
    }
}

struct Open {
    laid: Laid,
    level: Signal<Option<usize>>,
    open: Signal<bool>,
}

fn action(label: &'static str) -> Element {
    ui! { Button(label = label, variant = variant::Ghost, tone = tone::Neutral) }
}

fn sheet(case: Case) -> Open {
    pump::install_scheduler();
    let mut out = None;
    let laid = lay_out(W, H, || {
        let level = signal(case.start);
        let open = signal(true);
        out = Some((level, open));
        let root: Rc<dyn Fn(DrillCx) -> Element> = Rc::new(|cx| {
            let push = cx.push.clone();
            ui! {
                view {
                    SheetPushRow(label = "Division".to_string(), on_press = Rc::new(move || push(0)) as Rc<dyn Fn()>)
                }
            }
        });
        let pane: Rc<dyn Fn(usize, DrillCx) -> Element> = Rc::new(|i, _| {
            ui! {
                view {
                    for n in 0..40_usize, key = n {
                        Typography(content = format!("pane {i} row {n}"))
                    }
                }
            }
        });
        let pane_action: Rc<dyn Fn(usize, DrillCx) -> Option<Element>> =
            Rc::new(|i, _| (i == 0).then(|| action("Clear")));
        let footer: Option<Rc<dyn Fn() -> Element>> = case.footer.then(|| {
            Rc::new(|| ui! { Button(label = "Apply", block = true) }) as Rc<dyn Fn() -> Element>
        });
        ui! {
            view {
                DrillSheet(
                    open = open,
                    on_dismiss = Rc::new(move || open.set(false)) as Rc<dyn Fn()>,
                    level = level,
                    title = case.title.to_string(),
                    action = || action("Clear all"),
                    root = root,
                    pane_title = Rc::new(|i| format!("Pane {i}")) as Rc<dyn Fn(usize) -> String>,
                    pane_action = pane_action,
                    pane = pane,
                    back_label = case.back_label.clone(),
                    footer = footer,
                    height = case.height,
                    height_fraction = case.fraction,
                )
            }
        }
    });
    let (level, open) = out.expect("built");
    Open { laid, level, open }
}

impl Open {
    fn go(&self, to: Option<usize>) {
        self.laid.h.world.enter(|| self.level.set(to));
        self.laid.h.flush();
    }

    /// Let the slide end: the frames before a root drifts back, then the
    /// timers that take the covered layer away.
    fn settle(&self) {
        self.frames();
        pump::pump_timers();
        self.laid.h.flush();
    }

    fn frames(&self) {
        for _ in 0..2 {
            pump::pump_frames();
            self.laid.h.flush();
        }
    }

    /// The live node showing exactly `text`.
    fn text(&self, text: &str) -> Option<u32> {
        fn walk(o: &Open, node: u32, kind: &str) -> Option<u32> {
            if o.laid.h.kind_of(node).as_deref() == Some(kind) {
                return Some(node);
            }
            o.laid.h.children_of(node).into_iter().find_map(|c| walk(o, c, kind))
        }
        walk(self, self.laid.root, &format!("text {text:?}"))
    }

    fn expect(&self, text: &str) -> u32 {
        self.text(text).unwrap_or_else(|| panic!("no {text:?}:\n{}", self.laid.h.live_tree(self.laid.root)))
    }

    /// The two layers, root first: the nodes styled with a slide.
    fn layers(&self) -> [u32; 2] {
        let live = self.laid.live.borrow();
        let mut found: Vec<u32> = live
            .iter()
            .filter(|(n, s)| s.transform_transition.is_some() && s.transform.is_some() && self.laid.h.kind_of(**n).as_deref() == Some("view"))
            .map(|(n, _)| *n)
            .collect();
        found.sort_unstable();
        let parent = |n: u32| self.laid.h.shared.parent.borrow().get(&n).copied();
        assert_eq!(found.len(), 2, "two layers: {found:?}");
        assert_eq!(parent(found[0]), parent(found[1]));
        let order = self.laid.h.children_of(parent(found[0]).expect("a box round the layers"));
        assert_eq!(order.len(), 2, "the box holds the layers and nothing else");
        [order[0], order[1]]
    }

    fn x(&self, layer: u32) -> f32 {
        match self.laid.live.borrow()[&layer].transform.as_deref() {
            Some([Transform::TranslateX(Length::Px(x))]) => *x,
            other => panic!("a layer slides along x in px: {other:?}"),
        }
    }

    /// `(root x, pane x)`.
    fn at(&self) -> (f32, f32) {
        let [root, pane] = self.layers();
        (self.x(root), self.x(pane))
    }

    fn display(&self, layer: u32) -> Option<DisplayKind> {
        self.laid.live.borrow()[&layer].display
    }

    /// The sheet's surface: `(top, height)` now.
    fn surface(&self) -> (f32, f32) {
        let frames = self.laid.relaid();
        let dialog = {
            let a11y = self.laid.h.shared.a11y.borrow();
            let mut dialogs = a11y.iter().filter(|(_, (p, _))| p.role == Some(runtime_core::Role::Dialog));
            *dialogs.next().expect("the sheet is a dialog").0
        };
        (frames[&dialog].y, frames[&dialog].height)
    }
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.5
}

#[test]
fn regression_4316_the_sheet_keeps_one_height_across_levels() {
    let o = sheet(Case::default());
    // The harness doesn't stretch the portal to the window, so the edges
    // are only compared with where they began; the browser test has them
    // against the window.
    let (began, _) = o.surface();
    let same = |when: &str| {
        let (top, height) = o.surface();
        assert!(near(top, began), "{when}: the top edge moved from {began} to {top}");
        assert!(near(height, H * DRILL_SHEET_HEIGHT_FRACTION), "{when}: {height} tall");
    };
    let foot = o.expect("Apply");
    let foot_y = o.laid.relaid()[&foot].y;
    same("the short root");
    o.go(Some(0));
    same("pushing");
    o.settle();
    same("the long pane");
    assert_eq!(o.expect("Apply"), foot, "the footer is not rebuilt");
    assert!(near(o.laid.relaid()[&foot].y, foot_y), "and does not move");
    o.go(None);
    same("popping");
    o.settle();
    same("the root again");
}

/// The long pane scrolls inside its level: its scroller ends at the footer.
#[test]
fn a_long_level_scrolls_between_its_header_and_the_footer() {
    let o = sheet(Case::default());
    o.go(Some(0));
    o.settle();
    let frames = o.laid.relaid();
    let [_, pane] = o.layers();
    let scroller = common::find(&o.laid.h, pane, "scroll_view").expect("a scroller");
    let (top, height) = (frames[&scroller].y, frames[&scroller].height);
    let (surface_y, surface_h) = o.surface();
    let last = frames[&o.expect("pane 0 row 39")];
    assert!(last.y + last.height > surface_y + surface_h, "the rows are taller than the sheet");
    assert!(top >= surface_y + 48.0, "under the header row: {top}");
    let foot = frames[&o.expect("Apply")].y;
    assert!(top + height <= foot, "the scroller ({top} + {height}) ends above the footer ({foot})");
    assert!(height > 200.0, "and fills what is left");
}

#[test]
fn a_content_height_sheet_is_as_tall_as_its_level() {
    let o = sheet(Case { height: DrillHeight::Content, ..Default::default() });
    let (_, short) = o.surface();
    assert!(short < H * 0.4, "a one-row root hugs: {short}");
    o.go(Some(0));
    o.settle();
    let (_, tall) = o.surface();
    assert!(near(tall, idea_ui::modal_max_height(idea_ui::ModalPresentation::Sheet, H, None)), "to the cap: {tall}");
    o.go(None);
    o.settle();
    assert!(near(o.surface().1, short));
}

#[test]
fn the_height_is_the_apps_to_set() {
    let o = sheet(Case { fraction: 0.5, ..Default::default() });
    assert!(near(o.surface().1, H * 0.5));
    let o = sheet(Case { fraction: 1.0, ..Default::default() });
    assert!(near(o.surface().1, H * 0.92), "never the whole window: {:?}", o.surface());
}

#[test]
fn a_push_slides_the_pane_in_and_drifts_the_root() {
    let o = sheet(Case::default());
    let [root, pane] = o.layers();
    for layer in [root, pane] {
        let live = o.laid.live.borrow();
        assert_eq!(live[&layer].transform_transition, Some(SLIDE));
    }
    assert_eq!(o.at(), (0.0, W), "the pane waits off the right edge");
    assert!(o.text("Pane 0").is_none(), "and is empty");

    o.go(Some(0));
    assert_eq!(o.at(), (-0.28 * W, 0.0));
    assert!(o.text("Pane 0").is_some());
    assert_eq!(o.display(root), Some(DisplayKind::Flex), "the root shows while the pane covers it");
    assert_eq!(o.laid.live.borrow()[&root].pointer_events, Some(PointerEvents::None), "but takes no press");
    o.settle();
    assert_eq!(o.display(root), Some(DisplayKind::None), "covered, it leaves the Tab order");

    // Back. The root is drawn where it was before it slides, or a backend
    // has nowhere to slide it from.
    let row = o.expect("Division");
    o.go(None);
    assert_eq!(o.display(root), Some(DisplayKind::Flex));
    assert_eq!(o.at(), (-0.28 * W, W));
    pump::pump_frames();
    o.laid.h.flush();
    assert_eq!(o.at().0, -0.28 * W, "one frame is not yet painted on web");
    pump::pump_frames();
    o.laid.h.flush();
    assert_eq!(o.at(), (0.0, W));
    assert!(o.text("Pane 0").is_some(), "the pane is still there as it leaves");
    o.settle();
    assert!(o.text("Pane 0").is_none(), "and gone after");
    assert_eq!(o.expect("Division"), row, "the root was kept, not rebuilt");
}

/// A push while the pane slides out: the timer that would have emptied the
/// pane is off, and the root doesn't vanish under the returning pane.
#[test]
fn a_push_during_the_slide_out_brings_the_pane_back() {
    let o = sheet(Case::default());
    let [root, _] = o.layers();
    o.go(Some(0));
    o.settle();
    o.go(None);
    o.go(Some(1));
    assert!(o.text("Pane 1").is_some() && o.text("Pane 0").is_none());
    assert_eq!(o.display(root), Some(DisplayKind::Flex));
    assert_eq!(o.at(), (-0.28 * W, 0.0));
    o.settle();
    assert!(o.text("Pane 1").is_some(), "the old timer did not empty it");
    assert_eq!(o.at(), (-0.28 * W, 0.0), "nor the old frame drift the root back");
}

#[test]
fn a_sheet_opened_on_a_pane_starts_there() {
    let o = sheet(Case { start: Some(1), ..Default::default() });
    let [root, _] = o.layers();
    assert_eq!(o.at(), (-0.28 * W, 0.0));
    assert_eq!(o.display(root), Some(DisplayKind::None));
    assert!(o.text("Pane 1").is_some());
}

/// Reduced motion: a level replaces the other at once, both ways.
#[test]
fn reduce_motion_stops_the_slide() {
    set_overrides(Overrides { reduce_motion: Some(true), ..Default::default() });
    let o = sheet(Case::default());
    let [root, pane] = o.layers();
    for layer in [root, pane] {
        let live = o.laid.live.borrow();
        assert_eq!(live[&layer].transform_transition.as_ref().map(|t| t.duration_ms), Some(0));
    }
    o.go(Some(0));
    assert_eq!(o.at(), (-0.28 * W, 0.0));
    assert_eq!(o.display(root), Some(DisplayKind::None), "no slide to wait for");
    o.go(None);
    assert_eq!(o.at(), (0.0, W));
    assert_eq!(o.display(root), Some(DisplayKind::Flex));
    assert!(o.text("Pane 0").is_none());
    set_overrides(Overrides::default());
}

#[test]
fn each_level_has_its_header_row() {
    let o = sheet(Case::default());
    let clear = o.laid.relaid()[&o.expect("Clear all")];
    assert!(clear.x > W * 0.6, "the action is at the row's end: {clear:?}");
    let title = o.text("Filters").expect("the root's title");
    let f = o.laid.relaid()[&title];
    assert!(near(f.x + f.width / 2.0, W / 2.0), "centred: {f:?}");

    o.go(Some(0));
    o.settle();
    let f = o.laid.relaid()[&o.expect("Pane 0")];
    assert!(near(f.x + f.width / 2.0, W / 2.0), "centred between unequal ends: {f:?}");
    assert!(o.text("Clear").is_some());
    let back = o.laid.h.a11y_by_label("Back to Filters");
    assert!(back.is_some(), "the back control is named for where it goes");
    assert!(o.text("Division").is_some());

    // A pane may have no action.
    o.go(Some(1));
    o.settle();
    assert!(o.text("Pane 1").is_some() && o.text("Clear").is_none());
}

/// The back control pops, and draws the parent's title.
#[test]
fn the_back_control_pops_the_pane() {
    let o = sheet(Case::default());
    o.laid.h.press_labelled("Division");
    o.laid.h.flush();
    assert_eq!(o.level.peek(), Some(0));
    o.settle();
    let [_, pane] = o.layers();
    let mut label = None;
    fn walk(h: &host_mock::Harness, n: u32, out: &mut Option<u32>) {
        if h.kind_of(n).as_deref() == Some("text \"Filters\"") {
            *out = Some(n);
        }
        for c in h.children_of(n) {
            walk(h, c, out);
        }
    }
    walk(&o.laid.h, pane, &mut label);
    let mut node = label.expect("the back control draws the root's title");
    let press = loop {
        if let Some(press) = o.laid.h.shared.press_by_node.borrow().get(&node).cloned() {
            break press;
        }
        node = o.laid.h.shared.parent.borrow()[&node];
    };
    press();
    o.laid.h.flush();
    assert_eq!(o.level.peek(), None);
}

/// Every word the kit draws or speaks is the app's to replace: the whole
/// kit's with the installed labels, one sheet's with `back_label`.
#[test]
fn the_back_controls_words_are_the_apps() {
    let mut fr = LayoutLabels::english();
    fr.back = "Retour".to_string();
    fr.back_to = Rc::new(|parent| format!("Retour à {parent}"));
    install_layout_labels(fr);
    let pushed = |case: Case| {
        let o = sheet(case);
        o.go(Some(0));
        o.settle();
        o
    };
    let o = pushed(Case { title: "Filtres", ..Default::default() });
    assert!(o.laid.h.a11y_by_label("Retour à Filtres").is_some());

    let o = pushed(Case { back_label: Some("Tous les filtres".to_string()), ..Default::default() });
    assert!(o.text("Tous les filtres").is_some(), "drawn");
    assert!(o.laid.h.a11y_by_label("Tous les filtres").is_some(), "and spoken");
    assert!(o.laid.h.a11y_by_label("Retour à Filters").is_none());

    let o = pushed(Case { title: "", ..Default::default() });
    assert!(o.laid.h.a11y_by_label("Retour").is_some(), "no title: the chevron alone, named");
    install_layout_labels(LayoutLabels::english());
}

#[test]
fn the_footer_is_drawn_only_when_filled() {
    assert!(sheet(Case::default()).text("Apply").is_some());
    let bare = sheet(Case { footer: false, ..Default::default() });
    assert!(bare.text("Apply").is_none());
    assert!(near(bare.surface().1, H * DRILL_SHEET_HEIGHT_FRACTION), "the height is the same without one");
}

/// Android's Back goes one step, as on a stack; Escape closes the sheet.
#[test]
fn system_back_pops_a_pane_before_it_closes_the_sheet() {
    let o = sheet(Case::default());
    o.go(Some(0));
    o.settle();
    let back = o.laid.h.shared.portal_backs.borrow().values().next().cloned().expect("the sheet takes Back");
    back();
    o.laid.h.flush();
    assert_eq!((o.level.peek(), o.open.peek()), (None, true));
    back();
    o.laid.h.flush();
    assert!(!o.open.peek());
}

/// The sheet is a dialog named by the root's title, live.
#[test]
fn the_title_names_the_dialog() {
    let mut name = None;
    pump::install_scheduler();
    let laid = lay_out(W, H, || {
        let title = signal("Filters".to_string());
        name = Some(title);
        ui! { view { DrillSheet(open = rx!(true), title = title, level = signal(None)) } }
    });
    assert_eq!(laid.h.a11y_by_label("Filters").and_then(|p| p.role), Some(runtime_core::Role::Dialog));
    laid.h.world.enter(|| name.expect("built").set("View".to_string()));
    laid.h.flush();
    assert_eq!(laid.h.a11y_by_label("View").and_then(|p| p.role), Some(runtime_core::Role::Dialog));
}
