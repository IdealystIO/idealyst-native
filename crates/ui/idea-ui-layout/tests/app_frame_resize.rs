//! #3951: `AppFrame`'s sidebar is resized by dragging its edge, with the
//! handle a resizable `SplitView` has, and follows a live `sidebar_width`.

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::{lay_out, Laid};
use idea_ui::Typography;
use idea_ui_layout::{
    AppFrame, SidebarCollapse, SidebarState, SplitResize, SIDEBAR_RAIL_WIDTH, SIDEBAR_RESIZE_MAX, SIDEBAR_WIDTH,
    SPLIT_RESIZE_MIN, SPLIT_RESIZE_STEP,
};
use runtime_core::{signal, ui, viewport_size, AppKeyEvent, Element, Signal, TouchPhase, TouchPoint, ViewportSize};

const DESKTOP: f32 = 1440.0;
const PHONE: f32 = 390.0;
const HEIGHT: f32 = 800.0;

struct Framed {
    laid: Laid,
    width: Signal<f32>,
    sidebar: SidebarState,
    ended: Rc<RefCell<Vec<f32>>>,
}

impl Framed {
    /// A desktop or phone frame whose sidebar resizes from `saved`.
    fn new(window: f32, saved: f32, collapse: SidebarCollapse, drawer_width: f32) -> Self {
        host_mock::pump::install_scheduler();
        let ended: Rc<RefCell<Vec<f32>>> = Rc::default();
        let mut made = None;
        let sink = ended.clone();
        let laid = lay_out(window, HEIGHT, || {
            let width = signal(saved);
            let sidebar = SidebarState::new(collapse);
            made = Some((width, sidebar));
            let resize = SplitResize::new(width)
                .reset_to(SIDEBAR_WIDTH)
                .on_end(move |w| sink.borrow_mut().push(w));
            frame(sidebar, drawer_width, Some(resize))
        });
        // The frame measures itself for the handle's `keep_other`.
        host_mock::fire_layouts(window, HEIGHT);
        laid.h.flush();
        let (width, sidebar) = made.expect("built");
        Self { laid, width, sidebar, ended }
    }

    fn saved(&self) -> f32 {
        self.laid.h.world.enter(|| self.width.peek())
    }

    /// The handle's strip, and the pressable it sits in.
    fn handle(&self) -> (u32, u32) {
        let shared = &self.laid.h.shared;
        let grips: Vec<u32> = shared.touch_handlers.borrow().iter().map(|(n, _)| *n).collect();
        assert_eq!(grips.len(), 1, "the handle's strip is the one touch target");
        let handle = *shared.parent.borrow().get(&grips[0]).expect("the strip is in the handle");
        (grips[0], handle)
    }

    fn drag(&self, from: f32, to: f32, t_ms: u64) {
        let (grip, _) = self.handle();
        let at = |x: f32| TouchPoint::new(x, 10.0);
        self.laid.h.touch(grip, TouchPhase::Began, at(from), t_ms);
        self.laid.h.touch(grip, TouchPhase::Moved, at(to), t_ms + 10);
        self.laid.h.touch(grip, TouchPhase::Ended, at(to), t_ms + 20);
    }

    fn focus_handle(&self) {
        let (_, handle) = self.handle();
        let handlers = self.laid.h.shared.focus_within_handlers.borrow();
        let focus = handlers.iter().find(|(n, _)| *n == handle).map(|(_, f)| f.clone()).expect("hears focus");
        drop(handlers);
        focus(true);
        self.laid.h.flush();
    }

    fn key(&self, key: &str) {
        self.laid.h.world.enter(|| runtime_shared::key_input::deliver(&AppKeyEvent::down(key, key)));
        self.laid.h.flush();
    }

    /// The width the sidebar's panel is drawn at: the one applied
    /// absolute, full-height, left-edge style that carries a width.
    fn panel_width(&self) -> f32 {
        use runtime_core::{Length, Position, Tokenized};
        let shared = &self.laid.h.shared;
        let widths: Vec<f32> = self
            .styles()
            .into_iter()
            .filter(|(n, s)| {
                s.position == Some(Position::Absolute)
                    && s.transform.is_some()
                    && shared.parent.borrow().contains_key(n)
            })
            .filter_map(|(_, s)| match s.width {
                Some(Tokenized::Literal(Length::Px(w))) => Some(w),
                _ => None,
            })
            .collect();
        assert_eq!(widths.len(), 1, "one panel: {widths:?}");
        widths[0]
    }

    fn styles(&self) -> Vec<(u32, runtime_core::StyleRules)> {
        self.laid.live.borrow().iter().map(|(n, s)| (*n, s.clone())).collect()
    }
}

fn frame(sidebar: SidebarState, drawer_width: f32, resize: Option<SplitResize>) -> Element {
    ui! {
        AppFrame(
            state = sidebar,
            sidebar = vec![ui! { Typography(content = "DESTINATIONS".to_string()) }],
            sidebar_width = drawer_width,
            resize = resize,
        ) {
            Typography(content = "SCREEN".to_string())
        }
    }
}

