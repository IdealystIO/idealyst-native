//! The test panel as lines: the [`Model`], what the keys have chosen ([`Ui`])
//! and the terminal's size in, a [`Screen`] out. The components in
//! [`super::panel`] draw it and do no arithmetic.

use super::labels::Labels;
use super::model::{BoxState, Cell, Column, Model};
use super::Pick;
use crate::lines::{keyed, pad};
use crate::view::{Line, Tone};

/// Name column widths, and the two widths of a grid column.
const NAME_MIN: usize = 24;
const NAME_MAX: usize = 40;
const COLUMN_FULL: usize = 12;
const COLUMN_NARROW: usize = 6;
/// The cells of one box: a space, the glyph, a space.
pub const BOX: usize = 3;
/// Cells ahead of every block.
const INDENT: usize = 2;
/// Under this width the progress line drops its words and bar.
const WORDS_MIN: usize = 100;
/// The progress bar.
const BAR: usize = 16;
/// Under this height the workers block is one line.
const WORKERS_MIN_HEIGHT: usize = 24;
/// Under this height the headings are numbered.
const HEADINGS_MIN_HEIGHT: usize = 18;
/// The smallest terminal that shows the grid.
const MIN_WIDTH: usize = 40;
const MIN_HEIGHT: usize = 12;

/// What the log pane shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LogPane {
    #[default]
    Off,
    /// The box at the cursor.
    Box,
    /// The run's own log.
    Run,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SuiteFilter {
    #[default]
    All,
    Suite(String),
    /// The tests in no suite.
    Loose,
}

/// What the keys have chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ui {
    /// The box at the cursor: its column's id and its test's row in the
    /// model.
    pub column: u32,
    pub test: usize,
    /// The grid follows the run until an arrow key is pressed.
    pub follow: bool,
    /// The first visible row and column shown.
    pub top: usize,
    pub left: usize,
    /// Rows the grid showed last, for paging.
    pub page: usize,
    pub log: LogPane,
    /// Lines the log is scrolled up from its end.
    pub back: usize,
    /// Lines the log pane showed last, for paging.
    pub log_page: usize,
    pub suite: SuiteFilter,
    pub platform: Option<String>,
    /// [`BoxState::Failed`] stands for errors too, [`BoxState::Skipped`] for
    /// n/a.
    pub state: Option<BoxState>,
    /// Asking whether to stop the run and quit.
    pub asking: bool,
    /// `r` was pressed and the next round hasn't started.
    pub sent: bool,
}

impl Default for Ui {
    fn default() -> Self {
        Self {
            column: 0,
            test: 0,
            follow: true,
            top: 0,
            left: 0,
            page: 1,
            log: LogPane::Off,
            back: 0,
            log_page: 1,
            suite: SuiteFilter::All,
            platform: None,
            state: None,
            asking: false,
            sent: false,
        }
    }
}

impl Ui {
    pub fn filtered(&self) -> bool {
        self.suite != SuiteFilter::All || self.platform.is_some() || self.state.is_some()
    }
}

/// The boxes the filters show: column ids and test rows, both in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Visible {
    pub columns: Vec<u32>,
    pub tests: Vec<usize>,
}

/// Whether `state` is one the state filter `want` shows.
fn matches_state(want: BoxState, state: BoxState) -> bool {
    match want {
        BoxState::Failed => state.is_failure(),
        BoxState::Skipped => matches!(state, BoxState::Skipped | BoxState::NotApplicable),
        other => state == other,
    }
}

pub fn visible(model: &Model, ui: &Ui) -> Visible {
    let columns: Vec<u32> = model
        .columns
        .iter()
        .filter(|c| ui.platform.as_ref().is_none_or(|p| &c.info.platform == p))
        .map(|c| c.info.id)
        .collect();
    let tests = (0..model.tests.len())
        .filter(|&t| match &ui.suite {
            SuiteFilter::All => true,
            SuiteFilter::Suite(s) => model.tests[t].groups.contains(s),
            SuiteFilter::Loose => model.tests[t].groups.is_empty(),
        })
        .filter(|&t| {
            ui.state.is_none_or(|want| {
                columns.iter().any(|&c| model.state(c, t).is_some_and(|s| matches_state(want, s)))
            })
        })
        .collect();
    Visible { columns, tests }
}

