//! Every word and glyph the panel draws. Names and messages from the project
//! or the runner are data, and are not here.

use std::rc::Rc;

use dev_events::test_run::TestStage;

use super::model::BoxState;

/// Text with values in it: a function, so a translation controls the order.
pub type Fmt<A> = Rc<dyn Fn(A) -> String>;

/// The panel's words. Replace any of them; [`Default`] is English.
#[derive(Clone)]
pub struct Labels {
    /// The header's first part.
    pub title: String,
    /// `4 workers, 4 busy`: (workers, busy).
    pub workers_busy: Fmt<(usize, usize)>,
    /// `rerun 1`: the rerun's number.
    pub rerun_round: Fmt<u32>,
    /// `finished in 03:10`: the round's time, already [`Labels::clock`]ed.
    pub finished_in: Fmt<String>,
    /// Between the parts of a line.
    pub separator: String,
    /// Marks text cut to fit.
    pub ellipsis: String,
    /// `01:42`: milliseconds, as a clock.
    pub clock: Fmt<u64>,
    /// `1m 12s` / `3.2s`: milliseconds, as a duration.
    pub duration: Fmt<u64>,
    /// `31/48`: (done, total).
    pub progress: Fmt<(usize, usize)>,
    /// The word of each state, as the progress line and detail name it:
    /// waiting, running, passed, failed, error, skipped, n/a.
    pub state: Rc<dyn Fn(BoxState) -> String>,
    /// The state filter's steps: failed, running, waiting, passed, skipped.
    pub filter_state: Rc<dyn Fn(BoxState) -> String>,
    /// A box's glyph. A running box draws [`Labels::spinner`] instead.
    pub glyph: Rc<dyn Fn(BoxState) -> char>,
    /// The spinner's frames.
    pub spinner: Vec<char>,
    /// Around the box at the cursor.
    pub cursor_open: char,
    pub cursor_close: char,
    /// The progress bar's filled and empty cells.
    pub bar_full: char,
    pub bar_empty: char,
    /// The workers block's title.
    pub workers_title: String,
    pub starting: String,
    pub changing_size: String,
    pub idle: String,
    /// `… 4 more workers, 3 busy`: (more, busy among them).
    pub more_workers: Fmt<(usize, usize)>,
    /// An open stage's line: the stage and the platform it is for.
    pub stage: Rc<dyn Fn(TestStage) -> String>,
    /// `✗ building the tests failed: <error>`: (stage, error).
    pub stage_failed: Fmt<(String, String)>,
    /// `✗ the run failed: <error>`, when no stage says which step it was.
    pub run_failed: Fmt<String>,
    pub waiting_for_tests: String,
    pub no_tests: String,
    /// Nothing matches the filters.
    pub no_match: String,
    /// The terminal is under 40 × 12.
    pub too_small: String,
    /// A skipped column's heading.
    pub column_skipped: String,
    /// `✗1` in a column's heading: how many failed.
    pub column_failures: Fmt<usize>,
    /// `‹ 2`: columns hidden to the left.
    pub hidden_left: Fmt<usize>,
    /// `3 ›`: columns hidden to the right.
    pub hidden_right: Fmt<usize>,
    /// `rows 1–8 of 16 · 8 below`: (first, last, total, below).
    pub rows: Fmt<(usize, usize, usize, usize)>,
    /// `suite: smoke`.
    pub suite_filter: Fmt<String>,
    /// The suite filter's step for tests in none.
    pub no_suite: String,
    /// `platform: web`.
    pub platform_filter: Fmt<String>,
    /// `state: failed`.
    pub state_filter: Fmt<String>,
    /// `failed, then passed on rerun 1`: (earlier state, latest state, rerun).
    pub then_on_rerun: Fmt<(String, String, u32)>,
    /// A waiting box in the log pane.
    pub not_started: String,
    /// A box with no log to show.
    pub no_log: String,
    /// `can't read <path>: <why>`.
    pub unreadable_log: Fmt<(String, String)>,
    /// The log pane's title for `l`.
    pub run_log: String,
    /// `lines 11–14 of 14 · esc closes`: (first, last, total).
    pub log_position: Fmt<(usize, usize, usize)>,
    /// The message of a box still unfinished when its column ended.
    pub ended_before: String,
    /// The same, when the run was stopped.
    pub stopped: String,
    /// Where a stage's own output is: the path.
    pub see_log: Fmt<String>,
    /// The footer's keys, each as it reads there.
    pub key_rerun: Fmt<usize>,
    /// `r` after a round that failed before it had a test.
    pub key_rerun_all: String,
    pub key_move: String,
    pub key_move_short: String,
    pub key_log: String,
    pub key_close: String,
    pub key_next: String,
    pub key_next_short: String,
    pub key_suite: String,
    pub key_platform: String,
    pub key_state: String,
    pub key_filters_short: String,
    pub key_run_log: String,
    pub key_run_log_short: String,
    pub key_clear: String,
    pub key_follow: String,
    pub key_quit: String,
    pub confirm_quit: String,
}

fn f<A: 'static>(f: impl Fn(A) -> String + 'static) -> Fmt<A> {
    Rc::new(f)
}

