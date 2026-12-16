# Arena small tasks

Twelve tasks exercise small edits in a single Idealyst app. The starter
shares concepts with the copy, todo, modal-confirm, signup, i18n and tab
scenarios. Each task starts from a fresh source copy. The run uses one
Cargo target cache across tasks and prebuilds the starter before timing
the implementer. All judging runs headlessly.

`tasks.toml` holds the prompts. The Rust checks exercise the data and the
UI payloads, including firing button callbacks, setting form input, and
reading reactive values. The rename also checks source and the tab-test
task verifies that the new test catches an intentionally changed return
value. The task process sees the prompt and starter. The runner hides
references and checks inside the container until grading.

## Validate locally

With Cargo idle and at least 25 GB free according to the disk guard, run
from the repo root:

```sh
python3 -B arena/runner/small_suite.py validate
python3 -B arena/runner/small_suite.py estimate
```

Validation warms one temporary Cargo cache, then runs the same grader
against the untouched starter and a task-specific reference patch. It
requires all 12 starter outcomes to fail and all 12 references to pass.
Its temporary files and build cache are removed when it exits.

## Run after approval

Use the snapshot and matching Arena Docker image described in the
[parent README](../README.md#comparing-agents). Use distinct indices for
each arm or repeat and run serially on the Mac.

```sh
# Example invocation for an approved run
python3 -B arena/runner/small_suite.py run codex:gpt-6.2-sol:low 1
python3 -B arena/runner/small_suite.py report "$(dirname "$FW")/small-tasks"
```

The runner also accepts Astra, Opus 5.5, Sonnet 5.5, Haiku 5.5 and
`dsh:TimQwen:low`, a self-hosted Qwen model run through the DeepSeek
Harness. The `estimate` command lists their exact arm strings. The dsh
arm's setup, key handling and usage source are described in the
[parent README](../README.md#comparing-agents). Its rate is $0 per
token, so its cost metrics read zero while its token counts can be
priced later. Each task stores its
setup, implementer wall time (including tool waits), transcript usage,
binary outcome, grade log and estimated cost. Per-arm output pools
completed tasks and shows tasks per hour, tokens per task and USD per task
and per passed task. Failed attempts contribute to the denominators and
cost. Infrastructure failures are shown in the task rows and excluded
from those aggregates.

## Planning estimate

The estimates include all 12 tasks, with low reasoning requested for
every arm. The Codex budget per task is 30k uncached input, 85k cached
input, and 2k output tokens. The Claude budget is 3k uncached input,
65k cache reads, 22k cache writes and 1.8k output per task. These are
planning assumptions for one CLI session and a few edit/check turns per
task. The time ranges cover active CLI time and exclude image build,
starter prebuild, and grading. Allow another 2–5 minutes per arm for
container startup and grading with the image and Cargo cache already warm.
Actual cost depends on tool output and cache reuse.

| Arm | Uncached input | Cache reads | Cache writes | Output | Active minutes | Estimated USD |
|---|---:|---:|---:|---:|---:|---:|
| Codex Sol | 360,000 | 1,020,000 | 0 | 24,000 | 9–18 | $1.164 |
| Codex Astra | 360,000 | 1,020,000 | 0 | 24,000 | 12–24 | $4.656 |
| Claude Opus 5.5 | 36,000 | 780,000 | 264,000 | 21,600 | 9–20 | $2.844 |
| Claude Sonnet 5.5 | 36,000 | 780,000 | 264,000 | 21,600 | 7–16 | $1.422 |
| Claude Haiku 5.5 | 36,000 | 780,000 | 264,000 | 21,600 | 5–13 | $0.075 |
| dsh TimQwen | n/a | n/a | n/a | n/a | n/a | $0 |

The estimates use the Arena rate card. Sonnet and Haiku use Anthropic's
standard rates with one-hour cache writes. Haiku uses the tier for
individual prompts up to 100k input tokens.
[Anthropic pricing](https://platform.claude.com/docs/en/about-claude/pricing)
