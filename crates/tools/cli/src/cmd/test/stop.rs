//! Stopping a run: Ctrl-C, SIGINT, or `q` in the panel.
//!
//! [`Stop::request`] sets a flag every wait of the runner reads
//! ([`Stop::check`]) and ends the processes the run is blocked on
//! ([`Stop::watch`]: cargo, `--before` hooks, test processes). The run then
//! unwinds as it does after any error, so the same `Drop`s stop its apps,
//! browsers and servers, and `--after` runs. Without this, Ctrl-C ends the
//! runner and leaves `idealyst dev`, which leads its own process group,
//! running with the `test` session key.
//!
//! On Windows there are no process groups to signal: the tests in progress
//! finish first.

use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use anyhow::Result;

/// What a column the stop cut short says.
pub(super) const STOPPED: &str = "stopped before it finished";

/// The exit code of a run stopped before it finished.
pub(super) const EXIT_CODE: i32 = 130;

pub(crate) struct Stop {
    requested: AtomicBool,
    /// Watched children lead process groups of their own and read no
    /// terminal: set while the panel is open.
    grouped: AtomicBool,
    /// The panel is open: a signal closes it first.
    panel: AtomicBool,
    children: Mutex<Vec<Watched>>,
}

#[derive(Clone, Copy)]
struct Watched {
    pid: u32,
    /// Ended by the first request. The rest (apps, servers) are torn down by
    /// the run's unwinding, and only a second signal kills them.
    on_request: bool,
}

/// The process's own, which its signal handler requests.
pub(super) fn global() -> &'static Stop {
    static STOP: Stop = Stop::new();
    &STOP
}

impl Stop {
    pub const fn new() -> Self {
        Self {
            requested: AtomicBool::new(false),
            grouped: AtomicBool::new(false),
            panel: AtomicBool::new(false),
            children: Mutex::new(Vec::new()),
        }
    }

    pub fn request(&self) {
        self.requested.store(true, Ordering::SeqCst);
        for child in self.watched().iter().filter(|c| c.on_request) {
            signal(child.pid, Signal::Term);
        }
    }

    /// Kill every process the run holds.
    pub fn kill(&self) {
        self.requested.store(true, Ordering::SeqCst);
        for child in self.watched().iter() {
            signal(child.pid, Signal::Kill);
        }
    }

    pub fn requested(&self) -> bool {
        self.requested.load(Ordering::SeqCst)
    }

    /// An error once a stop is requested.
    pub fn check(&self) -> Result<()> {
        anyhow::ensure!(!self.requested(), STOPPED);
        Ok(())
    }

    /// The panel opened (`true`) or closed.
    pub fn set_panel(&self, open: bool) {
        self.panel.store(open, Ordering::SeqCst);
        self.grouped.store(open, Ordering::SeqCst);
    }

    /// Set `cmd` up as a child of this run. With the panel open it leads its
    /// own process group and reads nothing: the terminal is the panel's.
    pub fn isolate(&self, cmd: &mut Command) {
        if !self.grouped.load(Ordering::SeqCst) {
            return;
        }
        cmd.stdin(std::process::Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
    }

    /// End `child` when a stop is requested, for as long as the guard lives.
    pub fn watch(&self, child: &Child) -> Guard<'_> {
        self.add(child.id(), true);
        // Spawned as the request was made: it was not in the list to signal.
        if self.requested() {
            signal(child.id(), Signal::Term);
        }
        Guard { stop: self, pid: child.id() }
    }

    /// A process the run tears down itself, killed only by a second signal.
    /// [`Stop::forget`] it once it is reaped.
    pub fn hold(&self, pid: u32) {
        self.add(pid, false);
    }

    pub fn forget(&self, pid: u32) {
        self.watched().retain(|c| c.pid != pid);
    }

    fn add(&self, pid: u32, on_request: bool) {
        self.watched().push(Watched { pid, on_request });
    }

    fn watched(&self) -> std::sync::MutexGuard<'_, Vec<Watched>> {
        self.children.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// A watched child ([`Stop::watch`]).
pub(crate) struct Guard<'a> {
    stop: &'a Stop,
    pid: u32,
}

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        self.stop.forget(self.pid);
    }
}

#[derive(Clone, Copy)]
enum Signal {
    Term,
    Kill,
}

