# MCP Arena

A benchmark for how well an AI uses the **idealyst MCP server** to build
cross-platform apps. The implementation AI runs in isolation with the MCP
server as its *only* source of documentation and app introspection (Robot is
itself an MCP tool). Each scenario is scored against a secret, objective rubric
— never by an LLM judge.

## The pieces

```
arena/
  Cargo.toml          its OWN workspace (decoupled from the framework's)
  spine/              the deterministic Rust core — this is what's built so far
  scenarios/          tasks + secret rubrics (TOML)
    todo-app/
      scenario.toml   PUBLIC: the prompt the agent receives
      rubric.toml     SECRET: atomic, tiered, objectively-checkable items
  agents/             the LLM-driven half: implementation / locator / feedback
  runs/               per-run artifacts (gitignored)
```

## How a run works

1. **Isolate.** Scaffold a fresh idealyst app in a temp dir, repoint its
   idealyst deps at this working tree (so the run tests the *current* framework
   + MCP), connect only the idealyst MCP, and disable web/other doc sources.
2. **Preamble.** The agent gets one identical line — *"idealyst MCP available,
   use it"* — plus the scenario's `prompt`. Nothing about *how* to navigate the
   MCP; that would mask the doc deficiencies the arena exists to find.
3. **Implement.** The agent codes, building/running via the CLI and
   introspecting **only** through Robot (an MCP tool). The framework is mounted read-only. The spine counts
   apparent source reads as documentation bypasses.
4. **Verify.** Each rubric item is checked at its tier (below). The evaluator
   *does* get Playwright/CLI.
