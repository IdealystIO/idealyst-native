//! What a run reports as `dev_events::DevEvent::Test`, its log folder, and
//! running a child whose output the run captures.
//!
//! A run captures its children's output only when something reads the events
//! (`--events-file`). Otherwise every child inherits stdio and the run's
//! events go to the plain sink, which prints none of them.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use dev_events::test_run::{ColumnOutcome, TestEvent, TestStage, WorkerState};
use dev_events::{DevEvent, JsonLines, PlainLines, Queue, Reporter, Sink, Verbosity};

use super::stop::{self, Stop, STOPPED};
use super::{Outcome, RunResult};

/// How long a captured child's output is still read after it exits. A hook
/// that leaves a service running (`server &`) hands it the pipe, which then
/// never closes.
const DRAIN_AFTER_EXIT: Duration = Duration::from_millis(500);

/// The log folder's file for every event and stray output line.
const RUN_LOG: &str = "run.log";

pub(super) struct Report {
    reporter: Reporter,
    logs: Option<LogDir>,
    round: AtomicU32,
    /// The sinks kept whether the panel is open or not.
    kept: Vec<Arc<dyn Sink>>,
    /// The panel has the terminal: nothing is written to it.
    quiet: AtomicBool,
}

/// Removed when dropped, unless [`Report::finish`] or a run that got as far
/// as starting says to keep it.
struct LogDir {
    path: PathBuf,
    keep: AtomicBool,
}

impl Drop for LogDir {
    fn drop(&mut self) {
        if !self.keep.load(Ordering::SeqCst) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

impl Report {
    /// The process's reporter as it is, capturing nothing.
    pub fn plain() -> Self {
        Self {
            reporter: dev_events::global(),
            logs: None,
            round: AtomicU32::new(1),
            kept: Vec::new(),
            quiet: AtomicBool::new(false),
        }
    }

    /// Capturing, when `events_file` is named or the run has a panel: the
    /// plain lines as before, a `run.log` in a log folder of the run's own,
    /// and every event as a JSON line in the file.
    pub fn new(events_file: Option<&Path>, panel: bool) -> Result<Self> {
        if events_file.is_none() && !panel {
            return Ok(Self::plain());
        }
        let json = events_file
            .map(|path| JsonLines::file(path).with_context(|| format!("creating {}", path.display())))
            .transpose()?;
        let mut report = Self::capturing(dev_events::global(), &std::env::temp_dir())?;
        report.kept.push(report.run_log_sink()?);
        if let Some(json) = json {
            report.kept.push(Arc::new(json));
        }
        report.close_panel();
        Ok(report)
    }

    /// Hand the terminal to the panel: the run's events go to the returned
    /// queue in place of the plain lines.
    pub fn open_panel(&self) -> Queue {
        let queue = Queue::new();
        self.quiet.store(true, Ordering::SeqCst);
        self.set_sinks(Arc::new(queue.clone()));
        queue
    }

    /// Print plain lines again.
    pub fn close_panel(&self) {
        self.quiet.store(false, Ordering::SeqCst);
        self.set_sinks(Arc::new(PlainLines::stderr()));
    }

    fn set_sinks(&self, terminal: Arc<dyn Sink>) {
        let mut sinks = vec![terminal];
        sinks.extend(self.kept.iter().cloned());
        self.reporter.set_sinks(sinks);
    }

    /// Stdout for what a suite prints; nothing while the panel is open.
    pub fn stdout(&self) -> Box<dyn Write + '_> {
        Box::new(Terminal(self))
    }

    pub fn set_round(&self, round: u32) {
        self.round.store(round, Ordering::SeqCst);
    }

    /// A capturing report on `reporter`, whose log folder goes in `root`.
    /// Its sinks are the caller's.
    pub fn capturing(reporter: Reporter, root: &Path) -> Result<Self> {
        let path = root.join(format!("idealyst-test-{}", std::process::id()));
        // A crashed run that had this pid may have left it.
        let _ = std::fs::remove_dir_all(&path);
        create_private_dir(&path).with_context(|| format!("creating {}", path.display()))?;
        Ok(Self {
            reporter,
            logs: Some(LogDir { path, keep: AtomicBool::new(false) }),
            round: AtomicU32::new(1),
            kept: Vec::new(),
            quiet: AtomicBool::new(false),
        })
    }

    fn run_log_sink(&self) -> Result<Arc<dyn Sink>> {
        let path = self.run_log().expect("only asked of a capturing report");
        // Appending: [`Report::stray`] writes the same file.
        let file = append_to(&path).with_context(|| format!("creating {}", path.display()))?;
        Ok(Arc::new(PlainLines::new(file, Verbosity::Verbose)))
    }

    /// Output that is no test's and already reached the terminal: into the
    /// run's log only.
    pub fn stray(&self, bytes: &[u8]) {
        if let Some(mut file) = self.run_log().and_then(|path| append_to(&path).ok()) {
            copy(&mut file, bytes);
        }
    }

    pub fn capture(&self) -> bool {
        self.logs.is_some()
    }

    pub fn run_log(&self) -> Option<PathBuf> {
        self.logs.as_ref().map(|l| l.path.join(RUN_LOG))
    }

    pub fn round(&self) -> u32 {
        self.round.load(Ordering::SeqCst)
    }

    pub fn emit(&self, event: TestEvent) {
        // The first event says the run has started: from here its logs are
        // worth keeping.
        if let Some(logs) = &self.logs {
            logs.keep.store(true, Ordering::SeqCst);
        }
        self.reporter.emit(DevEvent::Test { event });
    }

    /// A line a child printed, that reached the runner some other way than
    /// its pipe.
    pub fn child_line(&self, source: &str, line: &str) {
        self.reporter.output(source, line);
    }

    /// A raw line of the runner's own (the plan, the summary).
    pub fn line(&self, text: impl Into<String>) {
        self.reporter.output("test", text);
    }

    pub fn worker(&self, worker: &str, state: WorkerState, column: Option<u32>) {
        self.emit(TestEvent::WorkerChanged { worker: worker.to_string(), state, column });
    }

    /// A worker that exists for as long as the returned value.
    pub fn worker_scope(&self, name: String) -> Worker<'_> {
        self.worker(&name, WorkerState::Starting, None);
        Worker { report: self, name }
    }

