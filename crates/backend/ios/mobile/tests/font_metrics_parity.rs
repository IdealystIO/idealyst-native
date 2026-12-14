//! `font_metrics` (#3034) against the text UIKit lays out: for each spec, a
//! `text` of 100 `M`s built and styled through the backend measures 100 ×
//! `advance` wide (`sizeThatFits:` rounds up to a point, so within 1) and
//! one line of it is `line_height` tall (within 1). iOS shares macOS's
//! measurement (`backend_apple_core::font::font_metrics_of`); this holds it
//! to UIKit's own label.
//!
//! `harness = false`: UIKit is main-thread only. Build for the simulator
//! and run the binary there:
//!
//! ```sh
//! cargo test -p backend-ios-mobile --target aarch64-apple-ios-sim \
//!     --test font_metrics_parity --no-run
//! xcrun simctl spawn <device> target/aarch64-apple-ios-sim/debug/deps/font_metrics_parity-<hash>
//! ```

#[cfg(not(target_os = "ios"))]
fn main() {}

#[cfg(target_os = "ios")]
fn main() {
    imp::run();
}

#[cfg(target_os = "ios")]
mod imp {
    use std::rc::Rc;

    use backend_ios::{IosBackend, IosNode};
    use objc2::msg_send;
    use objc2_foundation::{CGSize, MainThreadMarker};
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_shared::{FontFamily, FontSpec, FontWeight, Length, StyleRules, Tokenized};
    use runtime_vocabulary::caps::{StyleOps, TextOps};

    /// The label's unconstrained size: what the layout's measure gets for
    /// one unwrapped line.
    fn measure(backend: &mut IosBackend, spec: &FontSpec, content: &str) -> (f64, f64) {
        let node = backend.create_text(content, &AccessibilityProps::default());
        let style = Rc::new(StyleRules {
            font_family: Some(spec.family.clone()),
            font_size: Some(Tokenized::Literal(Length::Px(spec.size))),
            font_weight: Some(spec.weight),
            font_style: Some(spec.style),
            ..StyleRules::default()
        });
        StyleOps::apply_style(backend, &node, &style);
        let IosNode::Label(label) = &node else { panic!("a text mounts a label") };
        let size: CGSize = unsafe { msg_send![&**label, sizeThatFits: CGSize::new(100_000.0, 10_000.0)] };
        (size.width, size.height)
    }

    fn font_metrics_match_laid_out_text(mtm: MainThreadMarker) {
        let mut backend = IosBackend::new(mtm);
        let specs = [
            FontSpec { family: FontFamily::Monospace, size: 12.5, ..FontSpec::default() },
            FontSpec { family: FontFamily::System("Georgia, serif".into()), size: 16.0, ..FontSpec::default() },
            FontSpec { size: 20.0, weight: FontWeight::Bold, ..FontSpec::default() },
        ];
        for spec in specs {
            let m = TextOps::font_metrics(&backend, &spec).expect("an answer");
            let (w, _) = measure(&mut backend, &spec, &"M".repeat(100));
            let (_, h) = measure(&mut backend, &spec, "M");
            println!("{spec:?}: advance={} 100x={} text_w={w} line_height={} text_h={h} mono={} family={}",
                m.advance, 100.0 * m.advance, m.line_height, m.monospace, m.resolved_family);
            assert!((100.0 * m.advance as f64 - w).abs() <= 1.0, "{spec:?}: 100 × advance vs {w}: {m:?}");
            assert!((m.line_height as f64 - h).abs() <= 1.0, "{spec:?}: line {h}: {m:?}");
            assert!(m.ascent > 0.0 && m.descent > 0.0, "{m:?}");
        }
        let mono = TextOps::font_metrics(&backend, &FontSpec { family: FontFamily::Monospace, ..FontSpec::default() }).unwrap();
        assert!(mono.monospace, "the monospace family is fixed-pitch: {mono:?}");
        let sans = TextOps::font_metrics(&backend, &FontSpec::default()).unwrap();
        assert!(!sans.monospace, "the system face is proportional: {sans:?}");
    }

    pub fn run() {
        // SAFETY: `harness = false` — `main` IS the main thread.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        backend_ios::install_scheduler();
        font_metrics_match_laid_out_text(mtm);
        println!("test font_metrics_match_laid_out_text ... ok");
        println!("font_metrics_parity: 1 passed");
    }
}
