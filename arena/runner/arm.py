"""Host driver for one disposable comparison arm. Run from the repo root."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess as sp
import time
import tomllib

from pricing import cost_usd, usage
import dsh
import small_suite

ROOT = Path("/workspaces/idealyst-native")
IMAGE = "idealyst-arena-runner"
# Where the runner image installs the idealyst CLI.
BAKED_IDEALYST = "/usr/local/cargo/bin/idealyst"


def parse_arm(value):
    parts = value.split(":")
    if len(parts) in (2, 3):
        agent, model = parts[:2]
        effort = parts[2] if len(parts) == 3 else None
        if agent == "claude" and model in ("opus", "sonnet", "haiku", "claude-opus-5-5",
                                         "claude-sonnet-5-5", "claude-haiku-5-5"):
            if effort in (None, "low", "medium", "high", "max"):
                return agent, model, effort
        if agent == "codex" and re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]*", model):
            if effort in (None, "minimal", "low", "medium", "high", "xhigh", "max", "ultra", "persistent"):
                return agent, model, effort
        # A dsh model is a models.toml entry name, resolved when the run starts.
        if agent == "dsh" and re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]*", model):
            if effort in (None, "minimal", "low", "medium", "high", "xhigh"):
                return agent, model, effort
    raise argparse.ArgumentTypeError("expected claude:MODEL[:EFFORT], codex:MODEL[:EFFORT] or dsh:MODEL[:EFFORT]")


def inputs(project, mode, prompt, lint_gate=False):
    servers = {"idealyst": {"command": "idealyst", "args": ["mcp"]}}
    preamble = "idealyst MCP available, use it."
    if mode == "design":
        # A run has no one to watch the live preview, and the container no
        # browser: DESIGN_MCP_OPEN=off keeps design-mcp from trying to open
        # it (an older design-mcp ignores the variable; it would refuse an
        # unknown --no-open).
        servers["design"] = {"command": "design-mcp", "args": ["--project", str(project)],
                             "env": {"DESIGN_MCP_OPEN": "off"}}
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
            # A table goes key by key: a JSON object isn't a TOML value.
            for path, item in (value.items() if isinstance(value, dict) else [(None, value)]):
                key_path = f"{key}.{path}" if path else key
                args.extend(["-c", f"mcp_servers.{name}.{key_path}={json.dumps(item)}"])
    return args + [task]


def infrastructure_error(log):
    if re.search(r"installed\s+wasm-bindgen CLI|rust Wasm file schema version|"
                 r"exec wasm-bindgen — is it on PATH", log, re.I):
        return "wasm-bindgen CLI mismatch or missing CLI"
    if re.search(r"(?:MCP startup failed|required MCP server|MCP handshake|"
                 r"handshaking with MCP server failed)", log, re.I):
        return "MCP startup handshake"
    # dsh prints `dsh: <code>: <message>` when the run fails outside the model's work.
    if re.search(r"^dsh: .*(fetch failed|ECONNREFUSED|ECONNRESET|ENOTFOUND|ETIMEDOUT|EAI_AGAIN|"
                 r"socket hang up|Connection error)", log, re.I | re.M):
        return "model endpoint unreachable"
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


def measure_command(scenario, port, run):
    """`arena measure` against the live app: measure-tier facts into
    run/measure and the taste screenshots into run/screens."""
    return ["arena", "measure", scenario, "--base-url", f"http://127.0.0.1:{port}",
            "--out", run / "measure", "--screens", run / "screens"]


def measure_score_args(host, run):
    """`--measure-dir` for `arena score` when start measured; without it
    (a failed build) measure items skip, like Playwright items without
    verdicts."""
    return ["--measure-dir", run / "measure"] if (host / "measure").is_dir() else []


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
    parser.add_argument("--small-task", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--mcp", choices=["plain", "design"], default="plain")
    parser.add_argument("--lint-gate", action="store_true",
                        help="ask the implementer to run lint_project and fix all diagnostics")
    parser.add_argument("--port", type=int, default=8095)
    parser.add_argument("--defer-record", action="store_true",
                        help="score and tear down, then run arena record separately")
    args = parser.parse_args()
    if args.small_task and (args.action != "start" or args.lint_gate or args.mcp != "plain"):
        parser.error("small tasks use start with the plain MCP and prompt")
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
    task_spec = small_suite.tasks(fw).get(sid) if args.small_task else None
    if args.small_task and not task_spec:
        parser.error("unknown small task in snapshot")
    relative = Path(sid) / f"run-{idx}"
    if task_spec:
        relative = Path("small-tasks") / relative
    host = fw.parent / relative
    run = Path("/workspaces/arena-runs") / relative
    metadata = dict(type="arena.arm", agent=agent, model=model, mcp=mode, commit=sha)
    if reasoning:
        metadata["reasoning"] = reasoning
    if args.lint_gate:
        metadata["lint_gate"] = True
    transcript = host / "impl-transcript.jsonl"

    def execute(*cmd, cwd=ROOT, env=()):
        # `-e NAME` without a value copies NAME from this process, keeping values off argv.
        passed = [arg for var in env for arg in ("-e", var)]
        return ["docker", "exec", "-u", "vscode", *passed, "-w", str(cwd), name, *cmd]

    setup_path = host / "setup.json"

    def write_small_result(status, elapsed=None, counts=None):
        counts = counts or {}
        tokens = {field: counts.get(field) for field in small_suite.TOKEN_FIELDS}
        arm = ":".join(part for part in (agent, model, reasoning) if part)
        result = dict(task=sid, arm=arm, status=status, wall_seconds=elapsed,
                      cost_usd=cost_usd(counts.get("resolved_model") or model, counts), **tokens)
        (host / "small-result.json").write_text(json.dumps(result, indent=2))

    def record():
        if not args.defer_record:
            sp.run(["arena/target/debug/arena", "record", scenario, host, "--commit", sha], check=True)

    def infra_failed(reason):
        setup.update(status="infra-failed", infra_reason=reason)
        setup_path.write_text(json.dumps(setup, indent=2))
        print(f"infra-failed: {reason}")
        if task_spec:
            stats_path = host / "usage.json"
            seconds_path = host / "seconds"
            write_small_result("infra-failed",
                               float(seconds_path.read_text()) if seconds_path.exists() else None,
                               json.loads(stats_path.read_text()) if stats_path.exists() else None)
        else:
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
                       "--impl-transcript", run / transcript.name, "--locate-dir", run / "locate",
                       *measure_score_args(host, run)), check=True)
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
    secret = None
    if agent == "codex":
        login = Path(os.environ.get("ARENA_CODEX_AUTH", config / "codex-auth.json")).resolve(strict=True)
        auth = ["-v", f"{login}:/run/codex-auth.json:ro"]
    elif agent == "dsh":
        entry = dsh.model_entry(model)
        toolkit = Path(os.environ.get("ARENA_DSH_TOOLKIT") or sp.check_output(
            ["bash", str(Path(__file__).with_name("dsh-toolkit.sh"))], text=True).strip())
        auth = ["-v", f"{toolkit.resolve(strict=True)}:{dsh.TOOLKIT}:ro"]
        # Only the implementer's exec receives the key, by name.
        secret = dsh.credential(entry)
        os.environ[dsh.KEY_ENV] = secret
    else:
        os.environ["CLAUDE_CODE_OAUTH_TOKEN"] = (config / "claude-oauth-token").read_text().strip()
        auth = ["-e", "CLAUDE_CODE_OAUTH_TOKEN"]
    host.mkdir(parents=True, exist_ok=False)
    docker_isolation = (["--tmpfs", f"{ROOT / small_suite.SUITE}:ro"]
                        if task_spec else ["-p", f"127.0.0.1:{port}:{port}"])
    build_env = ["env", f"CARGO_TARGET_DIR={ROOT / 'target/arena-small-cache'}"] if task_spec else ["env"]
    setup = dict(metadata, mcp_servers="idealyst+design" if mode == "design" else "idealyst",
                 prompt_variant="lint-gate" if args.lint_gate else "plain",
                 image=f"{IMAGE}@{sha}", image_id=output("docker", "image", "inspect", "--format", "{{.Id}}", IMAGE),
                 launcher_commit=output("git", "rev-parse", "--short", "HEAD"), status="scored")
    if agent == "dsh":
        setup.update(dsh_model=entry["model"], dsh_endpoint=dsh.endpoint_host(entry),
                     dsh_toolkit=toolkit.name)
    # A replacement Linux `idealyst` (CLI and MCP server) for this run only,
    # e.g. one built from the snapshot plus a single MCP fix. Everything else
    # still comes from the image and the snapshot.
    swapped = []
    if os.environ.get("ARENA_IDEALYST_BIN"):
        binary = Path(os.environ["ARENA_IDEALYST_BIN"]).resolve(strict=True)
        swapped = ["-v", f"{binary}:{BAKED_IDEALYST}:ro"]
        setup.update(idealyst_bin=str(binary), idealyst_bin_sha256=hashlib.sha256(binary.read_bytes()).hexdigest())
    setup_path.write_text(json.dumps(setup, indent=2))
    if task_spec:
        setup.update(suite="small-tasks", task=sid)
        small_suite.prepare(fw, host / "project", ROOT)
        project = run / "project"
    stage = "container initialization"
    container_started = False
    try:
        sp.run(["docker", "run", "-d", "--rm", "--init", "--name", name, "--label", "arena-run",
                "--cap-add", "NET_ADMIN", "--cap-add", "NET_RAW", *docker_isolation,
                "-v", f"{fw}:{ROOT}:ro", "-v", f"{fw}/target:{ROOT}/target",
                "-v", f"{host}:{run}", "-e", f"ARENA_AGENT={agent}", *auth, *swapped, setup["image_id"]], check=True)
        container_started = True
        setup["agent_cli"] = output(*execute(*(dsh.CLI if agent == "dsh" else [agent]), "--version"))
        setup_path.write_text(json.dumps(setup, indent=2))
        wait_for(lambda: output("docker", "logs", name), "firewall ok: open web blocked")
        if agent == "dsh":
            # The shared firewall allowlists Anthropic and Codex hosts only. Add
            # the model endpoint's current addresses after it applies.
            stage = "dsh endpoint firewall rule"
            sp.run(["docker", "exec", "-u", "root", name, "bash", "-c",
                    'ips=$(dig +short A "$1" | grep -E "^[0-9.]+$"); [ -n "$ips" ]; '
                    'for ip in $ips; do iptables -I OUTPUT 1 -d "$ip" -j ACCEPT; done',
                    "allow", dsh.endpoint_host(entry)], check=True)
        if task_spec:
            stage = "small-task starter prebuild"
            prompt = task_spec["prompt"] + (
                "\nMake only the requested change in src/. Run cargo test locally to check your work. "
                "The evaluator runs headless."
            )
            with (host / "prebuild.log").open("w") as log:
                sp.run(execute(*build_env, *small_suite.CARGO_TEST, "--no-run", cwd=project),
                       stdout=log, stderr=sp.STDOUT, check=True)
        else:
            project = output(*execute("arena", "scaffold", scenario, ROOT, "--run-dir", run,
                                      "--index", str(idx))).splitlines()[-1]
            prompt = tomllib.loads((fw / scenario / "scenario.toml").read_text())["prompt"]
        (host / "proj.txt").write_text(str(project))
        servers, task = inputs(project, mode, prompt, args.lint_gate)
        (host / Path(project).relative_to(run) / ".mcp.json").write_text(json.dumps({"mcpServers": servers}))
        (host / "task-prompt.txt").write_text(task)
        setup["prompt_sha256"] = hashlib.sha256(task.encode()).hexdigest()
        setup_path.write_text(json.dumps(setup, indent=2))
        print("Warming catalog", flush=True)
        sp.run(execute("idealyst", "catalog-json", cwd=project), stdout=sp.DEVNULL, check=True)
        stage = None
        if agent == "dsh":
            (host / "dsh-overlay.yml").write_text(dsh.overlay(entry, reasoning, project))
            cli = dsh.command(run / "dsh-overlay.yml", task, run / "dsh-home")
        else:
            cli = command(agent, model, servers, task, reasoning)
        print("Running", agent, model, flush=True)
        start = time.monotonic()
        with transcript.open("w") as out, (host / "impl-stderr.log").open("w") as err:
            print(json.dumps(metadata), file=out, flush=True)
            exited = sp.run(execute(*build_env, "MCP_TIMEOUT=120000", *cli, cwd=project,
                                    env=[dsh.KEY_ENV] if agent == "dsh" else []),
                            stdout=out, stderr=err)
        elapsed = time.monotonic() - start
        (host / "seconds").write_text(str(elapsed))
        if agent == "dsh":
            # dsh exits 1 when the turn aborts, including a model that gives up.
            # The grader still judges its edits unless stderr names an
            # infrastructure cause. A run whose model never answered has no usage.
            reason = infrastructure_error((host / "impl-stderr.log").read_text())
            if exited.returncode and reason:
                return infra_failed(reason)
            try:
                counts = dsh.usage(host / "dsh-home")
            except ValueError:
                return infra_failed("dsh reported no model usage")
            stats = dict(metadata, **counts, exit_code=exited.returncode, final_reason=dsh.final(transcript))
        else:
            exited.check_returncode()
            stats = dict(metadata, **usage(transcript))
        (host / "usage.json").write_text(json.dumps(stats, indent=2))

        if task_spec:
            # Stage checks only after the implementer process exits. Keep the
            # trusted Cargo manifest and lockfile, and evaluate submitted src/.
            evaluation = host / "evaluation"
            small_suite.prepare(fw, evaluation, ROOT)
            shutil.rmtree(evaluation / "src")
            submitted = host / "project/src"
            if not submitted.is_dir() or submitted.is_symlink() or any(
                path.is_symlink() for path in submitted.rglob("*")
            ):
                write_small_result("fail", elapsed, stats)
                (host / "check.log").write_text("Expected regular source files under src/.\n")
                return
            shutil.copytree(submitted, evaluation / "src", copy_function=shutil.copy)

            def cargo(*cmd):
                return sp.run(execute(*build_env, *cmd, cwd=run / "evaluation"), text=True,
                              stdout=sp.PIPE, stderr=sp.STDOUT)

            passed, log = small_suite.evaluate(fw, evaluation, task_spec, cargo)
            (host / "check.log").write_text(log)
            reason = infrastructure_error(log)
            if reason:
                return infra_failed(reason)
            write_small_result("pass" if passed else "fail", elapsed, stats)
            print(f"{sid}: {'pass' if passed else 'fail'}")
            return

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
        # Deterministic design checks and the taste screenshots: headless
        # Chromium in the runner against the live app, no model involved.
        # A scenario with neither measure items nor screens is a no-op.
        stage = "measure tier collection"
        with (host / "measure.log").open("w") as measure_log:
            sp.run(execute(*measure_command(scenario, port, run)), stdout=measure_log, stderr=sp.STDOUT, check=True)
        stage = None
        print(host / "locate-prompts.json")
    except (sp.CalledProcessError, RuntimeError):
        stderr = host / "impl-stderr.log"
        reason = stage or (infrastructure_error(stderr.read_text()) if stderr.exists() else None)
        if not reason:
            raise
        infra_failed(reason)
    finally:
        if container_started and (task_spec or setup["status"] == "infra-failed"):
            sp.run(["docker", "rm", "-f", name], check=False)
        if secret:
            changed = dsh.redact(host, secret)
            if changed:
                print(f"Redacted the dsh key from {changed} run files", flush=True)


if __name__ == "__main__":
    main()
