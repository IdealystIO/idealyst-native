//! #3948: with the drawer open on a notched phone, a `Raised` sidebar was
//! its own colour only between the status bar and the home indicator. The
//! panel under those strips stayed `surface`.
//!
//! Headless stand-in for iOS: the bug is in which node paints which colour
//! and where that node's frame lies, both decided by the shared styles and
//! layout every backend draws from. The test lays the frame out with an
//! iPhone's insets and reads the colour painted in each strip.

mod common;

use common::{lay_out_inset, Laid};
use idea_theme::theme::IdeaTheme;
use idea_ui::Typography;
use idea_ui_layout::{AppFrame, FrameSurface, SidebarState};
use runtime_core::{signal, ui, Color, Position, Reactive, Signal, Tokenized};

const PHONE: (f32, f32) = (390.0, 844.0);
/// An iPhone 17's status bar and home indicator.
const INSET: (f32, f32) = (62.0, 34.0);

fn phone_drawer(surface: impl FnOnce() -> Reactive<FrameSurface>) -> Laid {
    host_mock::pump::install_scheduler();
    lay_out_inset(PHONE.0, PHONE.1, INSET, || {
        let sidebar = SidebarState::default();
        sidebar.toggle();
        let surface = surface();
        ui! {
            AppFrame(
                state = sidebar,
                surface = surface,
                sidebar = vec![ui! { Typography(content = "DESTINATIONS".to_string()) }],
            ) {
                Typography(content = "SCREEN".to_string())
            }
        }
    })
}

/// The drawer's panel: the absolute node that slides.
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

/// The colour seen at height `y` in the drawer: the deepest painted node of
/// the panel's subtree that covers it.
fn painted_at(laid: &Laid, y: f32) -> Color {
    fn deepest(laid: &Laid, node: u32, x: f32, y: f32) -> Option<Color> {
        let below = laid.h.children_of(node).into_iter().rev().find_map(|c| deepest(laid, c, x, y));
        below.or_else(|| {
            let f = laid.frames[&node];
            let covers = x >= f.x && x < f.x + f.width && y >= f.y && y < f.y + f.height;
            let fill = laid.live.borrow().get(&node).and_then(|s| s.background.clone());
            fill.filter(|_| covers).map(resolved)
        })
    }
    let panel = panel(laid);
    let x = laid.frames[&panel].x + 4.0;
    deepest(laid, panel, x, y).unwrap_or_else(|| panic!("nothing painted at y = {y}:\n{}", laid.h.tree(panel)))
}

/// The status-bar strip, the rows' band and the home-indicator strip.
fn strips(laid: &Laid) -> [Color; 3] {
    [1.0, PHONE.1 / 2.0, PHONE.1 - 1.0].map(|y| painted_at(laid, y))
}

fn theme_colors(laid: &Laid) -> (Color, Color) {
    laid.h.world.enter(|| {
        let theme = idea_ui::light_theme();
        let colors = theme.colors();
        (resolved(colors.surface.clone()), resolved(colors.background.clone()))
    })
}

fn resolved(color: Tokenized<Color>) -> Color {
    match color {
        Tokenized::Literal(c) => c,
        Tokenized::Token { fallback, .. } => fallback,
    }
}

#[test]
fn raised_drawer_safe_area_strips_take_the_sidebar_colour() {
    let laid = phone_drawer(|| Reactive::Static(FrameSurface::Raised));
    let (surface, background) = theme_colors(&laid);
    assert_ne!(surface, background, "the theme must tell the two apart");
    assert_eq!(strips(&laid), [background.clone(), background.clone(), background]);
}

#[test]
fn flat_drawer_is_surface_edge_to_edge() {
    let laid = phone_drawer(|| Reactive::Static(FrameSurface::Flat));
    let (surface, _) = theme_colors(&laid);
    assert_eq!(strips(&laid), [surface.clone(), surface.clone(), surface]);
}

#[test]
fn a_live_surface_repaints_the_safe_area_strips() {
    let mut look: Option<Signal<FrameSurface>> = None;
    let laid = phone_drawer(|| {
        let s = signal(FrameSurface::Flat);
        look = Some(s);
        Reactive::derive(move || s.get())
    });
    let (surface, background) = theme_colors(&laid);
    assert_eq!(painted_at(&laid, 1.0), surface);
    laid.h.world.enter(|| look.expect("built").set(FrameSurface::Raised));
    laid.h.flush();
    assert_eq!(painted_at(&laid, 1.0), background);
}