5. **Score + feed back.** A score per run, plus a two-pass feedback report that
   points at MCP improvements (it doesn't change the score).

## Two epistemologies, kept separate

- **Robot** = the framework's self-report — what the agent can see.
- **Playwright** = platform truth — what the evaluator can see.

When they disagree (the agent wrote the right code, Robot says fine, the
platform renders wrong), the agent is **not** penalized: the gap becomes a
*framework finding* in the feedback report. This is encoded as
**divergence neutralization** — an `outcome` item that fails while its
`depends_on` `decision` item passed is removed from the score and surfaced as a
finding.

## Rubric tiers

| tier | checks | cost |
|---|---|---|
| `compile` | `idealyst build <target>` / `cargo check` succeeds | low |
| `static` | regex/AST assertion over produced source | lowest |
| `robot` | a Robot verb against the app's self-report | mid |
| `playwright` | platform truth via the `arena-locate` skill | high |
| `measure` | platform truth without a model: `arena measure` reads geometry and computed styles from headless Chromium | mid |

All five tiers are wired. `robot` + `playwright` need a live app: `arena
build <proj> --robot`, then `arena live <proj>` (serve + relay + headless
client) stays up while `arena score --locate-dir …` verifies. `live` serves
deep links: a path with no file extension that isn't a file gets
`index.html`, so a routed app loads at `/projects/2`; a missing asset is
still a 404. The locator is
the `arena-locator` subagent; its `{passed, evidence}` replies persist via
`arena verdict`. Items with no live app or verdict `skip` (never for/against).

`measure` items hold a deterministic design check in
`[item.assertion.measure]` (`check = "tap_targets"`, `"contrast"`,
`"grouped"`, … — the full list is `MeasureSpec` in
`spine/src/measure/mod.rs`). `arena measure <scenario> --base-url <url>
--out <run>/measure [--screens <run>/screens]` loads each item's pages in
a fresh headless Chromium page, does the clicks and key presses its check
needs, and writes the raw facts (boxes, composited colours, accessible
names, text) to `<item_id>.json`; `arena score --measure-dir` judges them.
The verdict is a pure function of the facts, so re-scoring never changes
it. `--screens` also photographs the scenario's `screens` pages at 390
and 1280 px for the taste tool (`arena/taste`). The arm runner measures
right after `arena live` comes up and passes `--measure-dir` on finish.

## Item classes

- `decision` — did the agent pick/wire the right thing (source/Robot-verifiable).
  Always the agent's responsibility.
- `outcome` — does it actually render/behave (platform truth). Gated on a
  `decision` via `depends_on` for the neutralization rule above.

## Scoring

```
final = rubric_points + token_bonus
  token_bonus ∈ [0, ε),  ε < smallest rubric item value
```

Rubric points dominate; the token bonus can never outrank a single rubric
point but always breaks ties toward the cheaper run. `mcp_payload_tokens` is
tracked separately — it's the dial *you* watch when deciding whether a doc edit
earned its length.

## Aggregation

Run each scenario N times. The headline signal isn't the mean — it's the
**per-item pass-rate**: an item passing 8/8 is well-documented; 3/8 is a doc
*ambiguity*, not mere model variance, and is exactly where to improve the MCP.

## Results over time

`arena record <scenario_dir> <run_dir>` appends each run to a repo-tracked
CSV pair under `arena/results/`: `<scenario>.csv` (one summary row per run —
score, tokens, process metrics, judge grades, framework commit) and
`<scenario>-items.csv` (long format, one row per rubric item per run — the
shape per-item pass-rate-over-time queries want). Append-only with a
duplicate guard (`--force` to re-record); columns are flat and stable so the
files can lift into a database table unchanged when the time comes.

## CLI

```
cargo run -p arena-spine --bin arena -- verify scenarios/todo-app <project_dir>
cargo run -p arena-spine --bin arena -- metrics <transcript.json>
```

## Comparing agents

Use Python 3.11+ from the repo root. Build the host spine for recording
and the runner from one committed snapshot. Set `FW` to an extracted
`git archive` under the runs directory, with a writable `target/` and
the same short SHA in `.arena-commit` and Docker build argument `COMMIT`.

Choose `claude:opus`, `claude:sonnet`, `claude:haiku`, `codex:MODEL`
or `dsh:MODEL`.
The launcher reads only the selected subscription login at runtime.
Claude uses `~/.config/arena/claude-oauth-token`. For Codex set
`ARENA_CODEX_AUTH` to a ChatGPT CLI login file outside the checkout
(default `~/.config/arena/codex-auth.json`). The file mounts read-only
and the disposable container gets its own writable copy. Refreshes stay
in that container. Never put a login in a build context or results.

```bash
python3 arena/runner/arm.py start design-settings 8 claude:opus
# Run the locator on each locate-prompts.json item from a fresh page.
# Save its raw reply as reply-<item_id>.json in the same run directory.
python3 arena/runner/arm.py finish design-settings 8 claude:opus
python3 -I arena/runner/table.py "$FW"/../design-settings/run-8
```

Use a fresh index for every arm. Pass `--mcp design` on both commands
to add design-mcp. The Codex launcher passes the container's `CARGO_HOME`
and `RUSTUP_HOME` to design-mcp so it can run Cargo for project discovery.
Start waits for the firewall, warms the catalog,
captures native events after an `arena.arm` line, builds and serves.
Finish applies verdicts, scores inside the runner, records the snapshot
in both CSVs and removes the container. Historical rows gain empty
columns on first append. Run tests with `python3 -B -m unittest discover
-s arena/runner` and `cargo test --manifest-path arena/Cargo.toml -p arena-spine`.

For Codex use e.g. `codex:gpt-6.2-sol:low` or
`codex:gpt-6.3-astra:medium` on both start and finish.

`dsh:NAME[:EFFORT]` runs the DeepSeek Harness on a `[[models]]` entry
in Lumicode's `~/.lumicode/models.toml` (or `ARENA_DSH_MODELS`), e.g.
`dsh:TimQwen:low`, on scenarios and small tasks alike. The scenario
scorer reads dsh's `--json` events: `tool_call`/`tool_result` pairs
become the call log (its lower-case built-in tools map to the Claude
names the framework-source read count matches), and each `step_end`
status supplies that model call's usage. The image has no Node, so
`runner/dsh-toolkit.sh` installs Linux Node and dsh once in a throwaway
Node container under `~/.cache/arena` (or `ARENA_DSH_TOOLKIT`), and the
run mounts that tree read-only. After the firewall applies, the run adds
an allow rule for the entry's endpoint host. The key comes from the
entry's environment variable or Keychain item. It is passed by name to
the implementer's `docker exec` only, and the runner replaces any copy
in the run directory with `<redacted>`. dsh runs headless with
`--json`, full access and approval `never`, like the other arms'
bypass flags. Its overlay (`dsh-overlay.yml` in the run directory)
names the provider, attaches the idealyst MCP and turns off the same
tool plugins as Lumicode's dsh sessions. Like Lumicode, it declares image
input when the entry sets `images = true`. It also turns off dsh's
session-title model call, so every model call is a counted step. An
effort becomes the model's only `reasoning_effort` level. Usage is
summed from the uncompressed session log in `dsh-home`, where input
excludes cache reads. A nonzero exit is graded
like any other attempt unless stderr shows the endpoint was unreachable
or the model never answered.
The host stores the selected effort, raw input (including cached), cached
input, output and any reported rate-limit snapshots in `usage.json`.
An empty rate-limit list means the CLI supplied no usage-window data.

Arm syntax is `agent:model[:reasoning]`. Omitting the third field leaves
the CLI default in force. Claude Code uses `--effort` and Codex uses
`model_reasoning_effort`. Choose an effort the selected model supports.
The ledger keeps the requested level in both CSVs. Use `--defer-record`
on finish to separate teardown from a later host `arena record` invocation
with the same `--commit`.

For the lint-gate prompt comparison, pass `--lint-gate` on both commands
with plain MCP. This appends a single instruction to run `lint_project`
and fix its diagnostics. Run artifacts and the comparison table identify
the prompt variant.

The summary ledger records the MCP servers, prompt variant, CLI version,
image and image ID, launcher commit, and run status. The run's
`setup.json` also records the exact prompt hash when a prompt was prepared.
Study #3451 is backfilled from its reports and run artifacts. The
historical image content ID and per-run launcher commit were not recorded.
The #3451 image is identified by its pinned framework commit and the
Codex version by the runner's image recipe.

To test one CLI or MCP change against an unchanged snapshot, set
`ARENA_IDEALYST_BIN` to a Linux `idealyst` built in the runner image.
The run bind-mounts it read-only over the image's own, and `setup.json`
records its path and SHA-256 as `idealyst_bin` and
`idealyst_bin_sha256`.

Infrastructure failures have a status and reason in the summary ledger.
Their score fields are blank and the comparison table lists those attempts
separately. Ordinary app compile errors remain eligible for scoring.
When the build identifies a wasm-bindgen CLI mismatch and supplies the
resolved version, the runner installs that exact CLI in the disposable
container and retries once.

Reports estimate USD from `rates.toml` using native CLI usage. Total input
includes cache reads and cache writes. The report lists both cache counts
separately and applies the corresponding rates. Unpriced models and runs
without usage have no cost estimate.

For short, binary tasks and per-arm time, token and cost comparisons, see
the [small-task suite](small-tasks/README.md).
