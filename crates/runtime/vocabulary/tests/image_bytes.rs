//! `image(bytes = …)` / `ImageSource::Bytes` through the mount handler, on
//! a backend with no bytes path of its own (host-mock): the
//! `ImageOps::create_image_bytes` / `update_image_bytes` defaults hand it
//! the bytes as a `data:` URI through its `src` path, and only bytes in a
//! new allocation reach it.

use host_mock::Harness;
use runtime_scene::realize;
use runtime_shared::image_src::{self, bytes_data_uri, vectors};
use runtime_shared::{ImageBytes, ImageSource};
use runtime_vocabulary::builders::image;
use runtime_vocabulary::glue::{image_from, IntoElement};
use runtime_world::signal;

fn image_ops(log: &[String]) -> Vec<String> {
    log.iter()
        .filter(|l| l.starts_with("create") || l.starts_with("update_image_src"))
        .cloned()
        .collect()
}

fn png() -> ImageBytes {
    image_src::parse_data_uri(vectors::PNG_1X1_BASE64).unwrap().bytes.into()
}

fn svg() -> ImageBytes {
    image_src::parse_data_uri(vectors::SVG_2X1_PERCENT).unwrap().bytes.into()
}

/// Static bytes: created once, as the `data:` URI of the bytes, and not
/// applied a second time at mount (a `src` image is).
#[test]
fn static_bytes_create_once_as_a_data_uri() {
    let h = Harness::new();
    h.record_all();
    let world = h.world.clone();
    let _realized = world.enter(|| realize(&h.backend, &h.registry, image().bytes(png()).build()));
    let ops = image_ops(&h.take_log());
    assert_eq!(ops, vec![format!("create n0 image {:?}", vectors::PNG_1X1_BASE64)], "{ops:?}");
}

/// Live bytes: each new value replaces the image; a closure re-run that
/// hands back the same `Rc` is not a new frame and reaches no backend.
#[test]
fn live_bytes_update_per_new_allocation_only() {
    let h = Harness::new();
    h.record_all();
    let world = h.world.clone();
    let (_realized, frame, tick) = world.enter(|| {
        let frame = signal(png());
        let tick = signal(0u32);
        let el = image()
            .bytes(move || {
                tick.get();
                frame.get()
            })
            .build();
        (realize(&h.backend, &h.registry, el), frame, tick)
    });
    let ops = image_ops(&h.take_log());
    assert_eq!(ops, vec![format!("create n0 image {:?}", vectors::PNG_1X1_BASE64)], "mount: {ops:?}");

    tick.set(1);
    world.flush();
    assert_eq!(image_ops(&h.take_log()), Vec::<String>::new(), "same Rc: no update");

    frame.set(svg());
    world.flush();
    assert_eq!(
        image_ops(&h.take_log()),
        vec![format!("update_image_src n0 {:?}", bytes_data_uri(&svg()))],
        "a new frame replaces the image"
    );
}

/// An `ImageSource` built from a bytes signal — what idea-ui's
/// `Image(src = frame)` passes — mounts the bytes image.
#[test]
fn image_source_from_bytes_signal_mounts_the_bytes() {
    let h = Harness::new();
    h.record_all();
    let world = h.world.clone();
    let (_realized, frame) = world.enter(|| {
        let frame = signal(png());
        let el = image_from(ImageSource::from(frame)).into_element();
        (realize(&h.backend, &h.registry, el), frame)
    });
    assert_eq!(
        image_ops(&h.take_log()),
        vec![format!("create n0 image {:?}", vectors::PNG_1X1_BASE64)]
    );
    frame.set(svg());
    world.flush();
    assert_eq!(
        image_ops(&h.take_log()),
        vec![format!("update_image_src n0 {:?}", bytes_data_uri(&svg()))]
    );
    // Static bytes and a `Vec<u8>` convert too.
    assert_eq!(ImageSource::from(png()).variant_name(), "Bytes");
    assert_eq!(ImageSource::from(png().to_vec()).variant_name(), "Bytes");
}
