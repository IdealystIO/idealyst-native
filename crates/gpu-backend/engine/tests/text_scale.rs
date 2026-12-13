//! The OS text size on the GPU engine (#2835): the vocabulary scales the
//! rules render-wgpu receives, and an unstyled text or text field scales
//! from the size the engine actually draws it at
//! (`StyleOps::unstyled_font_size`, `unstyled_input_font_size`).
//!
//! Requires a usable wgpu adapter (Metal on macOS); with none the tests skip.
//!
//! Run with: `cargo test -p render-wgpu --features headless --test text_scale`

#![cfg(feature = "headless")]

use std::cell::Cell;
use std::rc::Rc;

use render_wgpu::headless::Screenshotter;
use runtime_shared::text_scale::{self as ts, TextScaler};
use runtime_shared::{AlignItems, Length, StyleRules, Tokenized};
use runtime_vocabulary::glue::primitives::text_area::text_area;
use runtime_vocabulary::glue::{view, IntoElement, Ref, ViewHandle};

const PLAIN: &str = "plain words in a row";

/// The size render-wgpu draws unstyled text at.
const UNSTYLED_PX: f32 = 14.0;

fn frames(shot: &mut Screenshotter) {
    for _ in 0..3 {
        runtime_shared::scheduling::drain_buffered_microtasks();
        shot.capture_rgba();
    }
}

/// #2835: render-wgpu reported the trait's default unstyled size (16 px)
/// while drawing unstyled text at 14 px, so at a 2× OS setting the
/// vocabulary set 32 px on it instead of 28. An unstyled text must draw
/// exactly as a text styled at the engine's unstyled size does, at 1× and
/// at 2×.
#[test]
fn regression_gpu_unstyled_text_scaled_from_the_wrong_size() {
    let mut shot = match Screenshotter::new(1000, 200) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[headless test] skipping — no usable wgpu adapter: {e}");
            return;
        }
    };
    let widths: [Rc<Cell<f32>>; 2] = Default::default();
    let refs: [Ref<ViewHandle>; 2] = [Ref::new(), Ref::new()];
    let app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || {
        let unstyled = runtime_vocabulary::builders::text().content(PLAIN).build();
        let styled = runtime_vocabulary::builders::text()
            .content(PLAIN)
            .style(StyleRules { font_size: Some(Tokenized::Literal(Length::Px(UNSTYLED_PX))), ..Default::default() })
            .build();
        view(vec![
            view(vec![unstyled]).bind(refs[0]).into_element(),
            view(vec![styled]).bind(refs[1]).into_element(),
        ])
        .with_style(StyleRules {
            // Each box shrinks to its text's width.
            align_items: Some(AlignItems::FlexStart),
            width: Some(Tokenized::Literal(Length::Percent(100.0))),
            ..Default::default()
        })
        .into_element()
    });
    frames(&mut shot);
    let subs: Vec<_> = (0..2)
        .map(|i| {
            let w = widths[i].clone();
            refs[i].with(|h| h.on_layout(move |x, _| w.set(x))).expect("the ref is filled at mount")
        })
        .collect();

    ts::report_text_scale(TextScaler::linear(1.0));
    frames(&mut shot);
    let at_one = (widths[0].get(), widths[1].get());
    ts::report_text_scale(TextScaler::linear(2.0));
    frames(&mut shot);
    let at_two = (widths[0].get(), widths[1].get());
    ts::reset_text_scale_for_tests();
    drop(subs);
    drop(app);

    assert!(at_one.0 > 0.0 && at_one.0 == at_one.1, "1x: unstyled draws at {UNSTYLED_PX} px: {at_one:?}");
    assert!(at_two.1 > at_one.1, "2x: the styled text grew: {at_one:?} -> {at_two:?}");
    assert_eq!(at_two.0, at_two.1, "2x: unstyled scaled from {UNSTYLED_PX} px, as the styled text did");
}

/// An unstyled text area grows with the setting from the size the engine
/// draws a field at, as one styled at that size does: by the same amount
/// from 1× to 2×. (The vocabulary scales an unstyled field from
/// `unstyled_input_font_size`; a field created at another size than its
/// style resolves to would scale from the wrong one.)
#[test]
fn an_unstyled_field_scales_from_the_size_it_draws_at() {
    let mut shot = match Screenshotter::new(1000, 400) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[headless test] skipping — no usable wgpu adapter: {e}");
            return;
        }
    };
    let heights: [Rc<Cell<f32>>; 2] = Default::default();
    let refs: [Ref<ViewHandle>; 2] = [Ref::new(), Ref::new()];
    let app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || {
        let a = runtime_world::signal(PLAIN.to_string());
        let b = runtime_world::signal(PLAIN.to_string());
        let unstyled = text_area(a, move |v: String| a.set(v)).into_element();
        let styled = text_area(b, move |v: String| b.set(v))
            .with_style(StyleRules { font_size: Some(Tokenized::Literal(Length::Px(UNSTYLED_PX))), ..Default::default() })
            .into_element();
        view(vec![
            view(vec![unstyled]).bind(refs[0]).into_element(),
            view(vec![styled]).bind(refs[1]).into_element(),
        ])
        .with_style(StyleRules {
            align_items: Some(AlignItems::FlexStart),
            width: Some(Tokenized::Literal(Length::Percent(100.0))),
            ..Default::default()
        })
        .into_element()
    });
    frames(&mut shot);
    let subs: Vec<_> = (0..2)
        .map(|i| {
            let h = heights[i].clone();
            refs[i].with(|r| r.on_layout(move |_, y| h.set(y))).expect("the ref is filled at mount")
        })
        .collect();

    ts::report_text_scale(TextScaler::linear(1.0));
    frames(&mut shot);
    let at_one = (heights[0].get(), heights[1].get());
    ts::report_text_scale(TextScaler::linear(2.0));
    frames(&mut shot);
    let at_two = (heights[0].get(), heights[1].get());
    ts::reset_text_scale_for_tests();
    drop(subs);
    drop(app);

    // The two heights can differ by a rounded pixel at rest (a field's
    // line spacing settles slightly differently when its style names the
    // size); what the setting does to them must not.
    let grew = (at_two.0 - at_one.0, at_two.1 - at_one.1);
    assert!(at_one.0 > 0.0 && (at_one.0 - at_one.1).abs() <= 1.0, "1x: an unstyled field draws at {UNSTYLED_PX} px: {at_one:?}");
    assert!(grew.1 > 0.0, "2x: the styled field grew: {at_one:?} -> {at_two:?}");
    assert!((grew.0 - grew.1).abs() <= 1.0, "2x: the unstyled field grew as one styled at {UNSTYLED_PX} px did: {at_one:?} -> {at_two:?}");
}
