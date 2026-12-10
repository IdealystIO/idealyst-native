//! Where a GPU frame's time goes while a long chat scrolls: a `flat_list`
//! of measured markdown rows, scrolled by wheel events, rendered
//! headlessly. Prints each phase's share and the slowest frames.
//!
//!   cargo run --release -p render-wgpu --features headless,debug-stats \
//!       --example scroll_profile [rows] [frames] [scale] [paragraphs] [px_per_frame]
//!
//! Without `debug-stats` it prints frame times only.

#[cfg(not(feature = "headless"))]
fn main() {
    eprintln!("re-run with `--features headless`");
}

#[cfg(feature = "headless")]
fn main() {
    use std::time::{Duration, Instant};

    use render_api::{ScrollEvent, ScrollPhase};
    use render_wgpu::headless::Screenshotter;
    use runtime_shared::{Length, StyleRules, Tokenized};
    use runtime_vocabulary::glue::IntoElement;
    use runtime_vocabulary::glue::primitives::flat_list::{flat_list, FlatListItemSize};
    use runtime_vocabulary::view;
    use runtime_world::signal;

    let mut args = std::env::args().skip(1);
    let rows: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(400);
    let frames: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(600);
    // 2 on a Retina display.
    let scale: f32 = args.next().and_then(|a| a.parse().ok()).unwrap_or(2.0);
    // How long each reply runs.
    let paragraphs: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(3);
    let step: f32 = args.next().and_then(|a| a.parse().ok()).unwrap_or(60.0);

    // A chat turn: a paragraph or two, sometimes a list, a code block or a
    // table, like an assistant's replies.
    let entry = |i: usize| -> String {
        let mut s = String::new();
        for p in 0..paragraphs {
            s.push_str(&format!(
                "**Turn {i}, part {p}.** The scroll position is restored after the list \
                 re-measures its rows, so a reply that grows while it streams keeps the \
                 reader's place. Each row is shaped once when it enters the window.\n\n"
            ));
        }
        match i % 4 {
            0 => s.push_str("- first point about `flat_list`\n- second point, with *emphasis*\n- third\n"),
            1 => s.push_str("```rust\nfn main() {\n    let rows = 400;\n    println!(\"{rows}\");\n}\n```\n"),
            2 => s.push_str("| name | value |\n|---|---|\n| rows | 400 |\n| frames | 600 |\n"),
            _ => s.push_str("A second paragraph that wraps over a couple of lines at this width, \
                             because chat replies usually run long.\n"),
        }
        s
    };
    let sources: Vec<String> = (0..rows).map(entry).collect();

    let (w, h) = ((900.0 * scale) as u32, (700.0 * scale) as u32);
    let mut shot = Screenshotter::new(w, h).expect("headless device");
    shot.set_scale(scale);
    let _app = render_wgpu::newcore::start(shot.backend(), markdown::register, move || {
        let data = signal(sources.clone());
        let fill = StyleRules {
            width: Some(Tokenized::Literal(Length::Percent(100.0))),
            height: Some(Tokenized::Literal(Length::Percent(100.0))),
            ..StyleRules::default()
        };
        view()
            .style(fill.clone())
            .child(
                flat_list::<String, _, (), _>(
                    data,
                    |i, _| i as u64,
                    FlatListItemSize::Measured(std::rc::Rc::new(|_, _| 120.0)),
                    |_, src| markdown::markdown(src.clone(), markdown::MdTheme::default()).into_element(),
                )
                .with_style(fill)
                .into_element(),
            )
            .build()
    });

    // Settle: first layout, shaping of the first window.
    for _ in 0..3 {
        shot.tick();
        shot.capture_rgba();
    }
    #[cfg(feature = "debug-stats")]
    runtime_shared::debug::clear_phase_counters();

    let centre = (450.0, 350.0);
    let mut times: Vec<(usize, Duration)> = Vec::with_capacity(frames);
    let mut sign = 1.0f32;
    for f in 0..frames {
        // Trackpad-like: `step` px a frame, turning back every 200 frames.
        if f % 200 == 0 && f > 0 {
            sign = -sign;
        }
        let t = Instant::now();
        shot.host_mut().scroll(ScrollEvent {
            position: centre,
            delta: (0.0, step * sign),
            phase: if f == 0 { ScrollPhase::Started } else { ScrollPhase::Moved },
        });
        shot.tick();
        shot.capture_rgba();
        times.push((f, t.elapsed()));
    }

    let mut sorted: Vec<Duration> = times.iter().map(|(_, d)| *d).collect();
    sorted.sort();
    let pct = |p: f64| sorted[((sorted.len() - 1) as f64 * p) as usize];
    let total: Duration = sorted.iter().sum();
    println!(
        "{rows} rows of {paragraphs} paragraphs, scale {scale}, {step} px/frame, {frames} frames: mean {:.2} ms, p50 {:.2}, p90 {:.2}, p99 {:.2}, max {:.2}",
        total.as_secs_f64() * 1000.0 / frames as f64,
        pct(0.5).as_secs_f64() * 1000.0,
        pct(0.9).as_secs_f64() * 1000.0,
        pct(0.99).as_secs_f64() * 1000.0,
        sorted[sorted.len() - 1].as_secs_f64() * 1000.0,
    );
    let mut slow = times.clone();
    slow.sort_by(|a, b| b.1.cmp(&a.1));
    let list: Vec<String> = slow.iter().take(8).map(|(f, d)| format!("#{f} {:.1}ms", d.as_secs_f64() * 1000.0)).collect();
    println!("slowest: {}", list.join(", "));

    #[cfg(feature = "debug-stats")]
    {
        let mut phases: Vec<_> = runtime_shared::debug::take_phase_counters().into_iter().collect();
        phases.sort_by(|a, b| b.1.total_us.cmp(&a.1.total_us));
        println!("{:<28} {:>7} {:>10} {:>9} {:>9}", "phase", "calls", "total ms", "mean us", "max us");
        for (name, c) in phases {
            println!(
                "{:<28} {:>7} {:>10.1} {:>9.0} {:>9}",
                name,
                c.call_count,
                c.total_us as f64 / 1000.0,
                c.total_us as f64 / c.call_count.max(1) as f64,
                c.max_us
            );
        }
    }
}
