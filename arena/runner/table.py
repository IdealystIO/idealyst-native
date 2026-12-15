"""Print the design suite comparison table from explicit run directories."""
import json
from pathlib import Path
import re
import statistics
import sys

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

    score = read("scored.json")
    process = read("process.json")
    stats = read("usage.json") if (directory / "usage.json").exists() else {}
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
        cmds=commands, gens=generations, mins=minutes, turns=final.get("num_turns"),
        tok=tokens / 1000, pay=score["mcp_payload_tokens"] / 1000,
        cost=final.get("total_cost_usd"), mcp=process["pathologies"]["mcp_calls"],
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
    ("Cached input", "cached"), ("Output", "output"), ("Turns", "turns"),
    ("Agent tokens, k", "tok", 3), ("idealyst MCP payload, k", "pay", 1),
    ("Reported cost, $", "cost", 2), ("MCP calls", "mcp"), ("MCP errors", "err"),
    ("Framework-source reads", "src"),
]


if __name__ == "__main__":
    groups = {}
    for path in map(Path, sys.argv[1:]):
        arm, data = metrics(path)
        groups.setdefault(arm, []).append(data)
    print("| Metric | " + " | ".join(groups) + " |")
    print("|---|" + "---|" * len(groups))
    for title, *spec in ROWS:
        print("| " + title + " | " + " | ".join(cell(g, *spec) for g in groups.values()) + " |")
