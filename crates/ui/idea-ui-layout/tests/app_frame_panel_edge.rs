//! #4311: the rule between the sidebar and the screen was drawn by the
//! sidebar's content, inside the seat that is inset from the safe areas. It
//! started below the status bar and ended above the home indicator, while
//! the panel's colour ran the whole height.
//!
//! Headless stand-in for iOS: which node draws the rule and where its frame
//! lies are decided by the shared styles and layout every backend draws
//! from. The test lays the frame out with an iPhone's insets and reads the
//! frames of the nodes in the panel that draw a trailing border.

mod common;

use common::{lay_out_inset, Laid};
use idea_ui::Typography;
use idea_ui_layout::{AppFrame, FrameSurface, SidebarCollapse, SidebarState};
use runtime_core::{signal, ui, Position, Reactive, Signal, Tokenized, Transform, Length};

const PHONE: (f32, f32) = (390.0, 844.0);
const TABLET: (f32, f32) = (820.0, 1180.0);
const DESKTOP: (f32, f32) = (1280.0, 800.0);
/// An iPhone 17's status bar and home indicator.
const INSET: (f32, f32) = (62.0, 34.0);

fn frame(
    (width, height): (f32, f32),
    state: impl FnOnce() -> SidebarState,
    surface: impl FnOnce() -> Reactive<FrameSurface>,
) -> Laid {
    host_mock::pump::install_scheduler();
    lay_out_inset(width, height, INSET, || {
        let state = state();
        if width < DESKTOP.0 {
            state.toggle();
        }
        let surface = surface();
        ui! {
            AppFrame(
                state = state,
                surface = surface,
                sidebar = vec![ui! { Typography(content = "DESTINATIONS".to_string()) }],
            ) {
                Typography(content = "SCREEN".to_string())
            }
        }
    })
}

fn look(size: (f32, f32), surface: FrameSurface) -> Laid {
    frame(size, SidebarState::default, move || Reactive::Static(surface))
}

/// The sidebar's panel: the absolute node that slides.
fn panel(laid: &Laid) -> u32 {
    let panels: Vec<u32> = laid
        .styles
        .iter()
        .filter(|(_, s)| s.position == Some(Position::Absolute) && s.transform.is_some())
        .map(|(n, _)| *n)
        .collect();
    assert_eq!(panels.len(), 1, "one panel");
    panels[0]
}

/// `(y, height)` of every node in the panel that draws a trailing border.
fn rules(laid: &Laid) -> Vec<(f32, f32)> {
    fn walk(laid: &Laid, node: u32, out: &mut Vec<(f32, f32)>) {
        let drawn = laid.live.borrow().get(&node).is_some_and(|s| {
            s.border_right_width.as_ref().is_some_and(|w| *w != Tokenized::Literal(0.0))
        });
        if drawn {
            out.push((laid.frames[&node].y, laid.frames[&node].height));
        }
        for c in laid.h.children_of(node) {
            walk(laid, c, out);
        }
    }
    let mut out = Vec::new();
    walk(laid, panel(laid), &mut out);
    out
}

/// One rule, from the top of the screen to the bottom.
fn edge_to_edge(size: (f32, f32)) -> Vec<(f32, f32)> {
    vec![(0.0, size.1)]
}

#[test]
fn drawer_edge_rule_stops_at_the_safe_areas() {
    for size in [PHONE, TABLET] {
        for surface in [FrameSurface::Flat, FrameSurface::Raised] {
            let laid = look(size, surface);
            assert_eq!(rules(&laid), edge_to_edge(size), "{surface:?} drawer at {size:?}");
        }
    }
}

#[test]
fn a_pinned_flat_sidebar_is_ruled_off_edge_to_edge() {
    assert_eq!(rules(&look(DESKTOP, FrameSurface::Flat)), edge_to_edge(DESKTOP));
}

#[test]
fn a_pinned_raised_sidebar_has_no_rule() {
    assert_eq!(rules(&look(DESKTOP, FrameSurface::Raised)), vec![]);
}

#[test]
fn a_live_surface_adds_and_removes_the_pinned_rule() {
    let mut look: Option<Signal<FrameSurface>> = None;
    let laid = frame(DESKTOP, SidebarState::default, || {
        let s = signal(FrameSurface::Raised);
        look = Some(s);
        Reactive::derive(move || s.get())
    });
    let look = look.expect("built");
    assert_eq!(rules(&laid).len(), 0);
    laid.h.world.enter(|| look.set(FrameSurface::Flat));
    laid.h.flush();
    assert_eq!(rules(&laid).len(), 1);
    laid.h.world.enter(|| look.set(FrameSurface::Raised));
    laid.h.flush();
    assert_eq!(rules(&laid).len(), 0);
}

/// A sidebar collapsed to nothing must not leave its rule at the screen's
/// leading edge: the border takes its width even in a panel 0 wide.
#[test]
fn a_hidden_sidebar_takes_its_rule_off_screen() {
    let mut state: Option<SidebarState> = None;
    let laid = frame(
        DESKTOP,
        || {
            let s = SidebarState::new(SidebarCollapse::Hidden);
            state = Some(s);
            s
        },
        || Reactive::Static(FrameSurface::Flat),
    );
    let state = state.expect("built");
    let panel = panel(&laid);
    let right_edge = || {
        let style = laid.live.borrow()[&panel].clone();
        let slide = style.transform.iter().flatten().find_map(|t| match t {
            Transform::TranslateX(Length::Px(x)) => Some(*x),
            _ => None,
        });
        let border = match style.border_right_width {
            Some(Tokenized::Literal(w)) => w,
            _ => 0.0,
        };
        let width = match style.width {
            Some(Tokenized::Literal(Length::Px(w))) => w,
            other => panic!("panel width: {other:?}"),
        };
        slide.expect("panel slides") + width.max(border)
    };
    assert!(right_edge() > 0.0, "open: on screen");
    laid.h.world.enter(|| state.collapsed.set(true));
    laid.h.flush();
    assert!(right_edge() <= 0.0, "hidden: nothing of the panel is on screen, got {}", right_edge());
}
