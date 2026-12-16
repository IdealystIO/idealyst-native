"""Validate and report the Arena's deterministic small tasks."""

import argparse
import csv
import json
import os
from pathlib import Path
import re
import shutil
import subprocess as sp
import sys
from tempfile import TemporaryDirectory
import tomllib

from pricing import cost_usd

ROOT = Path(__file__).resolve().parents[2]
SUITE = Path("arena/small-tasks")
ARMS = {
    "codex:gpt-6.2-sol:low": "gpt-6.2-sol",
    "codex:gpt-6.3-astra:low": "gpt-6.3-astra",
    "claude:claude-opus-5-5:low": "claude-opus-5-5",
    "claude:claude-sonnet-5-5:low": "claude-sonnet-5-5",
    "claude:claude-haiku-5-5:low": "claude-haiku-5-5",
    # Self-hosted Qwen through the DeepSeek Harness; a Lumicode models.toml entry.
    "dsh:TimQwen:low": "TimQwen",
}
TOKEN_FIELDS = ("input_tokens", "cached_input_tokens", "cache_write_input_tokens", "output_tokens")
CARGO_TEST = ["cargo", "test", "--locked"]


def tasks(root):
    return {task["id"]: task for task in tomllib.loads((root / SUITE / "tasks.toml").read_text())["task"]}


def prepare(root, project, framework):
    # A shared Cargo target can reuse relative dep-info paths between copies.
    # Fresh mtimes force Cargo to rebuild the app from each copy's source.
    shutil.copytree(root / SUITE / "starter", project, copy_function=shutil.copy,
                    ignore=shutil.ignore_patterns("target"))
    manifest = project / "Cargo.toml"
    manifest.write_text(manifest.read_text().replace("../../../crates/", f"{framework}/crates/"))
    registry = tomllib.loads((root / ".cargo/config.toml").read_text())["registries"]["idealyst"]["index"]
    (project / ".cargo").mkdir()
    (project / ".cargo/config.toml").write_text(f"[registries.idealyst]\nindex = {json.dumps(registry)}\n")


def evaluate(root, project, task, cargo):
    """Call the same grader for reference validation and finished model edits."""
    if "unit_test" in task:
        listed = cargo(*CARGO_TEST, "--lib", "--", "--list")
        if listed.returncode:
            return False, listed.stdout
        pattern = rf"(?m)^(.*::)?({re.escape(task['unit_test'])}): test$"
        match = re.search(pattern, listed.stdout)
        if not match:
            return False, f"Missing registered unit test {task['unit_test']}"
        name = match[0].removesuffix(": test")
        tested = cargo(*CARGO_TEST, "--lib", "--", name, "--exact")
        if tested.returncode or "1 passed" not in tested.stdout:
            return False, tested.stdout
        # A vacuous test would also pass a fresh, deliberately wrong title.
        labels = project / "src/labels.rs"
        source = labels.read_text()
        try:
            if not re.search(r'1\s*=>\s*"Search"', source):
                return False, "tab_title's Search branch must remain unchanged"
            labels.write_text(re.sub(r'(1\s*=>\s*)"Search"', r'\1"Changed title"', source, count=1))
            mutated = cargo(*CARGO_TEST, "--lib", "--", name, "--exact")
            return ("1 failed" in mutated.stdout and mutated.returncode != 0, mutated.stdout)
        finally:
            labels.write_text(source)

    checks = root / SUITE / "checks"
    tests = project / "tests"
    tests.mkdir(exist_ok=True)
    judge = tests / "arena_task.rs"
    shutil.copyfile(checks / (task["id"] + ".rs"), judge)
    shutil.copytree(checks / "support", tests / "support", dirs_exist_ok=True)
    result = cargo(*CARGO_TEST, "--test", "arena_task")
    if result.returncode:
        return False, result.stdout
    if "forbidden" in task:
        sources = sorted((project / "src").rglob("*.rs"))
        if any(re.search(task["forbidden"], path.read_text()) for path in sources):
            return False, "Disallowed source expression is present"
    return True, result.stdout


def validate():
    with TemporaryDirectory(prefix="arena-small-validate-") as scratch:
        scratch = Path(scratch)
        env = dict(os.environ, CARGO_NET_OFFLINE="true")
        env.setdefault("CARGO_TARGET_DIR", str(scratch / "build-cache"))
        starter = scratch / "starter"
        prepare(ROOT, starter, ROOT)
        sp.run([*CARGO_TEST, "--no-run"], cwd=starter, env=env, check=True)
        for task in tasks(ROOT).values():
            for reference in (False, True):
                project = scratch / "case"
                shutil.copytree(starter, project, copy_function=shutil.copy)
                if reference:
                    patch = ROOT / SUITE / "references" / f"{task['id']}.patch"
                    with patch.open() as stream:
                        sp.run(["patch", "-s", "-p1"], cwd=project, stdin=stream, check=True)

                def cargo(*args):
                    return sp.run(args, cwd=project, env=env, text=True,
                                  stdout=sp.PIPE, stderr=sp.STDOUT)

                passed, log = evaluate(ROOT, project, task, cargo)
                if passed != reference:
                    raise SystemExit(f"{task['id']}, reference={reference}: unexpected result\n{log}")
                shutil.rmtree(project)
            print(f"{task['id']}: starter FAIL, reference PASS", flush=True)


