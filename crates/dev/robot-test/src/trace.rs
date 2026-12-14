//! The per-call timing trace, on with `IDEALYST_ROBOT_TRACE=<dir>`.
//!
//! Every bridge call a test makes ([`RobotClient::call`](crate::RobotClient::call)),
//! every poll sleep (50 ms) between a waiting action's or
//! assertion's attempts, and every long-press hold is written as one JSON
//! line to `<dir>/<test>.jsonl`, one file per test. The last line is the
//! test's summary: where its wall time went.
//!
//! ```text
//! {"at_ms":0.4,"call":"find_element","target":"{\"test_id\":\"inc\"}","rt_ms":21.3,"outcome":"ok","wait":"test_id(\"inc\").click","attempt":1}
//! {"at_ms":21.8,"sleep":"poll","ms":50.1,"wait":"test_id(\"inc\").click","after":"not_yet"}
//! {"at_ms":72.0,"call":"find_element",…,"attempt":2}
//! {"summary":{"test":"…","outcome":"passed","total_ms":…,"calls":…,"retries":…,"round_trip_ms":…,"poll_ms":…,"hold_ms":…,"other_sleep_ms":…,"host_ms":…}}
//! ```
//!
//! - A call's `outcome` is what the bridge said: `ok`, `busy` (the app did
//!   not answer in time, or the relay had no app), `error` (the app
//!   answered with an error, or the connection failed). A look that found
//!   nothing yet is an `ok` call; the `poll` line after it says `not_yet`.
//! - `wait` and `attempt` name the waiting action or assertion a call or
//!   poll belongs to; `attempt` above 1 is a retry. A call outside any wait
//!   has neither.
//! - `target` is the call's `element_id`, else its arguments (cut to
//!   [`TARGET_MAX`] bytes).
//! - In the summary, `host_ms` is what is left of `total_ms` after round
//!   trips and sleeps: the test's own work between calls (and fixture or
//!   harness work that makes no call).
//!
//! The tracer is process-wide, so a second connection a test opens
//! ([`App::connect_project`](crate::App::connect_project)) is traced into the same file. One test
//! runs at a time against the shared app (the harness serializes them), so
//! there is one current test. Off, every hook is a load of an empty
//! `OnceLock` and nothing else.

use serde_json::{json, Value};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The environment variable naming the directory traces are written to.
pub const TRACE_ENV: &str = "IDEALYST_ROBOT_TRACE";

/// The longest `target` a call line carries, in bytes.
const TARGET_MAX: usize = 160;

struct State {
    dir: PathBuf,
    test: Option<TestTrace>,
}

struct TestTrace {
    name: String,
    file: Option<BufWriter<File>>,
    start: Instant,
    /// The waits in progress, innermost last: `(desc, attempt)`.
    waits: Vec<(String, u32)>,
    calls: u64,
    retries: u64,
    round_trip: Duration,
    poll: Duration,
    hold: Duration,
    other_sleep: Duration,
}

impl TestTrace {
    fn at_ms(&self, t: Instant) -> f64 {
        ms(t.saturating_duration_since(self.start))
    }

    fn write(&mut self, line: Value) {
        if let Some(f) = &mut self.file {
            // A trace that can't be written is dropped, never a test failure.
            let _ = writeln!(f, "{line}");
        }
    }

    fn tag(&self, line: &mut Value) {
        if let Some((desc, attempt)) = self.waits.last() {
            line["wait"] = json!(desc);
            line["attempt"] = json!(attempt);
        }
    }
}

fn ms(d: Duration) -> f64 {
    (d.as_secs_f64() * 1e6).round() / 1e3
}

fn tracer() -> Option<&'static Mutex<State>> {
    static TRACER: OnceLock<Option<Mutex<State>>> = OnceLock::new();
    TRACER
        .get_or_init(|| {
            let dir = std::env::var_os(TRACE_ENV).filter(|d| !d.is_empty())?;
            Some(Mutex::new(State { dir: PathBuf::from(dir), test: None }))
        })
        .as_ref()
}

/// Run `f` on the current test's trace, if tracing is on and a test runs.
fn with_test(f: impl FnOnce(&mut TestTrace)) {
    if let Some(m) = tracer() {
        let mut state = m.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(t) = &mut state.test {
            f(t);
        }
    }
}

/// The file a test's trace goes to: its libtest name, with `::` as `.` and
/// anything a file name can't hold as `_`.
pub fn file_name(test: &str) -> String {
    let mut out: String = test
        .replace("::", ".")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
        .collect();
    out.push_str(".jsonl");
    out
}