    pub fn column_finished(&self, result: &RunResult) {
        let outcome = match &result.outcome {
            Outcome::Passed => ColumnOutcome::Passed,
            Outcome::Failed(_) => ColumnOutcome::Failed,
            Outcome::Error(message) if message == STOPPED => ColumnOutcome::Stopped,
            Outcome::Error(message) => ColumnOutcome::Error { message: message.clone() },
            Outcome::Skipped(reason) => ColumnOutcome::Skipped { reason: reason.clone() },
        };
        self.emit(TestEvent::ColumnFinished { column: result.column, outcome });
    }

    /// Start a stage. It ends as failed unless [`Stage::done`] is called.
    pub fn stage(&self, stage: TestStage, on: Option<&str>, log: Option<&Path>) -> Stage<'_> {
        let on = on.map(str::to_string);
        self.emit(TestEvent::StageStarted {
            stage,
            on: on.clone(),
            log: log.map(|p| p.display().to_string()),
        });
        Stage { report: self, stage, on, started: Instant::now(), ok: false }
    }

    /// Where `test`'s output goes in `column`; `None` when not capturing.
    pub fn case_log(&self, column: u32, test: &str) -> Option<PathBuf> {
        let dir = self.logs.as_ref()?.path.join(format!("r{}-c{column}", self.round()));
        create_private_dir(&dir).ok()?;
        Some(dir.join(format!("{}.log", super::workers::sanitize(test))))
    }

    /// Run `cmd` to its end. Capturing, its lines become `Output` events of
    /// `source`; otherwise it inherits stdio.
    pub fn status(&self, cmd: &mut Command, source: &str) -> std::io::Result<ExitStatus> {
        self.run_status(cmd, source, None)
    }

    /// [`Report::status`] of a child a stop ends.
    pub fn status_watched(&self, cmd: &mut Command, source: &str, stop: &Stop) -> std::io::Result<ExitStatus> {
        self.run_status(cmd, source, Some(stop))
    }

    fn run_status(&self, cmd: &mut Command, source: &str, stop: Option<&Stop>) -> std::io::Result<ExitStatus> {
        stop::global().isolate(cmd);
        if !self.capture() {
            let mut child = cmd.spawn()?;
            let _watched = stop.map(|s| s.watch(&child));
            return child.wait();
        }
        let (mut child, reader) = spawn_piped(cmd)?;
        let _watched = stop.map(|s| s.watch(&child));
        let mut lines = Lines::default();
        let status = drain(&mut child, reader, |bytes| {
            lines.push(bytes, |line| self.reporter.output(source, line))
        })?;
        lines.finish(|line| self.reporter.output(source, line));
        Ok(status)
    }

    /// Run `cmd`, which a stop ends, for its stdout. Its stderr is
    /// inherited, or, capturing, becomes `Output` events of `source`.
    pub fn output_watched(&self, cmd: &mut Command, source: &str, stop: &Stop) -> std::io::Result<Output> {
        stop::global().isolate(cmd);
        cmd.stdin(Stdio::null()).stdout(Stdio::piped());
        if !self.capture() {
            let child = cmd.stderr(Stdio::inherit()).spawn()?;
            let _watched = stop.watch(&child);
            return child.wait_with_output();
        }
        let mut child = cmd.stderr(Stdio::piped()).spawn()?;
        let _watched = stop.watch(&child);
        let mut stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take().expect("piped");
        // cargo alone holds these two, so both reach their end with it.
        let read = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            stdout.read_to_end(&mut bytes).map(|_| bytes)
        });
        let status = drain(&mut child, stderr, {
            let mut lines = Lines::default();
            move |bytes| lines.push(bytes, |line| self.reporter.output(source, line))
        })?;
        let stdout = read.join().map_err(|_| std::io::Error::other("reading the child's stdout"))??;
        Ok(Output { status, stdout, stderr: Vec::new() })
    }

    /// Start a child that outlives the call (an app). Capturing, its lines
    /// become `Output` events of `source`.
    pub fn spawn(&self, cmd: &mut Command, source: &str) -> std::io::Result<Child> {
        if !self.capture() {
            return cmd.spawn();
        }
        let (child, mut reader) = spawn_piped(cmd)?;
        let (reporter, source) = (self.reporter.clone(), source.to_string());
        std::thread::spawn(move || {
            let mut lines = Lines::default();
            let mut buf = [0u8; 8192];
            while let Ok(n @ 1..) = reader.read(&mut buf) {
                lines.push(&buf[..n], |line| reporter.output(source.as_str(), line));
            }
            lines.finish(|line| reporter.output(source.as_str(), line));
        });
        Ok(child)
    }

    /// The run is over with `code`: its logs are deleted when it passed, else
    /// kept and named.
    pub fn finish(&self, code: i32) {
        let Some(logs) = &self.logs else { return };
        if code == 0 {
            logs.keep.store(false, Ordering::SeqCst);
        } else {
            logs.keep.store(true, Ordering::SeqCst);
            self.line(format!("[test] logs: {}", logs.path.display()));
        }
    }
}