def summarize(rows):
    measured = [r for r in rows if r["status"] in {"pass", "fail"}]
    completed = len(measured)
    passed = sum(row["status"] == "pass" for row in measured)
    seconds = sum(row["wall_seconds"] for row in measured)
    priced = all(row["cost_usd"] is not None for row in measured)
    total_cost = sum(row["cost_usd"] for row in measured) if priced else None
    total_tokens = sum(row["input_tokens"] + row["output_tokens"] for row in measured)
    return dict(attempted=len(rows), passed=passed, completed=completed,
                tasks_per_hour=completed * 3600 / seconds if seconds else None,
                tokens_per_task=total_tokens / completed if completed else None,
                cost_per_task_usd=total_cost / completed if completed and priced else None,
                cost_per_passed_task_usd=total_cost / passed if passed and priced else None)


def report(directory):
    groups = {}
    fields = ("task", "arm", "status", "wall_seconds", *TOKEN_FIELDS, "cost_usd")
    writer = csv.DictWriter(sys.stdout, fields, extrasaction="ignore", lineterminator="\n")
    writer.writeheader()
    for path in sorted(directory.glob("*/run-*/small-result.json")):
        row = json.loads(path.read_text())
        writer.writerow(row)
        groups.setdefault(row["arm"], []).append(row)
    if not groups:
        raise SystemExit("No small-task results in that directory")
    print()
    summaries = {arm: summarize(rows) for arm, rows in groups.items()}
    writer = csv.DictWriter(sys.stdout, ("arm", *next(iter(summaries.values()))), lineterminator="\n")
    writer.writeheader()
    for arm, summary in summaries.items():
        writer.writerow(dict(arm=arm, **summary))


def estimate():
    count = len(tasks(ROOT))
    print("arm | uncached input | cache read | cache write | output | active min | estimated USD")
    for arm, model in ARMS.items():
        if arm.startswith("dsh"):
            # No planning baseline exists for self-hosted models; tokens cost $0.
            print(f"{arm} | n/a | n/a | n/a | n/a | n/a | $0.000")
            continue
        claude = arm.startswith("claude")
        # Planning inputs per task, including CLI/tool context and several edit turns.
        uncached, cached, writes, output = (3000, 65000, 22000, 1800) if claude else (30000, 85000, 0, 2000)
        low, high = {"gpt-6.2-sol": (45, 90), "gpt-6.3-astra": (60, 120),
                     "claude-opus-5-5": (45, 100), "claude-sonnet-5-5": (35, 80),
                     "claude-haiku-5-5": (25, 65)}[model]
        usage = dict(input_tokens=(uncached + cached + writes) * count, cached_input_tokens=cached * count,
                     cache_write_input_tokens=writes * count, output_tokens=output * count)
        print(f"{arm} | {uncached * count:,} | {cached * count:,} | {writes * count:,} | {output * count:,} | "
              f"{low * count / 60:g}–{high * count / 60:g} | ${cost_usd(model, usage):.3f}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    sub.add_parser("validate")
    sub.add_parser("estimate")
    reporting = sub.add_parser("report")
    reporting.add_argument("directory", type=Path)
    run = sub.add_parser("run")
    run.add_argument("arm", choices=ARMS)
    run.add_argument("index", type=int)
    args = parser.parse_args()
    if args.action == "run":
        snapshot = Path(os.environ["FW"]).resolve()
        suite_tasks = tasks(snapshot)
        if args.index < 0:
            parser.error("index must be nonnegative")
        output = snapshot.parent / "small-tasks"
        for task in suite_tasks:
            if (output / task / f"run-{args.index}").exists():
                parser.error(f"run index {args.index} already exists for {task}")
        # One clean container and one CLI session per task, run serially.
        for task in suite_tasks:
            sp.run([sys.executable, str(ROOT / "arena/runner/arm.py"), "start",
                    task, str(args.index), args.arm, "--small-task"], cwd=ROOT, check=True)
    elif args.action == "report":
        report(args.directory)
    elif args.action == "estimate":
        estimate()
    else:
        validate()


if __name__ == "__main__":
    main()
