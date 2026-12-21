#!/usr/bin/env python3
"""Blind pairwise taste: which run's app looks better?

Taste has no rule to measure, so the arena never scores it. This tool
collects it instead, from a person, blind:

  collect <pool> <run_dir>...       copy each run's screens/ (phone and
                                    desktop screenshots from `arena measure
                                    --screens`) into the pool under a random
                                    name; pool/key.json maps names to runs
  serve <pool> [--port N] [--per-pair K]
                                    a local page showing two anonymous runs
                                    side by side; each pick is appended to the
                                    results file. Every pair is shown until it
                                    has K picks (default 1), then the page says
                                    it is done; /?more=1 ("keep going") goes on
                                    past K. One pick per served page.
  rank [--by human|judge]           Bradley–Terry ranking from the picks
  judge-prompts <pool>              one pairwise prompt per pair a person has
                                    picked, for the arena-quality judge
  judge-record <pool> <pair_id>     store the judge's reply (stdin) as a pick
  agree                             how often the judge picked what the person
                                    picked, on the same pairs

Picks live in arena/results/taste-<scenario>.json (``--picks`` overrides),
keyed by run label (``<scenario>/run-<n>``), never by the pool's random
names, so picks from several pools add up. The page shows only the random
names' order on screen, never a label or an arm.

Run with ``python3 -I`` (screenshots are run output).
"""

import argparse
import datetime
import html
import itertools
import json
import math
import random
import re
import secrets
import shutil
import sys
import threading
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
SHOT = re.compile(r"^[a-z0-9-]+-(390|1280)\.png$")
ANON = re.compile(r"^r[0-9a-f]{8}$")


def now():
    return datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds")


def read_json(path, default):
    path = Path(path)
    return json.loads(path.read_text()) if path.exists() else default


def write_json(path, data):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(".tmp")
    tmp.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n")
    tmp.replace(path)


def run_label(run_dir):
    run_dir = Path(run_dir).resolve()
    return f"{run_dir.parent.name}/{run_dir.name}"


def run_arm(run_dir):
    """`agent:model[:reasoning] mcp` from the run's setup.json, if any."""
    setup = read_json(Path(run_dir) / "setup.json", {})
    parts = [setup.get(k) for k in ("agent", "model", "reasoning") if setup.get(k)]
    arm = ":".join(parts)
    if setup.get("mcp"):
        arm += f" ({setup['mcp']})"
    return arm or "unknown"


# --- pool ---------------------------------------------------------------------


def collect(pool, run_dirs, scenario):
    pool = Path(pool)
    key = read_json(pool / "key.json", {"scenario": scenario, "runs": {}})
    if scenario and key.get("scenario") not in (None, scenario):
        raise SystemExit(f"pool holds {key['scenario']}, not {scenario}")
    known = {v["run_dir"] for v in key["runs"].values()}
    added = []
    for run_dir in run_dirs:
        run_dir = Path(run_dir).resolve()
        shots = sorted(p for p in (run_dir / "screens").glob("*.png") if SHOT.match(p.name))
        if not shots:
            print(f"skip {run_dir}: no screens/*.png", file=sys.stderr)
            continue
        if str(run_dir) in known:
            continue
        anon = "r" + secrets.token_hex(4)
        (pool / anon).mkdir(parents=True)
        for shot in shots:
            shutil.copyfile(shot, pool / anon / shot.name)
        key["runs"][anon] = {"label": run_label(run_dir), "run_dir": str(run_dir), "arm": run_arm(run_dir)}
        added.append(anon)
    write_json(pool / "key.json", key)
    return added


def picks_path(args, scenario):
    return Path(args.picks) if args.picks else REPO / "arena" / "results" / f"taste-{scenario}.json"


def load_picks(path, scenario=None):
    return read_json(path, {"scenario": scenario, "runs": {}, "picks": []})


def record(path, scenario, key, left, right, winner, by, reason=""):
    """Append one pick (`winner` is "left", "right" or "tie")."""
    if winner not in ("left", "right", "tie"):
        raise ValueError(winner)
    data = load_picks(path, scenario)
    for anon in (left, right):
        run = key["runs"][anon]
        data["runs"][run["label"]] = {"arm": run["arm"]}
    data["picks"].append({
        "at": now(), "by": by, "left": key["runs"][left]["label"], "right": key["runs"][right]["label"],
        "winner": winner, "reason": reason,
    })
    write_json(path, data)


