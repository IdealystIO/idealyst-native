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
    """A whole-run pick, as written before matchups existed (no scope field)."""
    return {"at": "t", "by": by, "left": left, "right": right, "winner": winner, "reason": ""}


def mpick(left, right, winner, screen="home", width=390, by="human", note=""):
    return {"at": "t", "by": by, "left": left, "right": right, "winner": winner, "reason": note if by == "judge" else "",
            "scope": "matchup", "screen": screen, "width": width, "note": "" if by == "judge" else note}


class PoolTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.pool = self.root / "pool"

    def tearDown(self):
        self.tmp.cleanup()

    def key(self):
        return json.loads((self.pool / "key.json").read_text())

    def test_collect_anonymises_and_never_adds_a_run_twice(self):
        a = make_run(self.root, "run-0", {"agent": "claude", "model": "opus", "mcp": "plain"})
        b = make_run(self.root, "run-1")
        added = taste.collect(self.pool, [a, b], "design-judgment")
        self.assertEqual(len(added), 2)
        key = self.key()
        for anon in added:
            self.assertRegex(anon, taste.ANON)
            self.assertEqual(len(list((self.pool / anon).glob("*.png"))), 4)
            self.assertNotIn("run", anon)
        self.assertEqual(key["runs"][added[0]]["label"], "design-judgment/run-0")
        self.assertEqual(key["runs"][added[0]]["arm"], "claude:opus (plain)")
        self.assertEqual(taste.collect(self.pool, [a], "design-judgment"), [])

    def test_matchups_are_screen_by_width_by_run_pair(self):
        taste.collect(self.pool, [make_run(self.root, f"run-{i}") for i in range(3)], "design-judgment")
        ms = taste.pool_matchups(self.pool, self.key())
        self.assertEqual(len(ms), 3 * 2 * 2, "3 run pairs x 2 screens x 2 widths")
        self.assertEqual({(m[2], m[3]) for m in ms}, {("home", 390), ("home", 1280), ("orders", 390), ("orders", 1280)})

    def test_a_screen_only_one_run_has_is_no_matchup(self):
        a, b = make_run(self.root, "run-0"), make_run(self.root, "run-1")
        (b / "screens" / "orders-390.png").unlink()
        taste.collect(self.pool, [a, b], "design-judgment")
        ms = taste.pool_matchups(self.pool, self.key())
        self.assertEqual(sorted((m[2], m[3]) for m in ms), [("home", 390), ("home", 1280), ("orders", 1280)])

    def test_next_matchup_prefers_the_least_compared(self):
        taste.collect(self.pool, [make_run(self.root, f"run-{i}") for i in range(2)], "design-judgment")
        key = self.key()
        ms = taste.pool_matchups(self.pool, key)
        l0, l1 = (key["runs"][a]["label"] for a in sorted(key["runs"]))
        picks = [mpick(l0, l1, "left", s, w) for s, w in (("home", 390), ("home", 1280), ("orders", 390))]
        for seed in range(10):
            m = taste.next_matchup(key, picks, ms, random.Random(seed))
            self.assertEqual((m[2], m[3]), ("orders", 1280))

    def test_whole_run_picks_do_not_count_toward_matchups(self):
        taste.collect(self.pool, [make_run(self.root, f"run-{i}") for i in range(2)], "design-judgment")
        key = self.key()
        ms = taste.pool_matchups(self.pool, key)
        l0, l1 = (key["runs"][a]["label"] for a in sorted(key["runs"]))
        picks = [pick(l0, l1, "left")] * 5
        self.assertEqual(taste.progress(key, picks, 1, ms), (0, 4, 0, 0))

    def test_record_stores_labels_not_pool_names_and_the_note(self):
        a, b = taste.collect(self.pool, [make_run(self.root, f"run-{i}") for i in range(2)], "design-judgment")
        key = self.key()
        path = self.root / "picks.json"
        taste.record(path, "design-judgment", key, a, b, "right", "human", screen="orders", width=1280, note="calmer")
        data = json.loads(path.read_text())
        p = data["picks"][0]
        self.assertEqual((p["winner"], p["scope"], p["screen"], p["width"], p["note"]), ("right", "matchup", "orders", 1280, "calmer"))
        self.assertTrue(p["left"].startswith("design-judgment/run-"))
        self.assertNotIn(a, json.dumps(data))
        with self.assertRaises(ValueError):
            taste.record(path, "design-judgment", key, a, b, "both", "human")
        with self.assertRaises(ValueError):
            taste.record(path, "design-judgment", key, a, b, "left", "human", screen="home", width=999)
        with self.assertRaises(ValueError):
            taste.record(path, "design-judgment", key, a, b, "left", "human", screen="home")

    def test_rewriting_the_file_marks_old_picks_as_whole_run(self):
        a, b = taste.collect(self.pool, [make_run(self.root, f"run-{i}") for i in range(2)], "design-judgment")
        path = self.root / "picks.json"
        path.write_text(json.dumps({"scenario": "design-judgment", "runs": {}, "picks": [pick("x", "y", "left")]}))
        taste.record(path, "design-judgment", self.key(), a, b, "tie", "human", screen="home", width=390)
        scopes = [p["scope"] for p in json.loads(path.read_text())["picks"]]
        self.assertEqual(scopes, ["run", "matchup"])

    def test_judge_prompts_and_reply_round_trip_per_matchup(self):
        a, b = taste.collect(self.pool, [make_run(self.root, f"run-{i}") for i in range(2)], "design-judgment")
        key = self.key()
        path = self.root / "picks.json"
        taste.record(path, "design-judgment", key, a, b, "left", "human", screen="orders", width=390)
        taste.record(path, "design-judgment", key, a, b, "left", "human", screen="orders", width=1280)
        taste.record(path, "design-judgment", key, a, b, "left", "human")  # whole-run: no prompt
        prompts = taste.judge_prompts(self.pool, taste.load_picks(path))
        self.assertEqual(len(prompts), 2)
        p = prompts[0]
        self.assertIn("orders-390.png", p["prompt"])
        self.assertNotIn("home-", p["prompt"], "only the matchup's screen")
        self.assertIn("phone", p["prompt"])
        self.assertNotIn("run-0", p["prompt"], "the judge sees no run names")
        x, y, screen, width = taste.parse_pair_id(p["pair_id"])
        self.assertEqual((screen, width), ("orders", 390))
        winner, reason = taste.parse_judge('{"winner": "B", "reason": "calmer"}')
        taste.record(path, "design-judgment", key, x, y, winner, "judge", reason, screen=screen, width=width)
        last = taste.load_picks(path)["picks"][-1]
        self.assertEqual((last["by"], last["screen"], last["width"], last["winner"]), ("judge", "orders", 390, "right"))
        self.assertEqual(taste.parse_judge('Sure: {"winner": "B", "reason": "calmer"}'), ("right", "calmer"))
        with self.assertRaises(ValueError):
            taste.parse_judge('{"winner": "both"}')
        with self.assertRaises(ValueError):
            taste.parse_pair_id("a.b.orders.390")


