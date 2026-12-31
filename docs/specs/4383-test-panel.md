# 4383 Interactive panel for `idealyst test`

| | |
|---|---|
| Status | Review (waiting for Nicho: Q-1 to Q-5 and approval) |
| Version | 0.1.0 |
| Author | Test panel spec worker (Opus 5.6), 2026-12-31 |
| LumiTask | [#4383](https://lumitask.app/lumi/idealyst/t/4383) |
| Design | Section 5, drawn as text grids |
| Estimate | Not timed. Three work packages, about 3,500 changed lines with tests and goldens. The `idealyst dev` panel, the nearest thing to it, is about 3,300 lines plus goldens. |

## 1 Summary

**Problem.** `idealyst test` prints interleaved `[test ios] …` lines. During
a run over several platforms, sizes or workers you can't see how many tests
there are, how far along it is, what each worker is doing, or which
combination failed until the summary at the end.

**Who it's for.** Anyone running an app's end-to-end tests at a terminal.
Nicho: "I just want to get more insights on the tests that run."

**Goals.**
- A live panel: the workers and what each is on, the total planned and done,
  and a grid with one colored box per test × platform and class × size.
- Move to a box to read its log or failure, filter, and rerun what failed.
- The runner reports what it does as typed events, on the stream `idealyst
  dev` already has.
- Off a terminal, the output stays as it is today.

**Non-goals.**
- `cargo test` or nextest as a source. The events fit one (section 6), and
  building it is a later work package outside this spec.
- `--parity`, `--plan` and `--list-suites`. They keep plain output.
- Rerunning while a run is going, rerunning a passed box, or watching files.
- Searching tests by name (`--filter` does that before the run).
- Mouse selection.
- Cargo's crate count for the app's build. The panel shows the stage, its
  time and its log.
- Changing what a run tests, its order, or how it picks workers.
- Making the `idealyst dev` panel's text replaceable.

## 2 Feature description

The runner emits a `test` event at each step: the run's columns, each
column's tests, a test starting and ending, a worker changing size. The
events go through the `dev_events` reporter, whose sinks are the plain lines,
a JSON file and the panel's queue.

The panel is an idealyst app on the terminal backend, in the `dev-tui` crate
beside the `idealyst dev` panel. It uses the same three layers: a model that
folds events, a view that lays the model out as lines, and components that
draw the lines.

Words used below:

- **Column**: one run of the suite, which is one platform, class or device,
  and size. It is today's `RunResult`: one line of the summary.
- **Box**: one test in one column.
- **Worker**: something that runs one test at a time. Under `--workers N` it
  is a copy of the app (`web 0`, `gpu 2`). On other runs it is a platform's
  app (`ios`), and `--jobs` sets how many run at once.
- **Round**: one pass of the runner. The first is the run; each rerun is
  another.

### 2.1 Business rules

- **BR-1** With no panel and no `--events-file`, stdout and stderr MUST be the
  bytes they are today, with the children's stdio inherited as today.
- **BR-2** The panel MUST NOT change what runs. The tests, their order, the
  processes they share and the workers they land on are the plain run's.
- **BR-3** Every planned test MUST have a box from the time the plan is known,
  and every box MUST end in a state. None may stay waiting or running after
  its column has finished.
- **BR-4** A box is in exactly one state:

  | State | Meaning |
  |---|---|
  | waiting | planned, not started |
  | running | on a worker now |
  | passed | the test passed |
  | failed | the test ran and failed |
  | error | the test never got a result: the app didn't come up, or the suite died before it |
  | skipped | it can't run here: the matrix's reason for the column, or the author's `#[ignore]` |
  | n/a | it doesn't apply to this device: `platforms`, `form` or `input` |

- **BR-5** Error, skipped and n/a boxes MUST carry their reason.
- **BR-6** The total is the number of boxes planned to run. A box planned to
  run counts in the total whatever it ends as, so the total never drops during
  a round. Boxes known to be skipped or n/a before their column starts are
  counted apart. Done is the boxes of the total that are no longer waiting or
  running.
- **BR-7** State MUST be readable without color: each has its own glyph.
- **BR-8** The exit code is the one the plain run gives for the same results.
  A run stopped before it finished exits 130.
- **BR-9** However the panel closes, the terminal MUST be restored first. Then
  the run's teardown happens (`--after` hooks, apps, workers, servers, and
  devices the run booted), and the plain summary is printed.
- **BR-10** Every word the panel draws, the glyphs included, MUST come from one
  replaceable label set (§9). Names and messages from the project or the
  runner are data.
- **BR-11** If the panel can't open, the run MUST go on with plain output and
  one line saying why.

### 2.2 Use cases

- **UC-1 Watch a run**
  - Actor: a developer at a terminal.
  - Steps: runs `idealyst test --interactive --workers 4 <project>`.
  - Result: while the suite and the app build, the panel shows each stage and
    its time. Then it shows the workers, the counts and the grid, live. When
    the run ends the panel stays open until they quit.
  - Fails when: a flag is wrong → the plain error, and no panel. The suite
    doesn't compile → the panel shows the error and opens the run log.
- **UC-2 Read a failure**
  - Steps: `n` goes to the next failed box; Enter opens its log.
  - Result: the message and its place in the test file, then the test's
    output. A running box's log grows as it is written.
  - Fails when: the log can't be read → the pane says so, with its path.
