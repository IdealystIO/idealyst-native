//! ToastHost's viewport strip and its pointer opt-in, using the same
//! overlay builder as idea-ui so the content wrapper participates.
#![cfg(feature = "headless")]

use render_wgpu::api::{PointerButton, PointerEvent, PointerId};
use render_wgpu::headless::Screenshotter;
use runtime_shared::primitives::{overlay::BackdropMode, portal::ViewportPlacement};
use runtime_shared::{Color, Cursor, Length, PointerEvents, StyleRules, TouchResponse};
use runtime_vocabulary::{overlay, pressable, view};
use std::cell::Cell;
use std::rc::Rc;

fn screen() -> Option<Screenshotter> {
    Screenshotter::new(240, 160)
        .map_err(|e| eprintln!("Skipping without a GPU adapter: {e}"))
        .ok()
}

fn strip() -> StyleRules {
    StyleRules {
        width: Some(Length::Percent(100.0).into()),
        height: Some(Length::Px(56.0).into()),
        ..Default::default()
    }
}

fn click(shot: &mut Screenshotter, x: f32, y: f32) {
    let event = PointerEvent {
        id: PointerId::MOUSE,
        button: PointerButton::Primary,
        position: (x, y),
    };
    shot.host_mut().pointer_move(event);
    shot.host_mut().pointer_down(event);
    shot.host_mut().pointer_up(event);
    runtime_shared::scheduling::drain_buffered_microtasks();
}

#[test]
fn regression_click_through_strip_doesnt_swallow_header_input() {
    let Some(mut shot) = screen() else { return };
    let pressed = Rc::new(Cell::new(0));
    let touched = Rc::new(Cell::new(false));
    let card = Rc::new(Cell::new(0));
    let (p, t, c) = (pressed.clone(), touched.clone(), card.clone());
    let _app = render_wgpu::newcore::start(
        shot.backend(),
        |_| {},
        move || {
            let header = view()
                .style(strip())
                .on_touch(Rc::new(move |_| {
                    t.set(true);
                    TouchResponse::IGNORED
                }))
                .child(
                    pressable(move || p.set(p.get() + 1))
                        .style(StyleRules {
                            cursor: Some(Cursor::Pointer),
                            width: Some(Length::Px(160.0).into()),
                            ..strip()
                        })
                        .build(),
                )
                .build();
            let toast = view()
                .style(StyleRules {
                    pointer_events: Some(PointerEvents::Auto),
                    width: Some(Length::Px(80.0).into()),
                    ..strip()
                })
                .child(
                    pressable(move || c.set(c.get() + 1))
                        .style(StyleRules {
                            width: Some(Length::Px(40.0).into()),
                            ..strip()
                        })
                        .build(),
                )
                .build();
            let layer = overlay()
                .placement(ViewportPlacement::Top)
                .backdrop(BackdropMode::None)
                .click_through(true)
                .child(view().style(strip()).child(toast).build())
                .build();
            view().child(header).child(layer).build()
        },
    );
    shot.capture_rgba();
    click(&mut shot, 120.0, 24.0);
    assert_eq!(
        (pressed.get(), shot.host_mut().cursor()),
        (1, Cursor::Pointer)
    );
    // A control owns its press. Check the header's touch responder in
    // the space beside it, where no control cuts off the responder path.
    click(&mut shot, 200.0, 24.0);
    assert!(touched.get());
    click(&mut shot, 20.0, 24.0);
    assert_eq!((pressed.get(), card.get()), (1, 1));
    // Padding on the opted-in card must shield the page beneath it.
    click(&mut shot, 60.0, 24.0);
    assert_eq!((pressed.get(), card.get()), (1, 1));
}

#[test]
fn regression_bottom_strip_draws_and_takes_presses_at_bottom() {
    let Some(mut shot) = screen() else { return };
    let pressed = Rc::new(Cell::new(0));
    let p = pressed.clone();
    let _app = render_wgpu::newcore::start(
        shot.backend(),
        |_| {},
        move || {
            let strip = pressable(move || p.set(p.get() + 1))
                .style(StyleRules {
                    background: Some(Color("#ff0000".into()).into()),
                    ..strip()
                })
                .build();
            view()
                .child(
                    overlay()
                        .placement(ViewportPlacement::Bottom)
                        .backdrop(BackdropMode::None)
                        .child(strip)
                        .build(),
                )
                .build()
        },
    );
    let rgba = shot.capture_rgba();
    let red = |y: usize| {
        let i = (240 * y + 120) * 4;
        rgba[i] > 200 && rgba[i + 1] < 60
    };
    assert_eq!(
        (red(24), red(103), red(104), red(159)),
        (false, false, true, true)
    );
    click(&mut shot, 120.0, 24.0);
    assert_eq!(pressed.get(), 0);
    click(&mut shot, 120.0, 136.0);
    assert_eq!(pressed.get(), 1);
}