/// The failed and error boxes shown, row by row.
pub fn failures<'a>(model: &'a Model, shown: &'a Visible) -> impl Iterator<Item = (u32, usize)> + 'a {
    shown
        .tests
        .iter()
        .flat_map(move |&t| shown.columns.iter().map(move |&c| (c, t)))
        .filter(move |&(c, t)| model.state(c, t).is_some_and(BoxState::is_failure))
}

/// Keep the cursor on a box the filters show, and, following, on the first
/// running test.
pub fn settle(model: &Model, ui: &mut Ui) {
    let shown = visible(model, ui);
    if ui.follow {
        let running = shown.tests.iter().find_map(|&t| {
            let column = shown.columns.iter().find(|&&c| model.state(c, t) == Some(BoxState::Running))?;
            // Stay on the column the cursor is in while it runs this test.
            let column = if model.state(ui.column, t) == Some(BoxState::Running) { ui.column } else { *column };
            Some((column, t))
        });
        if let Some((column, test)) = running {
            (ui.column, ui.test) = (column, test);
        }
    }
    if ui.follow && !model.running() {
        if let Some((column, test)) = failures(model, &shown).next() {
            (ui.column, ui.test) = (column, test);
        }
    }
    if !shown.tests.contains(&ui.test) {
        ui.test = shown.tests.first().copied().unwrap_or(0);
    }
    if !shown.columns.contains(&ui.column) {
        ui.column = shown.columns.first().copied().unwrap_or(0);
    }
}

/// What `r` runs again, once a round is over: the failed boxes the filters
/// show. A round that failed before it had any runs every column whole.
pub fn picks(model: &Model, ui: &Ui) -> Vec<Pick> {
    let Some(finished) = &model.finished else { return Vec::new() };
    let shown = visible(model, ui);
    let picks: Vec<Pick> = shown
        .columns
        .iter()
        .filter_map(|&column| {
            let cases: Vec<String> = shown
                .tests
                .iter()
                .filter(|&&t| model.state(column, t).is_some_and(BoxState::is_failure))
                .map(|&t| model.tests[t].id.clone())
                .collect();
            (!cases.is_empty()).then_some(Pick { column, cases })
        })
        .collect();
    if picks.is_empty() && finished.error.is_some() && model.tests.is_empty() {
        return shown.columns.iter().map(|&column| Pick { column, cases: Vec::new() }).collect();
    }
    picks
}

/// The log file the open pane shows, if it shows one.
pub fn log_path(model: &Model, ui: &Ui) -> Option<String> {
    match ui.log {
        LogPane::Off => None,
        LogPane::Run => model.log_file.clone(),
        LogPane::Box => {
            let cell = model.cell(ui.column, ui.test)?;
            matches!(cell.state, BoxState::Running | BoxState::Passed | BoxState::Failed)
                .then(|| cell.log.clone())
                .flatten()
        }
    }
}

/// One box of a grid row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GridBox {
    /// Cells between what is before it and it.
    pub lead: usize,
    pub glyph: char,
    /// What colours it; `None` draws it plain.
    pub paint: Option<BoxState>,
    /// The brackets, at the cursor.
    pub cursor: Option<(char, char)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GridRow {
    pub name: String,
    pub boxes: Vec<GridBox>,
    /// Changes only with what the row shows.
    pub key: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Screen {
    pub header: Vec<Line>,
    pub progress: Vec<Line>,
    pub workers: Vec<Line>,
    pub headings: Vec<Line>,
    pub rows: Vec<GridRow>,
    /// Under the headings in place of rows.
    pub message: Vec<Line>,
    pub position: Vec<Line>,
    pub detail: Vec<Line>,
    pub log: Vec<Line>,
    pub footer: Vec<Line>,
}

/// What [`screen`] is given besides the model and the keys' choices.
pub struct Frame<'a> {
    pub now_ms: u64,
    pub width: usize,
    pub height: usize,
    /// The log at [`log_path`]: its text, or why it can't be read.
    pub log: Option<&'a Result<String, String>>,
    pub labels: &'a Labels,
    pub color: bool,
}

