"""Tests for taste.py: python3 -B -m unittest discover -s arena/taste"""

import json
import random
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import taste  # noqa: E402

PNG = b"\x89PNG\r\n\x1a\n"


def make_run(root, name, arm=None):
    run = Path(root) / "design-judgment" / name
    (run / "screens").mkdir(parents=True)
    for page in ("home", "orders"):
        for w in (390, 1280):
            (run / "screens" / f"{page}-{w}.png").write_bytes(PNG)
    if arm:
        (run / "setup.json").write_text(json.dumps(arm))
    return run


def pick(left, right, winner, by="human"):
    return {"at": "t", "by": by, "left": left, "right": right, "winner": winner, "reason": ""}


class PoolTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.pool = self.root / "pool"

    def tearDown(self):
        self.tmp.cleanup()

    def test_collect_anonymises_and_never_adds_a_run_twice(self):
        a = make_run(self.root, "run-0", {"agent": "claude", "model": "opus", "mcp": "plain"})
        b = make_run(self.root, "run-1")
        added = taste.collect(self.pool, [a, b], "design-judgment")
        self.assertEqual(len(added), 2)
        key = json.loads((self.pool / "key.json").read_text())
        for anon in added:
            self.assertRegex(anon, taste.ANON)
            self.assertEqual(len(list((self.pool / anon).glob("*.png"))), 4)
            self.assertNotIn("run", anon)
        self.assertEqual(key["runs"][added[0]]["label"], "design-judgment/run-0")
        self.assertEqual(key["runs"][added[0]]["arm"], "claude:opus (plain)")
        self.assertEqual(taste.collect(self.pool, [a], "design-judgment"), [])

    def test_next_pair_prefers_the_least_compared_pair(self):
        runs = [make_run(self.root, f"run-{i}") for i in range(3)]
        taste.collect(self.pool, runs, "design-judgment")
        key = json.loads((self.pool / "key.json").read_text())
        label = {a: v["label"] for a, v in key["runs"].items()}
        picks = [pick("design-judgment/run-0", "design-judgment/run-1", "left"),
                 pick("design-judgment/run-1", "design-judgment/run-2", "left")]
        for seed in range(10):
            pair = taste.next_pair(key, picks, random.Random(seed))
            self.assertEqual({label[a] for a in pair}, {"design-judgment/run-0", "design-judgment/run-2"})

    def test_record_stores_labels_not_pool_names(self):
        runs = [make_run(self.root, f"run-{i}") for i in range(2)]
        a, b = taste.collect(self.pool, runs, "design-judgment")
        key = json.loads((self.pool / "key.json").read_text())
        path = self.root / "picks.json"
        taste.record(path, "design-judgment", key, a, b, "right", "human")
        data = json.loads(path.read_text())
        p = data["picks"][0]
        self.assertEqual(p["winner"], "right")
        self.assertTrue(p["left"].startswith("design-judgment/run-"))
        self.assertNotIn(a, json.dumps(data))
        with self.assertRaises(ValueError):
            taste.record(path, "design-judgment", key, a, b, "both", "human")

    def test_judge_prompts_and_reply_round_trip(self):
        runs = [make_run(self.root, f"run-{i}") for i in range(2)]
        a, b = taste.collect(self.pool, runs, "design-judgment")
        key = json.loads((self.pool / "key.json").read_text())
        path = self.root / "picks.json"
        taste.record(path, "design-judgment", key, a, b, "left", "human")
        prompts = taste.judge_prompts(self.pool, taste.load_picks(path))
        self.assertEqual(len(prompts), 1)
        self.assertIn("orders-390.png", prompts[0]["prompt"])
        self.assertNotIn("run-0", prompts[0]["prompt"], "the judge sees no run names")
        self.assertEqual(taste.parse_judge('Sure: {"winner": "B", "reason": "calmer"}'), ("right", "calmer"))
        with self.assertRaises(ValueError):
            taste.parse_judge('{"winner": "both"}')


class RankTests(unittest.TestCase):
    def test_bradley_terry_orders_a_clear_chain(self):
        picks = [pick("A", "B", "left")] * 3 + [pick("B", "C", "left")] * 3 + [pick("A", "C", "left")] * 3
        s = taste.bradley_terry(picks)
        self.assertGreater(s["A"], s["B"])
        self.assertGreater(s["B"], s["C"])
        self.assertTrue(all(v < 1e6 for v in s.values()), "an unbeaten run stays finite")

    def test_ties_pull_two_runs_together(self):
        s = taste.bradley_terry([pick("A", "B", "tie")] * 4)
        self.assertAlmostEqual(s["A"], s["B"], places=6)

    def test_judge_picks_never_count_as_human(self):
        picks = [pick("A", "B", "left"), pick("A", "B", "right", by="judge")]
        self.assertGreater(taste.bradley_terry(picks, "human")["A"], 1.0)
        self.assertLess(taste.bradley_terry(picks, "judge")["A"], 1.0)

    def test_rank_table_lists_every_run(self):
        data = {"runs": {"A": {"arm": "claude:opus"}}, "picks": [pick("A", "B", "left")]}
        table = taste.rank_table(data)
        self.assertIn("claude:opus", table)
        self.assertIn("1-0-0", table)
        self.assertIn("0-1-0", table)


class AgreementTests(unittest.TestCase):
    def test_agreement_counts_the_latest_pick_and_sets_ties_apart(self):
        picks = [
            pick("A", "B", "left"), pick("B", "A", "right", by="judge"),  # agree (A), order swapped
            pick("A", "C", "left"), pick("A", "C", "right", by="judge"),  # disagree
            pick("B", "C", "tie"), pick("B", "C", "left", by="judge"),     # human tie
            pick("C", "D", "left"),                                        # no judge pick
            pick("A", "D", "right"), pick("A", "D", "left"),               # human changed mind
            pick("A", "D", "left", by="judge"),                            # agrees with the latest
        ]
        r = taste.agreement({"picks": picks})
        self.assertEqual((r["pairs"], r["human_ties"], r["decided"], r["agreed"]), (4, 1, 3, 2))
        self.assertAlmostEqual(r["rate"], 2 / 3)
        low, high = r["wilson95"]
        self.assertLess(low, 2 / 3)
        self.assertGreater(high, 2 / 3)

    def test_no_shared_pairs_means_no_rate(self):
        r = taste.agreement({"picks": [pick("A", "B", "left")]})
        self.assertIsNone(r["rate"])


if __name__ == "__main__":
    unittest.main()
