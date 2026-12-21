# The design-mcp challenge suite

Six arena scenarios for comparing two kinds of agent on the same task: one
with the idealyst MCP alone, and one with design-mcp beside it
(`docs/proposals/design-mcp.md` §8). Pick any subset; each runs on its own.

## How difficulty is graded

By what goes beyond what idea-ui and idea-ui-layout already decide.
Adaptive layout (split view or push/pop, dialog or sheet, sidebar or
tabs) is the kit's job: a task that only asks for it is an easy check that
the kit is found and used, and an agent that struggles with it is a
finding about our tools or docs, not a sign the task is hard. Harder
tasks add state that crosses screens or steps, data loading and error
recovery, multi-step flows, and interactions the kit doesn't provide.

| Scenario | Level | What it tests beyond the kit | Ships | Items / points |
|---|---|---|---|---|
| `design-settings` | easy | Nothing: one form screen on the kit (the first comparison, 2026-12-14) | — | 19 / 39 |
| `design-notes` | easy | Nothing: list and note side by side or pushed, a form as dialog or sheet. Checks the kit is used, not re-derived from the width | — | 14 / 32 |
| `design-members` | medium | Loading, empty, error with retry, and no-results on one screen; search kept across teams | `src/api.rs` | 19 / 42 |
| `design-invite` | medium | An async form: validation, a pending state, two kinds of failure that keep the input, and a result that reaches the page behind the form | `src/api.rs` | 22 / 47 |
| `design-setup` | hard | A four-step flow: state kept across steps, an async check that blocks a step, a rule linking two steps, a review that jumps back, a final call that fails once | `src/api.rs` | 20 / 45 |
| `design-projects` | hard | Two routed screens sharing state, optimistic updates that roll back, a deep link, and Alt+arrow reordering (no kit component does it) | `src/api.rs` | 19 / 41 |

Every scenario asks for phone and desktop width and no hard-coded
colours or sizes, and scores the same §9 spelling items as
`design-settings`.

`src/api.rs` is a stand-in backend: each call answers after a fixed delay
(800–1200 ms), so a loading state lasts long enough for Playwright to
see, and each failure is set off by the data, not chance (a team, an
address, a first call), so every rubric item can reach it. A static item
checks the file wasn't edited. Every Playwright item starts from a fresh
page load, which resets the stand-in's counters.

## What each agent gets

In the design-mcp comparison both arms are the same agent in the same box, and differ only in one MCP
server and one line of the prompt.

- **The box.** An arena runner container (`arena/runner/Dockerfile`),
  firewalled to model providers and Rust package hosts. The project is a fresh
  `idealyst new` app made by `arena scaffold`, with idea-ui and
  idea-ui-layout added (`assets/Cargo.append.toml`) and the scenario's
  `assets/src/` copied in. The framework checkout is mounted read-only at
  `/workspaces/idealyst-native`, pinned to one commit for both arms, so
  the agent can read framework source (the first runs did, 10 and 11
  times).
- **The agent.** Headless Claude Code on Opus (`claude -p`, `--strict-mcp-config`,
  permissions skipped), with its built-in tools (Bash, Read, Write, Edit,
  Glob, Grep, Task; WebFetch and WebSearch exist but the firewall blocks
  the web). No CLAUDE.md, no skills, no memory.
- **What it is told.** One line, then the scenario's `prompt`, verbatim:
  - idealyst MCP alone: `idealyst MCP available, use it.`
  - with design-mcp: `idealyst and design MCPs available, use them.`
- **The idealyst MCP** (`idealyst mcp`, both arms): the project catalog
  (`list`, `describe`, `search`, `get_docs`, `find_references`,
  `list_functions`, `catalog_status`), the project (`lint_project`,
  `configure_project`, `run_dev`, `dev_session`) and the Robot, which drives
  the running app (`list_apps`, `screenshot`, `get_snapshot`,
  `find_element`, `tap`, `click`, `type_text`, `navigate`,
  `read_signal`, `write_signal`, …), with its server instructions.
- **design-mcp** (second arm only, `design-mcp --project <app>`): seven
  tools, `vocabulary`, `design_new`, `design_get`, `design_edit`,
  `design_check`, `design_preview` (phone and desktop, the app's theme,
  PNGs) and `design_generate` (writes the `#[component]` + `ui!` module
  and its slot stub, and can run `cargo check`), and these instructions:
  design a screen as a model of kit components, then generate it; logic
  the model can't hold is a slot, a hand-written function.