struct View<'a> {
    model: &'a Model,
    labels: &'a Labels,
    width: usize,
    now_ms: u64,
    color: bool,
}

impl View<'_> {
    fn line(&self, text: impl Into<String>, tone: Tone) -> Line {
        let tone = if self.color { tone } else { Tone::Normal };
        Line { text: self.fit(&text.into(), self.width), tone, key: String::new() }
    }

    /// At most `width` characters, the last the ellipsis when cut.
    fn fit(&self, text: &str, width: usize) -> String {
        if text.chars().count() <= width {
            return text.to_string();
        }
        let mark = &self.labels.ellipsis;
        let keep = width.saturating_sub(mark.chars().count());
        text.chars().take(keep).chain(mark.chars()).take(width).collect()
    }

    fn spinner(&self) -> char {
        let frames = &self.labels.spinner;
        frames.get((self.now_ms / 100) as usize % frames.len().max(1)).copied().unwrap_or(' ')
    }

    fn glyph(&self, state: BoxState) -> char {
        match state {
            BoxState::Running => self.spinner(),
            other => (self.labels.glyph)(other),
        }
    }

    fn join(&self, parts: &[String]) -> String {
        parts.iter().filter(|p| !p.is_empty()).cloned().collect::<Vec<_>>().join(&self.labels.separator)
    }

    fn header(&self) -> Line {
        let m = self.model;
        let mut parts = vec![self.labels.title.clone(), m.title.clone()];
        if m.round > 1 {
            parts.push((self.labels.rerun_round)(m.round - 1));
        }
        match &m.finished {
            Some(done) => parts.push((self.labels.finished_in)((self.labels.clock)(done.ms))),
            None => {
                if !m.workers.is_empty() {
                    parts.push(self.workers_busy());
                }
                parts.push((self.labels.clock)(self.now_ms.saturating_sub(m.started_ms)));
            }
        }
        self.line(self.join(&parts), Tone::Normal)
    }

    fn workers_busy(&self) -> String {
        let busy = self.model.workers.values().filter(|w| w.test.is_some()).count();
        (self.labels.workers_busy)((self.model.workers.len(), busy))
    }

    fn progress(&self) -> Line {
        let counts = self.model.counts();
        let (done, total) = self.model.progress();
        let wide = self.width >= WORDS_MIN;
        let mut text = String::new();
        if wide {
            let full = if total == 0 { 0 } else { done * BAR / total };
            text.extend(std::iter::repeat_n(self.labels.bar_full, full));
            text.extend(std::iter::repeat_n(self.labels.bar_empty, BAR - full));
            text.push_str("  ");
        }
        text.push_str(&(self.labels.progress)((done, total)));
        for state in [
            BoxState::Passed,
            BoxState::Failed,
            BoxState::Error,
            BoxState::Running,
            BoxState::Waiting,
            BoxState::NotApplicable,
            BoxState::Skipped,
        ] {
            let n = counts.get(&state).copied().unwrap_or(0);
            if n == 0 && !matches!(state, BoxState::Passed | BoxState::Failed) {
                continue;
            }
            text.push_str(&format!("  {} {n}", self.glyph(state)));
            if wide {
                text.push(' ');
                text.push_str(&(self.labels.state)(state));
            }
        }
        self.line(text, Tone::Normal)
    }

    /// `web tablet 820×1180`.
    fn column_name(&self, column: &Column) -> String {
        let info = &column.info;
        let parts: Vec<&str> = [
            Some(platform_of(column)),
            info.class.as_deref(),
            info.size.as_deref().or(info.device.as_deref()),
        ]
        .into_iter()
        .flatten()
        .collect();
        parts.join(" ")
    }

    /// The open stages' lines, then a line per worker.
    fn workers(&self, height: usize) -> Vec<Line> {
        let m = self.model;
        if m.finished.is_some() || (m.workers.is_empty() && m.stages.is_empty()) {
            return Vec::new();
        }
        let stages: Vec<Line> = m
            .stages
            .iter()
            .map(|s| {
                let text = self.join(&[
                    (self.labels.stage)(s.stage),
                    s.on.clone().unwrap_or_default(),
                    (self.labels.duration)(self.now_ms.saturating_sub(s.since_ms)),
                ]);
                self.line(format!("  {} {text}", self.spinner()), Tone::Busy)
            })
            .collect();
        if height < WORKERS_MIN_HEIGHT {
            return match stages.into_iter().next() {
                Some(stage) => vec![stage],
                None => vec![self.line(format!("  {}", self.workers_busy()), Tone::Muted)],
            };
        }
        let name_width = m.workers.keys().map(|n| n.chars().count()).max().unwrap_or(0).max(6);
        let time_width = 7;
        let rest = self.width.saturating_sub(INDENT + name_width + 2 + 2 + time_width);
        let column_width = (rest / 2).min(24);
        let test_width = rest - column_width;
        let mut lines = stages;
        lines.extend(m.workers.iter().map(|(name, worker)| {
            let column = worker.column.and_then(|c| m.column(c)).map(|c| self.column_name(c)).unwrap_or_default();
            let (mark, test, time, tone) = match worker.test {
                Some((test, since)) => (
                    self.spinner(),
                    m.tests[test].name.clone(),
                    (self.labels.duration)(self.now_ms.saturating_sub(since)),
                    Tone::Busy,
                ),
                None => {
                    let word = match worker.state {
                        dev_events::test_run::WorkerState::Starting => &self.labels.starting,
                        dev_events::test_run::WorkerState::Preparing => &self.labels.changing_size,
                        _ => &self.labels.idle,
                    };
                    (' ', word.clone(), String::new(), Tone::Muted)
                }
            };
            let test = pad(&self.fit(&test, test_width.saturating_sub(1)), test_width);
            let column = pad(&self.fit(&column, column_width.saturating_sub(1)), column_width);
            let text = format!("  {}  {mark} {test}{column}{time:>time_width$}", pad(name, name_width));
            self.line(text.trim_end(), tone)
        }));
        let room = (height / 4).max(2);
        if lines.len() > room {
            let shown = room - 1;
            let listed = shown.saturating_sub(m.stages.len());
            let hidden_workers = m.workers.len() - listed.min(m.workers.len());
            let busy = m.workers.values().skip(listed).filter(|w| w.test.is_some()).count();
            lines.truncate(shown);
            let more = (self.labels.more_workers)((hidden_workers, busy));
            lines.push(self.line(format!("  {more}"), Tone::Muted));
        }
        lines.insert(0, self.line(format!("  {}", self.labels.workers_title), Tone::Muted));
        lines
    }

    fn detail(&self, ui: &Ui) -> Vec<Line> {
        let m = self.model;
        let (Some(column), Some(test)) = (m.column(ui.column), m.tests.get(ui.test)) else { return Vec::new() };
        let Some(state) = m.state(ui.column, ui.test) else { return Vec::new() };
        let cell = m.cell(ui.column, ui.test);
        let time = cell.and_then(|c| match (c.state, c.ms) {
            (BoxState::Running, _) => Some(self.now_ms.saturating_sub(c.started_ms)),
            (_, ms) => ms,
        });
        let what = self.join(&[
            test.name.clone(),
            self.column_name(column),
            time.map(|ms| (self.labels.duration)(ms)).unwrap_or_default(),
            cell.and_then(|c| c.worker.clone()).unwrap_or_default(),
        ]);
        let tone = match state {
            BoxState::Running => Tone::Busy,
            BoxState::Passed => Tone::Ok,
            BoxState::Failed | BoxState::Error => Tone::Error,
            _ => Tone::Muted,
        };
        let mut lines =
            vec![self.line(format!("  {} {}  {what}", self.glyph(state), (self.labels.state)(state)), tone)];
        if let Some(message) = self.reason(column, cell) {
            let first = message.lines().next().unwrap_or_default();
            lines.push(self.line(format!("  {first}"), Tone::Normal));
        }
        if let Some(Cell { before: Some(before), round, .. }) = cell {
            if before.is_failure() && state == BoxState::Passed {
                let text = (self.labels.then_on_rerun)((
                    (self.labels.state)(*before),
                    (self.labels.state)(state),
                    round.saturating_sub(1),
                ));
                lines.push(self.line(format!("  {text}"), Tone::Muted));
            }
        }
        if state == BoxState::Error {
            if let Some(log) = m.stage_logs.get(&column.info.platform) {
                lines.push(self.line(format!("  {}", (self.labels.see_log)(log.clone())), Tone::Muted));
            }
        }
        lines
    }

    /// Why a box is failed, in error or skipped.
    fn reason<'c>(&'c self, column: &'c Column, cell: Option<&'c Cell>) -> Option<&'c str> {
        match cell {
            Some(cell) => cell.message.as_deref(),
            None => column.skip_reason(),
        }
    }

    fn log(&self, ui: &mut Ui, frame: &Frame, height: usize) -> Vec<Line> {
        let m = self.model;
        let room = height.saturating_sub(1).max(1);
        ui.log_page = room;
        let inner = self.width.saturating_sub(INDENT).max(1);
        let file = |missing: String| match frame.log {
            Some(Ok(text)) => text.lines().map(str::to_string).collect(),
            Some(Err(why)) => {
                let path = log_path(m, ui).unwrap_or_default();
                wrap(&(self.labels.unreadable_log)((path, why.clone())), inner)
            }
            None => vec![missing],
        };
        let (title, lines): (String, Vec<String>) = match ui.log {
            LogPane::Off => return Vec::new(),
            LogPane::Run => (self.labels.run_log.clone(), file(self.labels.no_log.clone())),
            LogPane::Box => {
                let (Some(column), Some(test)) = (m.column(ui.column), m.tests.get(ui.test)) else {
                    return Vec::new();
                };
                let title = self.join(&[test.name.clone(), self.column_name(column)]);
                let cell = m.cell(ui.column, ui.test);
                let lines = match m.state(ui.column, ui.test) {
                    Some(BoxState::Waiting) => vec![self.labels.not_started.clone()],
                    Some(BoxState::Error | BoxState::Skipped | BoxState::NotApplicable) => {
                        let mut lines = wrap(self.reason(column, cell).unwrap_or_default(), inner);
                        if m.state(ui.column, ui.test) == Some(BoxState::Error) {
                            if let Some(log) = m.stage_logs.get(&column.info.platform) {
                                lines.extend(wrap(&(self.labels.see_log)(log.clone()), inner));
                            }
                        }
                        lines
                    }
                    _ => file(self.labels.no_log.clone()),
                };
                (title, lines)
            }
        };
        ui.back = ui.back.min(lines.len().saturating_sub(room));
        let end = lines.len() - ui.back;
        let start = end.saturating_sub(room);
        let position = (self.labels.log_position)((if lines.is_empty() { 0 } else { start + 1 }, end, lines.len()));
        let left = self.fit(&title, self.width.saturating_sub(position.chars().count() + INDENT + 2));
        let gap = self.width.saturating_sub(INDENT + left.chars().count() + position.chars().count());
        let mut out = vec![self.line(format!("  {left}{}{position}", " ".repeat(gap.max(1))), Tone::Muted)];
        out.extend(lines[start..end].iter().map(|l| {
            let plain: String = dev_events::plain::strip_ansi(l).replace('\t', "    ");
            self.line(format!("  {plain}"), Tone::Normal)
        }));
        out
    }

    /// The keys that do something now, in their short forms when the long
    /// ones don't fit.
    fn footer(&self, ui: &Ui, shown: &Visible) -> Line {
        let l = self.labels;
        if ui.asking {
            return self.line(l.confirm_quit.clone(), Tone::Busy);
        }
        let mut text = self.keys(ui, shown, self.width >= WORDS_MIN);
        if text.chars().count() > self.width {
            text = self.keys(ui, shown, false);
        }
        self.line(text, Tone::Muted)
    }

    fn keys(&self, ui: &Ui, shown: &Visible, wide: bool) -> String {
        let l = self.labels;
        let any_failure = failures(self.model, shown).next().is_some();
        let mut keys = Vec::new();
        let picks = if ui.sent { Vec::new() } else { picks(self.model, ui) };
        let reruns: usize = picks.iter().map(|p| p.cases.len()).sum();
        if reruns > 0 {
            keys.push((l.key_rerun)(reruns));
        } else if !picks.is_empty() {
            keys.push(l.key_rerun_all.clone());
        }
        if !shown.tests.is_empty() {
            keys.push(if wide { l.key_move.clone() } else { l.key_move_short.clone() });
        }
        if ui.log != LogPane::Off {
            keys.push(l.key_close.clone());
        } else if !shown.tests.is_empty() {
            keys.push(l.key_log.clone());
        }
        if any_failure {
            keys.push(if wide { l.key_next.clone() } else { l.key_next_short.clone() });
        }
        if !self.model.tests.is_empty() {
            if wide {
                keys.extend([l.key_suite.clone(), l.key_platform.clone(), l.key_state.clone()]);
            } else {
                keys.push(l.key_filters_short.clone());
            }
        }
        if ui.filtered() {
            keys.push(l.key_clear.clone());
        }
        if !ui.follow && self.model.running() {
            keys.push(l.key_follow.clone());
        }
        if self.model.log_file.is_some() {
            keys.push(if wide { l.key_run_log.clone() } else { l.key_run_log_short.clone() });
        }
        keys.push(l.key_quit.clone());
        self.join(&keys)
    }

    /// Why there are no rows.
    fn message(&self, shown: &Visible) -> Vec<Line> {
        let m = self.model;
        let l = self.labels;
        if let Some(error) = m.finished.as_ref().and_then(|f| f.error.as_deref()) {
            let first = error.lines().next().unwrap_or_default().to_string();
            let text = match m.failed_stage {
                Some(stage) => (l.stage_failed)(((l.stage)(stage), first)),
                None => (l.run_failed)(first),
            };
            return vec![self.line(format!("  {text}"), Tone::Error)];
        }
        let text = if m.tests.is_empty() {
            if m.running() {
                &l.waiting_for_tests
            } else {
                &l.no_tests
            }
        } else if shown.tests.is_empty() {
            &l.no_match
        } else {
            return Vec::new();
        };
        vec![self.line(format!("  {text}"), Tone::Muted)]
    }
}