- **UC-3 Narrow the grid**
  - Steps: `s`, `p` and `t` step through suites, platforms and states.
  - Result: only matching rows and columns show, and the filter is named above
    the grid. The counts at the top stay those of the whole run.
  - Fails when: nothing matches → one line says so and names the key that
    clears the filters.
- **UC-4 Rerun what failed**
  - Starts with: a finished round with failed or error boxes.
  - Steps: `r`.
  - Result: those boxes return to waiting and run again. The others keep their
    results.
  - Fails when: nothing failed → `r` does nothing and isn't in the footer. A
    test is no longer in the suite → its box is an error saying so.
- **UC-5 Quit**
  - Steps: `q`. While tests are running the panel asks first; `y` confirms.
    Ctrl-C and SIGINT quit without asking.
  - Result: BR-8 and BR-9.
- **UC-6 Run in CI, a pipe or an agent**
  - Result: plain lines, as today, whatever `--interactive` says.
- **UC-7 Feed another tool**
  - Steps: `--events-file <path>`, with or without the panel.
  - Result: one JSON object per event.

## 3 Data model

None.

## 4 API

### 4.1 Existing pieces

| Piece | What it does | Change |
|---|---|---|
| `dev_events::{Reporter, Sink, Queue, PlainLines, JsonLines, Envelope}` | the event stream and its sinks | Reused as is |
| `dev_events::DevEvent` | the vocabulary | One new variant (API-1) |
| `dev_tui::{model, view, panel, Controller, run}` | the `idealyst dev` panel | Same behavior. Shared parts move to `dev_tui::lines` (API-6) |
| `host_terminal::{run, request_quit}` | raw mode, keys, painting, restore | Reused as is |
| `dev_log::resolve_ui` | the flag, env and TTY decision | Extended (API-5) |
| `cmd/dev.rs` `StderrToLog` | fd 2 to a file while a panel is open | Made `pub(crate)` and reused |
| `test.rs` `note!` | `[test] …` lines | Emits `DevEvent::Log`, which renders to the same text |
| `test.rs` `planned_tests`, `select_tests`, `summarize`, `junit` | choosing tests, reporting | Reused; the first two also take picks (API-8) |
| `test/workers.rs` `run_queue`, `run_matrix` | the worker pool | Emit events and can stop early (API-7) |
| `test/matrix.rs`, `engines.rs`, `browser.rs`, `rotation.rs`, `ports.rs` | plan, browsers, screens, ports | Not changed |

### 4.2 New and changed

- **API-1 `DevEvent::Test`**, with its vocabulary in a new module,
  `dev_events::test_run`.

  ```rust
  // dev_events::DevEvent
  /// A step of a test run.
  Test { #[serde(flatten)] event: TestEvent },

  // dev_events::test_run
  #[serde(tag = "event", rename_all = "snake_case")]
  #[non_exhaustive]
  pub enum TestEvent {
      /// A round starts. `columns` are the ones it covers.
      RunStarted { round: u32, runner: String, title: String, workers: u32,
                   columns: Vec<TestColumn>, log_file: Option<String> },
      StageStarted { stage: TestStage, on: Option<String>, log: Option<String> },
      StageFinished { stage: TestStage, on: Option<String>, ok: bool, ms: u64 },
      /// A column's tests. Sent again if the app reports another platform.
      ColumnPlanned { column: u32, cases: Vec<PlannedCase> },
      WorkerChanged { worker: String, state: WorkerState, column: Option<u32> },
      CaseStarted { column: u32, case: String, worker: String, log: Option<String> },
      CaseFinished { column: u32, case: String, worker: String,
                     #[serde(flatten)] outcome: CaseOutcome, ms: u64 },
      ColumnFinished { column: u32, #[serde(flatten)] outcome: ColumnOutcome },
      RunFinished { round: u32, code: i32, ms: u64, error: Option<String> },
  }

  pub struct TestColumn { pub id: u32, pub label: String, pub platform: String,
      pub class: Option<String>, pub size: Option<String>,
      pub device: Option<String>, pub engine: Option<String>,
      /// Why the whole column can't run here.
      pub skip: Option<String> }
  pub struct PlannedCase { pub id: String, pub name: String,
      pub groups: Vec<String>, pub skip: Option<CaseSkip> }
  #[serde(tag = "kind")]     pub enum CaseSkip { Ignored { reason: String }, NotApplicable { reason: String } }
  #[serde(tag = "outcome")]  pub enum CaseOutcome { Passed, Failed { message: Option<String> },
                                 Error { message: String }, Ignored { reason: String },
                                 NotApplicable { reason: String } }
  #[serde(tag = "outcome")]  pub enum ColumnOutcome { Passed, Failed, Error { message: String },
                                 Skipped { reason: String }, Stopped }
  pub enum WorkerState { Starting, Preparing, Ready, Stopped }
  pub enum TestStage { BuildTests, Before, CreateDevice, BuildApp, StartWorkers, After }
  ```

  - All enums are `snake_case` and `#[non_exhaustive]`. All types derive what
    `DevEvent`'s do, `JsonSchema` under `schema` included. Every `Option`
    field uses `#[serde(default, skip_serializing_if = "Option::is_none")]`.
  - `id` is the test's full libtest name and never changes. `name` is what
    people read (API-2). `groups` holds its suites.
  - Column ids number the plan's columns from 0 and stay the same in every
    round. `on` is the platform a stage is for, if it is for one.
  - One object: `{"v":1,"seq":88,"at_ms":102031,"type":"test",
    "event":"case_finished","column":1,"case":"adds_an_item","worker":"web 1",
    "outcome":"failed","message":"expected 1 row …","ms":4100}`.
  - `plain::render` returns `None` for it (BR-1), `render_verbose` describes
    it, `page::wants` is false, and `snapshot` ignores it.
  - `SCHEMA_VERSION` stays 1: a new event type is additive.
  - Serves: UC-1, UC-7.

