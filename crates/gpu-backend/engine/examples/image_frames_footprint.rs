//! Memory of an image fed a stream of frames on the headless GPU host — a
//! live simulator preview: 540×1170 JPEGs, each different, set one at a
//! time on one `image` and rendered. Prints the process footprint (macOS
//! `footprint`, which counts GPU memory on Apple silicon) as frames go by.
//!
//!   cargo run --release -p render-wgpu --features headless \
//!       --example image_frames_footprint [data|bytes] [frames]
//!
//! `data` sets each frame as a base64 `data:` src (`image(src = …)`);
//! `bytes` hands over the encoded bytes (`image(bytes = …)`). Frames are
//! encoded one at a time, so the app holds one encoded frame at most.

#[cfg(not(feature = "headless"))]
fn main() {
    eprintln!("re-run with `--features headless`");
}

#[cfg(feature = "headless")]
fn main() {
    use std::rc::Rc;

    use render_wgpu::headless::Screenshotter;
    use runtime_shared::{ImageBytes, Length, StyleRules, Tokenized};
    use runtime_vocabulary::glue::{image, image_bytes, IntoElement};
    use runtime_world::signal;

    const W: u32 = 540;
    const H: u32 = 1170;

    let mut args = std::env::args().skip(1);
    let mode = args.next().unwrap_or_else(|| "bytes".into());
    let frames: u32 = args.next().and_then(|a| a.parse().ok()).unwrap_or(100);
    assert!(mode == "data" || mode == "bytes", "mode is `data` or `bytes`");

    // A phone screen's worth of JPEG: a gradient that moves per frame, with
    // a little noise so it compresses like a real screen (~100 KB).
    let jpeg = |i: u32| -> ImageBytes {
        let mut seed = 0x9E37_79B9u32.wrapping_mul(i + 1);
        let img = image::RgbImage::from_fn(W, H, |x, y| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let n = (seed >> 27) as u8;
            image::Rgb([
                ((x + i * 7) % 256) as u8 ^ n,
                ((y + i * 3) % 256) as u8 ^ n,
                ((x + y + i * 11) % 256) as u8,
            ])
        });
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 80)
            .encode_image(&img)
            .expect("encode jpeg");
        out.into()
    };

    let footprint = |label: &str| {
        let out = std::process::Command::new("footprint")
            .args(["--noCategories", "-f", "bytes", &std::process::id().to_string()])
            .output()
            .expect("run footprint");
        let text = String::from_utf8_lossy(&out.stdout);
        let bytes: Option<u64> = text
            .split("Footprint:")
            .nth(1)
            .and_then(|s| s.split_whitespace().next())
            .and_then(|n| n.parse().ok());
        match bytes {
            Some(b) => println!("{label:>10}: {:>8.1} MB", b as f64 / 1_000_000.0),
            None => println!("{label:>10}: footprint said {text:?}"),
        }
    };

    let first = jpeg(0);
    println!("mode {mode}, {frames} frames of {W}x{H}, first frame {} bytes", first.len());
    let mut shot = Screenshotter::new(W, H).expect("headless device");
    let fill = StyleRules {
        width: Some(Tokenized::Literal(Length::Percent(100.0))),
        height: Some(Tokenized::Literal(Length::Percent(100.0))),
        ..StyleRules::default()
    };
    let src = Rc::new(std::cell::Cell::new(None));
    let bytes = Rc::new(std::cell::Cell::new(None));
    // Every frame must load, or the run measures one frame.
    let loads = Rc::new(std::cell::Cell::new(0u32));
    let _app = {
        let (src, bytes, mode, first) = (src.clone(), bytes.clone(), mode.clone(), first.clone());
        let loads = loads.clone();
        let on_load = move |_: &runtime_shared::ImageLoadEvent| loads.set(loads.get() + 1);
        render_wgpu::newcore::start(shot.backend(), |_| {}, move || {
            if mode == "data" {
                let s = signal(runtime_shared::image_src::bytes_data_uri(&first));
                src.set(Some(s));
                image(move || s.get()).on_load(on_load.clone()).with_style(fill.clone()).into_element()
            } else {
                let b = signal(first.clone());
                bytes.set(Some(b));
                image_bytes(b).on_load(on_load.clone()).with_style(fill.clone()).into_element()
            }
        })
    };
    drop(first);
    runtime_shared::scheduling::drain_buffered_microtasks();
    shot.tick();
    shot.capture_rgba();
    footprint("frame 0");

    let mut total = 0usize;
    for i in 1..=frames {
        let frame = jpeg(i);
        total += frame.len();
        match (src.get(), bytes.get()) {
            (Some(s), _) => s.set(runtime_shared::image_src::bytes_data_uri(&frame)),
            (_, Some(b)) => b.set(frame),
            _ => unreachable!(),
        }
        // Commit the write (the headless scheduler runs it on this tick).
        render_wgpu::newcore::schedule_flush();
        runtime_shared::scheduling::drain_buffered_microtasks();
        shot.tick();
        shot.capture_rgba();
        if i % 25 == 0 {
            footprint(&format!("frame {i}"));
        }
    }
    println!("mean frame {} bytes, {} frames loaded", total / frames.max(1) as usize, loads.get());
    assert_eq!(loads.get(), frames + 1, "every frame loaded");
}