/// The engine, when it isn't the usual one, else the platform.
fn platform_of(column: &Column) -> &str {
    match column.info.engine.as_deref() {
        Some(engine) if engine != "chromium" => engine,
        _ => &column.info.platform,
    }
}

/// How the grid's columns are laid out.
struct Columns {
    name: usize,
    width: usize,
    /// The first shown and how many are.
    from: usize,
    count: usize,
}

fn columns_layout(model: &Model, shown: &Visible, width: usize, short: bool, ui: &mut Ui) -> Columns {
    let longest = shown.tests.iter().map(|&t| model.tests[t].name.chars().count()).max().unwrap_or(0);
    let wanted = (longest + 5).clamp(NAME_MIN, NAME_MAX);
    let n = shown.columns.len();
    if !short && INDENT + wanted + n * COLUMN_FULL <= width {
        return Columns { name: wanted, width: COLUMN_FULL, from: 0, count: n };
    }
    if INDENT + NAME_MIN + n * COLUMN_NARROW <= width {
        let name = wanted.min(width - INDENT - n * COLUMN_NARROW);
        return Columns { name, width: COLUMN_NARROW, from: 0, count: n };
    }
    // Scrolling sideways, with room at the right for the count hidden there.
    let count = (width.saturating_sub(INDENT + NAME_MIN + 4) / COLUMN_NARROW).clamp(1, n.max(1));
    let cursor = shown.columns.iter().position(|&c| c == ui.column).unwrap_or(0);
    ui.left = ui.left.clamp((cursor + 1).saturating_sub(count), cursor).min(n.saturating_sub(count));
    Columns { name: NAME_MIN, width: COLUMN_NARROW, from: ui.left, count }
}

