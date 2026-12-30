import json
import unittest
import unittest.mock
from argparse import ArgumentTypeError

from pathlib import Path
from tempfile import TemporaryDirectory
from table import efficiency, metrics
from pricing import cost_usd
from arm import (command, inputs, parse_arm, usage, infrastructure_error, bindgen_repair_version,
                 measure_command, measure_score_args)
import dsh


class Arms(unittest.TestCase):
    def test_measure_runs_against_the_live_port_and_scoring_reads_it_only_when_present(self):
        run = Path("/workspaces/arena-runs/design-judgment/run-0")
        cmd = measure_command(Path("arena/scenarios/design-judgment"), "8095", run)
        self.assertEqual(cmd[:2], ["arena", "measure"])
        self.assertIn("http://127.0.0.1:8095", cmd)
        self.assertEqual(cmd[cmd.index("--out") + 1], run / "measure")
        self.assertEqual(cmd[cmd.index("--screens") + 1], run / "screens")
        with TemporaryDirectory() as tmp:
            host = Path(tmp)
            self.assertEqual(measure_score_args(host, run), [], "a failed build measured nothing")
            (host / "measure").mkdir()
            self.assertEqual(measure_score_args(host, run), ["--measure-dir", run / "measure"])

    def test_supported_pairs(self):
        for model in ("opus", "sonnet", "haiku"):
            self.assertEqual(parse_arm("claude:" + model), ("claude", model, None))
        self.assertEqual(parse_arm("codex:gpt-5.4-mini"), ("codex", "gpt-5.4-mini", None))
        self.assertEqual(parse_arm("codex:gpt-6.2-sol:low"), ("codex", "gpt-6.2-sol", "low"))
        self.assertEqual(parse_arm("claude:opus:high"), ("claude", "opus", "high"))
        for bad in ("opus", "claude:gpt", "codex:", "codex:--flag", "codex:a:b", "codex:a:", "claude:opus:xhigh", "other:a"):
            with self.assertRaises(ArgumentTypeError):
                parse_arm(bad)

    def test_explicit_effort_and_reported_usage(self):
        args = command("codex", "gpt-test", {}, "prompt", "medium")
        self.assertIn('model_reasoning_effort="medium"', args)
        with TemporaryDirectory() as directory:
            transcript = Path(directory) / "events"
            event = dict(type="turn.completed", usage=dict(input_tokens=25, cached_input_tokens=15, output_tokens=4))
            transcript.write_text((json.dumps(event) + "\n") * 2)
            self.assertEqual(usage(transcript), dict(input_tokens=50, cached_input_tokens=30,
                                                     output_tokens=8, cache_write_input_tokens=0, rate_limits=[]))

    def test_efficiency_uses_sol_equivalent_tokens(self):
        sol = efficiency(30, 5, 10000, "gpt-6.2-sol")
        astra = efficiency(30, 5, 10000, "gpt-6.3-astra")
        self.assertEqual(sol, dict(per_min=6, per_k=3, per_cost=3))
        self.assertEqual(astra["per_cost"], 1.5)
        self.assertIsNone(efficiency(30, 5, 10000, "other")["per_cost"])
        self.assertIsNone(efficiency(0, 0, 0, "gpt-6.2-sol")["per_min"])

    def test_shared_task_and_servers(self):
        for mode in ("plain", "design"):
            servers, task = inputs("/project", mode, "Make it.")
            self.assertEqual("design" in servers, mode == "design")
            self.assertIn("idealyst", servers)
            self.assertTrue(task.endswith("\n\nMake it."))
            claude = command("claude", "haiku", servers, task)
            codex = command("codex", "gpt-test", servers, task)
            self.assertIn(task, claude)
            self.assertIn(task, codex)
            self.assertIn("--strict-mcp-config", claude)
            for name, spec in servers.items():
                for key, value in spec.items():
                    if isinstance(value, dict):
                        for inner, item in value.items():
                            self.assertIn(f"mcp_servers.{name}.{key}.{inner}={json.dumps(item)}", codex)
                    else:
                        self.assertIn(f"mcp_servers.{name}.{key}={json.dumps(value)}", codex)

    def test_design_mcp_never_opens_a_browser_in_a_run(self):
        servers, task = inputs("/project", "design", "Make it.")
        self.assertEqual(servers["design"]["env"], {"DESIGN_MCP_OPEN": "off"})
        codex = command("codex", "gpt-test", servers, task)
        self.assertIn('mcp_servers.design.env.DESIGN_MCP_OPEN="off"', codex)

    def test_codex_design_mcp_inherits_container_rust_toolchain(self):
        servers, task = inputs("/project", "design", "Make it.")
        codex = command("codex", "gpt-test", servers, task)
        self.assertIn('mcp_servers.design.env_vars=["CARGO_HOME", "RUSTUP_HOME"]', codex)

    def test_lint_gate_changes_only_one_prompt_line(self):
        servers, task = inputs("/project", "plain", "Make it.\n")
        lint_servers, lint_task = inputs("/project", "plain", "Make it.\n", lint_gate=True)
        self.assertEqual(servers, lint_servers)
        self.assertEqual(
            lint_task.splitlines(), task.splitlines() + [
                "Before finishing, run the idealyst lint_project tool and fix every diagnostic until it reports clean.",
            ],
        )
        self.assertEqual(
            command("codex", "gpt-6.2-sol", servers, task, "low")[:-1],
            command("codex", "gpt-6.2-sol", lint_servers, lint_task, "low")[:-1],
        )


    def test_claude_cache_read_and_write_are_billed_once(self):
        usage_counts = dict(input_tokens=10, cache_creation_input_tokens=20,
                            cache_read_input_tokens=30, output_tokens=40)
        with TemporaryDirectory() as directory:
            transcript = Path(directory) / "events"
            transcript.write_text(json.dumps(dict(type="result", usage=usage_counts,
                                                   modelUsage={"claude-opus-5-5": {}})))
            counts = usage(transcript)
        self.assertEqual(counts["input_tokens"], 60)
        self.assertEqual(counts["cache_write_input_tokens"], 20)
        self.assertAlmostEqual(cost_usd(counts["resolved_model"], counts), 1006 / 1_000_000)
        self.assertAlmostEqual(cost_usd("gpt-6.2-sol", dict(input_tokens=25,
                               cached_input_tokens=15, cache_write_input_tokens=0,
                               output_tokens=4)), 63 / 1_000_000)

    def test_infrastructure_failures_have_no_score_dependency(self):
        for log in ("required MCP servers failed to initialize",
                    "OCI runtime exec failed", "the installed wasm-bindgen CLI is 0.2.128"):
            self.assertIsNotNone(infrastructure_error(log))
        self.assertIsNone(infrastructure_error("error[E0308]: mismatched types"))
        self.assertEqual(bindgen_repair_version("installed wasm-bindgen CLI is 0.2.128\n"
                         "cargo install -f wasm-bindgen-cli --version 0.2.130"), "0.2.130")
        with TemporaryDirectory() as directory:
            path = Path(directory)
            (path / "setup.json").write_text(json.dumps(dict(status="infra-failed", infra_reason="MCP")))
            self.assertEqual(metrics(path), (None, "MCP"))


