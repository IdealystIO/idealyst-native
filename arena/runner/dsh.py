"""The DeepSeek Harness (dsh) arm: model lookup, launch overlay, usage and key hygiene.

A dsh arm names a model entry from Lumicode's models.toml, e.g. `dsh:TimQwen:low`.
The entry supplies the OpenAI- or Anthropic-compatible endpoint, the wire model
id, the context window and where the key lives. The key is read on the host and
reaches only the implementer's `docker exec` environment under KEY_ENV. It never
appears in an argument list, an overlay or a run artifact; `redact` scrubs any
copy a tool printed into the run directory before results are reported.
"""

import json
import os
from pathlib import Path
import subprocess as sp
import tomllib
from urllib.parse import urlsplit

TOOLKIT = Path("/opt/dsh")
CLI = [str(TOOLKIT / "bin/node"), str(TOOLKIT / "lib/node_modules/@deepseek-ai/dsh/lib/bin.js")]
KEY_ENV = "ARENA_DSH_API_KEY"
PROVIDER = "arena"
# Lumicode's dsh sessions turn these plugins off, leaving bash, read, write, edit,
# grep, glob and read_image; it found that small tool set suits weaker models.
# tool-web could not reach the web through the container firewall anyway.
TOOLS_OFF = ("tool-jobs", "tool-skill", "tool-subagent-control", "tool-subagent", "tool-subagent-fork",
             "tool-agent-team", "tool-workflow", "tool-todo", "tool-goal", "tool-web", "mcp-resources",
             "tool-working-directory")
# Lumicode's per-request output cap for dsh models.
MAX_TOKENS = 4000


def models_path():
    return Path(os.environ.get("ARENA_DSH_MODELS", Path.home() / ".lumicode/models.toml"))


def model_entry(name, path=None):
    """Return the named [[models]] entry. Its key source is returned unresolved."""
    entries = tomllib.loads((path or models_path()).read_text()).get("models", [])
    for entry in entries:
        if entry.get("name") == name:
            if entry.get("harness") != "dsh" or entry.get("protocol") not in ("openai", "anthropic"):
                raise SystemExit(f"models.toml entry {name} needs harness dsh and protocol openai or anthropic")
            return entry
    raise SystemExit(f"No dsh model named {name} in {path or models_path()}")


def credential(entry):
    """Resolve the entry's key from the environment or the macOS Keychain without echoing it."""
    source = entry["key"]
    if "env" in source:
        key = os.environ.get(source["env"], "")
    else:
        found = sp.run(["/usr/bin/security", "find-generic-password", "-s", source["keychain"]["service"],
                        "-a", source["keychain"]["account"], "-w"], stdout=sp.PIPE, stderr=sp.DEVNULL, text=True)
        key = found.stdout.rstrip("\r\n") if found.returncode == 0 else ""
    if not key or not all(33 <= ord(c) <= 126 for c in key):
        raise SystemExit(f"Missing or invalid key for dsh model {entry['name']}")
    return key


def endpoint_host(entry):
    return urlsplit(entry["base_url"]).hostname


def overlay(entry, reasoning, project):
    """The --patch overlay for one headless run. JSON is valid YAML, so values need no escaping."""
    # `images = true` lets the model take image input, as Lumicode declares it.
    model = dict(id=entry["model"], contextWindow=entry.get("context_window", 32000), maxTokens=MAX_TOKENS,
                 input=["text", "image"] if entry.get("images") else ["text"])
    selection = dict(provider=PROVIDER, model=entry["model"])
    if reasoning:
        # A hand-declared model offers no effort until the profile names one.
        model.update(reasoningEfforts={reasoning: reasoning}, compat=dict(supportsReasoningEffort=True))
        selection["reasoningEffort"] = reasoning
    api = "openai-completions" if entry["protocol"] == "openai" else "anthropic-messages"
    rows = [
        dict(id="llm-pi-ai", config=dict(providers={PROVIDER: dict(
            apiKeyEnv=KEY_ENV, api=api, baseURL=entry["base_url"].rstrip("/"), models=[model])})),
        dict(id="agent-default-model", config=selection),
        # Like Codex's MCP children, the server gets dsh's scrubbed default environment.
        {"insert": [dict(id="mcp-idealyst", name="@deepseek-ai/dsh-mcp-client", config=dict(
            transport="stdio", serverName="idealyst", command="idealyst", args=["mcp"],
            env={}, cwd=str(project), toolCallTimeoutMs=600000,
            startupTimeoutMs=120000, closeTimeoutMs=5000, expandTemplates=False,
            failOnStartupError=True))]},
    ]
    rows += [dict(id=tool, disabled=True) for tool in TOOLS_OFF]
    # The title namer is a separate model call outside the per-step usage.
    rows.append(dict(id="session-title-llm", disabled=True))
    # Plain JSONL, as Lumicode writes it, so `usage` can read the session log.
    persistence = "- id: session-persistence-jsonl\n  config:\n    root: !!js dshHomePath('sessions')\n" \
                  "    compression: none\n"
    return "".join("- " + json.dumps(row) + "\n" for row in rows) + persistence


def command(overlay_path, task, home):
    """Headless dsh with full access: the disposable, firewalled container is the sandbox."""
    return ["env", f"DSH_HOME={home}", "DSH_TELEMETRY_MODE=DISABLED",
            "DSH_TELEMETRY_OTLP_URL=http://127.0.0.1:9/v1/logs", "DSH_PERMISSION_MODE=danger-full-access",
            *CLI, "--profile", "headless", "--patch", str(overlay_path),
            "--permission-mode", "danger-full-access", "--approval-policy", "never", "--json", task]


def usage(home):
    """Sum the per-step usage dsh persists with each assistant message.

    dsh reports uncached input separately from cache reads and writes, while
    the arena's input total includes both cache counts.
    """
    totals = dict(input_tokens=0, cached_input_tokens=0, cache_write_input_tokens=0, output_tokens=0,
                  reasoning_tokens=0)
    steps = 0
    for log in sorted(Path(home).glob("sessions/**/session*.jsonl")):
        with log.open() as events:
            for line in events:
                event = json.loads(line)
                if event.get("type") != "assistant/message":
                    continue
                counts = event.get("data", {}).get("usage")
                if not counts:
                    continue
                steps += 1
                read, write = counts.get("cacheReadTokens", 0), counts.get("cacheWriteTokens", 0)
                totals["input_tokens"] += counts["inputTokens"] + read + write
                totals["cached_input_tokens"] += read
                totals["cache_write_input_tokens"] += write
                totals["output_tokens"] += counts["outputTokens"]
                totals["reasoning_tokens"] += counts.get("reasoningTokens", 0)
    if not steps:
        raise ValueError("dsh session log reported no usage")
    return dict(totals, steps=steps, rate_limits=[])


def final(transcript):
    """The terminal `final` event's reason kind, or None when the stream has none."""
    kind = None
    with Path(transcript).open() as events:
        for line in events:
            try:
                event = json.loads(line)
            except json.JSONDecodeError:
                continue
            if event.get("type") == "final":
                kind = (event.get("reason") or {}).get("kind")
    return kind


def redact(directory, key):
    """Replace every copy of the key under a run directory. Returns how many files changed."""
    secret, changed = key.encode(), 0
    for path in Path(directory).rglob("*"):
        if path.is_symlink() or not path.is_file():
            continue
        data = path.read_bytes()
        if secret in data:
            path.write_bytes(data.replace(secret, b"<redacted>"))
            changed += 1
    return changed
