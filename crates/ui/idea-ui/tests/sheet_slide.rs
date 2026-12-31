//! LumiTask #4365: a `Modal` sheet comes up from the bottom edge and goes
//! back down to it, opaque the whole way. It used to fade in over a 32px
//! rise, which read as a popover appearing.
//!
//! host-mock's frame loop never ticks, so the tests tick the animation
//! clock and read what the surface was told to draw.

use std::time::Duration;

use host_mock::{pump, take_animated_log, Harness};
use idea_theme::theme::{install_idea_theme, light_theme};
use idea_ui::{Modal, ModalPresentation};
use runtime_core::animation::tick_for_test;
use runtime_core::primitives::portal::ViewportRect;
use runtime_core::{rx, signal, ui, viewport_size, Signal, ViewportSize};
use runtime_shared::app_state::{set_overrides, Overrides};

const FRAME: Duration = Duration::from_millis(10);
const ENTER_FRAMES: usize = 35;
const EXIT_FRAMES: usize = 28;

struct Opened {
    h: Harness,
    _tree: runtime_scene::Realized<host_mock::Node>,
    open: Signal<bool>,
    /// The view that moves.
    surface: u32,
    /// What the surface is mounted with, before the first frame.
    mounted: Vec<(String, f32)>,
}

/// The animated writes since the last call, as `(node, property, value)`.
fn writes() -> Vec<(u32, String, f32)> {
    take_animated_log()
        .iter()
        .filter_map(|line| {
            let mut words = line.strip_prefix("set_animated_f32 n")?.split(' ');
            Some((words.next()?.parse().ok()?, words.next()?.to_string(), words.next()?.parse().ok()?))
        })
        .collect()
}

fn open_modal(presentation: ModalPresentation, sheet_height: Option<f32>) -> Opened {
    pump::install_scheduler();
    let h = Harness::new();
    let mut made = None;
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        viewport_size().set(ViewportSize::new(390.0, 800.0));
        let open = signal(true);
        made = Some(open);
        ui! {
            view {
                Modal(
                    open = open,
                    presentation = presentation,
                    sheet_height = rx!(sheet_height),
                    content = || ui! { text { "body" } },
                )
            }
        }
    });
    let tree = h.mount(tree);
    h.flush();
    writes();
    // The binds write their starting values.
    pump::pump_timers();
    let all = writes();
    let surface = all.iter().find(|(_, prop, _)| prop == "TranslateY").expect("a surface that moves").0;
    let mounted = all.into_iter().filter(|(n, ..)| *n == surface).map(|(_, prop, v)| (prop, v)).collect();
    Opened { h, _tree: tree, open: made.expect("built"), surface, mounted }
}

impl Opened {
    /// Lay the surface out `height` tall and run the first frame; hand back
    /// what it drew.
    fn first_frame(&self, height: f32) -> Vec<(String, f32)> {
        self.h.place(self.surface, ViewportRect { x: 0.0, y: 800.0 - height, width: 390.0, height });
        pump::pump_frames();
        writes().into_iter().filter(|(n, ..)| *n == self.surface).map(|(_, prop, v)| (prop, v)).collect()
    }

    /// Play `frames`, and hand back every `prop` the surface was given.
    fn play(&self, frames: usize) -> (Vec<f32>, Vec<f32>) {
        for _ in 0..frames {
            tick_for_test(FRAME);
        }
        let all = writes();
        let of = |want: &str| {
            all.iter().filter(|(n, prop, _)| *n == self.surface && prop == want).map(|(.., v)| *v).collect::<Vec<_>>()
        };
        (of("TranslateY"), of("Opacity"))
    }

    fn close(&self) {
        self.h.world.enter(|| self.open.set(false));
        self.h.flush();
    }
}

#[test]
fn regression_4365_a_sheet_slides_up_from_the_edge_without_fading() {
    let o = open_modal(ModalPresentation::Sheet, Some(500.0));
    assert_eq!(o.mounted[0], ("Opacity".to_string(), 0.0), "unseen until it is placed");
    assert_eq!(o.first_frame(500.0), [("TranslateY".to_string(), 500.0), ("Opacity".to_string(), 1.0)]);

    let (slide, fade) = o.play(ENTER_FRAMES);
    assert!(fade.iter().all(|v| *v == 1.0), "opaque on every frame: {fade:?}");
    assert!(slide.windows(2).all(|w| w[1] <= w[0]), "it only ever comes up: {slide:?}");
    assert_eq!(slide.last(), Some(&0.0), "and lands");
    // Off quickly, then a long settle: a plain ease-out is past half way
    // at a quarter of the time, this is past three quarters.
    let quarter = slide[ENTER_FRAMES / 4];
    assert!(quarter < 500.0 * 0.25, "{quarter} left to go at a quarter of the time");
}

