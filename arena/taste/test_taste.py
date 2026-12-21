"""Tests for taste.py: python3 -B -m unittest discover -s arena/taste"""

import itertools
import json
import random
import re
import sys
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from http.server import ThreadingHTTPServer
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


class EndlessTaste(unittest.TestCase):
    """A pool ends: every pair reaches the per-pair target, then the page says done."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.pool = self.root / "pool"
        self.picks = self.root / "picks.json"

    def tearDown(self):
        self.tmp.cleanup()

    def make(self, n, per_pair=1):
        taste.collect(self.pool, [make_run(self.root, f"run-{i}") for i in range(n)], "design-judgment")
        self.key = json.loads((self.pool / "key.json").read_text())
        return taste.Taste(self.pool, self.picks, self.key, per_pair)

    @staticmethod
    def token(page):
        return re.search(r"token: '([0-9a-f]+)'", page).group(1)

    def test_two_runs_end_after_one_pick_instead_of_repeating_forever(self):
        t = self.make(2)
        page = t.page()
        self.assertIn("Pair 1 of 1", page)
        self.assertEqual(t.submit(self.token(page), "left")[0], 204)
        done = t.page()
        self.assertIn("Done", done)
        self.assertIn("1 pick(s) made", done)
        self.assertNotIn("/pick", done, "a finished pool offers no pair")
        self.assertIn("/?more=1", done)

    def test_progress_counts_pairs_and_the_pool_ends_after_all_of_them(self):
        t = self.make(4)  # 6 pairs
        seen = set()
        for k in range(6):
            page = t.page()
            self.assertIn(f"Pair {k + 1} of 6", page)
            ids = tuple(sorted(re.findall(r'/img/(r[0-9a-f]{8})/', page)))
            seen.add(ids)
            self.assertEqual(t.submit(self.token(page), "tie")[0], 204)
        self.assertEqual(len(seen), 6, "each pair was shown once")
        self.assertIn("Done", t.page())

    def test_per_pair_two_wants_two_picks_each(self):
        t = self.make(2, per_pair=2)
        for k in (1, 2):
            page = t.page()
            self.assertIn(f"Pick {k} of 2", page)
            t.submit(self.token(page), "right")
        self.assertIn("Done", t.page())

    def test_next_pair_none_once_every_pair_reached_the_target(self):
        t = self.make(3)
        picks = [pick(a["label"], b["label"], "left") for a, b in
                 itertools.combinations(self.key["runs"].values(), 2)]
        self.assertIsNone(taste.next_pair(self.key, picks, per_pair=1))
        self.assertIsNotNone(taste.next_pair(self.key, picks, per_pair=2))
        self.assertIsNotNone(taste.next_pair(self.key, picks), "no target, no end")

    def test_keep_going_offers_pairs_past_the_target(self):
        t = self.make(2)
        t.submit(self.token(t.page()), "left")
        more = t.page(more=True)
        self.assertIn("Extra pick", more)
        self.assertEqual(t.submit(self.token(more), "right")[0], 204)
        self.assertIn("Done", t.page(), "the plain page stays done")
        self.assertIn("2 pick(s) made", t.page())

    def test_rapid_double_post_records_one_pick(self):
        t = self.make(2)
        token = self.token(t.page())
        codes = [t.submit(token, "left")[0] for _ in range(5)]
        self.assertEqual(codes, [204, 409, 409, 409, 409])
        self.assertEqual(len(taste.load_picks(self.picks)["picks"]), 1)

    def test_second_tab_on_an_advanced_pair_is_refused(self):
        t = self.make(2, per_pair=3)
        first, second = self.token(t.page()), self.token(t.page())
        self.assertEqual(t.submit(first, "left")[0], 204)
        self.assertEqual(t.submit(second, "right")[0], 409)
        self.assertEqual(len(taste.load_picks(self.picks)["picks"]), 1)

    def test_unknown_token_and_bad_winner(self):
        t = self.make(2)
        self.assertEqual(t.submit("nope", "left")[0], 409)
        self.assertEqual(t.submit(self.token(t.page()), "both")[0], 400)
        self.assertFalse(self.picks.exists())

    def test_page_disables_buttons_after_the_first_click(self):
        page = self.make(2).page()
        self.assertIn("if (sent) return", page)
        self.assertIn("b.disabled = true", page)

    def test_http_spam_clicks_record_one_pick(self):
        t = self.make(2)
        # Same wiring as serve(), on a free port, so the real handler sees concurrent POSTs.
        handler = taste.make_handler(t)
        server = ThreadingHTTPServer(("127.0.0.1", 0), handler)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        base = f"http://127.0.0.1:{server.server_address[1]}"
        token = self.token(urllib.request.urlopen(base + "/").read().decode())
        results = []

        def click():
            req = urllib.request.Request(base + "/pick", json.dumps({"token": token, "winner": "left"}).encode(),
                                         {"Content-Type": "application/json"})
            try:
                results.append(urllib.request.urlopen(req).status)
            except urllib.error.HTTPError as e:
                results.append(e.code)
                e.close()

        threads = [threading.Thread(target=click) for _ in range(8)]
        [th.start() for th in threads]
        [th.join() for th in threads]
        self.assertEqual(sorted(results), [204] + [409] * 7)
        self.assertEqual(len(taste.load_picks(self.picks)["picks"]), 1)
        self.assertIn("Done", urllib.request.urlopen(base + "/").read().decode())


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
