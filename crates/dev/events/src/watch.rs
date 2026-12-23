//! A debounced file watcher whose recursive watches cover directories
//! created after they start (feature `watch`).
//!
//! notify's inotify backend watches one directory per inotify watch. In
//! recursive mode it adds a watch for a new directory when the kernel
//! reports `IN_CREATE` with `IN_ISDIR`. A Docker Desktop bind mount does
//! not: the event it synthesizes for a directory made on the macOS host is
//! a bare `IN_CREATE` (mask `0x100`), so the new directory is never
//! watched and no edit inside it is seen until the session restarts. A
//! devcontainer edited from the Mac is exactly that mount.
//!
//! [`Watcher`] wraps `notify_debouncer_mini`: every event path that is a
//! directory under a recursive root is watched again, recursively, on a
//! thread of its own (the handler runs on the debouncer's thread and
//! cannot reach the watcher). Re-watching a directory notify already
//! follows is harmless. Only the inotify platforms need it: FSEvents and
//! `ReadDirectoryChangesW` watch a whole tree natively, so a new directory
//! is covered without help.
//!
//! On FSEvents following would also lose events. notify (6.1) keeps one
//! stream for all paths, and every `watch` call stops it and starts a new
//! one from "now". The call blocks for about 580 ms on macOS (measured,
//! 2026-12), and nothing that happens between the two streams is ever
//! reported. Started from the follow thread, that restart would drop an
//! edit made inside a new directory just after the directory appears.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

pub use notify_debouncer_mini::notify::RecursiveMode;
pub use notify_debouncer_mini::{DebounceEventHandler, DebounceEventResult, DebouncedEvent};
use notify_debouncer_mini::notify::{self, RecommendedWatcher};
use notify_debouncer_mini::Debouncer;

/// Whether this platform's notify backend needs new directories watched
/// by hand: inotify (see the module docs).
pub const FOLLOWS_NEW_DIRS: bool = cfg!(any(target_os = "linux", target_os = "android"));

type Roots = Arc<Mutex<Vec<PathBuf>>>;

/// A debounced watcher that follows new directories. Dropping it stops
/// the watch.
pub struct Watcher {
    inner: Arc<Mutex<Debouncer<RecommendedWatcher>>>,
    roots: Roots,
}

/// Start a watcher that debounces events over `timeout` and hands each
/// batch to `handler`, as `notify_debouncer_mini::new_debouncer` does.
pub fn new_watcher<H: DebounceEventHandler>(timeout: Duration, handler: H) -> notify::Result<Watcher> {
    let follow = FOLLOWS_NEW_DIRS;
    let roots: Roots = Arc::default();
    let (tx, rx) = mpsc::channel::<Vec<PathBuf>>();
    let handler = Follow { inner: handler, tx: follow.then_some(tx), roots: roots.clone() };
    let inner = Arc::new(Mutex::new(notify_debouncer_mini::new_debouncer(timeout, handler)?));
    if follow {
        let weak = Arc::downgrade(&inner);
        std::thread::Builder::new()
            .name("watch-follow".into())
            .spawn(move || follow_dirs(&weak, &rx))
            .map_err(|e| notify::Error::io(e))?;
    }
    Ok(Watcher { inner, roots })
}

impl Watcher {
    /// Watch `path`; a recursive watch also follows directories created
    /// under it later.
    pub fn watch(&self, path: &Path, mode: RecursiveMode) -> notify::Result<()> {
        lock(&self.inner).watcher().watch(path, mode)?;
        if mode == RecursiveMode::Recursive {
            let mut roots = lock(&self.roots);
            if !roots.iter().any(|r| r == path) {
                roots.push(path.to_path_buf());
            }
        }
        Ok(())
    }

    /// Stop watching `path`.
    pub fn unwatch(&self, path: &Path) -> notify::Result<()> {
        lock(&self.roots).retain(|r| r != path);
        lock(&self.inner).watcher().unwatch(path)
    }
}

/// The handler wrapper: notes the batch's new directories, then hands the
/// batch on unchanged.
struct Follow<H> {
    inner: H,
    tx: Option<mpsc::Sender<Vec<PathBuf>>>,
    roots: Roots,
}

