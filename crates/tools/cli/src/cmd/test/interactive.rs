//! `idealyst test --interactive`: the panel on this thread, the run on
//! another, a round per `r`.

use std::io::{IsTerminal, Read, Seek, SeekFrom};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Instant;

use anyhow::{Context, Result};
use dev_events::test_run::TestEvent;
use dev_tui::test_run::{Labels, Pick, RunOptions};

use super::report::Report;
use super::stop;
use super::{finish_round, run_round, Prepared, RunResult, TestBuilds};
use crate::cmd::dev::StderrToLog;

/// The end of a log the panel reads.
const LOG_TAIL: u64 = 256 * 1024;

/// Room for the runner's deepest calls, which have the main thread's when
/// there is no panel.
const RUNNER_STACK: usize = 8 * 1024 * 1024;

/// The variable that asks for the panel, or for plain output.
pub(super) const UI_ENV: &str = "IDEALYST_TEST_UI";

/// Why a panel can't open here.
pub(super) fn why_not() -> Option<&'static str> {
    if !std::io::stdin().is_terminal() {
        Some("stdin is not a terminal")
    } else if !std::io::stdout().is_terminal() {
        Some("stdout is not a terminal")
    } else if std::env::var_os("TERM").is_some_and(|t| t == "dumb") {
        Some("TERM is dumb")
    } else {
        None
    }
}

enum Next {
    Rerun(Vec<Pick>),
    Quit,
}

/// Every round's results, as the run stands.
struct Ran {
    results: Vec<RunResult>,
    code: i32,
    /// Why the last round ran no column.
    error: Option<anyhow::Error>,
}

/// Run with the panel, and once it closes and the run is torn down, print
/// the summary. Returns the exit code.
pub(super) fn run(prepared: &Prepared, report: &Report) -> Result<i32> {
    let stop = stop::global();
    let builds = Mutex::new(TestBuilds::default());
    let queue = report.open_panel();
    stop.set_panel(true);
    // The panel draws on stdout; what the runner's own processes write to
    // stderr goes to the run's log.
    let redirect = report.run_log().map(|log| StderrToLog::install(&log));
    let (send, receive) = mpsc::channel();
    let ran = std::thread::scope(|scope| -> Result<Ran> {
        let runner = std::thread::Builder::new()
            .name("test-runner".into())
            .stack_size(RUNNER_STACK)
            .spawn_scoped(scope, || rounds(prepared, report, &builds, receive))
            .context("starting the runner's thread")?;
        let again = send.clone();
        let shown = dev_tui::test_run::run(
            queue,
            RunOptions {
                labels: Labels::default(),
                color: std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()),
                on_rerun: Arc::new(move |picks| {
                    let _ = again.send(Next::Rerun(picks));
                }),
                read_log: Arc::new(read_tail),
            },
        );
        drop(redirect);
        stop.set_panel(false);
        report.close_panel();
        match shown {
            // The user quit: end whatever is still running.
            Ok(()) => stop.request(),
            // No panel: the round goes on in plain lines.
            Err(e) => note!("plain output: {e}"),
        }
        let _ = send.send(Next::Quit);
        runner.join().map_err(|_| anyhow::anyhow!("the test runner panicked"))
    })?;

    let traces = super::trace_report(&ran.results);
    if !traces.is_empty() {
        report.line(traces);
    }
    if let Some(e) = &ran.error {
        eprintln!("Error: {e:?}");
    }
    if !ran.results.is_empty() {
        report.line(format!("\n{}", super::summarize(&ran.results).0));
    }
    // `process::exit` follows, which drops nothing.
    drop(builds);
    Ok(ran.code)
}

/// The runner: the run, then a round per rerun asked for.
fn rounds(prepared: &Prepared, report: &Report, builds: &Mutex<TestBuilds>, next: mpsc::Receiver<Next>) -> Ran {
    let mut ran = Ran { results: Vec::new(), code: 0, error: None };
    let mut picks: Option<Vec<Pick>> = None;
    for round in 1.. {
        report.set_round(round);
        let started = Instant::now();
        match run_round(prepared, report, picks.as_deref(), Some(builds)) {
            Ok(done) => {
                ran.results = super::rounds::merge(std::mem::take(&mut ran.results), done.results);
                ran.code = finish_round(prepared, report, started, &ran.results, done.after, false);
                ran.error = None;
            }
            Err(e) => {
                report.emit(TestEvent::RunFinished {
                    round,
                    code: 1,
                    ms: started.elapsed().as_millis() as u64,
                    error: Some(format!("{e:#}")),
                });
                ran.code = 1;
                ran.error = Some(e);
            }
        }
        match next.recv() {
            Ok(Next::Rerun(wanted)) if !stop::global().requested() => picks = Some(wanted),
            _ => break,
        }
    }
    ran
}

/// The end of the file at `path`.
fn read_tail(path: &str) -> Result<String, String> {
    let read = || -> std::io::Result<Vec<u8>> {
        let mut file = std::fs::File::open(path)?;
        let length = file.metadata()?.len();
        file.seek(SeekFrom::Start(length.saturating_sub(LOG_TAIL)))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    read().map(|b| String::from_utf8_lossy(&b).into_owned()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_tail_is_the_end_of_the_file_or_why_not() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("log");
        std::fs::write(&path, [vec![b'a'; LOG_TAIL as usize], b"end".to_vec()].concat()).unwrap();
        let text = read_tail(path.to_str().unwrap()).unwrap();
        assert_eq!(text.len(), LOG_TAIL as usize);
        assert!(text.ends_with("aend"));
        assert!(read_tail(dir.path().join("none").to_str().unwrap()).is_err());
    }
}
