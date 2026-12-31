//! A whole-suite process's output, cut into its tests.
//!
//! Under `--test-threads=1` libtest prints `test <name> ... ` at the start of
//! a line, and flushes it, before the test runs. So in the one pipe the
//! suite's stdout and stderr share, everything from that line to the next is
//! the test's. Its status is the one libtest has written to its `--logfile`
//! by then.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::time::Instant;

use dev_events::test_run::{CaseOutcome, TestEvent};

use super::stop::Stop;
use super::report::{copy, drain, panic_message, spawn_piped, Report};
use super::{read_not_applicable, read_test_log, TestStatus};

/// The longest a line starting `test ` is held waiting for its ` ... `.
const LONGEST_START: usize = 4096;

/// Part of a suite's output, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Piece {
    /// A test starts here; the line that says so follows as [`Piece::Output`].
    Start(String),
    Output(Vec<u8>),
}

pub(super) struct SuiteSplitter {
    /// The suite's tests; `None` when they could not be listed, and any
    /// `test <name> ... ` line starts one.
    listed: Option<HashSet<String>>,
    started: HashSet<String>,
    /// A line's start, held until it is known whether it starts a test.
    held: Vec<u8>,
    /// The next byte starts a line, or `held` is the current line so far.
    deciding: bool,
}

impl SuiteSplitter {
    pub fn new(listed: Option<HashSet<String>>) -> Self {
        Self { listed, started: HashSet::new(), held: Vec::new(), deciding: true }
    }

    pub fn push(&mut self, bytes: &[u8]) -> Vec<Piece> {
        let mut out = Vec::new();
        for &byte in bytes {
            if !self.deciding {
                append(&mut out, &[byte]);
                self.deciding = byte == b'\n';
                continue;
            }
            self.held.push(byte);
            let prefix = b"test ";
            let could_start = prefix.starts_with(&self.held[..self.held.len().min(prefix.len())]);
            if could_start && byte != b'\n' && self.held.len() <= LONGEST_START {
                let Some(name) = self.held.strip_suffix(b" ... ").map(|line| line[prefix.len()..].to_vec()) else {
                    continue;
                };
                if let Some(name) = self.start_of(&name) {
                    out.push(Piece::Start(name));
                }
            }
            let held = std::mem::take(&mut self.held);
            append(&mut out, &held);
            self.deciding = byte == b'\n';
        }
        out
    }

    /// What is still held when the process ends.
    pub fn finish(&mut self) -> Vec<Piece> {
        let held = std::mem::take(&mut self.held);
        if held.is_empty() {
            return Vec::new();
        }
        vec![Piece::Output(held)]
    }

    /// The test a `test <head> ... ` line starts, if it starts one.
    fn start_of(&mut self, head: &[u8]) -> Option<String> {
        let head = std::str::from_utf8(head).ok()?;
        let name = head.strip_suffix(" - should panic").unwrap_or(head);
        let known = match &self.listed {
            Some(listed) => listed.contains(name),
            None => !name.contains(' '),
        };
        (known && self.started.insert(name.to_string())).then(|| name.to_string())
    }
}

fn append(out: &mut Vec<Piece>, bytes: &[u8]) {
    match out.last_mut() {
        Some(Piece::Output(last)) => last.extend_from_slice(bytes),
        _ => out.push(Piece::Output(bytes.to_vec())),
    }
}

/// One column's run of the whole suite, as the events need it.
pub(super) struct SuiteRun<'a> {
    pub report: &'a Report,
    pub column: u32,
    pub worker: &'a str,
    /// The column's tests; `None` when they could not be listed.
    pub listed: Option<HashSet<String>>,
    /// The ones planned as skipped or not applicable: they are never started.
    pub skipped: HashSet<String>,
    /// libtest's `--logfile` of this run.
    pub test_log: &'a Path,
    /// Where the suite records its not-applicable tests.
    pub results_file: &'a Path,
    pub stop: &'a Stop,
}

struct Running {
    name: String,
    log: Option<(PathBuf, std::fs::File)>,
    started: Instant,
    /// How many not-applicable records there were before it.
    recorded: usize,
}