class MatchupTaste(unittest.TestCase):
    """A pool ends: every matchup reaches the per-pair target, then the page says done."""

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

    def test_two_runs_show_four_matchups_then_done_instead_of_repeating_forever(self):
        t = self.make(2)  # 2 screens x 2 widths
        seen = set()
        for k in range(4):
            page = t.page()
            self.assertIn(f"Matchup {k + 1} of 4", page)
            seen.add(re.search(r"<strong>(.*?)</strong>", page).group(1))
            self.assertEqual(t.submit(self.token(page), "left")[0], 204)
        self.assertEqual(len(seen), 4, "each screen at each width once")
        done = t.page()
        self.assertIn("Done", done)
        self.assertIn("4 pick(s) made", done)
        self.assertNotIn("/pick", done, "a finished pool offers no matchup")
        self.assertIn("/?more=1", done)

    def test_page_names_screen_and_width_but_not_the_runs(self):
        page = self.make(2).page()
        self.assertRegex(page, r"(home|orders) · (phone \(390|desktop \(1280)")
        self.assertNotIn("run-", page)
        self.assertEqual(len(re.findall(r'<img class="(?:phone|desk)"', page)), 2)

    def test_three_runs_count_matchups_across_all_pairs(self):
        t = self.make(3)
        self.assertEqual(len(t.matchups), 12)
        self.assertIn("Matchup 1 of 12", t.page())

    def test_per_pair_two_wants_two_picks_each(self):
        t = self.make(2, per_pair=2)
        for k in range(1, 9):
            page = t.page()
            self.assertIn(f"Pick {k} of 8", page)
            t.submit(self.token(page), "right")
        self.assertIn("Done", t.page())

    def test_next_matchup_none_once_every_matchup_reached_the_target(self):
        t = self.make(2)
        l0, l1 = (self.key["runs"][a]["label"] for a in sorted(self.key["runs"]))
        picks = [mpick(l0, l1, "left", m[2], m[3]) for m in t.matchups]
        self.assertIsNone(taste.next_matchup(self.key, picks, t.matchups, per_pair=1))
        self.assertIsNotNone(taste.next_matchup(self.key, picks, t.matchups, per_pair=2))
        self.assertIsNotNone(taste.next_matchup(self.key, picks, t.matchups), "no target, no end")

    def test_keep_going_offers_matchups_past_the_target(self):
        t = self.make(2)
        for _ in range(4):
            t.submit(self.token(t.page()), "left")
        more = t.page(more=True)
        self.assertIn("Extra pick", more)
        self.assertEqual(t.submit(self.token(more), "right")[0], 204)
        self.assertIn("Done", t.page(), "the plain page stays done")
        self.assertIn("5 pick(s) made", t.page())

    def test_note_is_stored_with_the_pick_and_a_tie_takes_one(self):
        t = self.make(2)
        self.assertEqual(t.submit(self.token(t.page()), "tie", "both cramped, left worse")[0], 204)
        self.assertEqual(t.submit(self.token(t.page()), "left")[0], 204)
        picks = taste.load_picks(self.picks)["picks"]
        self.assertEqual((picks[0]["winner"], picks[0]["note"]), ("tie", "both cramped, left worse"))
        self.assertEqual(picks[1]["note"], "")
        self.assertEqual(len(picks), 2)

    def test_note_is_capped(self):
        t = self.make(2)
        t.submit(self.token(t.page()), "left", "x" * (taste.NOTE_MAX + 50))
        self.assertEqual(len(taste.load_picks(self.picks)["picks"][0]["note"]), taste.NOTE_MAX)

    def test_page_has_note_box_and_enter_submits_the_chosen_side(self):
        page = self.make(2).page()
        self.assertIn('id="note"', page)
        self.assertIn("e.key === 'Enter'", page)
        self.assertIn("if (sent || !side) return", page)

    def test_rapid_double_post_records_one_pick(self):
        t = self.make(2)
        token = self.token(t.page())
        codes = [t.submit(token, "left")[0] for _ in range(5)]
        self.assertEqual(codes, [204, 409, 409, 409, 409])
        self.assertEqual(len(taste.load_picks(self.picks)["picks"]), 1)

    def test_second_tab_on_an_advanced_matchup_is_refused(self):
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
        self.assertIn("document.querySelectorAll('button, input').forEach(b => b.disabled = true)", page)

    def test_http_spam_clicks_record_one_pick(self):
        t = self.make(2)
        # Same wiring as serve(), on a free port, so the real handler sees concurrent POSTs.
        server = ThreadingHTTPServer(("127.0.0.1", 0), taste.make_handler(t))
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        base = f"http://127.0.0.1:{server.server_address[1]}"
        token = self.token(urllib.request.urlopen(base + "/").read().decode())
        results = []

        def click():
            req = urllib.request.Request(base + "/pick", json.dumps({"token": token, "winner": "left", "note": "n"}).encode(),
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
        picks = taste.load_picks(self.picks)["picks"]
        self.assertEqual((len(picks), picks[0]["note"]), (1, "n"))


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

    def test_rank_table_lists_every_run_for_whole_run_picks(self):
        data = {"runs": {"A": {"arm": "claude:opus"}}, "picks": [pick("A", "B", "left")]}
        table = taste.rank_table(data, scope="run")
        self.assertIn("claude:opus", table)
        self.assertIn("1-0-0", table)
        self.assertIn("0-1-0", table)

    def test_per_screen_ranking_can_disagree_with_overall_and_ignores_whole_run_picks(self):
        data = {"runs": {}, "picks": (
            [mpick("A", "B", "left", "settings", 390)] * 3      # A wins settings
            + [mpick("A", "B", "right", "orders", 390)] * 2      # B wins orders
            + [mpick("A", "B", "right", "orders", 1280)]
            + [pick("A", "B", "left")] * 20)}                    # old picks must not move anything
        row = lambda t, run: next(l for l in t.splitlines() if l.startswith(run)).split()
        by_screen = {s: taste.rank_table(data, screen=s) for s in ("settings", "orders")}
        self.assertTrue(by_screen["settings"].splitlines()[1].startswith("A"))
        self.assertTrue(by_screen["orders"].splitlines()[1].startswith("B"))
        self.assertEqual(row(by_screen["orders"], "B")[-1], "3-0-0")
        self.assertEqual(row(taste.rank_table(data, width=390), "A")[-1], "3-2-0")
        self.assertEqual(row(taste.rank_table(data), "A")[-1], "3-3-0")
        report = taste.rank_report(data)
        for heading in ("== overall ==", "== phone (390) ==", "== desktop (1280) ==", "== screen: orders ==", "== screen: settings =="):
            self.assertIn(heading, report)
        self.assertEqual(taste.rank_table({"runs": {}, "picks": [pick("A", "B", "left")]}), "(no picks)")


class ExportTests(unittest.TestCase):
    def data(self):
        return {"runs": {"X/run-0": {"arm": "claude:opus (plain)"}, "X/run-1": {"arm": "codex:sol"}}, "picks": [
            mpick("X/run-0", "X/run-1", "left", "orders", 390, note="clear totals"),
            mpick("X/run-1", "X/run-0", "tie", "orders", 1280, note="both cramped"),
            mpick("X/run-0", "X/run-1", "right", "home", 390, by="judge", note="calmer"),
            pick("X/run-0", "X/run-1", "left")]}

    def test_export_groups_by_screen_and_by_run_with_notes(self):
        e = taste.export(self.data())
        self.assertEqual(e["picks"], 3)
        self.assertEqual(sorted(e["by_screen"]), ["home", "orders"])
        self.assertEqual(sorted(e["by_screen"]["orders"]), ["desktop", "phone"])
        self.assertEqual(e["by_screen"]["orders"]["phone"][0]["note"], "clear totals")
        self.assertEqual(e["by_screen"]["orders"]["phone"][0]["winner_arm"], "claude:opus (plain)")
        run1 = e["by_run"]["X/run-1"]
        self.assertEqual(run1["arm"], "codex:sol")
        self.assertEqual(sorted(x["result"] for x in run1["entries"]), ["loss", "tie", "win"])
        self.assertEqual(sorted(e["by_arm"]), ["claude:opus (plain)", "codex:sol"])
        self.assertEqual(len(e["whole_run_picks"]), 1)
        json.dumps(e)

    def test_markdown_lists_notes_under_screen_and_run(self):
        md = taste.export_markdown(taste.export(self.data()))
        self.assertIn("### orders", md)
        self.assertIn("**phone**", md)
        self.assertIn("— clear totals", md)
        self.assertIn("### X/run-1 (codex:sol)", md)
        self.assertIn("orders desktop: tie against X/run-0 — both cramped", md)
        self.assertIn("1 whole-run pick(s) not shown", md)

    def test_export_command_writes_json_and_markdown(self):
        with tempfile.TemporaryDirectory() as tmp:
            picks = Path(tmp) / "picks.json"
            picks.write_text(json.dumps({"scenario": "s", "runs": self.data()["runs"], "picks": self.data()["picks"]}))
            taste.main(["--picks", str(picks), "--scenario", "s", "export", "--out", str(Path(tmp) / "out")])
            self.assertEqual(json.loads((Path(tmp) / "out.json").read_text())["picks"], 3)
            self.assertIn("## By screen", (Path(tmp) / "out.md").read_text())


class AgreementTests(unittest.TestCase):
    def test_whole_run_agreement_counts_the_latest_pick_and_sets_ties_apart(self):
        picks = [
            pick("A", "B", "left"), pick("B", "A", "right", by="judge"),  # agree (A), order swapped
            pick("A", "C", "left"), pick("A", "C", "right", by="judge"),  # disagree
            pick("B", "C", "tie"), pick("B", "C", "left", by="judge"),     # human tie
            pick("C", "D", "left"),                                        # no judge pick
            pick("A", "D", "right"), pick("A", "D", "left"),               # human changed mind
            pick("A", "D", "left", by="judge"),                            # agrees with the latest
        ]
        r = taste.agreement({"picks": picks}, scope="run")
        self.assertEqual((r["pairs"], r["human_ties"], r["decided"], r["agreed"]), (4, 1, 3, 2))
        self.assertAlmostEqual(r["rate"], 2 / 3)
        low, high = r["wilson95"]
        self.assertLess(low, 2 / 3)
        self.assertGreater(high, 2 / 3)

    def test_matchup_agreement_is_per_screen_and_per_width(self):
        picks = [
            mpick("A", "B", "left", "orders", 390), mpick("B", "A", "right", "orders", 390, by="judge"),   # agree
            mpick("A", "B", "left", "orders", 1280), mpick("A", "B", "right", "orders", 1280, by="judge"),  # disagree
            mpick("A", "B", "left", "home", 390), mpick("A", "B", "left", "home", 390, by="judge"),         # agree
            mpick("A", "B", "left", "home", 1280),                                                          # no judge
            pick("A", "B", "left"), pick("A", "B", "right", by="judge"),                                    # old kind: ignored
        ]
        r = taste.agreement({"picks": picks})
        self.assertEqual((r["pairs"], r["decided"], r["agreed"]), (3, 3, 2))
        self.assertEqual((r["by_screen"]["orders"]["decided"], r["by_screen"]["orders"]["agreed"]), (2, 1))
        self.assertEqual(r["by_screen"]["home"]["rate"], 1.0)
        self.assertEqual((r["by_width"]["phone"]["decided"], r["by_width"]["phone"]["agreed"]), (2, 2))
        self.assertEqual(r["by_width"]["desktop"]["rate"], 0.0)

    def test_no_shared_pairs_means_no_rate(self):
        self.assertIsNone(taste.agreement({"picks": [mpick("A", "B", "left")]})["rate"])
        self.assertIsNone(taste.agreement({"picks": [pick("A", "B", "left")]}, scope="run")["rate"])


if __name__ == "__main__":
    unittest.main()