/// Stdout, unless the panel has the terminal ([`Report::stdout`]).
struct Terminal<'a>(&'a Report);

impl Write for Terminal<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.0.quiet.load(Ordering::SeqCst) {
            return Ok(buf.len());
        }
        std::io::stdout().write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        std::io::stdout().flush()
    }
}

/// A live worker ([`Report::worker_scope`]).
pub(super) struct Worker<'a> {
    report: &'a Report,
    name: String,
}

impl Worker<'_> {
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl Drop for Worker<'_> {
    fn drop(&mut self) {
        self.report.worker(&self.name, WorkerState::Stopped, None);
    }
}

/// A stage in progress ([`Report::stage`]).
pub(super) struct Stage<'a> {
    report: &'a Report,
    stage: TestStage,
    on: Option<String>,
    started: Instant,
    ok: bool,
}

impl Stage<'_> {
    pub fn done(mut self) {
        self.ok = true;
    }
}

impl Drop for Stage<'_> {
    fn drop(&mut self) {
        self.report.emit(TestEvent::StageFinished {
            stage: self.stage,
            on: self.on.take(),
            ok: self.ok,
            ms: self.started.elapsed().as_millis() as u64,
        });
    }
}

fn append_to(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new().create(true).append(true).open(path)
}

/// A directory only its owner reads: test and hook output can hold secrets.
fn create_private_dir(path: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

/// Spawn `cmd` with stdout and stderr in one pipe, and the pipe's read end.
pub(super) fn spawn_piped(cmd: &mut Command) -> std::io::Result<(Child, std::io::PipeReader)> {
    let (reader, writer) = std::io::pipe()?;
    cmd.stdout(writer.try_clone()?).stderr(writer);
    let child = cmd.spawn();
    // `cmd` holds the write ends until it is given others: the reader would
    // never see the pipe close.
    cmd.stdout(Stdio::null()).stderr(Stdio::null());
    Ok((child?, reader))
}

/// Hand `reader`'s bytes to `on_bytes` until it closes, or until
/// [`DRAIN_AFTER_EXIT`] after `child` exits; returns the child's status.
/// The pipe is read to its end either way, so a process left holding it can
/// still write.
pub(super) fn drain(
    child: &mut Child,
    mut reader: impl Read + Send + 'static,
    mut on_bytes: impl FnMut(&[u8]),
) -> std::io::Result<ExitStatus> {
    let (send, receive) = mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let _ = send.send(buf[..n].to_vec());
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
    });
    let mut exited: Option<Instant> = None;
    loop {
        if exited.is_none() && child.try_wait()?.is_some() {
            exited = Some(Instant::now());
        }
        if exited.is_some_and(|at| at.elapsed() >= DRAIN_AFTER_EXIT) {
            break;
        }
        match receive.recv_timeout(Duration::from_millis(50)) {
            Ok(bytes) => on_bytes(&bytes),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    child.wait()
}

/// Bytes cut into lines.
#[derive(Default)]
struct Lines(Vec<u8>);

impl Lines {
    fn push(&mut self, bytes: &[u8], mut line: impl FnMut(String)) {
        for byte in bytes {
            if *byte == b'\n' {
                line(text_of(&self.0));
                self.0.clear();
            } else {
                self.0.push(*byte);
            }
        }
    }

    fn finish(&mut self, mut line: impl FnMut(String)) {
        if !self.0.is_empty() {
            line(text_of(&self.0));
            self.0.clear();
        }
    }
}

fn text_of(line: &[u8]) -> String {
    String::from_utf8_lossy(line).trim_end_matches('\r').to_string()
}

/// The errors in cargo's `--message-format=json` output. With that format
/// cargo puts the compiler's diagnostics on stdout, not stderr.
pub(super) fn compiler_errors(messages: &str) -> Vec<String> {
    messages
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|v| v["reason"] == "compiler-message" && v["message"]["level"] == "error")
        .filter_map(|v| v["message"]["rendered"].as_str().map(str::to_string))
        .collect()
}