impl SuiteRun<'_> {
    /// Run `cmd`, reporting each test as its output arrives and copying all
    /// of it to `to`.
    pub fn run(self, cmd: &mut Command, to: &mut dyn Write) -> std::io::Result<ExitStatus> {
        self.stop.isolate(cmd);
        let (mut child, reader) = spawn_piped(cmd)?;
        let _watched = self.stop.watch(&child);
        let mut splitter = SuiteSplitter::new(self.listed.clone());
        let mut running: Option<Running> = None;
        let status = drain(&mut child, reader, |bytes| {
            self.take(splitter.push(bytes), &mut running, to)
        })?;
        self.take(splitter.finish(), &mut running, to);
        self.end(&mut running);
        Ok(status)
    }

    fn take(&self, pieces: Vec<Piece>, running: &mut Option<Running>, to: &mut dyn Write) {
        for piece in pieces {
            match piece {
                Piece::Start(name) => {
                    self.end(running);
                    if !self.skipped.contains(&name) {
                        *running = Some(self.start(name));
                    }
                }
                Piece::Output(bytes) => {
                    copy(to, &bytes);
                    match running.as_mut().and_then(|r| r.log.as_mut()) {
                        Some((_, file)) => copy(file, &bytes),
                        // Between tests: the run's own log has it.
                        None => self.report.stray(&bytes),
                    }
                }
            }
        }
    }

    fn start(&self, name: String) -> Running {
        let log = self
            .report
            .case_log(self.column, &name)
            .and_then(|path| std::fs::File::create(&path).ok().map(|file| (path, file)));
        self.report.emit(TestEvent::CaseStarted {
            column: self.column,
            case: name.clone(),
            worker: self.worker.to_string(),
            log: log.as_ref().map(|(path, _)| path.display().to_string()),
        });
        let recorded = read_not_applicable(self.results_file).len();
        Running { name, log, started: Instant::now(), recorded }
    }

    fn end(&self, running: &mut Option<Running>) {
        let Some(test) = running.take() else { return };
        let status = read_test_log(self.test_log).into_iter().find(|(n, _)| *n == test.name).map(|(_, s)| s);
        // Ended by the stop: its column says why.
        if status.is_none() && self.stop.requested() {
            return;
        }
        let records = read_not_applicable(self.results_file);
        // The next test may have recorded its own already: match by name.
        let not_applicable = records.iter().skip(test.recorded).find(|(t, _)| records_test(t, &test.name));
        let outcome = match (not_applicable, status) {
            (Some((_, reason)), _) => CaseOutcome::NotApplicable { reason: reason.clone() },
            (None, Some(TestStatus::Ok)) => CaseOutcome::Passed,
            (None, Some(TestStatus::Failed)) => CaseOutcome::Failed {
                message: test
                    .log
                    .as_ref()
                    .and_then(|(path, _)| std::fs::read(path).ok())
                    .and_then(|bytes| panic_message(&String::from_utf8_lossy(&bytes))),
            },
            (None, Some(TestStatus::Ignored)) => CaseOutcome::Ignored { reason: "ignored".into() },
            (None, None) => CaseOutcome::Error { message: "the suite ended before this test finished".into() },
        };
        self.report.emit(TestEvent::CaseFinished {
            column: self.column,
            case: test.name,
            worker: self.worker.to_string(),
            outcome,
            ms: test.started.elapsed().as_millis() as u64,
        });
    }
}