- **API-2 `robot_test::display_name(name: &str) -> &str`**, next to
  `suites_of_test` in `harness.rs`. It cuts the `idea_suites_…` and
  `robot_only_…` segments off a libtest name:
  `pays::idea_suites_smoke::robot_only_ios` → `pays`. Serves: UC-1.

- **API-3 Where the runner emits**

  | Event | Emitted |
  |---|---|
  | `run_started` | `test::run`, once `jobs` is built, before anything compiles. A `Job::Skip` is a column with `skip` |
  | stage `build_tests` | around `build_test_binary` and `list_tests` |
  | stage `before`, `after` | around `run_hooks` |
  | stage `create_device` | around `provision::create` |
  | stage `build_app` | from the launch in `run_launch` until the app is up; around `gpu::build`. `log` is the dev session's log |
  | stage `start_workers` | around `start_workers` |
  | `column_planned` | for every column that can run, once the tests are listed, using the job's platform (`gpu::platform(size)` for GPU). Again in `run_launch` if `app_platform` answers something else |
  | `worker_changed` | `starting` when a worker is created, `preparing` when it changes column, `ready` when it can take tests, `stopped` when it is dropped |
  | `case_started`, `case_finished` | in `run_matrix`'s closure; otherwise from the suite's output (API-4) |
  | `column_finished` | once, when a column's `RunResult` is known, skipped columns included |
  | `run_finished` | after the `--after` hooks. `error` is set when the round ended before any column ran |

  - A test in `planned_tests`' `elsewhere` is planned with `NotApplicable`
    ("runs on ios, android"). An author's `#[ignore]` is planned with
    `Ignored`. Tests outside `--filter` and `--suite` aren't planned.
  - `message` for a failed test is the first panic: the line after the one
    containing ` panicked at `, then its `file:line` in brackets. `None` if
    the output has no such line.
  - Serves: UC-1, BR-3, BR-5.

- **API-4 Capture.** With a panel or `--events-file`, the runner captures its
  children's output. New files: `cmd/test/report.rs` (the reporter, the log
  folder, running a child) and `cmd/test/suite_output.rs` (the splitter).

  - The log folder is `<temp dir>/idealyst-test-<pid>/`: `run.log` for every
    event and stray line, and `r<round>-c<column>/<sanitized test>.log` for
    each test. It is deleted when the exit code is 0. Otherwise it is kept and
    the last line printed is `[test] logs: <folder>`.
  - Cargo and hooks run with piped output, and each line becomes a
    `DevEvent::Output` with source `cargo` or `hook`. This covers every child
    that inherits stdio today: `build_test_binary`, `workspace_package_dir`,
    `gpu::build`, `gpu`'s app, `run_hooks` and `provision`'s `.status()` calls.
  - A one-test process (`run_matrix`) writes to its log file directly.
  - A whole-suite process (`run_launch`) writes stdout and stderr to one pipe,
    which `SuiteSplitter` cuts into tests. Under `--test-threads=1` libtest
    prints `test <name> ... ` at the start of a line and flushes it before the
    test runs. A line starting so, with the name of a listed test that hasn't
    started, starts that test. `test <name> - should panic ... ` counts too.
  - The test before it ends at that moment, and the last one ends with the
    process. Its status comes from libtest's `--logfile`, as today, which has
    the line by then. An n/a record added to the results file since the test
    started belongs to it.
  - The output is also copied where it goes today: stdout, or the `--jobs`
    suite log. With the panel open, stdout gets nothing.
  - Serves: UC-2, UC-7, BR-2.

- **API-5 Command line**

  | Flag or variable | Does |
  |---|---|
  | `--interactive` | asks for the panel (Q-1) |
  | `IDEALYST_TEST_UI=panel` or `plain` | overrides the flag either way |
  | `--events-file <path>` | writes every event as a JSON line (Q-4) |
  | `NO_COLOR`, set and not empty | the panel draws no color |

  - The panel needs stdin and stdout to be terminals and `TERM` not to be
    `dumb`. Otherwise the run prints `[test] plain output: <why>` and carries
    on.
  - `resolve_ui` becomes `resolve_ui(flag, env, refuse: Option<&'static str>)`.
    Each caller works out why a panel can't open here, and the function only
    decides.
  - `--interactive` conflicts with `--parity`, `--plan` and `--list-suites`.
    With the variable set, those three ignore it.
  - Serves: UC-1, UC-6, UC-7, BR-11.