/// A failed test's first panic: the message line after ` panicked at `, with
/// the `file:line` it names.
pub(super) fn panic_message(output: &str) -> Option<String> {
    let mut lines = output.lines();
    while let Some(line) = lines.next() {
        let Some((_, at)) = line.split_once(" panicked at ") else { continue };
        let message = lines.next()?.trim();
        let at = at.trim_end_matches(':');
        let at = match at.rsplit_once(':') {
            Some((head, column)) if column.parse::<u32>().is_ok() => head,
            _ => at,
        };
        return Some(format!("{message} ({at})"));
    }
    None
}

/// Write `bytes` to `to`, flushed: a copy of live output must not lag.
pub(super) fn copy(to: &mut dyn Write, bytes: &[u8]) {
    // A closed stdout must not end the run.
    let _ = to.write_all(bytes);
    let _ = to.flush();
}

#[cfg(test)]
mod tests {
    use super::*;
    use dev_events::Queue;

    #[test]
    fn a_panic_message_names_its_file_and_line() {
        let with_id = "thread 'pays' (8813) panicked at tests/robot.rs:41:5:\nexpected 1 row\nnote: run with\n";
        let without = "thread 'pays' panicked at tests/robot.rs:41:5:\nexpected 1 row\n";
        for output in [with_id, without] {
            assert_eq!(panic_message(output).as_deref(), Some("expected 1 row (tests/robot.rs:41)"), "{output}");
        }
        assert_eq!(panic_message("test pays ... FAILED\n"), None);
        assert_eq!(panic_message("thread 'x' panicked at src/a.rs:1:1:"), None, "no message line");
    }

