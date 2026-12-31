//! A widget the skin paints fades with its view on the GPU renderer: a
//! text input's text, placeholder and selection highlight, a toggle, a
//! slider, a spinner and a scroll view's scrollbar thumb. The renderer fades each primitive it stages
//! itself by the node's opacity, and these are staged by the skin from
//! colours that carry no opacity, so they must be faded after the skin
//! has drawn them.
//!
//! Each test draws the same widget, in red, at opacity 1, 0.5 and 0 on a
//! white page. At 0 the page stays white; at 0.5 the widget is about half
//! as colourful as at 1.
//!
//! Run with: `cargo test -p render-wgpu --features headless --test widget_opacity`

#![cfg(feature = "headless")]

use std::cell::RefCell;
use std::rc::Rc;

use render_wgpu::headless::Screenshotter;
use runtime_scene::Element;
use runtime_shared::primitives::text_input::TextInputHandle;
use runtime_shared::{AlignItems, Color, Length, StyleRules, Tokenized};

const W: u32 = 220;
const H: u32 = 90;
const RED: &str = "#ff0000";

fn color(hex: &str) -> Option<Tokenized<Color>> {
    Some(Tokenized::Literal(Color(hex.to_string())))
}

fn px(v: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Px(v)))
}

/// `child` inside a view at `opacity`, on a white page.
fn faded(opacity: f32, child: Element) -> Element {
    let layer = runtime_vocabulary::view()
        .style(StyleRules { opacity: Some(Tokenized::Literal(opacity)), ..Default::default() })
        .child(child)
        .build();
    runtime_vocabulary::view()
        .style(StyleRules {
            width: Some(Tokenized::Literal(Length::Percent(100.0))),
            height: Some(Tokenized::Literal(Length::Percent(100.0))),
            background: color("#ffffff"),
            align_items: Some(AlignItems::FlexStart),
            ..Default::default()
        })
        .child(layer)
        .build()
}

/// A 200px-wide input at 32px, holding `value`, in `ink`.
fn input(value: &'static str, ink: &str) -> runtime_vocabulary::builders::TextInputBuilder {
    runtime_vocabulary::builders::text_input().value(value.to_string()).style(StyleRules {
        width: px(200.0),
        color: color(ink),
        font_size: px(32.0),
        ..Default::default()
    })
}

/// The page with `build()` at each opacity, or `None` without an adapter.
/// `ready` runs after the first frame, before the capture.
fn captures(build: impl Fn() -> Element + Clone + 'static, ready: impl Fn(&Screenshotter)) -> Option<[Vec<u8>; 3]> {
    let capture = |opacity: f32| {
        let mut shot = match Screenshotter::new(W, H) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("[widget_opacity] skipping — no usable wgpu adapter: {e}");
                return None;
            }
        };
        let build = build.clone();
        let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || faded(opacity, build()));
        shot.capture_rgba();
        ready(&shot);
        runtime_shared::scheduling::drain_buffered_microtasks();
        shot.capture_rgba();
        Some(shot.capture_rgba())
    };
    Some([capture(1.0)?, capture(0.5)?, capture(0.0)?])
}

/// How colourful the most colourful pixel is: its brightest channel less
/// its darkest. 0 for a page of greys.
fn chroma(rgba: &[u8]) -> u8 {
    rgba.chunks(4).map(|p| p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2])).max().unwrap_or(0)
}

/// The darkest channel on the page: 255 when nothing drew on the white.
fn darkest(rgba: &[u8]) -> u8 {
    rgba.chunks(4).map(|p| p[0].min(p[1]).min(p[2])).min().unwrap_or(255)
}

/// At 1 the widget is at least `least` colourful; at 0 the page is white;
/// at 0.5 the widget is about half as colourful as at 1.
fn assert_fades(what: &str, least: u8, [full, half, none]: [Vec<u8>; 3]) {
    let (full_c, half_c) = (chroma(&full), chroma(&half));
    assert!(full_c >= least, "{what} at opacity 1 draws in colour (chroma {full_c})");
    assert!(
        darkest(&none) >= 250,
        "{what} at opacity 0 must leave the page white; darkest channel {}",
        darkest(&none)
    );
    let ratio = f32::from(half_c) / f32::from(full_c);
    assert!(
        (0.3..=0.7).contains(&ratio),
        "{what} at opacity 0.5 must be about half as colourful as at 1: chroma {half_c} vs {full_c}"
    );
}

#[test]
fn regression_gpu_text_input_text_ignored_node_opacity() {
    let Some(shots) = captures(|| input("MMMM", RED).build(), |_| {}) else { return };
    assert_fades("an input's text", 150, shots);
}

#[test]
fn regression_gpu_text_input_placeholder_ignored_node_opacity() {
    let build = || input("", "#000000").placeholder("MMMM".to_string()).placeholder_color(Color(RED.into())).build();
    let Some(shots) = captures(build, |_| {}) else { return };
    assert_fades("an input's placeholder", 150, shots);
}

/// The selection highlight is the skin's translucent accent, so it is
/// less colourful than the other widgets' red even at full opacity.
#[test]
fn regression_gpu_text_input_selection_ignored_node_opacity() {
    let handle: Rc<RefCell<Option<TextInputHandle>>> = Rc::default();
    let build = {
        let handle = handle.clone();
        move || {
            let handle = handle.clone();
            input("MMMM", "#000000").on_handle(move |h| *handle.borrow_mut() = Some(h)).build()
        }
    };
    let select_all = |_: &Screenshotter| {
        let h = handle.borrow_mut().take().expect("the input hands out its handle");
        h.focus();
        h.select_all();
    };
    let Some(shots) = captures(build, select_all) else { return };
    assert_fades("an input's selection", 40, shots);
}

#[test]
fn regression_gpu_toggle_ignored_node_opacity() {
    let build = || {
        runtime_vocabulary::builders::toggle()
            .value(true)
            .style(StyleRules { background: color(RED), ..Default::default() })
            .build()
    };
    let Some(shots) = captures(build, |_| {}) else { return };
    assert_fades("an ON toggle", 150, shots);
}

#[test]
fn regression_gpu_slider_ignored_node_opacity() {
    let build = || {
        runtime_vocabulary::builders::slider()
            .value(0.5)
            .style(StyleRules { width: px(200.0), background: color(RED), ..Default::default() })
            .build()
    };
    let Some(shots) = captures(build, |_| {}) else { return };
    assert_fades("a slider", 150, shots);
}

#[test]
fn regression_gpu_spinner_ignored_node_opacity() {
    let build = || runtime_vocabulary::builders::activity_indicator().color(Color(RED.into())).build();
    let Some(shots) = captures(build, |_| {}) else { return };
    assert_fades("a spinner", 150, shots);
}

/// The thumb takes the theme's red so it shows against the white page;
/// its own is a translucent black.
#[test]
fn regression_gpu_scrollbar_thumb_ignored_node_opacity() {
    use runtime_vocabulary::caps::AppEnvOps;
    let build = || {
        runtime_vocabulary::scroll_view()
            .style(StyleRules { width: px(100.0), height: px(60.0), ..Default::default() })
            .child(runtime_vocabulary::view().style(StyleRules { height: px(640.0), ..Default::default() }).build())
            .build()
    };
    let red_thumb = |shot: &Screenshotter| {
        let theme = |hex: &str| Tokenized::Token { name: "scrollbar-thumb", fallback: Color(hex.to_string()) };
        shot.backend().borrow_mut().set_scrollbar_theme(&theme(RED), &theme(RED));
    };
    let Some(shots) = captures(build, red_thumb) else { return };
    assert_fades("a scrollbar thumb", 150, shots);
}