- **API-6 The panel**, `dev_tui::test_run`, with `model.rs`, `view.rs`,
  `panel.rs`, `labels.rs` and `mod.rs`.

  ```rust
  pub struct RunOptions {
      pub labels: Labels,
      pub color: bool,
      /// `r`: the failed boxes to run again.
      pub on_rerun: Arc<dyn Fn(Vec<Pick>) + Send + Sync>,
      /// The end of a log file, or why it can't be read.
      pub read_log: Arc<dyn Fn(&str) -> Result<String, String> + Send + Sync>,
  }
  /// Tests to run in one column. No cases means all of them.
  pub struct Pick { pub column: u32, pub cases: Vec<String> }
  pub fn run(events: Queue, opts: RunOptions) -> Result<(), host_terminal::RunError>;
  ```

  - `Controller`, with `new`, `key_handler`, `pump`, `pump_at` and `element`,
    is shaped like the one in `dev_tui`, so tests drive it the same way.
  - `Labels` has a field for each string and glyph, with an English default.
    Text with values in it is a function, such as
    `rerun: Rc<dyn Fn(usize) -> String>`, so a translation controls word order.
    `Labels` isn't `Send`; it is built on the panel's thread.
  - Shared with the dev panel and moved to `dev_tui::lines`: `Line`, `Tone`,
    `keyed`, `truncate`, `pad`, the spinner, `words`, `Words`, `Lines`, `Ink`,
    `Frame` and `Fill`. `view` and `panel` re-export the ones that are public
    today.
  - New: the model, the grid and its boxes, workers, the log pane, filters,
    keys, labels and no-color mode.
  - Serves: UC-1 to UC-5, BR-7, BR-10.

- **API-7 Stopping**, `cmd/test/stop.rs`. One `Stop` per process:
  `request()`, `requested()`, `check() -> Result<()>` and
  `watch(&Child) -> Guard`.

  - `request` sets the flag and sends SIGTERM to the process group of each
    watched child: cargo, hooks other than `--after`, and test processes.
    Those children lead their own groups when the panel is open.
  - `check` is called on each pass of every wait: `wait_for_registration`,
    `wait_for_session_web_server`, `wait_for_web_server`,
    `wait_for_initial_build`, `wait_until_ready`, `WorkerTemplate::read` and
    `gpu::run`'s startup loop. Also between launches, sizes and jobs, and
    before `run_queue` hands out a test.
  - The run then unwinds normally, so today's `Drop`s stop apps, browsers and
    servers. `--after` hooks run. A second Ctrl-C kills the watched groups and
    exits 130 at once.
  - A column the stop cut short gets `ColumnOutcome::Stopped` and
    `Outcome::Error("stopped before it finished")`, so the summary and the
    JUnit file name it.
  - On Windows there are no process groups to signal: the tests in progress
    finish first.
  - Serves: UC-5, BR-8, BR-9.

- **API-8 Rounds.** `test::run` splits into preparing (arguments, plan, keys,
  ports), which happens once, and `run_round(&Prepared, Option<&[Pick]>)`.

  - A round builds the suite, runs `--before`, runs the jobs and runs
    `--after`. A rerun is the same function with picks (Q-2).
  - Picks drop the columns, launches and jobs with nothing in them.
    `planned_tests` keeps only the picked names, and `select_tests` then always
    names its tests with `--exact`.
  - `merge(previous, next)` replaces the results of the tests that ran again. A
    column passes when each of its tests' latest result is not a failure.
  - The JUnit file is written after each round, from the merged results. The
    summary marks a test that failed and then passed: `reran <name>: passed`.
  - If a round fails before the tests are listed, `r` runs the whole round
    again: a pick per column, with no cases.
  - Serves: UC-4, BR-8.

## 5 Design

Drawn here rather than by a design agent: the panel is text, and the brief
asked for the layout. The mockups are plain text, so colors are described in
UI-3. When a mockup and the text differ, the text wins.

**UI-1 The panel, 100 columns**

- Serves: UC-1, UC-2.

```text
idealyst test · Shop · 4 workers, 4 busy · 01:42
━━━━━━━━━━──────  31/48  ✓ 28 passed  ✗ 2 failed  ⠹ 4 running  · 13 waiting  / 1 n/a  – 16 skipped

  workers
  web 0   ⠹ pays_with_a_saved_card                     web phone 390×844        3.2s
  web 1   ⠹ pays_with_a_saved_card                     web tablet 820×1180      2.9s
  web 2   ⠹ refunds_an_order                           web desktop 1440×900     0.8s
  web 3   ⠹ refunds_an_order                           web phone 390×844        0.4s

                                      web         web         web         ios
                                      phone       tablet      desktop     phone
                                      390×844     820×1180    1440×900    iPhone 17
                                      11/16 ✗1    10/16 ✗1    10/16       skipped
  signs_in                             ✓           ✓           ✓           –
  adds_an_item                         ✓          [✗]          ✓           –
  removes_an_item                      ✓           ✓           ✓           –
  opens_the_menu_by_swipe              ✗           ✓           /           –
  pays_with_a_saved_card               ⠹           ⠹           ✓           –
  refunds_an_order                     ⠹           ·           ⠹           –
  shows_an_empty_basket                ·           ·           ·           –
  keeps_the_basket_after_a_reload      ·           ·           ·           –
  rows 1–8 of 16 · 8 below

  ✗ failed  adds_an_item · web tablet 820×1180 · 4.1s · web 1
  expected 1 row in the basket, found 0 (tests/robot.rs:41)

arrows move · enter log · n next failure · s suite · p platform · t state · l run log · q quit
```

Top to bottom:

1. **Header.** The project, the workers and how many are busy, and the time.
   From round 2, also `rerun 1`. When finished: `finished in 03:10`.
2. **Progress.** A 16-cell bar, done/total, then a count per state. It is also
   the legend. States with no boxes are left out, except passed and failed.
