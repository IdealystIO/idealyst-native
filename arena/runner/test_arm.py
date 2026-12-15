import json
import unittest
from argparse import ArgumentTypeError

from pathlib import Path
from tempfile import TemporaryDirectory
from arm import command, inputs, parse_arm, usage


class Arms(unittest.TestCase):
    def test_supported_pairs(self):
        for model in ("opus", "sonnet", "haiku"):
            self.assertEqual(parse_arm("claude:" + model), ("claude", model))
        self.assertEqual(parse_arm("codex:gpt-5.4-mini"), ("codex", "gpt-5.4-mini"))
        for bad in ("opus", "claude:gpt", "codex:", "codex:--flag", "codex:a:b", "other:a"):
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
                                                     output_tokens=8, rate_limits=[]))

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
