//! The runtime-server host's change loop takes rebuild requests, and
//! under `idealyst dev --no-watch` holds saves until one arrives.
//!
//! Drives `spawn_change_loop_with` over a real temporary source tree: the
//! host feeds its `triggers` from the `rebuild` lines `idealyst dev`
//! writes to its stdin, and calls a rebuild for an empty path list.
//!
//! Each test waits for the loop to answer a request before it saves
//! ([`ready`]); a request is only taken once the watch has started. A fixed
//! sleep is not enough: starting an FSEvents watch registers the stream with
//! `fseventsd`, which has taken over 500 ms on a busy Mac, and a save made
//! before that is never reported. Every wait also skips a batch naming only
//! the watched root: FSEvents can report the root's own creation, made just
//! before the watch, after the watch has started.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use dev_server::spawn_change_loop_with;

const QUIET: Duration = Duration::from_millis(1500);
const PATIENT: Duration = Duration::from_secs(20);

fn tree() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().canonicalize().unwrap().join("src");
    std::fs::create_dir_all(&src).unwrap();
    (dir, src)
}

/// Wait until the loop has taken a request, so its watch has started.
fn ready(trigger: &mpsc::Sender<()>, calls: &mpsc::Receiver<Vec<PathBuf>>, src: &Path) {
    trigger.send(()).unwrap();
    next(calls, src).expect("the loop took a request");
}

/// The next call within `PATIENT`, without the watched root itself; a call
/// that named only the root is skipped.
fn next(calls: &mpsc::Receiver<Vec<PathBuf>>, src: &Path) -> Option<Vec<PathBuf>> {
    within(calls, src, PATIENT)
}

/// [`next`] within `wait`.
fn within(calls: &mpsc::Receiver<Vec<PathBuf>>, src: &Path, wait: Duration) -> Option<Vec<PathBuf>> {
    let deadline = Instant::now() + wait;
    loop {
        let left = deadline.checked_duration_since(Instant::now())?;
        let mut got = calls.recv_timeout(left).ok()?;
        let named_root = got.iter().any(|p| p == src);
        got.retain(|p| p != src);
        if named_root && got.is_empty() {
            continue;
        }
        return Some(got);
    }
}

fn names(paths: &[PathBuf]) -> Vec<String> {
    let mut v: Vec<String> =
        paths.iter().filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).collect();
    v.sort();
    v.dedup();
    v
}

#[test]
fn under_no_watch_saves_wait_for_a_rebuild_request() {
    let (_dir, src) = tree();
    let (trigger, triggers) = mpsc::channel();
    let (calls_tx, calls) = mpsc::channel::<Vec<PathBuf>>();
    let _loop = spawn_change_loop_with(
        vec![src.clone()],
        Duration::from_millis(100),
        true,
        triggers,
        Box::new(move |paths| {
            let _ = calls_tx.send(paths.to_vec());
        }),
    );
    ready(&trigger, &calls, &src);

    std::fs::write(src.join("app.rs"), "fn a() {}\n").unwrap();
    std::fs::write(src.join("lib.rs"), "fn b() {}\n").unwrap();
    assert_eq!(within(&calls, &src, QUIET), None, "a save reached the host under --no-watch");

    trigger.send(()).unwrap();
    let applied = next(&calls, &src).expect("the request applied the queue");
    assert_eq!(names(&applied), vec!["app.rs", "lib.rs"]);

    // Nothing queued: called with no paths, which the host rebuilds.
    trigger.send(()).unwrap();
    let forced = next(&calls, &src).expect("a request with nothing queued still calls");
    assert!(forced.is_empty(), "{forced:?}");
}

#[test]
fn without_no_watch_saves_apply_and_a_request_rebuilds() {
    let (_dir, src) = tree();
    let (trigger, triggers) = mpsc::channel();
    let (calls_tx, calls) = mpsc::channel::<Vec<PathBuf>>();
    let _loop = spawn_change_loop_with(
        vec![src.clone()],
        Duration::from_millis(100),
        false,
        triggers,
        Box::new(move |paths| {
            let _ = calls_tx.send(paths.to_vec());
        }),
    );
    ready(&trigger, &calls, &src);

    std::fs::write(src.join("app.rs"), "fn a() {}\n").unwrap();
    let saved = next(&calls, &src).expect("a save reached the host");
    assert!(names(&saved).contains(&"app.rs".to_string()), "{saved:?}");
    while within(&calls, &src, QUIET).is_some() {}

    trigger.send(()).unwrap();
    let forced = next(&calls, &src).expect("the request reached the host");
    assert!(forced.is_empty(), "{forced:?}");
}