3. **Workers.** One line each: its name, its test, its column and the test's
   time. A worker between tests says `starting`, `changing size` or `idle`.
   Open stages come first: `⠹ building the app · web · 1m 12s`. The block takes
   at most a quarter of the height, then says `… 4 more workers, 3 busy`.
4. **Grid.** Rows are tests in the suite's order; columns are in the plan's
   order. A column's heading is its platform (or engine, when it isn't
   Chromium), its class, and its size or device. Then comes its own done/total
   and failures. A heading line that would be empty in every column is left out.
5. **Position.** Which rows show, and how many are below, only when some
   don't fit. Filters are named here too: `suite: smoke · state: failed`.
6. **Detail.** The box at the cursor: its state, test, column, time and worker,
   then its message or reason. After a rerun: `failed, then passed on rerun 1`.
7. **Footer.** The keys that do something now.

| State of the run | What changes |
|---|---|
| Building, tests not listed yet | Stage lines, and the grid's headings over `waiting for the list of tests` |
| Finished, all passed | `finished in 03:10`; the workers block is gone |
| Finished with failures | The same; the cursor is on the first failure, and the footer starts with `r rerun 2 failed` |
| The round failed before its tests | `✗ building the tests failed: <error>`, with the run log open |
| A column never came up | Its boxes are `!`; the detail is the runner's message and the dev session's log |
| Nothing matches the filters | `no tests match · 0 clears the filters` |
| No tests | `no tests to run` |

**UI-2 Narrow and large**

- Serves: UC-1, UC-3.

```text
idealyst test · Shop · 4 workers, 4 busy · 01:42
31/48  ✓ 28  ✗ 2  ⠹ 4  · 13  / 1  – 16

                            1     2     3     4
                            11/16 10/16 10/16 –
  signs_in                   ✓     ✓     ✓     –
  adds_an_item               ✓    [✗]    ✓     –
  removes_an_item            ✓     ✓     ✓     –
  opens_the_menu_by_swipe    ✗     ✓     /     –
  pays_with_a_saved_card     ⠹     ⠹     ✓     –
  refunds_an_order           ⠹     ·     ⠹     –
  rows 1–6 of 16 · 10 below

  ✗ failed  adds_an_item · web tablet 820×1180 · 4.1s · we…
  expected 1 row in the basket, found 0 (tests/robot.rs:41)

arrows · enter log · n next · s p t filter · l · q quit
```

Width, in the order things give way:

1. The full form: names get 24 to 40 cells, columns 12 each.
2. If the columns don't fit, they become 6 wide with a number for a heading.
   The detail line names the cursor's column in full.
3. If they still don't fit, the grid scrolls sideways with the cursor.
   `‹ 2` and `3 ›` beside the headings count the hidden columns.

Under 100 columns the progress line drops its words and its bar.

Height, in the order things give way: the workers block shrinks to one line
(`4 workers, 4 busy`) under 24 rows, then the headings shrink to the numbered
form. The grid gets what is left and scrolls. Under 40 × 12 the panel shows
only the header, the progress line and `make the terminal bigger to see the
tests`.

Rows scroll to follow the run: the first running test stays in view until an
arrow key is pressed. `f` turns following back on. Only the rows on screen are
built, so a run of 300 tests at 6 sizes costs the same to draw as a small one.

**UI-3 Boxes**

- Serves: BR-4, BR-7.

A box is three cells: a space, the glyph, a space. At the cursor the spaces
are `[` and `]`.

| State | Glyph | Fill | Glyph color |
|---|---|---|---|
| waiting | `·` | none | `#8a8f98` |
| running | spinner | `#e5b443` | `#101214` |
| passed | `✓` | `#5cbf7c` | `#101214` |
| failed | `✗` | `#e5676b` | `#101214` |
| error | `!` | `#e5676b` | `#101214` |
| skipped | `–` | none | `#8a8f98` |
| n/a | `/` | none | `#8a8f98` |

- The colors are the dev panel's. Only boxes that ran are filled, so the grid
  fills in as the run goes. Red and green never differ by color alone.
- The fill is the background of a view with the text inside it. The terminal's
  `text` drops leading spaces, so the glyph is placed with a margin, as `Words`
  does.
- With `NO_COLOR`, nothing has a color or a fill. The glyphs and the brackets
  carry everything.
- The spinner moves about ten times a second, and only running boxes and busy
  lines redraw.

**UI-4 Log pane**

- Serves: UC-2.

```text
  adds_an_item · web tablet 820×1180                                  lines 11–14 of 14 · esc closes
  tap "Add to basket"
  wait for "1 item"
  thread 'main' panicked at tests/robot.rs:41:5:
  expected 1 row in the basket, found 0
```

- Enter opens the log of the box at the cursor, in the lower half of the
  screen; the grid keeps the upper half. Moving the cursor changes the log.
- `l` opens the run log instead: notes, cargo's output and the hooks'.
- It starts at the end and stays there until PageUp. Lines are cut at the
  width. The last 256 KB of a file is read, again whenever it grows.
- For an error, skipped or n/a box it shows the whole reason, wrapped. For a
  waiting box: `not started yet`.

**UI-5 Keys**

- Serves: UC-2 to UC-5.