/// Start tracing `test` (called as the harness hands a test the app). A
/// test that was still open (its guard never dropped) is finished first.
pub(crate) fn begin(test: &str) {
    let Some(m) = tracer() else { return };
    let mut state = m.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(open) = state.test.take() {
        finish_trace(open, "unknown");
    }
    let file = open_file(&state.dir, test);
    state.test = Some(TestTrace {
        name: test.to_string(),
        file,
        start: Instant::now(),
        waits: Vec::new(),
        calls: 0,
        retries: 0,
        round_trip: Duration::ZERO,
        poll: Duration::ZERO,
        hold: Duration::ZERO,
        other_sleep: Duration::ZERO,
    });
}

fn open_file(dir: &Path, test: &str) -> Option<BufWriter<File>> {
    let path = dir.join(file_name(test));
    let opened = std::fs::create_dir_all(dir).and_then(|()| File::create(&path));
    match opened {
        Ok(f) => Some(BufWriter::new(f)),
        Err(e) => {
            eprintln!("[idea_test] {TRACE_ENV}: can't write {}: {e}", path.display());
            None
        }
    }
}

/// Finish the current test's trace with its summary line.
pub(crate) fn end(outcome: &str) {
    let Some(m) = tracer() else { return };
    let mut state = m.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(t) = state.test.take() {
        finish_trace(t, outcome);
    }
}

fn finish_trace(mut t: TestTrace, outcome: &str) {
    let total = t.start.elapsed();
    let host = total.saturating_sub(t.round_trip + t.poll + t.hold + t.other_sleep);
    let summary = json!({ "summary": {
        "test": t.name,
        "outcome": outcome,
        "total_ms": ms(total),
        "calls": t.calls,
        "retries": t.retries,
        "round_trip_ms": ms(t.round_trip),
        "poll_ms": ms(t.poll),
        "hold_ms": ms(t.hold),
        "other_sleep_ms": ms(t.other_sleep),
        "host_ms": ms(host),
    }});
    t.write(summary);
    if let Some(f) = &mut t.file {
        let _ = f.flush();
    }
}

/// Whether a trace is being written now (on, and a test is running), so a
/// call site skips timing work that only the trace reads.
pub(crate) fn active() -> bool {
    let mut on = false;
    with_test(|_| on = true);
    on
}

/// Record one bridge call: sent at `start`, its round trip `rt`.
pub(crate) fn call(verb: &str, args: &Value, start: Instant, rt: Duration, outcome: &str) {
    with_test(|t| {
        t.calls += 1;
        t.round_trip += rt;
        if t.waits.last().is_some_and(|(_, a)| *a > 1) {
            t.retries += 1;
        }
        let target = match args.get("element_id") {
            Some(id) => id.to_string(),
            None => {
                let mut s = args.to_string();
                if s.len() > TARGET_MAX {
                    let mut cut = TARGET_MAX;
                    while !s.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    s.truncate(cut);
                    s.push('…');
                }
                s
            }
        };
        let mut line = json!({
            "at_ms": t.at_ms(start),
            "call": verb,
            "target": target,
            "rt_ms": ms(rt),
            "outcome": outcome,
        });
        t.tag(&mut line);
        t.write(line);
    });
}

/// A waiting action or assertion in progress: calls made while it lives
/// are tagged with it and their attempt number. Dropped when the wait ends
/// (returns or panics).
pub(crate) struct Wait {
    on: bool,
}

/// Open a wait named `desc` (`test_id("inc").click`).
pub(crate) fn wait(desc: &str) -> Wait {
    let mut on = false;
    with_test(|t| {
        t.waits.push((desc.to_string(), 1));
        on = true;
    });
    Wait { on }
}

impl Drop for Wait {
    fn drop(&mut self) {
        if self.on {
            with_test(|t| {
                t.waits.pop();
            });
        }
    }
}

/// Why a wait slept before its next attempt.
#[derive(Clone, Copy)]
pub(crate) enum After {
    /// The app answered, and the condition did not hold yet.
    NotYet,
    /// The app was busy, or the relay had no app.
    Busy,
}

/// Sleep `d` between two attempts of the innermost wait, and record it.
pub(crate) fn poll(d: Duration, after: After) {
    let start = Instant::now();
    std::thread::sleep(d);
    let slept = start.elapsed();
    with_test(|t| {
        t.poll += slept;
        let mut line = json!({
            "at_ms": t.at_ms(start),
            "sleep": "poll",
            "ms": ms(slept),
            "after": match after { After::NotYet => "not_yet", After::Busy => "busy" },
        });
        t.tag(&mut line);
        t.write(line);
        if let Some((_, attempt)) = t.waits.last_mut() {
            *attempt += 1;
        }
    });
}

