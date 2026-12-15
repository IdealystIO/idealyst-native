"""Print the design suite comparison table from explicit run directories."""
from pathlib import Path
import json, re, sys, statistics as st


def metrics(d):
    sc = json.load(open(f"{d}/scored.json")); q = json.load(open(f"{d}/quality.json")); p = json.load(open(f"{d}/process.json"))
    mode = "unknown"
    cmds, gens, final = 0, 0, None
    for line in open(f"{d}/impl-transcript.jsonl"):
        try: m = json.loads(line)
        except Exception: continue
        if m.get("type") == "result": final = m
        if m.get("type") == "arena.arm":
            mode = m["mcp"]
        if m.get("type") == "item.completed":
            item = m["item"]
            if item["type"] == "command_execution" and re.search(r"cargo (check|build)|idealyst (build|check)", item["command"]):
                cmds += 1
            if item.get("server") == "design" and item.get("tool") == "design_generate":
                gens += 1
        for c in (m.get("message") or {}).get("content") or []:
            if isinstance(c, dict) and c.get("type") == "tool_use":
                if c["name"] == "Bash" and re.search(r"cargo (check|build)|idealyst (build|check)", c["input"].get("command", "")): cmds += 1
                if c["name"] == "mcp__design__design_generate": gens += 1
    off = sum(1 for o in sc["outcomes"] if o.get("item_id") in ("no_hex_colours", "no_px_sizes") and not o.get("passed"))
    # Out of the full maximum (Nicho, 2026-12-14): a neutralized browser failure counts against the agent.
    full = sum(o["points"] for o in sc["outcomes"] if not o.get("skipped"))
    stats = json.loads((d / "usage.json").read_text()) if (d / "usage.json").exists() else {}
    label = f"{sc.get('agent', 'claude')} / {sc['model']} / {mode}"
    if stats.get("reasoning"):
        label += " / " + stats["reasoning"]
    return label, dict(raw=stats.get("input_tokens"), cached=stats.get("cached_input_tokens"),
                       output=stats.get("output_tokens"), pts=sc["rubric_points"], max=full, lint=q["lint"]["diagnostics"], off=off, cmds=cmds, gens=gens,
                mins=float((d / "seconds").read_text())/60 if (d / "seconds").exists() else final["duration_ms"]/60000, turns=final.get("num_turns") if final else None, tok=sc["agent_total_tokens"]/1000, pay=sc["mcp_payload_tokens"]/1000,
                cost=final.get("total_cost_usd") if final else None, mcp=p["pathologies"]["mcp_calls"], err=p["pathologies"]["mcp_errors"], src=p["doc_bypass_reads"])

M = {}
for directory in map(Path, sys.argv[1:]):
    label, data = metrics(directory)
    M.setdefault(label, []).append(data)


def cell(a, k, fmt="{:.0f}"):
    v = [m[k] for m in M[a]]
    if None in v: return "—"
    return f"{fmt.format(st.mean(v))} ({'/'.join(fmt.format(x) for x in v)})" if v else "—"
rows = [("Rubric points, mean (each run)", "pts"), ("`idealyst lint` findings", "lint"), ("Off-theme items failed (hex, px)", "off"),
        ("Compile commands the agent ran", "cmds"), ("`design_generate` calls", "gens"), ("Active time, min", "mins", "{:.1f}"),
        ("Input including cached", "raw"), ("Cached input", "cached"), ("Output", "output"),
        ("Turns", "turns"), ("Agent tokens, k", "tok"), ("idealyst MCP payload, k", "pay", "{:.1f}"), ("Cost, $", "cost", "{:.2f}"),
        ("MCP calls", "mcp"), ("MCP errors", "err"), ("Framework-source reads", "src")]

print("| Metric | " + " | ".join(M) + " |")
print("|---|" + "---|" * len(M))
for title, key, *fmt in [("Maximum counted points", "max"), *rows]:
    print("| " + title + " | " + " | ".join(cell(a, key, *fmt) for a in M) + " |")