def pair_counts(picks, by):
    counts = {}
    for p in picks:
        if p["by"] == by:
            k = frozenset((p["left"], p["right"]))
            counts[k] = counts.get(k, 0) + 1
    return counts


def pool_pairs(key):
    """Every pair of pool runs, as sorted (anon, anon) tuples."""
    return list(itertools.combinations(sorted(key["runs"]), 2))


def progress(key, picks, per_pair):
    """How far the person is through the pool.

    Returns ``(reached, total, toward, picks)``: pairs at the target, pairs in
    the pool, picks counted toward the target (each pair capped at it) and all
    the person's picks on the pool's pairs.
    """
    counts = pair_counts(picks, "human")
    label = {a: v["label"] for a, v in key["runs"].items()}
    per = [counts.get(frozenset((label[a], label[b])), 0) for a, b in pool_pairs(key)]
    return (sum(1 for c in per if c >= per_pair), len(per), sum(min(c, per_pair) for c in per), sum(per))


def next_pair(key, picks, rng=random, per_pair=None):
    """The least-compared pair of runs (by the person), in random order.

    With ``per_pair``, pairs that reached it are skipped and None means every
    pair has. Without it the pool never runs out.
    """
    anons = sorted(key["runs"])
    if len(anons) < 2:
        return None
    counts = pair_counts(picks, "human")
    label = {a: key["runs"][a]["label"] for a in anons}
    count = lambda p: counts.get(frozenset((label[p[0]], label[p[1]])), 0)
    pairs = [p for p in pool_pairs(key) if per_pair is None or count(p) < per_pair]
    if not pairs:
        return None
    least = min(count(p) for p in pairs)
    pair = list(rng.choice([p for p in pairs if count(p) == least]))
    rng.shuffle(pair)
    return pair


# --- ranking --------------------------------------------------------------------


def bradley_terry(picks, by="human", iterations=500):
    """Strengths by Hunter's MM algorithm. A tie is half a win each way.

    Every run also plays one tie against a virtual average opponent, so an
    unbeaten run gets a large finite strength instead of infinity.
    """
    runs = sorted({p[s] for p in picks if p["by"] == by for s in ("left", "right")})
    if not runs:
        return {}
    wins = {r: 0.5 for r in runs}  # the virtual tie's half win
    games = {}
    for p in picks:
        if p["by"] != by:
            continue
        a, b = p["left"], p["right"]
        games[(a, b)] = games.get((a, b), 0) + 1
        games[(b, a)] = games.get((b, a), 0) + 1
        if p["winner"] == "tie":
            wins[a] += 0.5
            wins[b] += 0.5
        else:
            wins[a if p["winner"] == "left" else b] += 1
    strength = {r: 1.0 for r in runs}
    for _ in range(iterations):
        new = {}
        for r in runs:
            denom = 1.0 / (strength[r] + 1.0)  # the virtual opponent, strength 1
            for (a, b), n in games.items():
                if a == r:
                    denom += n / (strength[r] + strength[b])
            new[r] = wins[r] / denom
        scale = math.exp(sum(math.log(v) for v in new.values()) / len(new))
        strength = {r: v / scale for r, v in new.items()}
    return strength


def rank_table(data, by="human"):
    picks = data["picks"]
    strength = bradley_terry(picks, by)
    record_of = {r: [0, 0, 0] for r in strength}
    for p in picks:
        if p["by"] != by:
            continue
        a, b = p["left"], p["right"]
        if p["winner"] == "tie":
            record_of[a][2] += 1
            record_of[b][2] += 1
        else:
            w, l = (a, b) if p["winner"] == "left" else (b, a)
            record_of[w][0] += 1
            record_of[l][1] += 1
    rows = sorted(strength, key=strength.get, reverse=True)
    lines = [f"{'run':<28} {'arm':<36} {'rating':>7}  W-L-T"]
    for r in rows:
        # Elo-like scale: 400 points per tenfold strength, 1500 = average.
        rating = 1500 + 400 * math.log10(strength[r])
        w, l, t = record_of[r]
        lines.append(f"{r:<28} {data['runs'].get(r, {}).get('arm', ''):<36} {rating:7.0f}  {w}-{l}-{t}")
    return "\n".join(lines)