/// What a sleep outside a wait's retries is for.
#[derive(Clone, Copy)]
pub(crate) enum Sleep {
    /// A long press held down.
    Hold,
    /// Waiting for the app to answer `ping` again (after `load_url`).
    Ready,
    /// Waiting for another project's app to register ([`App::connect_project`](crate::App::connect_project)).
    Dial,
}

/// Sleep `d` for `why`, and record it.
pub(crate) fn sleep(d: Duration, why: Sleep) {
    let start = Instant::now();
    std::thread::sleep(d);
    let slept = start.elapsed();
    with_test(|t| {
        let name = match why {
            Sleep::Hold => {
                t.hold += slept;
                "hold"
            }
            Sleep::Ready => "ready",
            Sleep::Dial => "dial",
        };
        if !matches!(why, Sleep::Hold) {
            t.other_sleep += slept;
        }
        let mut line = json!({ "at_ms": t.at_ms(start), "sleep": name, "ms": ms(slept) });
        t.tag(&mut line);
        t.write(line);
    });
}

/// One test's summary, read back from its trace file
/// ([`read_summaries`]).
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct TraceSummary {
    pub test: String,
    pub outcome: String,
    pub total_ms: f64,
    pub calls: u64,
    pub retries: u64,
    pub round_trip_ms: f64,
    pub poll_ms: f64,
    pub hold_ms: f64,
    pub other_sleep_ms: f64,
    pub host_ms: f64,
}

/// The summary of every test traced into `dir`, slowest first. A file with
/// no summary line (its test binary was killed) is skipped.
pub fn read_summaries(dir: &Path) -> Vec<TraceSummary> {
    #[derive(serde::Deserialize)]
    struct Line {
        summary: TraceSummary,
    }
    let mut out: Vec<TraceSummary> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
        .filter_map(|e| {
            let text = std::fs::read_to_string(e.path()).ok()?;
            let last = text.lines().rev().find(|l| !l.trim().is_empty())?;
            serde_json::from_str::<Line>(last).ok().map(|l| l.summary)
        })
        .collect();
    out.sort_by(|a, b| b.total_ms.total_cmp(&a.total_ms));
    out
}

/// A table of `summaries`, one test a row, for a terminal.
pub fn format_summaries(summaries: &[TraceSummary]) -> String {
    let mut out = format!(
        "{:>9} {:>6} {:>7} {:>9} {:>9} {:>9} {:>9}  test\n",
        "total ms", "calls", "retries", "rt ms", "poll ms", "hold ms", "host ms"
    );
    for s in summaries {
        let mark = if s.outcome == "passed" { "" } else { " (failed)" };
        out.push_str(&format!(
            "{:>9.0} {:>6} {:>7} {:>9.0} {:>9.0} {:>9.0} {:>9.0}  {}{mark}\n",
            s.total_ms, s.calls, s.retries, s.round_trip_ms, s.poll_ms, s.hold_ms + s.other_sleep_ms, s.host_ms, s.test
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_name_becomes_a_file_name() {
        assert_eq!(file_name("flows::sign_in::robot_only_web"), "flows.sign_in.robot_only_web.jsonl");
        assert_eq!(file_name("a b/c"), "a_b_c.jsonl");
    }

    #[test]
    fn summaries_read_back_slowest_first_and_skip_a_file_without_one() {
        let dir = std::env::temp_dir().join(format!("robot-trace-read-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let summary = |test: &str, total: f64| {
            json!({ "summary": { "test": test, "outcome": "passed", "total_ms": total, "calls": 2, "retries": 1,
                "round_trip_ms": 40.0, "poll_ms": 50.0, "hold_ms": 0.0, "other_sleep_ms": 0.0, "host_ms": total - 90.0 } })
        };
        std::fs::write(dir.join("fast.jsonl"), format!("{{\"call\":\"ping\"}}\n{}\n", summary("fast", 100.0))).unwrap();
        std::fs::write(dir.join("slow.jsonl"), format!("{}\n", summary("slow", 900.0))).unwrap();
        std::fs::write(dir.join("killed.jsonl"), "{\"call\":\"ping\"}\n").unwrap();
        let got = read_summaries(&dir);
        assert_eq!(got.iter().map(|s| s.test.as_str()).collect::<Vec<_>>(), ["slow", "fast"]);
        assert!(format_summaries(&got).contains("slow"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