    /// The runner's lines are events now; a plain terminal gets the same text.
    #[test]
    fn the_runner_s_lines_render_as_they_did() {
        let note = DevEvent::Log { source: super::super::note_tag(), line: "launching web app…".into() };
        assert_eq!(dev_events::plain::render(&note).as_deref(), Some("[test] launching web app…"));
        let summary = "\n[test] results:\n  PASS   web\n";
        let line = DevEvent::Output { source: "test".into(), line: summary.into(), target: None };
        assert_eq!(dev_events::plain::render(&line).as_deref(), Some(summary));
    }

    #[test]
    fn only_cargo_s_errors_are_kept() {
        let messages = concat!(
            r#"{"reason":"compiler-message","message":{"level":"warning","rendered":"warning: unused\n"}}"#,
            "\n",
            r#"{"reason":"compiler-message","message":{"level":"error","rendered":"error[E0308]: mismatched types\n"}}"#,
            "\n",
            r#"{"reason":"build-finished","success":false}"#,
        );
        assert_eq!(compiler_errors(messages), ["error[E0308]: mismatched types\n"]);
    }

    fn captured(queue: &Queue) -> Vec<(String, String)> {
        queue
            .drain()
            .into_iter()
            .filter_map(|e| match e.event {
                DevEvent::Output { source, line, .. } => Some((source, line)),
                _ => None,
            })
            .collect()
    }

    /// A hook that leaves a process running hands it the captured pipe: the
    /// run must go on when the hook exits, not when that process does.
    #[cfg(unix)]
    #[test]
    fn a_captured_hook_that_leaves_a_process_running_does_not_hang_the_run() {
        let root = tempfile::tempdir().unwrap();
        let reporter = Reporter::new();
        let queue = Queue::new();
        reporter.add_sink(Arc::new(queue.clone()));
        let report = Report::capturing(reporter, root.path()).unwrap();
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg("echo one; echo two >&2; printf three; sleep 5 &");
        let started = Instant::now();
        assert!(report.status(&mut cmd, "hook").unwrap().success());
        assert!(started.elapsed() < Duration::from_secs(4), "waited for the background process");
        let lines = captured(&queue);
        let text: Vec<&str> = lines.iter().map(|(_, l)| l.as_str()).collect();
        assert_eq!(text, ["one", "two", "three"]);
        assert!(lines.iter().all(|(s, _)| s == "hook"));
    }

    #[test]
    fn the_log_folder_is_private_and_kept_only_for_a_failed_run() {
        let root = tempfile::tempdir().unwrap();
        for (code, kept) in [(0, false), (1, true)] {
            let report = Report::capturing(Reporter::new(), root.path()).unwrap();
            let log = report.case_log(2, "pays::idea_suites_smoke").unwrap();
            assert!(log.ends_with("r1-c2/pays--idea_suites_smoke.log"), "{}", log.display());
            let dir = report.logs.as_ref().unwrap().path.clone();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
            }
            report.finish(code);
            drop(report);
            assert_eq!(dir.exists(), kept, "exit code {code}");
        }
    }
}
