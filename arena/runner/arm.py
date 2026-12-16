"""Host driver for one disposable comparison arm. Run from the repo root."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess as sp
import time
import tomllib

from pricing import usage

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


def infrastructure_error(log):
    if re.search(r"installed\s+wasm-bindgen CLI|rust Wasm file schema version|"
                 r"exec wasm-bindgen — is it on PATH", log, re.I):
        return "wasm-bindgen CLI mismatch or missing CLI"
    if re.search(r"(?:MCP startup failed|required MCP server|MCP handshake|"
                 r"handshaking with MCP server failed)", log, re.I):
        return "MCP startup handshake"
    if re.search(r"container .* is not running|Cannot connect to the Docker daemon|"
                 r"OCI runtime exec failed|no space left on device", log, re.I):
        return "container or host unavailable"
    return None


def bindgen_repair_version(log):
    if infrastructure_error(log) and "wasm-bindgen" in log:
        match = re.search(r"cargo install -f wasm-bindgen-cli --version (\d+\.\d+\.\d+)\b", log)
        if match:
            return match[1]
    return None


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

    setup_path = host / "setup.json"

    def record():
        if not args.defer_record:
            sp.run(["arena/target/debug/arena", "record", scenario, host, "--commit", sha], check=True)

    def infra_failed(reason):
        setup.update(status="infra-failed", infra_reason=reason)
        setup_path.write_text(json.dumps(setup, indent=2))
        print(f"infra-failed: {reason}")
        record()

    if args.action == "finish":
        setup = json.loads(setup_path.read_text()) if setup_path.exists() else {}
        if setup.get("status") == "infra-failed":
            if any(setup.get(key) != val for key, val in metadata.items()):
                parser.error("arm or snapshot mismatch")
            record()
            return
        with transcript.open() as stream:
            started = json.loads(stream.readline())
            if any(started.get(key) != metadata.get(key) for key in metadata.keys() | {"lint_gate", "reasoning"}):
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
        record()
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
    setup = dict(metadata, mcp_servers="idealyst+design" if mode == "design" else "idealyst",
                 prompt_variant="lint-gate" if args.lint_gate else "plain",
                 image=f"{IMAGE}@{sha}", image_id=output("docker", "image", "inspect", "--format", "{{.Id}}", IMAGE),
                 launcher_commit=output("git", "rev-parse", "--short", "HEAD"), status="scored")
    setup_path.write_text(json.dumps(setup, indent=2))
    stage = "container initialization"
    container_started = False
    try:
        sp.run(["docker", "run", "-d", "--rm", "--init", "--name", name, "--label", "arena-run",
                "--cap-add", "NET_ADMIN", "--cap-add", "NET_RAW", "-p", f"127.0.0.1:{port}:{port}",
                "-v", f"{fw}:{ROOT}:ro", "-v", f"{fw}/target:{ROOT}/target",
                "-v", f"{host}:{run}", "-e", f"ARENA_AGENT={agent}", *auth, setup["image_id"]], check=True)
        container_started = True
        setup["agent_cli"] = output(*execute(agent, "--version"))
        setup_path.write_text(json.dumps(setup, indent=2))
        wait_for(lambda: output("docker", "logs", name), "firewall ok: open web blocked")
        project = output(*execute("arena", "scaffold", scenario, ROOT, "--run-dir", run,
                                  "--index", str(idx))).splitlines()[-1]
        (host / "proj.txt").write_text(project)
        prompt = tomllib.loads((fw / scenario / "scenario.toml").read_text())["prompt"]
        servers, task = inputs(project, mode, prompt, args.lint_gate)
        (host / Path(project).relative_to(run) / ".mcp.json").write_text(json.dumps({"mcpServers": servers}))
        (host / "task-prompt.txt").write_text(task)
        setup["prompt_sha256"] = hashlib.sha256(task.encode()).hexdigest()
        setup_path.write_text(json.dumps(setup, indent=2))
        print("Warming catalog", flush=True)
        sp.run(execute("idealyst", "catalog-json", cwd=project), stdout=sp.DEVNULL, check=True)
        stage = None
        print("Running", agent, model, flush=True)
        start = time.monotonic()
        with transcript.open("w") as out, (host / "impl-stderr.log").open("w") as err:
            print(json.dumps(metadata), file=out, flush=True)
            sp.run(execute("env", "MCP_TIMEOUT=120000", *command(agent, model, servers, task, reasoning),
                           cwd=project), stdout=out, stderr=err, check=True)
        (host / "seconds").write_text(str(time.monotonic() - start))
        stats = dict(metadata, **usage(transcript))
        (host / "usage.json").write_text(json.dumps(stats, indent=2))

        def build(log_name):
            with (host / log_name).open("w") as log:
                return sp.run(execute("arena", "build", project, "--robot"),
                              stdout=log, stderr=sp.STDOUT).returncode == 0

        if not build("build.log"):
            log = (host / "build.log").read_text()
            built = False
            version = bindgen_repair_version(log)
            if version:
                stage = "matching wasm-bindgen CLI installation"
                with (host / "bindgen-install.log").open("w") as install:
                    sp.run(execute("cargo", "install", "--force", "--locked", "wasm-bindgen-cli",
                                   "--version", f"={version}", cwd=project),
                           stdout=install, stderr=sp.STDOUT, check=True)
                stage = None
                built = build("build-retry.log")
                log = (host / "build-retry.log").read_text()
            if not built:
                reason = infrastructure_error(log)
                if reason:
                    return infra_failed(reason)
                (host / "build-failed").touch()
                print("Build failed. Use finish for compile and static scores.")
                return
        stage = "container live verification startup"
        sp.run(["docker", "exec", "-d", "-u", "vscode", "-w", ROOT, name, "bash", "-c",
                'arena live "$1" --port "$2" > "$3/live.log" 2>&1', "live", project, port, run], check=True)
        log = host / "live.log"
        wait_for(lambda: log.read_text() if log.exists() else "", "LIVE ")
        prompts = output(*execute("arena", "locate-prompts", scenario, "--base-url", f"http://127.0.0.1:{port}"))
        (host / "locate-prompts.json").write_text(prompts)
        print(host / "locate-prompts.json")
    except (sp.CalledProcessError, RuntimeError):
        stderr = host / "impl-stderr.log"
        reason = stage or (infrastructure_error(stderr.read_text()) if stderr.exists() else None)
        if not reason:
            raise
        infra_failed(reason)
    finally:
        if container_started and setup["status"] == "infra-failed":
            sp.run(["docker", "rm", "-f", name], check=False)


if __name__ == "__main__":
    main()