class DshArm(unittest.TestCase):
    ENTRY = dict(name="Local", harness="dsh", protocol="openai", base_url="https://models.example/v1/",
                 model="qwen-test", tool_calls="native", context_window=1000, key=dict(env="ARENA_TEST_KEY"))

    @staticmethod
    def rows(text):
        return [json.loads(line.removeprefix("- ")) for line in text.splitlines() if line.startswith("- {")]

    def test_dsh_arms_name_a_models_entry_and_supported_effort(self):
        self.assertEqual(parse_arm("dsh:TimQwen:low"), ("dsh", "TimQwen", "low"))
        self.assertEqual(parse_arm("dsh:TimQwen"), ("dsh", "TimQwen", None))
        for bad in ("dsh:", "dsh:--x", "dsh:TimQwen:max", "dsh:a:b:c"):
            with self.assertRaises(ArgumentTypeError):
                parse_arm(bad)

    def test_dsh_overlay_names_the_key_variable_and_attaches_only_idealyst(self):
        rows = self.rows(dsh.overlay(self.ENTRY, "low", "/runs/project"))
        provider = rows[0]["config"]["providers"][dsh.PROVIDER]
        self.assertEqual(provider["apiKeyEnv"], dsh.KEY_ENV)
        self.assertEqual(provider["baseURL"], "https://models.example/v1")
        self.assertEqual(provider["api"], "openai-completions")
        self.assertEqual(provider["models"][0]["reasoningEfforts"], {"low": "low"})
        self.assertEqual(rows[1]["config"], dict(provider=dsh.PROVIDER, model="qwen-test", reasoningEffort="low"))
        servers = [row for entry in rows for row in entry.get("insert", [])]
        self.assertEqual([(s["config"]["serverName"], s["config"]["command"], s["config"]["cwd"])
                          for s in servers], [("idealyst", "idealyst", "/runs/project")])
        self.assertTrue(servers[0]["config"]["failOnStartupError"])
        self.assertIn(dict(id="tool-web", disabled=True), rows)
        # Every model call is a counted step, and the session log stays readable.
        self.assertIn(dict(id="session-title-llm", disabled=True), rows)
        self.assertIn("    compression: none\n", dsh.overlay(self.ENTRY, "low", "/p"))
        self.assertEqual(provider["models"][0]["input"], ["text"])
        seeing = self.rows(dsh.overlay(dict(self.ENTRY, images=True), None, "/p"))
        self.assertEqual(seeing[0]["config"]["providers"][dsh.PROVIDER]["models"][0]["input"], ["text", "image"])
        plain = self.rows(dsh.overlay(self.ENTRY, None, "/p"))
        self.assertNotIn("reasoningEfforts", plain[0]["config"]["providers"][dsh.PROVIDER]["models"][0])
        self.assertNotIn("reasoningEffort", plain[1]["config"])

    def test_dsh_key_stays_out_of_argv_and_run_files(self):
        with TemporaryDirectory() as directory, unittest.mock.patch.dict("os.environ", ARENA_TEST_KEY="sk-test-123"):
            key = dsh.credential(self.ENTRY)
            args = dsh.command("/runs/overlay.yml", "Do it.", "/runs/home")
            self.assertNotIn(key, " ".join(args))
            self.assertIn("danger-full-access", args)
            self.assertEqual(args[-2:], ["--json", "Do it."])
            path = Path(directory)
            (path / "nested").mkdir()
            (path / "nested/log").write_text(f"ARENA_DSH_API_KEY={key}\n")
            (path / "clean").write_text("nothing")
            self.assertEqual(dsh.redact(path, key), 1)
            self.assertEqual((path / "nested/log").read_text(), "ARENA_DSH_API_KEY=<redacted>\n")
        with unittest.mock.patch.dict("os.environ", ARENA_TEST_KEY=""), self.assertRaises(SystemExit):
            dsh.credential(self.ENTRY)

    def test_dsh_usage_counts_cache_reads_in_input(self):
        with TemporaryDirectory() as directory:
            log = Path(directory) / "sessions/--runs-project--/abc/session.v4.jsonl"
            log.parent.mkdir(parents=True)
            events = [dict(type="user/message", data={}),
                      dict(type="assistant/message", data=dict(usage=dict(inputTokens=4660, outputTokens=71))),
                      dict(type="assistant/message", data=dict(usage=dict(
                          inputTokens=573, outputTokens=220, cacheReadTokens=4730, reasoningTokens=50))),
                      dict(type="assistant/message", data=dict(interrupted=True))]
            log.write_text("".join(json.dumps(e) + "\n" for e in events))
            counts = dsh.usage(directory)
            self.assertEqual(counts["input_tokens"], 4660 + 573 + 4730)
            self.assertEqual(counts["cached_input_tokens"], 4730)
            self.assertEqual(counts["output_tokens"], 291)
            self.assertEqual(counts["steps"], 2)
            self.assertEqual(cost_usd("TimQwen", counts), 0)
            with self.assertRaises(ValueError):
                dsh.usage(Path(directory) / "empty")

    def test_dsh_scenario_run_fills_the_comparison_table(self):
        # Scenario runs were rejected for dsh arms; the table must read a
        # scored dsh run's compile commands, steps and $0 cost.
        with TemporaryDirectory() as directory:
            path = Path(directory)
            events = [dict(type="arena.arm", agent="dsh", model="TimQwen", mcp="plain", reasoning="low"),
                      dict(type="tool_call", callId="a", tool="bash", input=dict(command="idealyst build --web")),
                      dict(type="tool_call", callId="b", tool="bash", input=dict(command="ls src"))]
            (path / "impl-transcript.jsonl").write_text("".join(json.dumps(e) + "\n" for e in events))
            (path / "seconds").write_text("120")
            (path / "usage.json").write_text(json.dumps(dict(
                input_tokens=900, cached_input_tokens=800, cache_write_input_tokens=0, output_tokens=50,
                steps=7, resolved_model=None)))
            (path / "scored.json").write_text(json.dumps(dict(
                rubric_points=3, agent_total_tokens=150, agent="dsh", model="TimQwen", reasoning="low",
                mcp_payload_tokens=2000, outcomes=[dict(item_id="x", points=4, passed=True)])))
            (path / "process.json").write_text(json.dumps(dict(
                pathologies=dict(mcp_calls=5, mcp_errors=1), doc_bypass_reads=0)))
            (path / "quality.json").write_text(json.dumps(dict(lint=dict(diagnostics=2))))
            label, row = metrics(path)
        self.assertEqual(label, "dsh / TimQwen / low / plain")
        self.assertEqual((row["cmds"], row["turns"], row["mins"], row["cost"]), (1, 7, 2, 0))

    def test_dsh_endpoint_failures_are_infrastructure_but_model_aborts_are_not(self):
        self.assertEqual(infrastructure_error("dsh: PROVIDER_ERROR: fetch failed\n"), "model endpoint unreachable")
        self.assertIsNone(infrastructure_error("dsh: TURN_ABORTED: step limit reached\n"))
        with TemporaryDirectory() as directory:
            transcript = Path(directory) / "t"
            transcript.write_text('{"type":"arena.arm"}\n{"type":"final","reason":{"kind":"completed"}}\n')
            self.assertEqual(dsh.final(transcript), "completed")
