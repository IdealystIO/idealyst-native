"""Arena rate card and normalized native CLI usage."""

import json
from pathlib import Path
import tomllib

RATES = tomllib.loads((Path(__file__).resolve().parents[1] / "rates.toml").read_text())


def cost_usd(model, usage):
    rate = RATES.get(model)
    if not rate or not usage:
        return None
    cached = usage["cached_input_tokens"]
    writes = usage["cache_write_input_tokens"]
    return ((usage["input_tokens"] - cached - writes) * rate["input"]
            + cached * rate["cache_read"] + writes * rate["cache_write"]
            + usage["output_tokens"] * rate["output"]) / 1_000_000


def usage(transcript):
    totals = dict(input_tokens=0, cached_input_tokens=0, cache_write_input_tokens=0,
                  output_tokens=0)
    windows = []
    model = None
    turns = 0
    with transcript.open() as events:
        for line in events:
            event = json.loads(line)
            if event.get("rate_limits"):
                windows.append(event["rate_limits"])
            if event.get("type") == "result" and "usage" in event:
                # Claude's final result aggregates the session, even when the
                # stream repeated assistant messages for individual blocks.
                counts = event["usage"]
                cached = counts.get("cache_read_input_tokens", 0)
                writes = counts.get("cache_creation_input_tokens", 0)
                totals.update(input_tokens=counts["input_tokens"] + cached + writes,
                              cached_input_tokens=cached, cache_write_input_tokens=writes,
                              output_tokens=counts["output_tokens"])
                models = event.get("modelUsage", {})
                if len(models) == 1:
                    model = next(iter(models))
                return dict(totals, rate_limits=windows, resolved_model=model)
            if event.get("type") == "turn.completed":
                turns += 1
                for field in totals:
                    totals[field] += event["usage"].get(field, 0)
    if not turns:
        raise ValueError("CLI did not report final usage")
    return dict(totals, rate_limits=windows)
