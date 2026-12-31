//! The sidecar's frames and the app's own stdout don't mix.
//!
//! The host reads length-prefixed frames off the sidecar's stdout. A
//! `println!` from the app, or from any dependency, used to go into the
//! same pipe, where the host read its first four bytes as a frame length
//! (`"hell"` is about 1.8 GB), allocated that, and waited for bytes that
//! never came: every later frame was lost and the UI froze. The sidecar
//! now takes the pipe for its frames at start (`take_frame_channel`) and
//! points fd 1 at stderr, and a reader refuses a length no real frame has.
//!
//! `harness = false`: the test runs this binary again as a fake sidecar,
//! and libtest would print its own lines into that child's stdout first.

#[cfg(unix)]
fn main() {
    if std::env::var_os(CHILD).is_some() {
        fake_sidecar();
    } else {
        a_print_between_frames_goes_to_stderr();
        a_print_read_as_a_frame_length_is_refused();
        println!("sidecar_stdout: ok");
    }
}

#[cfg(not(unix))]
fn main() {
    println!("sidecar_stdout: unix only — skipped");
}

#[cfg(unix)]
const CHILD: &str = "SIDECAR_STDOUT_FAKE_SIDECAR";

/// What the generated sidecar does first, then prints around its frames
/// the way app code would.
#[cfg(unix)]
fn fake_sidecar() {
    use dev_server::sidecar::{take_frame_channel, write_frame};
    let mut frames = take_frame_channel().expect("take the frame channel");
    println!("hello from the app");
    write_frame(&mut frames, &serde_json::json!({ "frame": 1 })).expect("first frame");
    println!("between frames");
    write_frame(&mut frames, &serde_json::json!({ "frame": 2 })).expect("second frame");
}

#[cfg(unix)]
fn a_print_between_frames_goes_to_stderr() {
    use dev_server::sidecar::read_frame;
    let out = std::process::Command::new(std::env::current_exe().expect("own path"))
        .env(CHILD, "1")
        .output()
        .expect("run the fake sidecar");
    assert!(out.status.success(), "the fake sidecar failed: {}", String::from_utf8_lossy(&out.stderr));
    let mut stream = &out.stdout[..];
    for n in [1, 2] {
        let frame: serde_json::Value = read_frame(&mut stream)
            .unwrap_or_else(|e| panic!("regression_app_println_corrupts_the_frame_stream: frame {n}: {e}"));
        assert_eq!(frame, serde_json::json!({ "frame": n }));
    }
    assert!(stream.is_empty(), "only frames on the frame channel, left over: {:?}", String::from_utf8_lossy(stream));
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(log.contains("hello from the app") && log.contains("between frames"), "the prints go to stderr: {log:?}");
}

#[cfg(unix)]
fn a_print_read_as_a_frame_length_is_refused() {
    use dev_server::sidecar::read_frame;
    let mut stream: &[u8] = b"hello from an older sidecar\n";
    let err = read_frame::<serde_json::Value, _>(&mut stream).expect_err("a print is not a frame");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData, "{err}");
    assert!(err.to_string().contains("stdout"), "the error names the likely cause: {err}");
}
