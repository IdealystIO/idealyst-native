//! Runs `tests/pointer-events/run-host.sh`: the `pointer_events` verdict of
//! `RustPointerEvents.kt` in the backend's view classes, over real
//! `MotionEvent`s and Android's own view dispatch, on this machine. It needs
//! the layoutlib and Kotlin compiler Android Studio ships; without them it
//! says so and passes, and `pointer_events_policy`'s source checks alone hold
//! the classes to asking.

use std::process::Command;

#[test]
fn regression_4355_closed_drawer_scrim_lets_taps_through_androids_dispatch() {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/pointer-events/run-host.sh");
    let out = match Command::new("bash").arg(script).output() {
        Ok(out) => out,
        Err(e) => {
            eprintln!("skipped: no bash ({e})");
            return;
        }
    };
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if out.status.code() == Some(2) && text.contains("ANDROID_STUDIO") {
        eprintln!("skipped: {text}");
        return;
    }
    assert!(out.status.success() && text.contains("pointer-events host check: ok"), "{text}");
}
