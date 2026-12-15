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