# --- the judge ------------------------------------------------------------------

JUDGE_PROMPT = """You are judging VISUAL DESIGN only: hierarchy (is the one thing to do on each
screen obvious), spacing rhythm, alignment, type scale and restraint with colour.
Ignore features, wording and data; judge how it looks. Don't read any source.

App A's screenshots: {a}
App B's screenshots: {b}

Each file is <page>-<width>.png, 390 = phone and 1280 = desktop. Compare the
same page at the same width, then decide overall.

Reply with ONLY one JSON object, no other text:
{{"winner": "A" | "B" | "tie", "reason": "<one sentence naming what decided it>"}}"""


def judge_prompts(pool, data):
    pool = Path(pool).resolve()
    key = read_json(pool / "key.json", {"runs": {}})
    by_label = {v["label"]: a for a, v in key["runs"].items()}
    out = []
    for pair in sorted(pair_counts(data["picks"], "human"), key=sorted):
        a, b = sorted(pair)
        if a not in by_label or b not in by_label:
            continue
        shots = lambda label: ", ".join(str(p) for p in sorted((pool / by_label[label]).glob("*.png")))
        pair_id = f"{by_label[a]}-{by_label[b]}"
        out.append({"pair_id": pair_id, "prompt": JUDGE_PROMPT.format(a=shots(a), b=shots(b))})
    return out


def parse_judge(reply):
    span = reply[reply.find("{"): reply.rfind("}") + 1] if "{" in reply else reply
    v = json.loads(span)
    winner = {"A": "left", "B": "right", "tie": "tie"}.get(str(v.get("winner")).strip())
    if winner is None:
        raise ValueError(f"winner must be A, B or tie: {v.get('winner')!r}")
    return winner, str(v.get("reason", ""))


def agreement(data):
    """On pairs both the person and the judge picked: how often they agree.

    The latest pick of each counts. Pairs the person called a tie are
    reported apart, since a judge forced to choose can't agree with one.
    """
    latest = {}
    for p in data["picks"]:
        k = frozenset((p["left"], p["right"]))
        winner = None if p["winner"] == "tie" else (p["left"] if p["winner"] == "left" else p["right"])
        latest[(p["by"], k)] = winner
    pairs = {k for by, k in latest if by == "human"} & {k for by, k in latest if by == "judge"}
    decided = [k for k in pairs if latest[("human", k)] is not None]
    agreed = sum(1 for k in decided if latest[("human", k)] == latest[("judge", k)])
    n = len(decided)
    low, high = wilson(agreed, n)
    return {"pairs": len(pairs), "human_ties": len(pairs) - n, "decided": n, "agreed": agreed,
            "rate": agreed / n if n else None, "wilson95": [low, high] if n else None}


def wilson(k, n, z=1.96):
    if n == 0:
        return (None, None)
    p = k / n
    centre = (p + z * z / (2 * n)) / (1 + z * z / n)
    half = z * math.sqrt(p * (1 - p) / n + z * z / (4 * n * n)) / (1 + z * z / n)
    return (max(0.0, centre - half), min(1.0, centre + half))


# --- the page -------------------------------------------------------------------