/// Signal `pid`, with its group when it leads one.
fn signal(pid: u32, signal: Signal) {
    #[cfg(unix)]
    {
        let pid = pid as libc::pid_t;
        let signal = match signal {
            Signal::Term => libc::SIGTERM,
            Signal::Kill => libc::SIGKILL,
        };
        // SAFETY: signalling a child of this process that has not been
        // reaped: its pid cannot have been reused.
        unsafe {
            if libc::getpgid(pid) == pid {
                libc::killpg(pid, signal);
            } else {
                libc::kill(pid, signal);
            }
        }
    }
    #[cfg(not(unix))]
    let _ = (pid, signal);
}

/// Handle SIGINT and SIGTERM for the run: the first closes the panel or
/// requests a stop, one after a request kills what the run holds and exits.
pub(super) fn install() -> Result<()> {
    ctrlc::set_handler(|| {
        let stop = global();
        if stop.requested() {
            stop.kill();
            std::process::exit(EXIT_CODE);
        }
        if stop.panel.load(Ordering::SeqCst) {
            // The panel returns, and the run requests the stop.
            dev_tui::request_quit();
        } else {
            note!("stopping… (Ctrl-C again to kill)");
            stop.request();
        }
    })
    .map_err(|e| anyhow::anyhow!("installing the Ctrl-C handler: {e}"))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt;
    use std::time::{Duration, Instant};

    fn ended_within(child: &mut Child, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline {
            if child.try_wait().unwrap().is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = child.kill();
        false
    }

    #[test]
    fn a_request_ends_a_watched_child_and_a_group_it_leads() {
        for grouped in [false, true] {
            let stop = Stop::new();
            let mut cmd = Command::new("sleep");
            cmd.arg("60");
            if grouped {
                cmd.process_group(0);
            }
            let mut child = cmd.spawn().unwrap();
            let _guard = stop.watch(&child);
            assert!(stop.check().is_ok());
            stop.request();
            assert_eq!(stop.check().unwrap_err().to_string(), STOPPED);
            assert!(ended_within(&mut child, Duration::from_secs(2)), "grouped: {grouped}");
        }
    }

    #[test]
    fn a_child_spawned_after_the_request_is_ended_too() {
        let stop = Stop::new();
        stop.request();
        let mut child = Command::new("sleep").arg("60").spawn().unwrap();
        let _guard = stop.watch(&child);
        assert!(ended_within(&mut child, Duration::from_secs(2)));
    }

    /// Each wait of the runner gives up within two seconds of a request.
    #[test]
    fn every_wait_gives_up_after_a_request() {
        use super::super::{
            wait_for_initial_build, wait_for_registration, wait_for_session_web_server, wait_for_web_server,
            wait_until_ready, workers::WorkerTemplate, Launched,
        };
        let dir = tempfile::tempdir().unwrap();
        // Bound and never accepting: a port that answers nothing.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        let stop: &'static Stop = Box::leak(Box::new(Stop::new()));
        let requester = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            stop.request();
        });
        let long = Duration::from_secs(600);
        let launched = || Launched { platform: "web", child: None, log: None, stop };
        let gives_up = |what: &str, wait: &dyn Fn() -> bool| {
            let started = Instant::now();
            assert!(wait(), "{what}");
            assert!(started.elapsed() < Duration::from_secs(2), "{what}: {:?}", started.elapsed());
        };
        gives_up("ready", &|| wait_until_ready(addr, long, stop).is_err());
        gives_up("registration", &|| {
            wait_for_registration(dir.path(), &[], &[], launched(), long).is_err()
        });
        gives_up("web server", &|| !wait_for_web_server(port, long, stop));
        gives_up("session web server", &|| wait_for_session_web_server(port, long, launched()).is_err());
        gives_up("build", &|| wait_for_initial_build(&dir.path().join("none"), launched()).is_err());
        gives_up("template", &|| WorkerTemplate::read(dir.path(), long, stop).is_err());
        requester.join().unwrap();
    }

    #[test]
    fn a_held_process_outlives_a_request_and_not_a_kill() {
        let stop = Stop::new();
        let mut child = Command::new("sleep").arg("60").spawn().unwrap();
        stop.hold(child.id());
        stop.request();
        std::thread::sleep(Duration::from_millis(100));
        assert!(child.try_wait().unwrap().is_none(), "the run's unwinding stops it");
        stop.kill();
        assert!(ended_within(&mut child, Duration::from_secs(2)));
        stop.forget(child.id());
    }
}
