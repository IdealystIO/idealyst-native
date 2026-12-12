//! A robot test hands the app files instead of driving the OS picker:
//! `file_picker.queue` answers the next pick with no dialog. A robot build:
//! `cargo test -p file-picker --features robot`.

#![cfg(feature = "robot")]

use std::future::Future;
use std::task::{Context, Poll, Waker};

fn block_on<F: Future>(fut: F) -> F::Output {
    let mut fut = std::pin::pin!(fut);
    match fut.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(v) => v,
        Poll::Pending => panic!("a queued answer resolves at once; this one would open the OS picker"),
    }
}

/// want_3321136e (CrewForge): uploading template PDFs, person documents
/// and certification files went through the OS picker, which no test can
/// drive. A queued answer is what the next pick returns, read like any
/// picked file; a queued cancel is a dismissed picker; each pick is logged.
#[test]
fn regression_a_queued_file_is_what_the_next_pick_returns_without_a_dialog() {
    use file_picker::{FilePicker, PickOutcome, PickRequest};
    use runtime_vocabulary::robot::bridge::invoke_command;
    use serde_json::json;

    let call = |name: &str, args: serde_json::Value| invoke_command("call_function", &json!({ "name": name, "args": args }));
    file_picker::register_robot_controls();
    call("file_picker.clear", json!({})).unwrap();

    // "%PDF-1.4" base64, and a text file.
    call(
        "file_picker.queue",
        json!({ "files": [
            { "name": "template.pdf", "base64": "JVBERi0xLjQ=" },
            { "name": "notes.txt", "text": "hello", "mime": "text/plain" },
        ] }),
    )
    .unwrap();
    call("file_picker.cancel_next", json!({})).unwrap();

    let PickOutcome::Picked(files) =
        block_on(FilePicker::new().pick(PickRequest::documents(["application/pdf"]).multiple())).unwrap()
    else {
        panic!("picked")
    };
    assert_eq!(files.len(), 2);
    assert_eq!((files[0].name(), files[0].mime(), files[0].size()), ("template.pdf", "application/pdf", Some(8)));
    assert_eq!(block_on(files[0].read_all()).unwrap(), b"%PDF-1.4");
    assert_eq!(block_on(files[1].read_all()).unwrap(), b"hello");
    assert!(files[0].path().is_none(), "in memory, read through open");

    assert!(matches!(block_on(FilePicker::new().pick(PickRequest::documents(Vec::<String>::new()))).unwrap(), PickOutcome::Cancelled));

    let log = call("file_picker.requests", json!({})).unwrap();
    assert!(log.contains("documents application/pdf multiple") && log.contains("\"documents\""), "{log}");

    let err = call("file_picker.queue", json!({ "files": [{ "name": "x", "base64": "%%%" }] })).unwrap_err();
    assert!(err.contains("base64"), "{err}");
    call("file_picker.clear", json!({})).unwrap();
}

/// #2891 (ade): a `FileDropZone` could only be exercised by a real OS drag.
/// `file_picker.drop` drives it through the robot: `enter` sets `active`,
/// `leave` clears it, and the default `drop` hands `on_drop` the files,
/// read from memory like a queued pick, through a descendant of the zone.
#[test]
fn file_picker_drop_drives_a_drop_zone_without_an_os_drag() {
    use std::cell::RefCell;
    use std::rc::Rc;

    use file_picker::{FileDropZone, PickedFile};
    use runtime_vocabulary::builders::{text, view};
    use runtime_vocabulary::robot::bridge::invoke_command;
    use runtime_vocabulary::robot::Robot;
    use serde_json::json;

    let call = |name: &str, args: serde_json::Value| invoke_command("call_function", &json!({ "name": name, "args": args }));
    Robot::new().reset();
    file_picker::register_robot_controls();
    let h = host_mock::Harness::new();
    let got: Rc<RefCell<Vec<(String, String, Vec<u8>)>>> = Rc::new(RefCell::new(Vec::new()));
    let sink = got.clone();
    let (tree, active) = h.world.enter(|| {
        let zone = FileDropZone::new().on_drop(move |files: Vec<PickedFile>| {
            for f in files {
                let bytes = block_on(f.read_all()).unwrap();
                sink.borrow_mut().push((f.name().to_string(), f.mime().to_string(), bytes));
            }
        });
        let active = zone.active();
        let tree = view()
            .test_id("drop-zone")
            .on_file_drop(Rc::new(zone.handler()))
            .child(text().test_id("drop-label").content("Drop files here").build())
            .build();
        (tree, active)
    });
    let _realized = h.mount(tree);
    h.flush();

    let accepted = |out: String| serde_json::from_str::<serde_json::Value>(&out).unwrap()["value"].clone();
    assert_eq!(accepted(call("file_picker.drop", json!({ "test_id": "drop-zone", "phase": "enter" })).unwrap()), json!(true));
    h.flush();
    assert!(h.world.enter(|| active.get()), "enter lights the zone");
    call("file_picker.drop", json!({ "test_id": "drop-zone", "phase": "leave" })).unwrap();
    h.flush();
    assert!(!h.world.enter(|| active.get()), "leave clears it");

    let dropped = call(
        "file_picker.drop",
        json!({ "test_id": "drop-label", "files": [
            { "name": "photo.png", "base64": "iVBORw==" },
            { "name": "notes.txt", "text": "hello" },
        ] }),
    )
    .unwrap();
    assert_eq!(accepted(dropped), json!(true), "the zone accepted the drag");
    h.flush();
    assert!(!h.world.enter(|| active.get()), "a drop ends the drag");
    assert_eq!(
        got.borrow().as_slice(),
        &[
            ("photo.png".to_string(), "image/png".to_string(), vec![0x89, b'P', b'N', b'G']),
            ("notes.txt".to_string(), "text/plain".to_string(), b"hello".to_vec()),
        ],
    );

    let err = call("file_picker.drop", json!({ "test_id": "drop-zone" })).unwrap_err();
    assert!(err.contains("no files"), "{err}");
    let err = call("file_picker.drop", json!({ "test_id": "nope", "files": [{ "name": "a" }] })).unwrap_err();
    assert!(err.contains("no such element"), "{err}");
    Robot::new().reset();
}
