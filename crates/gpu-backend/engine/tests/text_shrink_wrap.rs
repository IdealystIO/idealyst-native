//! A text in a container that takes its width from its content (no
//! width, a max-width wider than the text) must lay out on one line.
//!
//! Run with: `cargo test -p render-wgpu --features headless --test text_shrink_wrap`

#![cfg(feature = "headless")]

use render_wgpu::headless::Screenshotter;
use runtime_scene::Element;
use runtime_vocabulary::glue::IntoElement;
use runtime_shared::{AlignItems, AlignSelf, Color, Length, StyleRules, Tokenized};

fn px(v: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Px(v)))
}

/// A chat column holding one right-aligned, shrink-to-fit bubble around
/// `content`, shaped as ade's `Said` > `Bubble` > text: no width anywhere,
/// `max_width: 85%`, horizontal padding.
fn bubble(content: &'static str, font_size: f32, line_height: Option<f32>, md: bool) -> Element {
    let leaf = if md {
        let root = StyleRules { font_size: px(font_size), ..StyleRules::default() };
        markdown::markdown(content).styles(markdown::MarkdownSlotStyles::default().root(root)).into_element()
    } else {
        runtime_vocabulary::builders::text()
            .content(content)
            .style(StyleRules {
                color: Some(Tokenized::Literal(Color("#000000".to_string()))),
                font_size: Some(Tokenized::Literal(Length::Px(font_size))),
                line_height: line_height.map(Tokenized::Literal),
                ..Default::default()
            })
            .build()
    };
    runtime_vocabulary::view()
        .style(StyleRules {
            width: Some(Tokenized::Literal(Length::Percent(100.0))),
            height: Some(Tokenized::Literal(Length::Percent(100.0))),
            background: Some(Tokenized::Literal(Color("#ffffff".to_string()))),
            ..Default::default()
        })
        .child(
            runtime_vocabulary::view()
                .style(StyleRules {
                    align_self: Some(AlignSelf::FlexEnd),
                    align_items: Some(AlignItems::FlexEnd),
                    min_width: px(0.0),
                    max_width: Some(Tokenized::Literal(Length::Percent(85.0))),
                    ..Default::default()
                })
                .child(
                    runtime_vocabulary::view()
                        .style(StyleRules {
                            min_width: px(0.0),
                            max_width: Some(Tokenized::Literal(Length::Percent(100.0))),
                            padding_left: px(12.0),
                            padding_right: px(12.0),
                            padding_top: px(6.0),
                            padding_bottom: px(6.0),
                            ..Default::default()
                        })
                        .child(leaf)
                        .build(),
                )
                .build(),
        )
        .build()
}

/// The lines `content` was drawn on, at `scale` physical px per logical px.
fn drawn_lines(content: &'static str, font_size: f32, line_height: Option<f32>, scale: f32, md: bool) -> Option<Vec<String>> {
    let shot = Screenshotter::new((900.0 * scale) as u32, (300.0 * scale) as u32);
    let mut shot = match shot {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[text_shrink_wrap] skipping — no usable wgpu adapter: {e}");
            return None;
        }
    };
    shot.set_scale(scale);
    let _app = render_wgpu::newcore::start(shot.backend(), markdown::register, move || {
        bubble(content, font_size, line_height, md)
    });
    shot.capture_rgba();
    let backend = shot.backend();
    let b = backend.borrow();
    let mut text = b.root()?.borrow().children[0].borrow().children[0].borrow().children[0].clone();
    // A markdown leaf is a column > paragraph > styled text.
    loop {
        let child = text.borrow().children.first().cloned();
        match child {
            Some(c) => text = c,
            None => break,
        }
    }
    let layout = text.borrow().layout;
    let store = shot.host_mut().text_store();
    let store = store.borrow();
    let entry = store.buffers.get(&layout)?;
    Some(entry.buffer.layout_runs().map(|r| r.text.to_string()).collect())
}

/// A chat bubble sized to its message keeps a message that fits on one
/// line, plain or markdown, at fractional sizes and on a 2x display: the
/// width a text measures at max-content is the width it wraps at (#2969,
/// where "Status on work?" wrapped; that was a nested `max_width: 85%`
/// resolving against a parent already shrunk to the text, which CSS wraps
/// too, not this path).
#[test]
fn gpu_shrink_to_fit_text_stays_on_one_line() {
    let strings = [
        "Status on work?",
        "Hi",
        "Can you check the build?",
        "Looks good, ship it.",
        "What changed in the last release of render-wgpu?",
    ];
    let sizes = [13.0, 14.5, 16.0, 11.6, 21.75];
    let mut failures = Vec::new();
    for scale in [1.0, 2.0] {
        for &size in &sizes {
            for (line_height, md) in [(None, false), (Some(22.0), false), (None, true)] {
                for s in strings {
                    let Some(lines) = drawn_lines(s, size, line_height, scale, md) else { return };
                    if lines.len() != 1 {
                        failures.push(format!(
                            "{s:?} at {size}px, line_height {line_height:?}, markdown {md}, scale {scale}: {lines:?}"
                        ));
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "wrapped though it fits:\n{}", failures.join("\n"));
}