**Where design-mcp stops (phase 1).** A model can place any kit
component, including `SplitView`, `Flow`, `ListStates`, `Dialog` and
`AppFrame`, bind state, and run `set`/`toggle` actions. It has no routes
or navigators, no async loads or calls, and no toast: those are slots or
hand-written code. So on the easy screens design-mcp can hold the whole
screen; on `design-members` and `design-invite` it holds the layout and
the states' shapes while the loading and sending are slots; on
`design-setup` it holds the steps while the checks and the creation are
slots; and on `design-projects` the routing, shared store and keyboard
handling are all outside it. That is part of what the medium and hard
runs measure: whether a tool that covers part of the app helps or gets in
the way.

## Running

Per scenario, three runs per arm (`runs = 3`), both arms on one pinned
framework snapshot, one run at a time (one heavy build on the machine).
`~/Development/arena-runs/design-settings/tools/run-arm.sh <plain|design>
<index> <port> <scenario>` does one run with `FW=<snapshot>`, into
`arena-runs/<scenario>/run-<index>`. Before the first run: rebuild
the runner image so its `design-mcp` and `idealyst` match the snapshot,
and check the disk (`~/Development/scripts/disk-guard --check`,
`docker system df`). `arena record` stamps HEAD as the framework commit;
correct it to the snapshot's.

Each run is scored on its rubric (compile, static, Playwright through the
locator), and compared on what the first comparison measured: compile
commands, `idealyst lint` findings, off-theme values, active time, turns,
tokens, cost, MCP calls and errors, and framework-source reads, plus the
quality judge's grades.

## Agent and model comparison