| Key | Does |
|---|---|
| Arrows | Move the cursor. Home and End go to the first and last row |
| Enter | Opens or closes the box's log |
| PageUp, PageDown | Scroll the log if it is open, otherwise the grid |
| `n`, `N` | Next and previous failed or error box |
| `s`, `S` | Next and previous suite: all, each suite, no suite |
| `p`, `P` | Next and previous platform: all, then each |
| `t`, `T` | Next and previous state: all, failed, running, waiting, passed, skipped |
| `0` | Clears the filters |
| `f` | Follows the run |
| `l` | Opens or closes the run log |
| `r` | Reruns the failed boxes that the filters show, once the round is finished |
| `q` | Quits. While tests run, asks `stop the run and quit? y / n` |
| Esc | Closes the log or cancels the question. It never quits |
| Ctrl-C | Quits at once |

- "failed" in the state filter includes error, and "skipped" includes n/a. A
  row shows when any of its visible boxes matches. Its other boxes stay, so a
  failure can be compared across sizes.
- After `r`, filters and cursor stay where they are.

## 6 Cross-cutting

- Permissions: None.
- Security and privacy: test output and hook output can hold secrets, and the
  log folder is in the system's temp directory, like today's dev session logs.
  It MUST be created readable by its owner only (0700).
- Performance: capturing adds a pipe and a file per test. The panel MUST NOT
  slow a run measurably; T-15 compares.
- Offline and sync: None.
- Logging: `run.log` in the log folder (API-4).
- Rollout: additive. `dev-events`, `robot-test` and `dev-tui` get minors, and
  so does the CLI. Off a terminal nothing changes.
- Terminals: colors are 24-bit, as the dev panel's are. Without 24-bit support
  the colors can be wrong, and the glyphs still read.
- **A later `cargo test` or nextest source** emits the same `TestEvent`s. A
  column is one configuration (a package, a target or a feature set), `groups`
  holds the test binary, and a worker is a thread or a nextest slot. The panel
  already copes with what those sources lack: a test that starts without being
  planned gets a box then, and the total grows. Nothing in `dev_tui::test_run`
  may mention robots, bridges or devices.

## 7 Test plan

- **T-1** Plain output is unchanged. Proves: BR-1. Level: unit. Passes when:
  `note!` and the runner's raw lines render to the exact text of today through
  `PlainLines`, and every `TestEvent` renders to `None`.
- **T-2** The schema covers the events. Proves: UC-7. Level: unit. Passes when:
  `every_event()` has each `TestEvent`, `CaseOutcome` and `ColumnOutcome`, and
  all validate and round-trip.
- **T-3** `SuiteSplitter` cuts a suite's output into tests. Proves: UC-2, BR-3.
  Level: unit. Passes when: it gives the same cuts for the same bytes split at
  every position. The input includes a test printing `test other ... ` in the
  middle of a line, output with no final newline, a should-panic test, an
  ignored test, and a process that dies in its second test.
- **T-4** The worker pool reports every test. Proves: BR-2, BR-3. Level: unit
  (unix). Passes when: `run_matrix` over a stub test binary (a shell script
  that writes `--logfile`) emits a start and an end for each test, with n/a
  and failure messages, and returns the same `RunResult`s as with capture off.
- **T-5** The model folds a run. Proves: BR-3 to BR-6. Level: unit. Passes
  when: counts are right after each event of a scripted run that has a skipped
  column, a column that errors with tests waiting, an n/a found while running,
  a replanned column, a test that was never planned, and a rerun.
- **T-6** Goldens. Proves: UC-1 to UC-5. Level: unit, in
  `crates/tools/dev-tui/tests/test_run_grid.rs`, rendered through the terminal
  backend. 100 × 30: building, running, finished with failures, log open, run
  log open, filtered, nothing matches, quit question, rerun, build failed.
  60 × 24: running. 200 × 50: six columns. 60 × 24 with twelve columns:
  scrolled sideways. 36 × 10: too small.
- **T-7** State without color. Proves: BR-7. Level: unit. Passes when: the
  seven glyphs differ; with color each box has UI-3's fill; with `color: false`
  no cell has a color and the glyph grid is identical.
- **T-8** Large runs. Proves: UI-2. Level: unit. Passes when: with 300 tests at
  6 columns only the visible rows reach the screen's row list, the cursor is
  always in view, and an idle frame changes nothing.
- **T-9** Keys. Proves: UC-2 to UC-5. Level: unit. Passes when: each key in
  UI-5 does what it says, `r` sends exactly the failed boxes the filters show,
  and Esc never reaches the host.
- **T-10** Labels. Proves: BR-10. Level: unit. Passes when: with every label
  replaced by a marker, T-6's screens hold no default English.
- **T-11** Stopping. Proves: UC-5, BR-9. Level: unit (unix). Passes when: after
  `request()`, `run_queue` hands out no more tests and returns; a watched
  `sleep 60` ends within 2 s; each wait in API-7 gives up within 2 s.
- **T-12** Rounds and exit codes. Proves: UC-4, BR-8. Level: unit. Passes when:
  `merge` and `summarize` give the right code and summary for: failed then
  passed, failed twice, one test of a column rerun, a column that errored and
  then passed, and a stopped run.
- **T-13** Choosing the panel. Proves: UC-6, BR-11. Level: unit. Passes when:
  `resolve_ui` is right for each mix of flag, variable and refusal, for `dev`
  and for `test`.
- **T-14** Picks. Proves: UC-4. Level: unit. Passes when: a rerun of two boxes
  in different columns selects those tests alone, by `--exact` name, with
  `--include-ignored` when one is platform-bound.