PAGE = """<!doctype html><html><head><meta charset="utf-8"><title>Which looks better?</title>
<style>
body {{ font: 15px system-ui, sans-serif; margin: 0; background: #f4f4f5; color: #18181b; }}
header {{ position: sticky; top: 0; background: #fff; padding: 10px 16px; display: flex; gap: 12px;
  align-items: center; border-bottom: 1px solid #e4e4e7; z-index: 1; }}
button {{ font: inherit; padding: 10px 16px; border-radius: 8px; border: 1px solid #a1a1aa; background: #fff; cursor: pointer; }}
button:disabled {{ opacity: .5; cursor: default; }}
.cols {{ display: grid; grid-template-columns: 1fr 1fr; gap: 16px; padding: 16px; }}
.col h2 {{ margin: 0 0 8px; font-size: 16px; }}
.shot {{ display: flex; gap: 8px; align-items: flex-start; margin-bottom: 16px; }}
.shot img {{ border: 1px solid #d4d4d8; background: #fff; }}
.phone {{ width: 30%; }} .desk {{ width: 68%; }}
small {{ color: #52525b; }}
</style></head><body>
<header><strong>Which app looks better?</strong>
<button class="pick" onclick="pick('left')">← Left</button><button class="pick" onclick="pick('tie')">About the same</button>
<button class="pick" onclick="pick('right')">Right →</button>
<small>{progress} Keys: ← / → / space.</small></header>
<div class="cols">{left}{right}</div>
<script>
let sent = false;
function pick(w) {{
  if (sent) return;  // one pick per page; the server refuses a second anyway
  sent = true;
  document.querySelectorAll('button.pick').forEach(b => b.disabled = true);
  fetch('/pick', {{method: 'POST', headers: {{'Content-Type': 'application/json'}},
    body: JSON.stringify({{token: '{token}', winner: w}})}}).then(() => location.reload());
}}
addEventListener('keydown', e => {{
  if (e.key === 'ArrowLeft') pick('left');
  if (e.key === 'ArrowRight') pick('right');
  if (e.key === ' ') {{ e.preventDefault(); pick('tie'); }}
}});
</script></body></html>"""

DONE_PAGE = """<!doctype html><html><head><meta charset="utf-8"><title>Done</title>
<style>
body {{ font: 16px system-ui, sans-serif; background: #f4f4f5; color: #18181b; }}
.done {{ max-width: 520px; margin: 15vh auto; text-align: center; }}
</style></head><body><div class="done"><h1>Done</h1>
<p>Every one of the {total} pair(s) has {per_pair} pick(s). {picks} pick(s) made in all.</p>
<p><a href="/?more=1">Keep going</a> to pick on the same pairs again.</p></div></body></html>"""


def column(pool, anon, side):
    shots = sorted(p.name for p in (Path(pool) / anon).glob("*.png") if SHOT.match(p.name))
    pages = sorted({s.rsplit("-", 1)[0] for s in shots})
    rows = []
    for page in pages:
        imgs = "".join(
            f'<img class="{cls}" src="/img/{anon}/{page}-{w}.png" alt="{html.escape(page)} at {w}">'
            for w, cls in (("390", "phone"), ("1280", "desk")) if f"{page}-{w}.png" in shots
        )
        rows.append(f'<div class="shot">{imgs}</div>')
    return f'<div class="col"><h2>{side}</h2>{"".join(rows)}</div>'


class Taste:
    """The page and pick logic, apart from the HTTP plumbing.

    Each served page carries a one-time token bound to its pair and to how
    many picks existed when it was served. A pick is taken only for a live
    token whose count still matches, so a double click, a second tab on the
    same pair or a replayed request records nothing.
    """

    def __init__(self, pool, path, key, per_pair=1):
        self.pool, self.path, self.key, self.per_pair = Path(pool), path, key, per_pair
        self.lock = threading.Lock()
        self.tokens = {}

    def human_picks(self, data):
        return sum(1 for p in data["picks"] if p["by"] == "human")

    def page(self, more=False):
        with self.lock:
            data = load_picks(self.path, self.key["scenario"])
            reached, total, toward, picks = progress(self.key, data["picks"], self.per_pair)
            pair = next_pair(self.key, data["picks"], per_pair=None if more else self.per_pair)
            if pair is None:
                return DONE_PAGE.format(total=total, per_pair=self.per_pair, picks=picks)
            token = secrets.token_hex(16)
            self.tokens[token] = (pair[0], pair[1], self.human_picks(data))
            if more:
                text = f"Extra pick {picks - toward + 1} past the target ({picks} so far). <a href='/'>Finish</a>"
            elif self.per_pair == 1:
                text = f"Pair {toward + 1} of {total}."
            else:
                text = f"Pick {toward + 1} of {total * self.per_pair} ({self.per_pair} per pair)."
            return PAGE.format(left=column(self.pool, pair[0], "Left"), right=column(self.pool, pair[1], "Right"),
                               token=token, progress=text)

    def submit(self, token, winner):
        """Record one pick for a page's token; returns (status, message)."""
        with self.lock:
            served = self.tokens.pop(token, None)
            if served is None:
                return 409, b"page already used or unknown"
            left, right, seen = served
            data = load_picks(self.path, self.key["scenario"])
            if self.human_picks(data) != seen:
                self.tokens.clear()
                return 409, b"page out of date"
            try:
                record(self.path, self.key["scenario"], self.key, left, right, winner, "human")
            except ValueError:
                return 400, b"bad winner"
            self.tokens.clear()  # every other page is now behind the pick
            return 204, b""


