//! #4325: `AppFrame(drawer_motion = DrawerMotion::Push)` hands the choice
//! to the shell, so the screen slides aside with the drawer on a phone.

mod common;

use common::{lay_out, Laid};
use idea_ui::Typography;
use idea_ui_layout::{AppFrame, DrawerMotion, SidebarState, SIDEBAR_WIDTH};
use runtime_core::{ui, Length, Position, Reactive, Transform};

fn frame(motion: DrawerMotion) -> (Laid, SidebarState) {
    host_mock::pump::install_scheduler();
    let mut state = None;
    let laid = lay_out(390.0, 844.0, || {
        let s = SidebarState::default();
        state = Some(s);
        ui! {
            AppFrame(
                state = s,
                drawer_motion = Reactive::Static(motion),
                sidebar = vec![ui! { Typography(content = "DESTINATIONS".to_string()) }],
            ) {
                Typography(content = "SCREEN".to_string())
            }
        }
    });
    (laid, state.expect("built"))
}

/// The horizontal slide of every node that isn't the (absolute) panel.
fn screen_slides(laid: &Laid) -> Vec<f32> {
    laid.live
        .borrow()
        .values()
        .filter(|s| s.position != Some(Position::Absolute))
        .flat_map(|s| s.transform.clone().unwrap_or_default())
        .filter_map(|t| match t {
            Transform::TranslateX(Length::Px(x)) => Some(x),
            _ => None,
        })
        .collect()
}

#[test]
fn regression_4325_app_frame_pushes_its_screen() {
    let (laid, state) = frame(DrawerMotion::Push);
    assert_eq!(screen_slides(&laid), vec![0.0]);
    laid.h.world.enter(|| state.toggle());
    laid.h.flush();
    assert_eq!(screen_slides(&laid), vec![SIDEBAR_WIDTH]);
}

#[test]
fn app_frame_overlays_unless_asked() {
    let (laid, state) = frame(DrawerMotion::Overlay);
    laid.h.world.enter(|| state.toggle());
    laid.h.flush();
    assert_eq!(screen_slides(&laid), Vec::<f32>::new());
}

/// Under reduce-motion a pushed screen and its panel move at once.
#[test]
fn reduce_motion_stops_a_push_from_sliding() {
    use runtime_shared::app_state::{set_overrides, Overrides};
    set_overrides(Overrides { reduce_motion: Some(true), ..Default::default() });
    let (laid, state) = frame(DrawerMotion::Push);
    laid.h.world.enter(|| state.toggle());
    laid.h.flush();
    // The pushed screen and the panel are the two nodes with a slide.
    let slides: Vec<u32> = laid
        .live
        .borrow()
        .values()
        .filter(|s| s.transform.is_some())
        .map(|s| s.transform_transition.as_ref().expect("a slide transition").duration_ms)
        .collect();
    set_overrides(Overrides::default());
    assert_eq!(slides, vec![0, 0]);
    assert_eq!(screen_slides(&laid), vec![SIDEBAR_WIDTH], "it still moves aside");
}
