//! `font_metrics` (#3034) against the text GTK lays out: for each spec, a
//! `text` of 100 `M`s built and styled through the backend is 100 ×
//! `advance` wide (within 1 px, the label's whole-pixel width) and one
//! line of it is `line_height` tall. A terminal's grid stays in step with
//! the rows it draws only while these agree.
//!
//! One test on purpose: GTK must be driven from the thread that ran `gtk::init`.

#![cfg(target_os = "linux")]

use std::rc::Rc;

use backend_linux::{gtk4, LinuxBackend};
use gtk4::prelude::*;
use runtime_shared::{FontFamily, FontSpec, FontStyle, FontWeight, Length, StyleRules, Tokenized};
use runtime_vocabulary::caps::{StyleOps, TextOps};

#[test]
fn font_metrics_match_laid_out_text() {
    if gtk4::init().is_err() {
        eprintln!("SKIP: no display / GTK init failed");
        return;
    }
    let window = gtk4::Window::new();
    let mut backend = LinuxBackend::new(window);
    let specs = [
        FontSpec { family: FontFamily::Monospace, size: 12.5, ..FontSpec::default() },
        FontSpec { family: FontFamily::System("ui-monospace, Menlo, monospace".into()), size: 14.0, ..FontSpec::default() },
        FontSpec { family: FontFamily::System("serif".into()), size: 16.0, style: FontStyle::Italic, ..FontSpec::default() },
        FontSpec {
            family: FontFamily::System("system-ui, sans-serif".into()),
            size: 20.0,
            weight: FontWeight::Bold,
            ..FontSpec::default()
        },
    ];
    for spec in specs {
        let m = TextOps::font_metrics(&backend, &spec).expect("an answer");
        let style = Rc::new(StyleRules {
            font_family: Some(spec.family.clone()),
            font_size: Some(Tokenized::Literal(Length::Px(spec.size))),
            font_weight: Some(spec.weight),
            font_style: Some(spec.style),
            ..StyleRules::default()
        });
        let hundred = TextOps::create_text(&mut backend, &"M".repeat(100), &Default::default());
        StyleOps::apply_style(&mut backend, &hundred, &style);
        let one = TextOps::create_text(&mut backend, "M", &Default::default());
        StyleOps::apply_style(&mut backend, &one, &style);
        let (_, width, _, _) = hundred.widget().measure(gtk4::Orientation::Horizontal, -1);
        let (_, height, _, _) = one.widget().measure(gtk4::Orientation::Vertical, -1);
        eprintln!(
            "{spec:?}: advance={} 100x={} text_w={width} line_height={} text_h={height} mono={} family={}",
            m.advance,
            100.0 * m.advance,
            m.line_height,
            m.monospace,
            m.resolved_family
        );
        assert!(
            (100.0 * m.advance - width as f32).abs() <= 1.0,
            "{spec:?}: 100 × advance {} vs a text of 100 Ms {width}",
            100.0 * m.advance
        );
        assert_eq!(m.line_height, height as f32, "{spec:?}: line height vs one line of text");
        assert!(m.ascent > 0.0 && m.descent > 0.0, "{spec:?}: ascent/descent {m:?}");
        assert!(!m.resolved_family.is_empty(), "{spec:?}: a resolved family");
    }
    let mono = TextOps::font_metrics(&backend, &FontSpec { family: FontFamily::Monospace, ..FontSpec::default() }).unwrap();
    assert!(mono.monospace, "fontconfig's monospace is fixed-pitch: {mono:?}");
    let sans = TextOps::font_metrics(&backend, &FontSpec::default()).unwrap();
    assert!(!sans.monospace, "the default sans face is proportional: {sans:?}");
}