/// A save and its request with no gap, twice. The first request found nothing
/// queued and rebuilt; the second then applied the FIRST save, which that build
/// had compiled ("no change"), and left the new edit queued behind it.
#[test]
fn regression_under_no_watch_a_request_applies_a_save_the_watcher_has_not_reported() {
    let (_dir, src) = tree();
    let (trigger, triggers) = mpsc::channel();
    let (calls_tx, calls) = mpsc::channel::<Vec<PathBuf>>();
    let _loop = spawn_change_loop_with(
        vec![src.clone()],
        Duration::from_millis(100),
        true,
        triggers,
        Box::new(move |paths| {
            let _ = calls_tx.send(paths.to_vec());
        }),
    );
    ready(&trigger, &calls, &src);
    let next = || next(&calls, &src).expect("the request reached the host");

    std::fs::write(src.join("first.rs"), "1").unwrap();
    trigger.send(()).unwrap();
    assert_eq!(names(&next()), vec!["first.rs"]);

    std::fs::write(src.join("second.rs"), "2").unwrap();
    trigger.send(()).unwrap();
    assert_eq!(names(&next()), vec!["second.rs"]);

    // The late events are those saves: a request with nothing new applies nothing.
    std::thread::sleep(QUIET);
    trigger.send(()).unwrap();
    assert_eq!(names(&next()), Vec::<String>::new(), "a save a request took was queued again");
}

#[test]
fn regression_a_batch_of_only_scratch_files_is_not_a_save() {
    // `sed -i` on macOS writes `.!<pid>!<name>` and renames it over the
    // file; the temp file's events can arrive as a batch of their own.
    // That batch reached the host, which rebuilt, and the real save
    // waited behind the rebuild.
    let (_dir, src) = tree();
    let (trigger, triggers) = mpsc::channel();
    let (calls_tx, calls) = mpsc::channel::<Vec<PathBuf>>();
    let _loop = spawn_change_loop_with(
        vec![src.clone()],
        Duration::from_millis(100),
        false,
        triggers,
        Box::new(move |paths| {
            let _ = calls_tx.send(paths.to_vec());
        }),
    );
    ready(&trigger, &calls, &src);

    std::fs::write(src.join(".!4242!app.rs"), "fn a() {}\n").unwrap();
    std::fs::write(src.join("sedAb12Cd"), "fn a() {}\n").unwrap();
    std::fs::write(src.join("app.rs~"), "fn a() {}\n").unwrap();
    assert_eq!(within(&calls, &src, QUIET), None, "a scratch-only batch reached the host");

    std::fs::rename(src.join(".!4242!app.rs"), src.join("app.rs")).unwrap();
    let saved = next(&calls, &src).expect("the renamed-in save reached the host");
    assert_eq!(names(&saved), vec!["app.rs"], "only the file itself, never its scratch: {saved:?}");
}

/// A save made while the watch was still starting was lost under
/// `--no-watch`. The loop recorded the files on disk only once its watch had
/// started, which on macOS can take over 500 ms (FSEvents registers the
/// stream with `fseventsd`): the save was already in that record, so a
/// request found nothing moved, and the watcher's late event for it was
/// dropped as one the record covered. The record is now taken before
/// `spawn_change_loop_with` returns. This saves straight after it returns,
/// before the loop's thread can have started its watch.
#[test]
fn regression_under_no_watch_a_save_while_the_watch_starts_is_taken_by_the_next_request() {
    let (_dir, src) = tree();
    let (trigger, triggers) = mpsc::channel();
    let (calls_tx, calls) = mpsc::channel::<Vec<PathBuf>>();
    let _loop = spawn_change_loop_with(
        vec![src.clone()],
        Duration::from_millis(100),
        true,
        triggers,
        Box::new(move |paths| {
            let _ = calls_tx.send(paths.to_vec());
        }),
    );
    std::fs::write(src.join("early.rs"), "fn e() {}\n").unwrap();

    trigger.send(()).unwrap();
    let applied = next(&calls, &src).expect("the request reached the host");
    assert_eq!(names(&applied), vec!["early.rs"], "a save made as the watch started was lost");
}