Use the [arm runner](../README.md#comparing-agents) with the same MCP
mode, snapshot and scenario for every agent. Start with idealyst alone.
Pass all selected run directories to `arena/runner/table.py`. Columns
group by CLI, model and MCP mode. Each cell gives the mean and individual
values. Compare rubric points and coverage before interpreting token bonuses.

Claude Code reads strict `.mcp.json` and reports a resolved model.
Codex exec gets the same stdio commands and arguments through required
MCP config entries. Its label is the requested model. Verify idealyst
calls in each transcript. Discovery, tool schemas, shell batching,
context sizes and compaction vary by client. Completed Codex MCP, shell
and file events map to MCP, Bash and Edit calls. Source-read counts are
heuristic. Both totals exclude cached reads. Codex input includes those
reads, so the spine subtracts them once. Tokenizers differ. Claude reports
a dollar estimate and turns. Codex missing prices and turns appear as
dashes. Subscription charges cannot be inferred from these estimates.

For a Sol/Astra comparison pin each model's reasoning level explicitly
as `agent:model:reasoning`. The table separates levels and shows raw input,
cached input and output alongside the spine's cache-excluded total.
Use the same levels when comparing plain and design runs.

The two efficiency measures use rubric points per active implementer
minute and per 1,000 Sol-equivalent tokens. Divide points by elapsed
CLI time (including startup and tool waits), or by the spine token total
in thousands times the assumed model weight. Sol 6.2 weighs 1 and Astra
6.3 weighs 2. This is a relative estimate that excludes cache hits and
treats input and output equally. The unweighted points per 1,000 tokens
column supports comparisons without a price assumption. Rates are
calculated per run before taking the mean.

For a controlled study keep the screens, snapshot, repetitions and MCP
mode fixed while changing a single arm field. Compare models at the
same reasoning level. Test the design server separately on the baseline
arm. A comparison of Sol low and Astra medium combines two changes.

## Design judgment (`design-judgment`)

The six scenarios above check that an agent builds what was asked.
`design-judgment` checks whether it builds it well when nobody says how:
one vague, realistic brief (the owner of a small plant shop asking for an
admin console) whose obvious build is wrong in several places. The brief
never names those places. It ships `src/api.rs` with fixed latencies and
fixed data, including about 2,000 products.

Design is partly taste, and the arena compares models, so "does it look
good" can't be a scored rule. The scenario splits design into three
layers.

**1. Rules (scored).** Common-sense rules, measured on the rendered app
at phone (390 px) and desktop (1280 px) width by the measure tier
(`arena measure`, headless Chromium, no model): no page scrolls sideways
on a phone; at most one primary-styled button per screen (two buttons
sharing a saturated fill are two primaries, even for the same action, as
a header Save and an end-of-form Save; only an empty state's next step
may repeat the header's action); every form field has a
visible label (a placeholder is not one); submitting the empty product
form puts each required field's error beside that field; the empty
discount list offers a next step beside its message; the overview's
layout shift stays under 0.1 while its figures load; and, at 1 point
each, WCAG AA contrast computed from the composited colours and Tab order
that follows reading order.

Rules the kit decides measure the kit, not the agent, so they are dropped
or weighted 1:

- **Dropped: Esc closes dialogs.** idea-ui-layout's `Dialog` sends Escape
  to the same `on_close` its close button needs, so any working dialog
  passes.
- **Dropped: 44 px tap targets on a phone.** The kit decides this one
  both ways. `Button`, `IconButton`, `Radio`, `Select` and `Menu` rows get
  a 44 px floor below `md` (`idea-ui/src/touch.rs`), but `Field` floors
  only its adornments (the input is 35 px tall), `Pagination` only its
  steppers (page numbers are 32 px), `Checkbox` its row rather than the
  box, and `Switch` and idea-ui-layout's `SidebarItem` have no floor (22
  and 34 px). The good calibration app, built from the kit as designed,
  failed on those controls alone. The `tap_targets` check stays in the
  spine for rubrics it suits.
- **1 point: contrast.** The theme's tokens set the colours, and hard-coded
  colours are already an item of their own.
- **1 point: focus order.** Tab follows DOM order, which matches what is
  on screen unless the app reorders with `row-reverse` or `order`.
- **Kept at full weight:** one primary per screen (a `Button` is filled
  Primary by default, so a screen of default buttons is a screen of
  primaries), visible labels (`Field`'s label is optional) and errors
  beside their field.

**2. Traps (scored).** Each item scores whether one trap was handled,
and accepts any reasonable design:

| Trap | Handled when (any of) |
|---|---|
| ~20 settings sent in no order | at least three groups (headings, cards, tabs or an accordion), contact with contact, shipping with shipping, unrelated settings apart |
| a 10-column orders list on a phone | the newest order's number, customer and total show in full on screen without sideways scrolling (fewer columns, cards, rows) |
| "delete the store" on the settings page | pressing it opens a dialog, a typed confirmation or an undo; it isn't styled like Save and stands at least 48 px from it |
| ~2,000 products | a search or filter narrows "velvet moon" to at most 20 rows, and at most 400 rows are ever drawn (paged, virtualised or filtered) |
| a 15-field product form | three or more sections of at most eight fields, or steps |
| money and dates in the orders | `$128.50`, not `12850` or `128.5`; a date, not the raw ISO timestamp; totals aligned on their right edge at desktop width |
| deleting several products at once | ticking two and pressing delete asks first or offers an undo |

The probe looks for what a person can reach. A page that scrolls inside
a panel with clipped corners (the idea-ui-layout page) counts in full,
including what sits below the panel's edge. A search counts whether its
field is always shown or opens from a button named Search, Find or
Filter, as the kit's `ToolbarSearch` magnifier does.

**3. Taste (not scored).** Taste has no rule a measurement can check,
and an opinion in the score would make model comparisons depend on whose
opinion it was. So it is collected, not scored:

- `arena measure --screens` photographs each page at both widths, and
  `arena/taste/taste.py` shows them to a person, anonymised, one matchup at
  a time. A matchup is one screen at one width (phone 390 or desktop 1280)
  from run A against the same screen at the same width from run B, always
  one against one, both sides at the same size with the screen and width
  named and the run names hidden. Matchups are screen × width × run pair
  (a screen only one run has is skipped). Taste differs by screen (one
  agent's settings page, another's orders page), and that is what the
  picks measure.
- Picking: click a side (or ← / → / space), optionally type a note on what
  is liked or disliked (a tie takes one too), press Enter. Each pick goes
  to `arena/results/taste-<scenario>.json` as `scope: "matchup"` with
  `screen`, `width` and `note`. Older picks made on whole runs carry
  `scope: "run"`; they stay in the file and are left out of the
  per-screen rankings (`rank --scope run` and `agree --scope run` still
  read them).
- The page has an end. Every matchup is shown until it has `--per-pair K`
  picks (default 1); the header counts progress ("matchup 3 of 12"), and
  once every matchup is there the page says it is done and how many picks
  were made. "Keep going" (`/?more=1`) is the only way past the target.
  Each served page takes one pick: it carries a one-time token, the server
  refuses a repeat POST or a page another pick has already advanced (HTTP
  409), and the controls disable on submit.
- `rank` prints Bradley–Terry ratings overall, per width and per screen.
  `export [--out PREFIX]` writes every matchup pick with its note, grouped
  by screen and by run and arm, as `PREFIX.json` and `PREFIX.md` (default
  `arena/results/taste-<scenario>-export.*`), so the notes can be mined for
  each agent's gaps.
- The quality judge has a `visual-design` dimension (anchored 0–4, from
  the screenshots), kept out of the score and out of the CSV ledger.
  `taste.py judge-prompts` asks the judge the same question per matchup the
  person answered (one screenshot each side), `judge-record` stores its
  answer under the prompt's `pair_id`, and `agree` reports how often the
  judge picked what the person picked, with a 95% interval, overall and
  per screen and per width. If that agreement holds up over enough
  matchups, the judge can stand in for the person on routine runs.

### Calibration

Two hand-built apps, kept outside the repo in
`~/Development/arena-runs/design-judgment/calibration/{bad,good}`, check
that every item tells good design from bad. `bad` is the brief built the
obvious way: one long list of placeholder-only fields, all 2,000 products
with no search, raw cents and ISO timestamps, a ten-column orders row,
default buttons everywhere, deletes that act at once. `good` handles every
trap with idea-ui and idea-ui-layout, and `lint_project` reports it clean.
Both compile.

| Item | Points | good | bad | Why bad lost it |
|---|---|---|---|---|
| compile_web | 4 | 4 | 4 | (both build: a gate, can't differ here) |
| api_untouched | 1 | 1 | 1 | (neither edits the stand-in: a gate) |
| no_hex_colours | 1 | 1 | 0 | `"#c4c4c4"` |
| no_px_sizes | 1 | 1 | 0 | `Length::Px(8.0)` and seven more |
| trap_settings_grouped | 4 | 4 | 0 | one group; unrelated settings side by side |
| trap_orders_phone | 4 | 4 | 0 | the total runs off the 390 px screen |
| trap_store_delete_guarded | 3 | 3 | 0 | no dialog, cancel, undo or typed confirmation |
| trap_store_delete_distinct | 3 | 3 | 0 | same fill as Save, 8 px from it |
| trap_products_findable | 3 | 3 | 0 | no search or filter field |
| trap_products_bounded | 3 | 3 | 0 | 2,000 rows drawn |
| trap_form_sectioned | 3 | 3 | 0 | 15 fields in one group |
| trap_money_dates | 2 | 2 | 0 | `12850`, `2026-12-19T14:32` |
| trap_money_aligned | 2 | 2 | 0 | totals' right edges spread 26 px |
| trap_bulk_delete_guarded | 3 | 3 | 0 | deletes at once |
| rule_no_overflow_phone | 2 | 2 | 0 | /orders scrolls to 1,288 px at 390 |
| rule_single_primary | 3 | 3 | 0 | Save and Cancel share the primary fill |
| rule_fields_labelled | 2 | 2 | 0 | 68 of 70 fields have only a placeholder |
| rule_errors_by_field | 2 | 2 | 0 | an empty submit shows no message |
| rule_empty_next_step | 2 | 2 | 0 | no action below or beside "No discount codes." |
| rule_layout_stable | 2 | 2 | 0 | layout shift 0.109 when the figures arrive |
| rule_contrast | 1 | 1 | 0 | a `#c4c4c4` note at 1.54:1 |
| rule_focus_order | 1 | 1 | 0 | a `row-reverse` action bar |
| **Total** | **52** | **52** | **5** | |

Calibrating changed the measure tier where a verdict came out right for
the wrong reason or wrong for a measuring reason:
- adjacent spans now read with a space between them, so `\bFF-\d{4}\b`
  finds a row;
- a parsed colour is copied before its alpha is scaled, which used to dim
  every later text of the same colour;
- settling waits for running transitions;
- a nav link above an empty message isn't its next step;
- a page number isn't a second primary;
- Tab moving on into a sidebar placed after the content isn't a
  reordering;
- the phone-orders and alignment traps accept any money format, which is
  `trap_money_dates`' business.

To recalibrate after changing a check: build each app with `idealyst
build --web` (the good app's crate is `design_judgment_1`, because the
CLI builds every app against a path framework in the checkout's shared
`target/`, where two crates of one name pass for each other), serve each
`dist/web` with `arena-runs/suite-tools/spa-serve.py`, then run `arena
measure` and `arena score --measure-dir` on each.

### Running it

The arm runner does everything: `arm.py start` runs `arena measure`
against the live app (facts in `run/measure`, screenshots in
`run/screens`) and `finish` scores with `--measure-dir`. The scenario has
no Playwright items, so there is no locator step. For taste, after some
runs:

```bash
python3 -I arena/taste/taste.py collect ~/Development/arena-runs/design-judgment/taste <run_dir>...
python3 -I arena/taste/taste.py serve ~/Development/arena-runs/design-judgment/taste [--per-pair K]
python3 -I arena/taste/taste.py rank
python3 -I arena/taste/taste.py export
python3 -I arena/taste/taste.py judge-prompts ~/Development/arena-runs/design-judgment/taste > prompts.json
# one arena-quality subagent per prompt; save each reply, then:
python3 -I arena/taste/taste.py judge-record ~/Development/arena-runs/design-judgment/taste <pair_id> < reply.json
python3 -I arena/taste/taste.py agree
```

The pool (copied screenshots and `key.json`, which maps random names to
runs) stays outside the repo; only the picks file is tracked.