- **T-15** A real run. Proves: UC-1, UC-7, BR-2. Level: e2e, on
  `crates/dev/robot-e2e/examples/robot-e2e-demo` with `--web --workers 2` at
  two sizes, and again with one worker. Passes when: the events' results equal
  the JUnit file's, no box is left waiting or running, and the time is within
  5 % of the same run without capture.
- **T-16** A real terminal. Proves: UC-4, UC-5, BR-8, BR-9. Level: e2e, in a
  pty. Passes when: after `q` and `y` mid-run the terminal is restored, the exit
  code is 130, `--after` ran, and no process of the run is left; and a failed
  test that is fixed on disk passes after `r`.

Unit-test suggestions: the panic message from old and new formats
(`thread 'x' panicked at` and `thread 'x' (123) panicked at`), `display_name`
on each marker combination, and the widths at each breakpoint of UI-2.

## 8 Work breakdown

Worker: one session runs WP-1 to WP-3 in order. WP-2 needs only API-1 from
WP-1, so a second worker MAY take it once those types have landed. Model:
Sonnet (`routine`). A strong model reviews, and runs T-15 and T-16.

- **WP-1 Events from the runner**
  - Implements: API-1, API-2, API-3, API-4, `--events-file` from API-5 (Q-4);
    BR-1, BR-2, BR-3, BR-5; UC-7.
  - Owns: `crates/dev/events/` (new `src/test_run.rs`),
    `crates/dev/robot-test/src/harness.rs` and its re-export,
    `crates/tools/cli/src/cmd/test.rs`, `cmd/test/workers.rs`,
    `cmd/test/gpu.rs`, `cmd/test/provision.rs`, new `cmd/test/report.rs` and
    `cmd/test/suite_output.rs`, the event table in `docs/hot-reload.md`, the
    test sections of `docs/robot.md` and
    `crates/mcp/catalog/guides/testing.md`, `CHANGELOG.md`.
  - Depends on: none. Land API-1 as its own first commit.
  - Done when: `cargo test -p dev-events -p robot-test -p idealyst-cli` passes,
    with T-1 to T-4.
  - Notes:
    - Keep `note!`'s call sites. Change its body to
      `dev_events::global().log(note_tag(), …)`. Raw `eprintln!` lines (the
      plan, traces, summary) become `global().output("test", text)`. Both
      render to today's text.
    - Set sinks with `global().set_sinks(…)`, not `install_global`: something
      may have used the global reporter already.
    - `plain::render`, `page::wants` and `snapshot::apply` match `DevEvent`
      without a `_` arm, so each needs the new variant.
    - Give `Size`, `Job::Skip` and `RunResult` a `column: u32`, set by one pass
      over `jobs` in result order after `merge_web`. Labels can repeat
      (`--viewport 390x844,390x844`).
    - An `ignored` result for a test already planned as skipped or n/a isn't
      emitted.
    - `list_tests` can fail and leave an empty list. Then no `column_planned`
      is sent and the splitter has no names, so it takes any line-start
      `test <name> ... ` as a start.
    - Use `std::io::pipe` for the one pipe, and drop the parent's write ends
      after spawning or the reader never ends.
    - `run_matrix` deletes its scratch folder at the end. Captured logs go to
      the log folder instead.
- **WP-2 The panel**
  - Implements: API-6, UI-1 to UI-5, BR-4, BR-6, BR-7, BR-10.
  - Owns: `crates/tools/dev-tui/`.
  - Depends on: API-1 from WP-1.
  - Done when: `cargo test -p dev-tui` passes with T-5 to T-10, and the dev
    panel's existing goldens are unchanged.
  - Notes:
    - Copy the harness in `tests/panel_grid.rs`. Freeze goldens with
      `IDEALYST_FREEZE_GOLDENS=1 cargo test -p dev-tui`, and read the diff.
    - Goldens hold glyphs only. Check colors on the `Grid`'s cells.
    - Model rules: a `column_finished` turns boxes still waiting or running
      into error, with its message or `the suite ended before this test`. In
      round 1 `column_planned` replaces a column's boxes; later it resets only
      the ones it lists. `case_started` for an unknown box adds it. A box keeps
      its earlier results for the detail line.
    - The view takes the log's text as an argument. Only `Controller` calls
      `read_log`, at most twice a second and only for the open pane.
    - The host quits on `q`, Esc and Ctrl-C when the key hook returns false.
      Consume `q` and Esc always, call `host_terminal::request_quit()` to quit,
      and leave Ctrl-C to the host.
    - A row's key must change only with what it shows, or every frame rebuilds
      the grid.
    - Update the crate's description in `Cargo.toml`, but not its version.