def make_handler(state):
    pool, key = state.pool.resolve(), state.key

    class Handler(BaseHTTPRequestHandler):
        def send(self, code, body, ctype="text/html; charset=utf-8"):
            self.send_response(code)
            self.send_header("Content-Type", ctype)
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self):
            if self.path.startswith("/img/"):
                parts = self.path[5:].split("/")
                if len(parts) == 2 and ANON.match(parts[0]) and parts[0] in key["runs"] and SHOT.match(parts[1]):
                    f = pool / parts[0] / parts[1]
                    if f.is_file():
                        return self.send(200, f.read_bytes(), "image/png")
                return self.send(404, b"not found", "text/plain")
            more = urllib.parse.urlsplit(self.path).query == "more=1"
            self.send(200, state.page(more).encode())

        def do_POST(self):
            if self.path != "/pick":
                return self.send(404, b"not found", "text/plain")
            try:
                body = json.loads(self.rfile.read(int(self.headers.get("Content-Length", 0))))
                token, winner = str(body["token"]), body["winner"]
            except (ValueError, KeyError, TypeError):
                return self.send(400, b"bad request", "text/plain")
            code, msg = state.submit(token, winner)
            self.send(code, msg, "text/plain")

        def log_message(self, *a):
            pass

    return Handler


def serve(pool, path, port, per_pair=1):
    pool = Path(pool).resolve()
    key = read_json(pool / "key.json", None)
    if not key or len(key["runs"]) < 2:
        raise SystemExit("collect at least two runs into the pool first")
    if per_pair < 1:
        raise SystemExit("--per-pair must be at least 1")
    state = Taste(pool, path, key, per_pair)

    server = ThreadingHTTPServer(("127.0.0.1", port), make_handler(state))
    print(f"http://127.0.0.1:{port}  (picks → {path}, {per_pair} per pair)", flush=True)
    server.serve_forever()


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--picks", help="results file (default arena/results/taste-<scenario>.json)")
    ap.add_argument("--scenario", default="design-judgment")
    sub = ap.add_subparsers(dest="cmd", required=True)
    c = sub.add_parser("collect")
    c.add_argument("pool")
    c.add_argument("runs", nargs="+")
    s = sub.add_parser("serve")
    s.add_argument("pool")
    s.add_argument("--port", type=int, default=8765)
    s.add_argument("--per-pair", type=int, default=1, help="picks wanted on each pair before the page says done")
    r = sub.add_parser("rank")
    r.add_argument("--by", choices=["human", "judge"], default="human")
    jp = sub.add_parser("judge-prompts")
    jp.add_argument("pool")
    jr = sub.add_parser("judge-record")
    jr.add_argument("pool")
    jr.add_argument("pair_id")
    sub.add_parser("agree")
    args = ap.parse_args(argv)
    path = picks_path(args, args.scenario)

    if args.cmd == "collect":
        added = collect(args.pool, args.runs, args.scenario)
        print(f"added {len(added)} run(s) to {args.pool}")
    elif args.cmd == "serve":
        serve(args.pool, path, args.port, args.per_pair)
    elif args.cmd == "rank":
        print(rank_table(load_picks(path, args.scenario), args.by))
    elif args.cmd == "judge-prompts":
        print(json.dumps(judge_prompts(args.pool, load_picks(path, args.scenario)), indent=2))
    elif args.cmd == "judge-record":
        key = read_json(Path(args.pool) / "key.json", None)
        left, right = args.pair_id.split("-")
        winner, reason = parse_judge(sys.stdin.read())
        record(path, key["scenario"], key, left, right, winner, "judge", reason)
        print(f"judge: {winner}")
    elif args.cmd == "agree":
        print(json.dumps(agreement(load_picks(path, args.scenario)), indent=2))


if __name__ == "__main__":
    main()