impl<H: DebounceEventHandler> DebounceEventHandler for Follow<H> {
    fn handle_event(&mut self, event: DebounceEventResult) {
        if let (Some(tx), Ok(events)) = (&self.tx, &event) {
            let paths: Vec<PathBuf> = events.iter().map(|e| e.path.clone()).collect();
            let dirs = dirs_to_follow(&paths, &lock(&self.roots));
            if !dirs.is_empty() {
                let _ = tx.send(dirs);
            }
        }
        self.inner.handle_event(event);
    }
}

/// The event paths to watch again: directories (as they are now) inside a
/// recursive root, other than a root itself.
fn dirs_to_follow(paths: &[PathBuf], roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for p in paths {
        let inside = roots.iter().any(|r| p != r && p.starts_with(r));
        if inside && p.is_dir() && !out.contains(p) {
            out.push(p.clone());
        }
    }
    out
}

/// Watch each directory the handler sends. Holds the debouncer only
/// weakly, so dropping the [`Watcher`] drops it; that drops the handler's
/// sender, which ends this loop.
fn follow_dirs(watcher: &Weak<Mutex<Debouncer<RecommendedWatcher>>>, rx: &mpsc::Receiver<Vec<PathBuf>>) {
    for dirs in rx {
        let Some(watcher) = watcher.upgrade() else { return };
        let mut watcher = lock(&watcher);
        for dir in dirs {
            // Gone again already, or unreadable: nothing to follow.
            let _ = watcher.watcher().watch(&dir, RecursiveMode::Recursive);
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_directories_inside_a_recursive_root_are_followed() {
        let tmp = tempdir();
        let root = tmp.join("src");
        std::fs::create_dir_all(root.join("overlays")).unwrap();
        std::fs::write(root.join("lib.rs"), "").unwrap();
        let elsewhere = tmp.join("other");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let got = dirs_to_follow(
            &[
                root.clone(),
                root.join("lib.rs"),
                root.join("overlays"),
                root.join("overlays"),
                root.join("gone"),
                elsewhere,
            ],
            std::slice::from_ref(&root),
        );
        assert_eq!(got, vec![root.join("overlays")]);
    }

    /// Regression (#884): a directory made after the watch started, inside
    /// a recursive root, is watched again, so an edit inside it is seen.
    /// The bare `IN_CREATE` that leaves it unwatched only comes from a
    /// Docker Desktop bind mount edited from the host, which no test can
    /// make. Verified by hand in a Linux container over a host bind mount.
    ///
    /// The test uses the production configuration on every platform: the
    /// follow path on inotify ([`FOLLOWS_NEW_DIRS`]) and the native
    /// recursive watch elsewhere. Forcing the follow path on macOS would
    /// test something production never does, and it fails there: the
    /// follow thread's re-watch restarts the FSEvents stream (see the
    /// module docs), and the edit below lands while no stream is up.
    #[test]
    fn regression_a_directory_created_after_the_watch_is_followed() {
        let tmp = tempdir();
        let root = tmp.join("src");
        std::fs::create_dir_all(&root).unwrap();
        let (tx, rx) = mpsc::channel::<DebounceEventResult>();
        let watcher = new_watcher(Duration::from_millis(50), tx).unwrap();
        watcher.watch(&root, RecursiveMode::Recursive).unwrap();

        let dir = root.join("overlays");
        std::fs::create_dir(&dir).unwrap();
        assert!(wait_for(&rx, |p| p == dir), "the new directory's own event");
        // On inotify the follow thread re-watches it; give that time to land.
        std::thread::sleep(Duration::from_millis(300));
        let file = dir.join("layout.rs");
        std::fs::write(&file, "pub fn f() {}\n").unwrap();
        assert!(wait_for(&rx, |p| p == file), "an edit inside the new directory");
    }

    fn wait_for(rx: &mpsc::Receiver<DebounceEventResult>, want: impl Fn(&Path) -> bool) -> bool {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(Ok(events)) => {
                    // FSEvents reports the canonical path (`/private/var`).
                    if events.iter().any(|e| want(&e.path) || e.path.canonicalize().is_ok_and(|c| want(&c))) {
                        return true;
                    }
                }
                Ok(Err(_)) => {}
                Err(_) => return false,
            }
        }
        false
    }

    fn tempdir() -> PathBuf {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("dev-events-watch-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }
}