- **WP-3 Joining them: `--interactive`, stopping and reruns**
  - Implements: the rest of API-5, API-7, API-8; UC-1 to UC-6; BR-8, BR-9,
    BR-11; Q-5.
  - Owns: `crates/tools/cli/src/cmd/test.rs`, `cmd/test/`, new
    `cmd/test/stop.rs`, `crates/tools/cli/src/dev_log.rs`. May touch
    `cmd/dev.rs` for `resolve_ui`'s call and `StderrToLog`'s visibility. The
    docs WP-1 lists, and `CHANGELOG.md`.
  - Depends on: WP-1, WP-2.
  - Done when: `cargo test -p idealyst-cli` passes with T-11 to T-14, and
    `docs/robot.md` and the testing guide describe the panel, its keys, the
    exit codes and `IDEALYST_TEST_UI`.
  - Notes:
    - The panel holds the main thread. The runner gets its own thread with an
      8 MB stack, and waits on a channel for a rerun or the end.
    - Open the panel after arguments, plan and session keys are checked, so
      those errors print plainly.
    - Order on quitting: the panel returns and the terminal is restored; drop
      `StderrToLog`; set the plain sinks; request the stop if a round is
      running; join the runner; print traces and the summary; call
      `retention::Session::finish()`; exit. `process::exit` skips `Drop`.
    - `run_queue` unwraps every result. With a stop some tests never ran, so it
      must return `Option`s and `run_matrix` must handle `None`.
    - `run_job` drops `TestBuilds` at its end, which deletes the native
      wrapper's build. Keep them until the panel closes, or a rerun on iOS or
      Android builds from nothing. Drop them before `process::exit`.
    - `ctrlc::set_handler` works once per process. One handler does both jobs:
      quit the panel or request the stop, and on the second signal kill and
      exit 130.
    - Extra `--before` runs on a rerun are intended: the round before it ran
      `--after`.

## 9 Decisions and questions

- **D-1** `idealyst test` first. The events must also suit a `cargo test` or
  nextest source, which is built later. By: Nicho, 2026-12-31, as recorded on
  #4383.
- **D-2** Plain lines when not on a terminal, as today. By: Nicho, on #4383.
- **D-3** One new `DevEvent` variant rather than a second event stream. Why:
  the reporter, queue, JSON and plain sinks, and the schema check all work as
  they are. By: author.
- **D-4** The panel is a module of `dev-tui`, not a new crate. Why: it shares
  the drawing code, the test harness and the CLI's existing dependency. By:
  author.
- **D-5** The suite keeps running as one process per column without
  `--workers`, and its output is split. Why: one process per test would be
  easier to watch, but tests that share state would then behave differently
  under the panel (BR-2). By: author.
- **D-6** The panel stays open when the run ends, until you quit. Why: reading
  failures and rerunning happen then. By: author.
- **D-7** Rerunning waits for the round to end. Why: the workers are busy, and
  two sets of results for one column at once would need a second queue. By:
  author.
- **D-8** A device the run booted is still shut down after its row, so a rerun
  boots it again. `--keep-devices` avoids that. Why: several simulators left
  running are heavy. By: author.
- **D-9** Section 5 was filled by the spec's author. Why: the manager's brief
  asked for the layout and a mockup in the spec. By: manager.

Each question has a pick, so approving the spec with "your picks" settles all
five.

- **Q-1 When does the panel open?** Owner: Nicho. Blocks: WP-3.
  - A) Only with `--interactive` or `IDEALYST_TEST_UI=panel`, as `idealyst dev`
    does. **Pick.** The panel stays open at the end, so a script or git hook
    run from a terminal would hang if it opened by itself.
  - B) Always on a terminal, with `--plain` to turn it off. You never have to
    ask for it, but `idealyst test && …` waits for `q`.
  - Switching from A to B later is a one-line change.
- **Q-2 What does a rerun test?** Owner: Nicho. Blocks: WP-3.
  - A) The code on disk now: it builds the suite and app again, then runs the
    failed tests. **Pick.** You can fix a test and press `r`. With nothing
    changed the builds have little to do, but the app does start again.
  - B) The same build as the first round. Results are from one version of the
    code, but a fix needs a new run, and the app must stay up or skip building.
- **Q-3 If a failed test passes on a rerun, does the run pass?** Owner: Nicho.
  Blocks: WP-3.
  - A) Yes, exit 0, and the summary names the tests that needed a rerun.
    **Pick.** It fits Q-2 A, where you fix and rerun. CI has no panel, so no
    flaky test gets through there this way.
  - B) No. Any failure in the first round makes the exit code non-zero.
- **Q-4 Add `--events-file` as well?** Owner: Nicho. Blocks: WP-1.
  - A) Yes. **Pick.** You didn't ask for it. `idealyst dev` has the same flag,
    the sink exists, and it lets a real run be checked without a terminal
    (T-15).
  - B) No. The events feed only the panel, and T-15 needs a test-only hook.
- **Q-5 Should Ctrl-C in a plain run clean up too?** Owner: Nicho. Blocks:
  WP-3.
  - Today `idealyst test` has no Ctrl-C handler, and it starts `idealyst dev`
    in its own process group. From reading the code, Ctrl-C ends the runner and
    leaves that session running, which would hold the `test` key against the
    next run, and `--after` hooks don't run. I haven't run it to confirm.
  - A) Yes, use API-7's stop there as well. **Pick.** It is the same handler.
    It changes plain mode only on Ctrl-C: teardown, then exit 130.
  - B) No, leave it, and file it separately.

## 10 Alternatives considered

- **A TUI library such as ratatui.** The dev panel already runs on the
  framework's terminal backend, with golden tests. A second toolkit would share
  none of that.
- **Reading the `[test …]` lines.** They don't say when a test starts, and
  parsing them would freeze their wording.
- **A denser map: one-cell boxes, no names, one block per column.** It shows
  300 tests at once, but a box needs its name to mean anything. The per-column
  counts and the state filter give the overview. It could be a second view
  later.
- **One line per column instead of a grid.** That is the summary printed today.
  It can't show the same test failing at one size only.
- **Nextest running the suites.** It would bring its own events. The runner
  assigns tests to app copies and changes their size between tests, which
  nextest doesn't do.

## Changelog

- 0.1.0 2026-12-31: first draft.