impl Default for Labels {
    fn default() -> Self {
        Self {
            title: "idealyst test".into(),
            workers_busy: f(|(n, busy)| {
                format!("{n} worker{}, {busy} busy", if n == 1 { "" } else { "s" })
            }),
            rerun_round: f(|n| format!("rerun {n}")),
            finished_in: f(|time| format!("finished in {time}")),
            separator: " · ".into(),
            ellipsis: "…".into(),
            clock: f(|ms| format!("{:02}:{:02}", ms / 60_000, ms / 1000 % 60)),
            duration: f(|ms| {
                if ms >= 60_000 {
                    format!("{}m {:02}s", ms / 60_000, ms / 1000 % 60)
                } else {
                    format!("{:.1}s", ms as f64 / 1000.0)
                }
            }),
            progress: f(|(done, total)| format!("{done}/{total}")),
            state: Rc::new(|s| {
                match s {
                    BoxState::Waiting => "waiting",
                    BoxState::Running => "running",
                    BoxState::Passed => "passed",
                    BoxState::Failed => "failed",
                    BoxState::Error => "error",
                    BoxState::Skipped => "skipped",
                    BoxState::NotApplicable => "n/a",
                }
                .into()
            }),
            filter_state: Rc::new(|s| {
                match s {
                    BoxState::Running => "running",
                    BoxState::Waiting => "waiting",
                    BoxState::Passed => "passed",
                    BoxState::Skipped | BoxState::NotApplicable => "skipped",
                    BoxState::Failed | BoxState::Error => "failed",
                }
                .into()
            }),
            glyph: Rc::new(|s| match s {
                BoxState::Waiting => '·',
                BoxState::Running => '⠋',
                BoxState::Passed => '✓',
                BoxState::Failed => '✗',
                BoxState::Error => '!',
                BoxState::Skipped => '–',
                BoxState::NotApplicable => '/',
            }),
            spinner: vec!['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'],
            cursor_open: '[',
            cursor_close: ']',
            bar_full: '━',
            bar_empty: '─',
            workers_title: "workers".into(),
            starting: "starting".into(),
            changing_size: "changing size".into(),
            idle: "idle".into(),
            more_workers: f(|(more, busy)| {
                format!("… {more} more worker{}, {busy} busy", if more == 1 { "" } else { "s" })
            }),
            stage: Rc::new(|stage| {
                match stage {
                    TestStage::BuildTests => "building the tests",
                    TestStage::Before => "running --before",
                    TestStage::CreateDevice => "creating the device",
                    TestStage::BuildApp => "building the app",
                    TestStage::StartWorkers => "starting workers",
                    TestStage::After => "running --after",
                    _ => "working",
                }
                .into()
            }),
            stage_failed: f(|(stage, error)| format!("✗ {stage} failed: {error}")),
            run_failed: f(|error| format!("✗ the run failed: {error}")),
            waiting_for_tests: "waiting for the list of tests".into(),
            no_tests: "no tests to run".into(),
            no_match: "no tests match · 0 clears the filters".into(),
            too_small: "make the terminal bigger to see the tests".into(),
            column_skipped: "skipped".into(),
            column_failures: f(|n| format!("✗{n}")),
            hidden_left: f(|n| format!("‹ {n}")),
            hidden_right: f(|n| format!("{n} ›")),
            rows: f(|(first, last, total, below)| {
                let below = if below > 0 { format!(" · {below} below") } else { String::new() };
                format!("rows {first}–{last} of {total}{below}")
            }),
            suite_filter: f(|s| format!("suite: {s}")),
            no_suite: "no suite".into(),
            platform_filter: f(|p| format!("platform: {p}")),
            state_filter: f(|s| format!("state: {s}")),
            then_on_rerun: f(|(before, after, rerun)| format!("{before}, then {after} on rerun {rerun}")),
            not_started: "not started yet".into(),
            no_log: "no output was captured".into(),
            unreadable_log: f(|(path, why)| format!("can't read {path}: {why}")),
            run_log: "run log".into(),
            log_position: f(|(first, last, total)| format!("lines {first}–{last} of {total} · esc closes")),
            ended_before: "the suite ended before this test".into(),
            stopped: "stopped before it finished".into(),
            see_log: f(|path| format!("its output is in {path}")),
            key_rerun: f(|n| format!("r rerun {n} failed")),
            key_rerun_all: "r run again".into(),
            key_move: "arrows move".into(),
            key_move_short: "arrows".into(),
            key_log: "enter log".into(),
            key_close: "esc close".into(),
            key_next: "n next failure".into(),
            key_next_short: "n next".into(),
            key_suite: "s suite".into(),
            key_platform: "p platform".into(),
            key_state: "t state".into(),
            key_filters_short: "s p t filter".into(),
            key_run_log: "l run log".into(),
            key_run_log_short: "l".into(),
            key_clear: "0 clear filters".into(),
            key_follow: "f follow".into(),
            key_quit: "q quit".into(),
            confirm_quit: "stop the run and quit? y / n".into(),
        }
    }
}
