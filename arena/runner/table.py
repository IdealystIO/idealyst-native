"""Print the design suite comparison table from explicit run directories."""
import csv
import json
from pathlib import Path
import re
import statistics
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from pricing import cost_usd, usage

BUILD = re.compile(r"cargo (check|build)|idealyst (build|check)")
# Approximate relative prices supplied for the comparison, in Sol units.
WEIGHTS = {"gpt-6.2-sol": 1, "gpt-6.3-astra": 2}


def efficiency(points, minutes, tokens, model):
    weight = WEIGHTS.get(model)
    return {
        "per_min": points / minutes if minutes else None,
        "per_k": points * 1000 / tokens if tokens else None,
        "per_cost": points * 1000 / (tokens * weight) if tokens and weight else None,
    }


def activity(directory):
    mode, final = "unknown", {}
    commands = generations = 0
    with (directory / "impl-transcript.jsonl").open() as events:
        for line in events:
            try:
                event = json.loads(line)
            except json.JSONDecodeError:
                continue
            kind = event.get("type")
            if kind == "result":
                final = event
            elif kind == "arena.arm":
                mode = event["mcp"]
            elif kind == "item.completed":
                item = event["item"]
                if item["type"] == "command_execution" and BUILD.search(item["command"]):
                    commands += 1
                if item.get("server") == "design" and item.get("tool") == "design_generate":
                    generations += 1
            elif kind == "tool_call":
                # dsh: one event per call, with its built-in tools in lower case.
                if event["tool"] == "bash" and BUILD.search(event["input"].get("command", "")):
                    commands += 1
                if event["tool"] == "mcp__design__design_generate":
                    generations += 1
            elif kind == "assistant":
                for block in event["message"]["content"]:
                    if block.get("type") != "tool_use":
                        continue
                    if block["name"] == "Bash" and BUILD.search(block["input"].get("command", "")):
                        commands += 1
                    if block["name"] == "mcp__design__design_generate":
                        generations += 1
    return mode, final, commands, generations


def metrics(directory):
    def read(name):
        return json.loads((directory / name).read_text())

    setup = read("setup.json") if (directory / "setup.json").exists() else {}
    if not setup:
        transcript = directory / "impl-transcript.jsonl"
        ledger = Path(__file__).resolve().parents[1] / "results" / f"{directory.parent.name}.csv"
        if ledger.exists() and transcript.exists():
            with transcript.open() as stream:
                first = json.loads(stream.readline())
            with ledger.open() as stream:
                setup = next((row for row in csv.DictReader(stream)
                              if row["run_id"] == directory.name and
                              row["framework_commit"] == first.get("commit")), {})
    if setup.get("status") == "infra-failed":
        return None, setup["infra_reason"]
    score = read("scored.json")
    process = read("process.json")
    stats = read("usage.json") if (directory / "usage.json").exists() else {}
    transcript = directory / "impl-transcript.jsonl"
    if "cache_write_input_tokens" not in stats:
        try:
            stats = usage(transcript)
        except ValueError:
            pass
    mode, final, commands, generations = activity(directory)
    seconds = directory / "seconds"
    minutes = float(seconds.read_text()) / 60 if seconds.exists() else final["duration_ms"] / 60000
    points, tokens = score["rubric_points"], score["agent_total_tokens"]
    level = score.get("reasoning") or stats.get("reasoning") or "default"
    label = f"{score.get('agent', 'claude')} / {score['model']} / {level} / {mode}"
    if score.get("lint_gate"):
        label += " / lint gate"
    outcomes = score["outcomes"]
    return label, dict(
        raw=stats.get("input_tokens"), cached=stats.get("cached_input_tokens"),
        output=stats.get("output_tokens"), pts=points,
        # Keep neutralized browser failures in the suite denominator.
        maximum=sum(o["points"] for o in outcomes if not o.get("skipped")),
        lint=read("quality.json")["lint"]["diagnostics"],
        off=sum(o["item_id"] in ("no_hex_colours", "no_px_sizes") and not o["passed"]
                for o in outcomes),
        cmds=commands, gens=generations, mins=minutes,
        # dsh reports no turn count; its model calls (steps) are the same measure.
        turns=final.get("num_turns") or stats.get("steps"),
        tok=tokens / 1000, pay=score["mcp_payload_tokens"] / 1000,
        writes=stats.get("cache_write_input_tokens"),
        cost=cost_usd(stats.get("resolved_model") or score["model"], stats if "cache_write_input_tokens" in stats else None), mcp=process["pathologies"]["mcp_calls"],
        err=process["pathologies"]["mcp_errors"], src=process["doc_bypass_reads"],
        **efficiency(points, minutes, tokens, score["model"]),
    )


def cell(runs, key, precision=0):
    values = [run[key] for run in runs]
    if None in values:
        return "—"
    samples = "/".join(f"{value:.{precision}f}" for value in values)
    return f"{statistics.mean(values):.{precision}f} ({samples})"


ROWS = [
    ("Maximum counted points", "maximum"), ("Rubric points, mean (each run)", "pts"),
    ("Points / active min", "per_min", 2), ("Points / 1k tokens", "per_k", 3),
    ("Points / 1k Sol-equivalent tokens", "per_cost", 3),
    ("`idealyst lint` findings", "lint"), ("Off-theme items failed (hex, px)", "off"),
    ("Compile commands the agent ran", "cmds"), ("`design_generate` calls", "gens"),
    ("Active time, min", "mins", 2), ("Input including cached", "raw"),
    ("Cached input", "cached"), ("Cache writes", "writes"), ("Output", "output"), ("Turns", "turns"),
    ("Agent tokens, k", "tok", 3), ("idealyst MCP payload, k", "pay", 1),
    ("Estimated cost, $", "cost", 2), ("MCP calls", "mcp"), ("MCP errors", "err"),
    ("Framework-source reads", "src"),
]


if __name__ == "__main__":
    groups = {}
    failures = []
    for path in map(Path, sys.argv[1:]):
        arm, data = metrics(path)
        if arm is None:
            failures.append((path, data))
        else:
            groups.setdefault(arm, []).append(data)
    print("| Metric | " + " | ".join(groups) + " |")
    print("|---|" + "---|" * len(groups))
    for title, *spec in ROWS:
        print("| " + title + " | " + " | ".join(cell(g, *spec) for g in groups.values()) + " |")
    if failures:
        print("\nInfrastructure failures")
        for path, reason in failures:
            print(f"- {path}: {reason}")
