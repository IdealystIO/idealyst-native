//! Runs `tests/hit-slop/run-host.sh`: the Kotlin that moves the touch events
//! of a hit slop press (`RustHitSlop.kt`), over real `MotionEvent`s and
//! Android's own view dispatch, on this machine. It needs the layoutlib and
//! Kotlin compiler Android Studio ships; without them it says so and passes,
//! and the arithmetic is covered by `hit_slop_policy` alone.

use std::process::Command;

#[test]
fn hit_slop_events_reach_the_control_through_androids_dispatch() {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/hit-slop/run-host.sh");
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
    assert!(out.status.success() && text.contains("hit-slop host check: ok"), "{text}");
}
