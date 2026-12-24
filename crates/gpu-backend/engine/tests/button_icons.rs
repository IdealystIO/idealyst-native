//! `button`'s `leading_icon` / `trailing_icon`, in rendered pixels (#3982).
//!
//! The reference is web's row: each icon 1em of the button's font, a 0.4em
//! gap, leading · label · trailing, centred in the button and tinted with its
//! text colour. The label here is empty, so the icons' columns are exact:
//! with a 20px font an icon is 20 wide and a gap 8. Skips without a wgpu
//! adapter, like `headless_screenshot.rs`.
//! Run with: `cargo test -p render-wgpu --features headless --test button_icons`

#![cfg(feature = "headless")]

use std::cell::Cell;
use std::rc::Rc;

use render_wgpu::headless::Screenshotter;
use runtime_shared::{Color, FillRule, IconData, Length, StyleRules, Tokenized};

const W: u32 = 120;
const H: u32 = 40;

/// A solid square filling its box.
const SQUARE: IconData = IconData {
    view_box: (24, 24),
    paths: &["M0 0L24 0L24 24L0 24Z"],
    fill_rule: FillRule::NonZero,
    filled: true,
};

/// The left half of its box.
const HALF: IconData = IconData {
    view_box: (24, 24),
    paths: &["M0 0L12 0L12 24L0 24Z"],
    fill_rule: FillRule::NonZero,
    filled: true,
};

fn sheet() -> StyleRules {
    let px = |v| Some(Tokenized::Literal(Length::Px(v)));
    StyleRules {
        width: px(W as f32),
        height: px(H as f32),
        font_size: px(20.0),
        color: Some(Tokenized::Literal(Color("#ff0000".into()))),
        ..Default::default()
    }
}

/// The runs of columns holding a red pixel, each `(first, past the last)`,
/// and the same for rows.
fn red_spans(rgba: &[u8]) -> (Vec<(u32, u32)>, Vec<(u32, u32)>) {
    let red = |x: u32, y: u32| {
        let p = &rgba[((y * W + x) * 4) as usize..][..4];
        p[0] > 180 && p[1] < 90 && p[2] < 90
    };
    let spans = |len: u32, hit: &dyn Fn(u32) -> bool| {
        let mut out: Vec<(u32, u32)> = Vec::new();
        for i in (0..len).filter(|i| hit(*i)) {
            match out.last_mut() {
                Some(last) if last.1 == i => last.1 = i + 1,
                _ => out.push((i, i + 1)),
            }
        }
        out
    };
    (
        spans(W, &|x| (0..H).any(|y| red(x, y))),
        spans(H, &|y| (0..W).any(|x| red(x, y))),
    )
}

fn screenshotter() -> Option<Screenshotter> {
    match Screenshotter::new(W, H) {
        Ok(s) => Some(s),
        Err(e) => {
            eprintln!("[button_icons] skipping, no usable wgpu adapter: {e}");
            None
        }
    }
}

#[test]
fn regression_button_icons_drawn_3982() {
    let cases: [(Option<IconData>, Option<IconData>, &[(u32, u32)]); 3] = [
        // icon + gap + the empty label, centred.
        (Some(SQUARE), None, &[(46, 66)]),
        // label + gap + icon.
        (None, Some(SQUARE), &[(54, 74)]),
        (Some(SQUARE), Some(HALF), &[(32, 52), (68, 78)]),
    ];
    for (leading, trailing, columns) in cases {
        let Some(mut shot) = screenshotter() else { return };
        let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || {
            let mut button = runtime_vocabulary::builders::button().label("").style(sheet);
            if let Some(icon) = leading {
                button = button.leading_icon(icon);
            }
            if let Some(icon) = trailing {
                button = button.trailing_icon(icon);
            }
            button.build()
        });
        render_wgpu::newcore::flush_sync();
        let (xs, ys) = red_spans(&shot.capture_rgba());
        assert_eq!(xs, columns, "leading {}, trailing {}", leading.is_some(), trailing.is_some());
        assert_eq!(ys, [(10, 30)], "icons are 1em, centred on the cross axis");
    }
}

#[test]
fn button_icon_change_swaps_in_place_3982() {
    let Some(mut shot) = screenshotter() else { return };
    let backend = shot.backend();
    let slot: Rc<Cell<Option<runtime_world::Signal<bool>>>> = Rc::new(Cell::new(None));
    let slot_in = slot.clone();
    let _app = render_wgpu::newcore::start(backend.clone(), |_| {}, move || {
        let half = runtime_world::signal(false);
        slot_in.set(Some(half));
        runtime_vocabulary::builders::button()
            .label("")
            .leading_icon(move || if half.get() { HALF } else { SQUARE })
            .style(sheet)
            .build()
    });
    render_wgpu::newcore::flush_sync();
    assert_eq!(red_spans(&shot.capture_rgba()).0, [(46, 66)]);
    let button = backend.borrow().root().expect("mounted");

    slot.get().expect("the build ran").set(true);
    render_wgpu::newcore::flush_sync();
    assert_eq!(red_spans(&shot.capture_rgba()).0, [(46, 56)]);
    let after = backend.borrow().root().expect("mounted");
    assert!(Rc::ptr_eq(&button, &after), "the button was remounted");
}