/// Whether a not-applicable record's test name is `case`: the record names
/// the test's function, libtest's name may carry modules before it and
/// markers after it.
pub(super) fn records_test(record: &str, case: &str) -> bool {
    let shown = robot_test::display_name(case);
    case == record
        || case.starts_with(&format!("{record}::"))
        || shown.ends_with(&format!("::{record}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pieces with neighbouring output joined, so cuts made at different
    /// byte boundaries compare equal.
    fn joined(pieces: Vec<Piece>) -> Vec<Piece> {
        let mut out: Vec<Piece> = Vec::new();
        for piece in pieces {
            match piece {
                Piece::Output(bytes) => append(&mut out, &bytes),
                start => out.push(start),
            }
        }
        out
    }

    fn names(names: &[&str]) -> Option<HashSet<String>> {
        Some(names.iter().map(|n| n.to_string()).collect())
    }

    fn cut(listed: Option<HashSet<String>>, chunks: &[&[u8]]) -> Vec<Piece> {
        let mut splitter = SuiteSplitter::new(listed);
        let mut pieces: Vec<Piece> = chunks.iter().flat_map(|c| splitter.push(c)).collect();
        pieces.extend(splitter.finish());
        joined(pieces)
    }

    fn starts(pieces: &[Piece]) -> Vec<&str> {
        pieces
            .iter()
            .filter_map(|p| match p {
                Piece::Start(n) => Some(n.as_str()),
                _ => None,
            })
            .collect()
    }

    fn bytes_of(pieces: &[Piece]) -> Vec<u8> {
        pieces
            .iter()
            .filter_map(|p| match p {
                Piece::Output(b) => Some(b.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    }

    const SUITE: &[u8] = b"\nrunning 4 tests\n\
test adds ... printed test refunds ... in the middle\n\
and no newline at the endok\n\
test empties - should panic ... \nthread 'empties' panicked at a.rs:1:1:\nboom\nok\n\
test later ... ignored, not yet\n\
test refunds ... starts, then the process dies";

    #[test]
    fn a_suite_is_cut_the_same_however_its_bytes_arrive() {
        let listed = names(&["adds", "empties", "later", "refunds"]);
        let whole = cut(listed.clone(), &[SUITE]);
        assert_eq!(starts(&whole), ["adds", "empties", "later", "refunds"]);
        assert_eq!(bytes_of(&whole), SUITE, "nothing is lost or repeated");
        // `test refunds ... ` in the middle of a line stays `adds`'s.
        let Piece::Output(adds) = &whole[2] else { panic!("{whole:?}") };
        assert!(String::from_utf8_lossy(adds).contains("test refunds ... in the middle"), "{whole:?}");
        for at in 0..=SUITE.len() {
            assert_eq!(cut(listed.clone(), &[&SUITE[..at], &SUITE[at..]]), whole, "split at {at}");
        }
        let single: Vec<&[u8]> = SUITE.chunks(1).collect();
        assert_eq!(cut(listed, &single), whole);
    }

    #[test]
    fn only_a_listed_test_that_has_not_started_starts_one() {
        let out = b"test adds ... ok\ntest adds ... again\ntest stranger ... \ntest result: ok.\n";
        assert_eq!(starts(&cut(names(&["adds"]), &[out])), ["adds"]);
        assert_eq!(starts(&cut(None, &[out])), ["adds", "stranger"], "with no list, any line starts one");
    }

    /// A suite that dies in its second test: the first keeps its result, the
    /// second is an error, and each has its own log.
    #[cfg(unix)]
    #[test]
    fn a_suite_s_tests_are_reported_as_they_run() {
        use dev_events::{DevEvent, Queue, Reporter};

        let root = tempfile::tempdir().unwrap();
        let test_log = root.path().join("log");
        let results = root.path().join("results");
        let reporter = Reporter::new();
        let queue = Queue::new();
        reporter.add_sink(std::sync::Arc::new(queue.clone()));
        let report = Report::capturing(reporter, root.path()).unwrap();
        let script = format!(
            "printf 'test fails ... '; printf \"thread 'fails' panicked at a.rs:7:1:\\nboom\\n\" >&2; \
             echo 'failed fails' >> {log}; echo FAILED; printf 'test skip ... '; echo ignored; \
             printf 'test dies ... '; echo output of dies; exit 3",
            log = test_log.display()
        );
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(script);
        let mut copied = Vec::new();
        let status = SuiteRun {
            stop: &Stop::new(),
            report: &report,
            column: 0,
            worker: "web",
            listed: names(&["fails", "skip", "dies"]),
            skipped: ["skip".to_string()].into(),
            test_log: &test_log,
            results_file: &results,
        }
        .run(&mut cmd, &mut copied)
        .unwrap();
        assert_eq!(status.code(), Some(3));
        let copied = String::from_utf8(copied).unwrap();
        assert!(copied.contains("boom") && copied.contains("output of dies"), "{copied}");

        let mut seen = Vec::new();
        let mut logs = Vec::new();
        for envelope in queue.drain() {
            match envelope.event {
                DevEvent::Test { event: TestEvent::CaseStarted { case, log, .. } } => {
                    seen.push(format!("start {case}"));
                    logs.push(log.unwrap());
                }
                DevEvent::Test { event: TestEvent::CaseFinished { case, outcome, .. } } => {
                    seen.push(format!("end {case} {outcome:?}"));
                }
                _ => {}
            }
        }
        assert_eq!(
            seen,
            [
                "start fails".to_string(),
                format!("end fails {:?}", CaseOutcome::Failed { message: Some("boom (a.rs:7)".into()) }),
                "start dies".to_string(),
                format!(
                    "end dies {:?}",
                    CaseOutcome::Error { message: "the suite ended before this test finished".into() }
                ),
            ],
            "a test planned as skipped is never started"
        );
        let dies = std::fs::read_to_string(&logs[1]).unwrap();
        assert!(dies.contains("output of dies") && !dies.contains("boom"), "{dies}");
    }

    #[test]
    fn a_record_names_a_test_by_its_function() {
        for case in ["pays", "pays::idea_suites_smoke", "flows::pays::robot_only_web"] {
            assert!(records_test("pays", case), "{case}");
        }
        assert!(!records_test("pays", "repays"));
    }
}
