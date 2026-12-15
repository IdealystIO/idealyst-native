import json
import unittest
from argparse import ArgumentTypeError

from arm import command, inputs, parse_arm


class Arms(unittest.TestCase):
    def test_supported_pairs(self):
        for model in ("opus", "sonnet", "haiku"):
            self.assertEqual(parse_arm("claude:" + model), ("claude", model))
        self.assertEqual(parse_arm("codex:gpt-5.4-mini"), ("codex", "gpt-5.4-mini"))
        for bad in ("opus", "claude:gpt", "codex:", "codex:--flag", "codex:a:b", "other:a"):
            with self.assertRaises(ArgumentTypeError):
                parse_arm(bad)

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