impl View<'_> {
    fn headings(&self, shown: &Visible, layout: &Columns) -> Vec<Line> {
        let m = self.model;
        let l = self.labels;
        let columns: Vec<(usize, &Column)> = shown.columns[layout.from..layout.from + layout.count]
            .iter()
            .enumerate()
            .filter_map(|(i, &id)| Some((layout.from + i, m.column(id)?)))
            .collect();
        let count = |column: &Column| {
            if column.skip_reason().is_some() {
                return if layout.width == COLUMN_NARROW {
                    self.glyph(BoxState::Skipped).to_string()
                } else {
                    l.column_skipped.clone()
                };
            }
            let (done, total, failed) = m.column_progress(column.info.id);
            let mut text = (l.progress)((done, total));
            if failed > 0 && layout.width == COLUMN_FULL {
                text.push(' ');
                text.push_str(&(l.column_failures)(failed));
            }
            text
        };
        let rows: Vec<Vec<String>> = if layout.width == COLUMN_FULL {
            let row = |f: &dyn Fn(&Column) -> String| columns.iter().map(|(_, c)| f(c)).collect::<Vec<_>>();
            vec![
                row(&|c| platform_of(c).to_string()),
                row(&|c| c.info.class.clone().unwrap_or_default()),
                row(&|c| c.info.size.clone().or_else(|| c.info.device.clone()).unwrap_or_default()),
                row(&count),
            ]
        } else {
            vec![
                columns.iter().map(|(i, _)| format!(" {}", i + 1)).collect(),
                columns.iter().map(|(_, c)| count(c)).collect(),
            ]
        };
        let lead = INDENT + layout.name;
        let mut lines: Vec<Line> = rows
            .into_iter()
            .filter(|cells| cells.iter().any(|c| !c.is_empty()))
            .map(|cells| {
                let text: String = cells
                    .iter()
                    .map(|c| pad(&self.fit(c, layout.width - 1), layout.width))
                    .collect();
                Line { text: format!("{}{}", " ".repeat(lead), text.trim_end()), ..Line::default() }
            })
            .collect();
        if let Some(first) = lines.first_mut() {
            let hidden_left = layout.from;
            let hidden_right = shown.columns.len() - layout.from - layout.count;
            if hidden_left > 0 {
                let mark = (l.hidden_left)(hidden_left);
                let rest: String = first.text.chars().skip(lead).collect();
                first.text = format!("{}{mark} {rest}", " ".repeat(lead.saturating_sub(mark.chars().count() + 1)));
            }
            if hidden_right > 0 {
                let end = lead + layout.count * layout.width;
                first.text = format!("{}{}", pad(&first.text, end), (l.hidden_right)(hidden_right));
            }
        }
        lines.into_iter().map(|line| self.line(line.text, Tone::Muted)).collect()
    }

    fn row(&self, test: usize, shown: &Visible, layout: &Columns, ui: &Ui) -> GridRow {
        // `Words` ends at the name's last character: the rest of the name
        // column is the first box's lead.
        let name = format!("  {}", self.fit(&self.model.tests[test].name, layout.name.saturating_sub(1)));
        let name = name.trim_end().to_string();
        let pad = (INDENT + layout.name).saturating_sub(name.chars().count());
        let boxes: Vec<GridBox> = shown.columns[layout.from..layout.from + layout.count]
            .iter()
            .enumerate()
            .map(|(i, &column)| {
                let state = self.model.state(column, test);
                GridBox {
                    lead: if i == 0 { pad } else { layout.width - BOX },
                    glyph: state.map_or(' ', |s| self.glyph(s)),
                    paint: state.filter(|_| self.color),
                    cursor: (column == ui.column && test == ui.test)
                        .then_some((self.labels.cursor_open, self.labels.cursor_close)),
                }
            })
            .collect();
        let key = format!("{name}\u{1f}{boxes:?}");
        GridRow { name, boxes, key }
    }
}

