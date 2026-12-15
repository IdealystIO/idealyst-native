"""Host driver for one disposable comparison arm. Run from the repo root."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess as sp
import time
import tomllib

ROOT = Path("/workspaces/idealyst-native")
IMAGE = "idealyst-arena-runner"


def parse_arm(value):
    parts = value.split(":")
    if len(parts) in (2, 3):
        agent, model = parts[:2]
        effort = parts[2] if len(parts) == 3 else None
        if agent == "claude" and model in ("opus", "sonnet", "haiku"):
            if effort in (None, "low", "medium", "high", "max"):
                return agent, model, effort
        if agent == "codex" and re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]*", model):
            if effort in (None, "minimal", "low", "medium", "high", "xhigh", "max", "ultra", "persistent"):
                return agent, model, effort
    raise argparse.ArgumentTypeError("expected claude:MODEL[:EFFORT] or codex:MODEL[:EFFORT]")


def inputs(project, mode, prompt, lint_gate=False):
    servers = {"idealyst": {"command": "idealyst", "args": ["mcp"]}}
    preamble = "idealyst MCP available, use it."
    if mode == "design":
        servers["design"] = {"command": "design-mcp", "args": ["--project", str(project)]}
        preamble = "idealyst and design MCPs available, use them."
    task = preamble + "\n\n" + prompt.strip()
    if lint_gate:
        task += "\nBefore finishing, run the idealyst lint_project tool and fix every diagnostic until it reports clean."
    return servers, task


def command(agent, model, servers, task, reasoning=None):
    if agent == "claude":
        return ["claude", "-p", task, "--model", model, "--output-format", "stream-json",
                "--verbose", "--mcp-config", ".mcp.json", "--strict-mcp-config",
                "--dangerously-skip-permissions"] + (["--effort", reasoning] if reasoning else [])
    args = ["codex", "exec", "--ephemeral", "--json", "--skip-git-repo-check",
            "--dangerously-bypass-approvals-and-sandbox", "--model", model,
            "-c", 'web_search="disabled"']
    if reasoning:
        args.extend(["-c", f"model_reasoning_effort={json.dumps(reasoning)}"])
    for name, spec in servers.items():
        config = dict(spec, startup_timeout_sec=120, required=True)
        if name == "design":
            # Project discovery runs cargo metadata in the MCP child process.
            config["env_vars"] = ["CARGO_HOME", "RUSTUP_HOME"]
        for key, value in config.items():
            args.extend(["-c", f"mcp_servers.{name}.{key}={json.dumps(value)}"])
    return args + [task]


def usage(transcript):
    totals = dict(input_tokens=0, cached_input_tokens=0, output_tokens=0)
    windows = []
    turns = 0
    with transcript.open() as events:
        for line in events:
            event = json.loads(line)
            if event.get("rate_limits"):
                windows.append(event["rate_limits"])
            if event.get("type") == "turn.completed":
                turns += 1
                for field in totals:
                    totals[field] += event["usage"][field]
    if not turns:
        raise ValueError("Codex did not report a completed turn")
    return dict(**totals, rate_limits=windows)


def output(*args):
    return sp.check_output(args, text=True).strip()


def wait_for(read, marker):
    for _ in range(60):
        if marker in read():
            return
        time.sleep(5)
    raise RuntimeError(f"missing {marker}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["start", "finish"])
    parser.add_argument("scenario")
    parser.add_argument("index", type=int)
    parser.add_argument("arm", type=parse_arm)
    parser.add_argument("--mcp", choices=["plain", "design"], default="plain")
    parser.add_argument("--lint-gate", action="store_true",
                        help="ask the implementer to run lint_project and fix all diagnostics")
    parser.add_argument("--port", type=int, default=8095)
    parser.add_argument("--defer-record", action="store_true",
                        help="score and tear down, then run arena record separately")
    args = parser.parse_args()
    if args.lint_gate and args.mcp != "plain":
        parser.error("--lint-gate requires plain MCP")
    sid, idx, mode, port = args.scenario, args.index, args.mcp, str(args.port)
    if not re.fullmatch("[a-z0-9-]+", sid) or idx < 0:
        parser.error("invalid scenario or index")
    agent, model, reasoning = args.arm
    fw = Path(os.environ["FW"]).resolve()
    sha = (fw / ".arena-commit").read_text().strip()
    name = f"arena-run-{sid}-{mode}-{idx}"
    scenario = Path("arena/scenarios") / sid
    relative = Path(sid) / f"run-{idx}"
    host = fw.parent / relative
    run = Path("/workspaces/arena-runs") / relative
    metadata = dict(type="arena.arm", agent=agent, model=model, mcp=mode, commit=sha)
    if reasoning:
        metadata["reasoning"] = reasoning
    if args.lint_gate:
        metadata["lint_gate"] = True
    transcript = host / "impl-transcript.jsonl"

    def execute(*cmd, cwd=ROOT):
        return ["docker", "exec", "-u", "vscode", "-w", str(cwd), name, *cmd]

    if args.action == "finish":
        with transcript.open() as stream:
            if json.loads(stream.readline()) != metadata:
                parser.error("arm or snapshot mismatch")
        project = (host / "proj.txt").read_text().strip()
        if (host / "locate-prompts.json").exists():
            for item in json.loads((host / "locate-prompts.json").read_text()):
                key = item["item_id"]
                with (host / f"reply-{key}.json").open() as reply:
                    sp.run(["docker", "exec", "-i", name, "arena", "verdict", run / "locate", key],
                           stdin=reply, check=True)
        elif not (host / "build-failed").exists():
            parser.error("missing locator prompts")
        sp.run(execute("arena", "score", scenario, project, "--run-dir", run,
                       "--impl-transcript", run / transcript.name, "--locate-dir", run / "locate"), check=True)
        sp.run(execute("arena", "quality", project, "--run-dir", run), check=True)
        if reasoning or args.lint_gate:
            for artifact in ("scored.json", "process.json"):
                path = host / artifact
                data = json.loads(path.read_text())
                if reasoning:
                    data["reasoning"] = reasoning
                if args.lint_gate:
                    data["lint_gate"] = True
                path.write_text(json.dumps(data, indent=2))
            with (host / "report.md").open("a") as report:
                if reasoning:
                    print(f"\n**Reasoning** `{reasoning}`", file=report)
                if args.lint_gate:
                    print("\n**Prompt variant** lint gate", file=report)
        if not args.defer_record:
            sp.run(["arena/target/debug/arena", "record", scenario, host, "--commit", sha], check=True)
        sp.run(["docker", "rm", "-f", name], check=True)
        return

    baked = output("docker", "image", "inspect", "--format",
                   '{{ index .Config.Labels "org.idealyst.arena.commit" }}', IMAGE)
    if baked != sha:
        parser.error(f"image {baked} differs from snapshot {sha}")
    config = Path.home() / ".config/arena"
    auth = []
    if agent == "codex":
        login = Path(os.environ.get("ARENA_CODEX_AUTH", config / "codex-auth.json")).resolve(strict=True)
        auth = ["-v", f"{login}:/run/codex-auth.json:ro"]
    else:
        os.environ["CLAUDE_CODE_OAUTH_TOKEN"] = (config / "claude-oauth-token").read_text().strip()
        auth = ["-e", "CLAUDE_CODE_OAUTH_TOKEN"]
    host.mkdir(parents=True, exist_ok=False)
    sp.run(["docker", "run", "-d", "--rm", "--init", "--name", name, "--label", "arena-run",
            "--cap-add", "NET_ADMIN", "--cap-add", "NET_RAW", "-p", f"127.0.0.1:{port}:{port}",
            "-v", f"{fw}:{ROOT}:ro", "-v", f"{fw}/target:{ROOT}/target",
            "-v", f"{host}:{run}", "-e", f"ARENA_AGENT={agent}", *auth, IMAGE], check=True)
    wait_for(lambda: output("docker", "logs", name), "firewall ok: open web blocked")
    project = output(*execute("arena", "scaffold", scenario, ROOT, "--run-dir", run,
                              "--index", str(idx))).splitlines()[-1]
    (host / "proj.txt").write_text(project)
    prompt = tomllib.loads((fw / scenario / "scenario.toml").read_text())["prompt"]
    servers, task = inputs(project, mode, prompt, args.lint_gate)
    (host / Path(project).relative_to(run) / ".mcp.json").write_text(json.dumps({"mcpServers": servers}))
    (host / "task-prompt.txt").write_text(task)
    print("Warming catalog", flush=True)
    sp.run(execute("idealyst", "catalog-json", cwd=project), stdout=sp.DEVNULL, check=True)
    print("Running", agent, model, flush=True)
    start = time.monotonic()
    with transcript.open("w") as out, (host / "impl-stderr.log").open("w") as err:
        print(json.dumps(metadata), file=out, flush=True)
        sp.run(execute("env", "MCP_TIMEOUT=120000", *command(agent, model, servers, task, reasoning),
                       cwd=project), stdout=out, stderr=err, check=True)
    (host / "seconds").write_text(str(time.monotonic() - start))
    if agent == "codex":
        stats = dict(metadata, **usage(transcript))
        (host / "usage.json").write_text(json.dumps(stats, indent=2))
    with (host / "build.log").open("w") as log:
        if sp.run(execute("arena", "build", project, "--robot"), stdout=log, stderr=sp.STDOUT).returncode:
            (host / "build-failed").touch()
            print("Build failed. Use finish for compile and static scores.")
            return
    sp.run(["docker", "exec", "-d", "-u", "vscode", "-w", ROOT, name, "bash", "-c",
            'arena live "$1" --port "$2" > "$3/live.log" 2>&1', "live", project, port, run], check=True)
    log = host / "live.log"
    wait_for(lambda: log.read_text() if log.exists() else "", "LIVE ")
    prompts = output(*execute("arena", "locate-prompts", scenario, "--base-url", f"http://127.0.0.1:{port}"))
    (host / "locate-prompts.json").write_text(prompts)
    print(host / "locate-prompts.json")


if __name__ == "__main__":
    main()
