//! Text in a faded view fades with it on the GPU renderer, including the
//! glyphs that carry their own colour: a span with a colour of its own
//! and a colour glyph (an emoji). The view's opacity reaches the
//! paragraph's base colour, and these glyphs don't draw in that colour,
//! so they must take the opacity some other way.
//!
//! Each test draws the same text at opacity 1, 0.5 and 0 on a white page.
//! At 0 the page stays white; at 0.5 the text is about half as colourful
//! as at 1.
//!
//! Run with: `cargo test -p render-wgpu --features headless --test text_opacity`

#![cfg(feature = "headless")]

use render_wgpu::headless::Screenshotter;
use runtime_scene::Element;
use runtime_shared::{AlignItems, Color, Length, StyleRules, TextRun, TextRunStyle, Tokenized};

const W: u32 = 200;
const H: u32 = 60;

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

/// Black text whose one run is red.
fn red_span() -> Element {
    let red = TextRunStyle { color: color("#ff0000"), ..Default::default() };
    runtime_vocabulary::builders::text()
        .runs(vec![TextRun::styled("MMMM", red)])
        .style(StyleRules { color: color("#000000"), font_size: px(32.0), ..Default::default() })
        .build()
}

fn emoji() -> Element {
    runtime_vocabulary::builders::text()
        .content("😀😀")
        .style(StyleRules { color: color("#000000"), font_size: px(32.0), ..Default::default() })
        .build()
}

/// The page with `build()` at each opacity, or `None` without an adapter.
fn captures(build: fn() -> Element) -> Option<[Vec<u8>; 3]> {
    let capture = |opacity: f32| {
        let mut shot = match Screenshotter::new(W, H) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("[text_opacity] skipping — no usable wgpu adapter: {e}");
                return None;
            }
        };
        let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || faded(opacity, build()));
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

fn assert_fades(what: &str, [full, half, none]: [Vec<u8>; 3]) {
    let (full_c, half_c) = (chroma(&full), chroma(&half));
    assert!(full_c > 150, "{what} at opacity 1 draws in colour (chroma {full_c})");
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
fn regression_gpu_span_colour_ignored_node_opacity() {
    let Some(shots) = captures(red_span) else { return };
    assert_fades("a red span", shots);
}

#[test]
fn regression_gpu_emoji_ignored_node_opacity() {
    if !render_text::FontSystem::new().db().faces().any(|f| f.families.iter().any(|(n, _)| n.contains("Emoji"))) {
        eprintln!("[text_opacity] skipping — no emoji font");
        return;
    }
    let Some(shots) = captures(emoji) else { return };
    assert_fades("an emoji", shots);
}