/// The screen for one frame. Scroll positions in `ui` are moved to keep the
/// cursor in view.
pub fn screen(model: &Model, ui: &mut Ui, frame: &Frame) -> Screen {
    let view = View { model, labels: frame.labels, width: frame.width, now_ms: frame.now_ms, color: frame.color };
    let height = frame.height;
    let mut out = Screen { header: vec![view.header()], progress: vec![view.progress()], ..Screen::default() };
    if frame.width < MIN_WIDTH || height < MIN_HEIGHT {
        out.message = wrap(&frame.labels.too_small, frame.width.max(1))
            .into_iter()
            .map(|l| view.line(l, Tone::Muted))
            .collect();
        return number(out);
    }
    let shown = visible(model, ui);
    let layout = columns_layout(model, &shown, frame.width, height < HEADINGS_MIN_HEIGHT, ui);
    out.workers = view.workers(height);
    out.headings = if model.columns.is_empty() { Vec::new() } else { view.headings(&shown, &layout) };
    out.message = view.message(&shown);
    out.footer = vec![view.footer(ui, &shown)];

    let log_height = if ui.log == LogPane::Off { 0 } else { height / 2 };
    if log_height == 0 {
        out.detail = if shown.tests.is_empty() { Vec::new() } else { view.detail(ui) };
    } else {
        out.log = view.log(ui, frame, log_height);
        // The grid keeps the upper half.
        if out.workers.len() > 1 {
            out.workers = view.workers(WORKERS_MIN_HEIGHT - 1);
        }
    }
    let filters = view.filters(ui);
    // Header, progress, a blank, the workers and their blank, the headings,
    // a blank before the detail or log, and the footer.
    let fixed = 3
        + out.workers.len()
        + usize::from(!out.workers.is_empty())
        + out.headings.len()
        + out.message.len()
        + if log_height == 0 { 1 + out.detail.len().max(2) } else { log_height + 1 }
        + 1;
    let mut room = height.saturating_sub(fixed);
    let total = shown.tests.len();
    let fits = total <= room;
    if !fits || !filters.is_empty() {
        room = room.saturating_sub(1);
    }
    let room = room.min(total);
    ui.page = room.max(1);
    let cursor = shown.tests.iter().position(|&t| t == ui.test).unwrap_or(0);
    ui.top = ui
        .top
        .clamp((cursor + 1).saturating_sub(room.max(1)), cursor)
        .min(total.saturating_sub(room.max(1)));
    out.rows = shown.tests[ui.top..ui.top + room].iter().map(|&t| view.row(t, &shown, &layout, ui)).collect();

    let mut position = Vec::new();
    if !fits && room > 0 {
        let last = ui.top + room;
        position.push((frame.labels.rows)((ui.top + 1, last, total, total - last)));
    }
    position.extend(filters);
    if !position.is_empty() {
        out.position = vec![view.line(format!("  {}", view.join(&position)), Tone::Muted)];
    }
    number(out)
}