#[test]
fn dragging_the_edge_sets_the_width_and_reports_once() {
    let f = Framed::new(DESKTOP, 300.0, SidebarCollapse::Off, SIDEBAR_WIDTH);
    assert_eq!(f.panel_width(), 300.0, "the saved width");

    f.drag(300.0, 360.0, 0);
    assert_eq!(f.saved(), 360.0);
    assert_eq!(f.panel_width(), 360.0, "the sidebar follows the drag");
    assert_eq!(*f.ended.borrow(), vec![360.0]);

    f.drag(360.0, 2000.0, 1_000);
    assert_eq!(f.saved(), SIDEBAR_RESIZE_MAX);
    f.drag(SIDEBAR_RESIZE_MAX, -500.0, 2_000);
    assert_eq!(f.saved(), SPLIT_RESIZE_MIN);
    assert_eq!(f.panel_width(), SPLIT_RESIZE_MIN);
}

#[test]
fn a_double_press_resets_and_the_focused_handle_takes_keys() {
    let f = Framed::new(DESKTOP, 400.0, SidebarCollapse::Off, SIDEBAR_WIDTH);
    let (grip, _) = f.handle();
    let at = TouchPoint::new(4.0, 4.0);
    f.laid.h.touch(grip, TouchPhase::Began, at, 1_000);
    f.laid.h.touch(grip, TouchPhase::Ended, at, 1_050);
    f.laid.h.touch(grip, TouchPhase::Began, at, 1_200);
    assert_eq!(f.saved(), SIDEBAR_WIDTH);
    assert_eq!(*f.ended.borrow(), vec![SIDEBAR_WIDTH]);

    f.focus_handle();
    f.key("ArrowRight");
    assert_eq!(f.saved(), SIDEBAR_WIDTH + SPLIT_RESIZE_STEP, "the handle moves right: the sidebar widens");
    f.key("End");
    assert_eq!(f.saved(), SIDEBAR_RESIZE_MAX);
    assert_eq!(f.ended.borrow().last(), Some(&SIDEBAR_RESIZE_MAX));
    assert!(f.laid.h.a11y_by_label("Resize sidebar").is_some(), "named for assistive tech");
}

/// A collapsed sidebar takes its collapsed width, has no handle to act,
/// and leaves the saved width for when it opens again.
#[test]
fn a_collapsed_sidebar_is_not_resized_and_keeps_the_saved_width() {
    for (collapse, collapsed_width) in [(SidebarCollapse::Icons, SIDEBAR_RAIL_WIDTH), (SidebarCollapse::Hidden, 0.0)] {
        let f = Framed::new(DESKTOP, 360.0, collapse, SIDEBAR_WIDTH);
        f.focus_handle();
        f.laid.h.world.enter(|| f.sidebar.collapsed.set(true));
        f.laid.h.flush();
        assert_eq!(f.panel_width(), collapsed_width);
        f.key("ArrowRight");
        assert_eq!(f.saved(), 360.0);
        f.laid.h.world.enter(|| f.sidebar.collapsed.set(false));
        f.laid.h.flush();
        assert_eq!(f.panel_width(), 360.0);
    }
}

/// The dragged width is the pinned column's. A drawer takes
/// `sidebar_width`, so a wide saved width never covers a phone.
#[test]
fn a_drawer_takes_sidebar_width_and_has_no_handle() {
    let f = Framed::new(PHONE, 460.0, SidebarCollapse::Off, 280.0);
    assert_eq!(f.panel_width(), 280.0);
    f.focus_handle();
    f.key("ArrowRight");
    assert_eq!(f.saved(), 460.0);
    f.laid.h.world.enter(|| viewport_size().set(ViewportSize::new(DESKTOP, HEIGHT)));
    f.laid.h.flush();
    // The backend lays the frame out at the new window.
    host_mock::fire_layouts(DESKTOP, HEIGHT);
    f.laid.h.flush();
    assert_eq!(f.panel_width(), 460.0, "pinned again at the saved width");
}

#[test]
fn a_live_sidebar_width_changes_the_frame_in_place() {
    let mut made = None;
    let laid = lay_out(DESKTOP, HEIGHT, || {
        let w = signal(264.0_f32);
        made = Some((w, SidebarState::default()));
        ui! {
            AppFrame(
                sidebar = vec![ui! { Typography(content = "DESTINATIONS".to_string()) }],
                sidebar_width = runtime_core::rx!(w.get()),
            ) {
                Typography(content = "SCREEN".to_string())
            }
        }
    });
    let (width, sidebar) = made.expect("built");
    assert!(laid.h.shared.touch_handlers.borrow().is_empty(), "no handle without `resize`");
    let f = Framed { laid, width, sidebar, ended: Rc::default() };
    assert_eq!(f.panel_width(), 264.0);
    f.laid.h.take_log();
    f.laid.h.world.enter(|| width.set(340.0));
    f.laid.h.flush();
    assert_eq!(f.panel_width(), 340.0);
    let log = f.laid.h.take_log().join("\n");
    assert!(!log.contains("create "), "nothing is remounted:\n{log}");
}

/// The handle sits on the sidebar's edge, over the full height.
#[test]
fn the_handle_is_laid_out_on_the_sidebars_edge() {
    let f = Framed::new(DESKTOP, 300.0, SidebarCollapse::Off, SIDEBAR_WIDTH);
    let (_, handle) = f.handle();
    let strip = f.laid.frames[&handle];
    assert_eq!((strip.x + strip.width / 2.0, strip.height), (300.0, HEIGHT), "{}", f.laid.h.tree(f.laid.root));
}
