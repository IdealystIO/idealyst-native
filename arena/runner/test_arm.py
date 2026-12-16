import json
import unittest
from argparse import ArgumentTypeError

from pathlib import Path
from tempfile import TemporaryDirectory
from table import efficiency, metrics
from pricing import cost_usd
from arm import command, inputs, parse_arm, usage, infrastructure_error, bindgen_repair_version


class Arms(unittest.TestCase):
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
                    self.assertIn(f"mcp_servers.{name}.{key}={json.dumps(value)}", codex)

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