impl View<'_> {
    /// The filters in force, as the position line names them.
    fn filters(&self, ui: &Ui) -> Vec<String> {
        let l = self.labels;
        let mut out = Vec::new();
        match &ui.suite {
            SuiteFilter::All => {}
            SuiteFilter::Suite(s) => out.push((l.suite_filter)(s.clone())),
            SuiteFilter::Loose => out.push((l.suite_filter)(l.no_suite.clone())),
        }
        if let Some(platform) = &ui.platform {
            out.push((l.platform_filter)(platform.clone()));
        }
        if let Some(state) = ui.state {
            out.push((l.state_filter)((l.filter_state)(state)));
        }
        out
    }
}

/// Number every line's key, so a block rebuilds only what changed.
fn number(mut screen: Screen) -> Screen {
    for block in [
        &mut screen.header,
        &mut screen.progress,
        &mut screen.footer,
        &mut screen.workers,
        &mut screen.headings,
        &mut screen.message,
        &mut screen.position,
        &mut screen.detail,
        &mut screen.log,
    ] {
        *block = keyed(std::mem::take(block));
    }
    screen
}

/// `text` cut into lines of at most `width`, at spaces where it can be.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut current = String::new();
        for word in line.split(' ') {
            let mut word = word.to_string();
            loop {
                let space = usize::from(!current.is_empty());
                if current.chars().count() + space + word.chars().count() <= width {
                    if space == 1 {
                        current.push(' ');
                    }
                    current.push_str(&word);
                    break;
                }
                if current.is_empty() {
                    let head: String = word.chars().take(width).collect();
                    word = word.chars().skip(width).collect();
                    out.push(head);
                } else {
                    out.push(std::mem::take(&mut current));
                }
            }
        }
        out.push(current);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::wrap;

    #[test]
    fn wrapping_cuts_at_spaces_and_splits_a_word_only_when_it_must() {
        assert_eq!(wrap("needs a Mac to run", 7), ["needs a", "Mac to", "run"]);
        assert_eq!(wrap("abcdefgh ij", 3), ["abc", "def", "gh", "ij"]);
    }
}