/// A sheet as tall as its content starts by its own height. From the tallest
/// it could be, a short one would spend the quick part of the curve below
/// the screen. One with no layout yet has only that to go by.
#[test]
fn a_short_sheet_starts_by_its_own_height() {
    let o = open_modal(ModalPresentation::Sheet, None);
    assert_eq!(o.first_frame(240.0)[0], ("TranslateY".to_string(), 240.0));
    assert_eq!(o.play(ENTER_FRAMES).0.last(), Some(&0.0));

    let o = open_modal(ModalPresentation::Sheet, None);
    let (_, start) = o.first_frame(0.0)[0];
    assert!(start > 600.0, "clear of an 800 tall window at any height: {start}");
}

#[test]
fn a_sheet_leaves_by_the_edge_it_came_from() {
    let o = open_modal(ModalPresentation::Sheet, None);
    o.first_frame(240.0);
    o.play(ENTER_FRAMES);
    o.close();
    let (slide, fade) = o.play(EXIT_FRAMES);
    assert!(fade.is_empty(), "opaque on the way out: {fade:?}");
    assert!(slide.windows(2).all(|w| w[1] >= w[0]), "it only ever goes down: {slide:?}");
    assert_eq!(slide.last(), Some(&240.0));
}

/// Closed and opened again before it has left, it turns round where it is.
#[test]
fn a_sheet_reopened_on_its_way_out_turns_round() {
    let o = open_modal(ModalPresentation::Sheet, Some(500.0));
    o.first_frame(500.0);
    o.play(ENTER_FRAMES);
    o.close();
    let at = *o.play(3).0.last().expect("moving");
    assert!(at > 0.0 && at < 500.0);
    o.h.world.enter(|| o.open.set(true));
    o.h.flush();
    pump::pump_frames();
    let (slide, _) = o.play(ENTER_FRAMES);
    assert!(slide[0] <= at, "from {at}: {slide:?}");
    assert_eq!(slide.last(), Some(&0.0));
}

/// Closed before its first frame, it was never seen. Opened again, it still
/// arrives by the edge.
#[test]
fn a_sheet_closed_before_it_showed_arrives_when_reopened() {
    let o = open_modal(ModalPresentation::Sheet, Some(500.0));
    o.close();
    assert!(o.first_frame(500.0).is_empty(), "the first arrival was called off");
    o.h.world.enter(|| o.open.set(true));
    o.h.flush();
    assert_eq!(o.first_frame(500.0), [("TranslateY".to_string(), 500.0), ("Opacity".to_string(), 1.0)]);
    assert_eq!(o.play(ENTER_FRAMES).0.last(), Some(&0.0));
}

/// Reduced motion: nothing slides. The sheet fades where it rests.
#[test]
fn reduced_motion_keeps_a_sheet_still() {
    set_overrides(Overrides { reduce_motion: Some(true), ..Default::default() });
    let o = open_modal(ModalPresentation::Sheet, Some(500.0));
    let (slide, fade) = o.play(ENTER_FRAMES);
    o.close();
    let (leaving, fading) = o.play(EXIT_FRAMES);
    set_overrides(Overrides::default());
    assert_eq!(o.mounted, [("Opacity".to_string(), 0.0), ("TranslateY".to_string(), 0.0)]);
    assert!(slide.iter().chain(&leaving).all(|v| *v == 0.0), "{slide:?} then {leaving:?}");
    assert_eq!((fade.last(), fading.last()), (Some(&1.0), Some(&0.0)));
}

/// A card is not a sheet: it still fades in over a small rise.
#[test]
fn a_card_still_fades_and_settles() {
    let o = open_modal(ModalPresentation::Centered, None);
    assert_eq!(o.mounted, [("Opacity".to_string(), 0.0), ("TranslateY".to_string(), 14.0)]);
    let (slide, fade) = o.play(ENTER_FRAMES);
    assert_eq!((slide.last(), fade.last()), (Some(&0.0), Some(&1.0)));
}
