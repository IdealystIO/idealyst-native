import unittest

from arm import parse_arm
from pricing import cost_usd
from small_suite import ARMS, ROOT, summarize, tasks


class SmallSuite(unittest.TestCase):
    def test_planned_arms_resolve_and_have_rates(self):
        usage = dict(input_tokens=100, cached_input_tokens=70, cache_write_input_tokens=0,
                     output_tokens=10)
        for arm, model in ARMS.items():
            self.assertEqual(parse_arm(arm)[1], model)
            if arm.startswith("dsh:"):
                # Self-hosted models are priced at zero, never left unpriced.
                self.assertEqual(cost_usd(model, usage), 0)
            else:
                self.assertGreater(cost_usd(model, usage), 0)
        self.assertEqual(len(tasks(ROOT)), 12)

    def test_arm_summary_includes_failed_task_cost_and_excludes_infra(self):
        rows = [
            dict(status="pass", wall_seconds=45, input_tokens=100, output_tokens=20, cost_usd=0.1),
            dict(status="fail", wall_seconds=75, input_tokens=200, output_tokens=40, cost_usd=0.2),
            dict(status="infra-failed", wall_seconds=100, input_tokens=None, output_tokens=None, cost_usd=None),
        ]
        summary = summarize(rows)
        self.assertEqual(summary["attempted"], 3)
        self.assertEqual(summary["passed"], 1)
        self.assertEqual(summary["completed"], 2)
        self.assertEqual(summary["tasks_per_hour"], 60)
        self.assertEqual(summary["tokens_per_task"], 180)
        self.assertAlmostEqual(summary["cost_per_task_usd"], 0.15)
        self.assertAlmostEqual(summary["cost_per_passed_task_usd"], 0.3)

    def test_missing_prices_and_zero_passes_leave_cost_metrics_empty(self):
        self.assertIsNone(summarize([])["cost_per_passed_task_usd"])
        summary = summarize([
            dict(status="fail", wall_seconds=45, input_tokens=100, output_tokens=20, cost_usd=None)
        ])
        self.assertIsNone(summary["cost_per_task_usd"])
        self.assertIsNone(summary["cost_per_passed_task_usd"])
