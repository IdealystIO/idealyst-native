#!/usr/bin/env python3
"""Blind pairwise taste: which run's app looks better, screen by screen?

Taste has no rule to measure, so the arena never scores it. This tool
collects it instead, from a person, blind. A matchup is one screen at one
width (phone 390 or desktop 1280) from run A against the same screen at the
same width from run B, one against one. Someone may prefer run A's settings
screen and run B's orders screen; that difference is the data.

  collect <pool> <run_dir>...       copy each run's screens/ (phone and
                                    desktop screenshots from `arena measure
                                    --screens`) into the pool under a random
                                    name; pool/key.json maps names to runs
  serve <pool> [--port N] [--per-pair K]
                                    a local page showing one matchup, both
                                    sides at the same size, run names hidden.
                                    Pick a side (click or <- / -> / space),
                                    optionally type a note, press Enter. Every
                                    matchup is shown until it has K picks
                                    (default 1), then the page says it is
                                    done; /?more=1 ("keep going") goes on past
                                    K. One pick per served page.
  rank [--by human|judge] [--scope matchup|run]
                                    Bradley-Terry ranking from the picks:
                                    overall, per width and per screen
  export [--out PREFIX]             every matchup pick with its note, grouped
                                    by screen and by run/arm, as PREFIX.json
                                    and PREFIX.md
  judge-prompts <pool>              one prompt per matchup a person has picked,
                                    for the arena-quality judge
  judge-record <pool> <pair_id>     store the judge's reply (stdin) as a pick
  agree [--scope matchup|run]       how often the judge picked what the person
                                    picked, overall, per screen and per width

Picks live in arena/results/taste-<scenario>.json (``--picks`` overrides),
keyed by run label (``<scenario>/run-<n>``), never by the pool's random
names, so picks from several pools add up. A pick's ``scope`` is "matchup"
(it carries ``screen``, ``width`` and ``note``) or "run" (the older
whole-run kind: no screen, kept in the file and left out of the per-screen
rankings). The page shows the random names' order on screen, never a label
or an arm.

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
WIDTHS = {390: "phone", 1280: "desktop"}
NOTE_MAX = 2000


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


def scope_of(pick):
    """Picks written before matchups existed have no scope: whole-run picks."""
    return pick.get("scope", "run")


def matchup_key(pick):
    return (frozenset((pick["left"], pick["right"])), pick["screen"], pick["width"])


def record(path, scenario, key, left, right, winner, by, reason="", screen=None, width=None, note=""):
    """Append one pick (`winner` is "left", "right" or "tie").

    With `screen` and `width` it is a matchup pick (scope "matchup") and may
    carry a free-text `note`; without, the older whole-run kind.
    """
    if winner not in ("left", "right", "tie"):
        raise ValueError(winner)
    if (screen is None) != (width is None) or (width is not None and width not in WIDTHS):
        raise ValueError(f"bad matchup: {screen!r} at {width!r}")
    data = load_picks(path, scenario)
    for old in data["picks"]:
        old.setdefault("scope", "run")  # name the legacy picks the first time the file is rewritten
    for anon in (left, right):
        run = key["runs"][anon]
        data["runs"][run["label"]] = {"arm": run["arm"]}
    pick = {"at": now(), "by": by, "left": key["runs"][left]["label"], "right": key["runs"][right]["label"],
            "winner": winner, "reason": reason, "scope": "run" if screen is None else "matchup"}
    if screen is not None:
        pick.update(screen=screen, width=width, note=str(note)[:NOTE_MAX])
    data["picks"].append(pick)
    write_json(path, data)


def matchup_counts(picks, by):
    counts = {}
    for p in picks:
        if p["by"] == by and scope_of(p) == "matchup":
            k = matchup_key(p)
            counts[k] = counts.get(k, 0) + 1
    return counts


def shot_set(pool, anon):
    """The (screen, width) screenshots a pool run has."""
    out = set()
    for f in (Path(pool) / anon).glob("*.png"):
        m = SHOT.match(f.name)
        if m:
            out.add((f.name[: -len(f"-{m.group(1)}.png")], int(m.group(1))))
    return out


def pool_matchups(pool, key):
    """Every matchup: (anon_a, anon_b, screen, width) for each run pair and each screen
    and width both runs have. Sorted, so the order is stable."""
    shots = {a: shot_set(pool, a) for a in key["runs"]}
    return [(a, b, screen, width) for a, b in itertools.combinations(sorted(key["runs"]), 2)
            for screen, width in sorted(shots[a] & shots[b])]


def _count(key, counts, m):
    label = key["runs"]
    return counts.get((frozenset((label[m[0]]["label"], label[m[1]]["label"])), m[2], m[3]), 0)


def progress(key, picks, per_pair, matchups):
    """How far the person is through the pool.

    Returns ``(reached, total, toward, picks)``: matchups at the target,
    matchups in the pool, picks counted toward the target (each matchup
    capped at it) and all the person's picks on the pool's matchups.
    """
    counts = matchup_counts(picks, "human")
    per = [_count(key, counts, m) for m in matchups]
    return (sum(1 for c in per if c >= per_pair), len(per), sum(min(c, per_pair) for c in per), sum(per))


def next_matchup(key, picks, matchups, rng=random, per_pair=None):
    """The least-compared matchup (by the person), sides in random order.

    With ``per_pair``, matchups that reached it are skipped and None means
    every one has. Without it the pool never runs out.
    """
    counts = matchup_counts(picks, "human")
    open_ = [m for m in matchups if per_pair is None or _count(key, counts, m) < per_pair]
    if not open_:
        return None
    least = min(_count(key, counts, m) for m in open_)
    a, b, screen, width = rng.choice([m for m in open_ if _count(key, counts, m) == least])
    sides = [a, b]
    rng.shuffle(sides)
    return (sides[0], sides[1], screen, width)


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


def select(picks, by="human", scope="matchup", screen=None, width=None):
    return [p for p in picks if p["by"] == by and scope_of(p) == scope
            and (screen is None or p.get("screen") == screen) and (width is None or p.get("width") == width)]


def rank_table(data, by="human", scope="matchup", screen=None, width=None):
    picks = select(data["picks"], by, scope, screen, width)
    strength = bradley_terry(picks, by)
    if not strength:
        return "(no picks)"
    record_of = {r: [0, 0, 0] for r in strength}
    for p in picks:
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


def rank_report(data, by="human"):
    """Overall, then per width, then per screen (matchup picks only)."""
    picks = select(data["picks"], by)
    out = ["== overall ==", rank_table(data, by)]
    for width in sorted({p["width"] for p in picks}):
        out += ["", f"== {WIDTHS[width]} ({width}) ==", rank_table(data, by, width=width)]
    for screen in sorted({p["screen"] for p in picks}):
        out += ["", f"== screen: {screen} ==", rank_table(data, by, screen=screen)]
    return "\n".join(out)


def winner_label(p):
    return None if p["winner"] == "tie" else (p["left"] if p["winner"] == "left" else p["right"])


def export(data):
    """Every matchup pick with its note, grouped by screen and by run and arm.

    The whole-run picks go in apart: they have no screen and no note.
    """
    arm = lambda label: data["runs"].get(label, {}).get("arm", "unknown")
    picks = [p for p in data["picks"] if scope_of(p) == "matchup"]
    entries = []
    for p in picks:
        win = winner_label(p)
        entries.append({
            "at": p["at"], "by": p["by"], "screen": p["screen"], "width": p["width"], "device": WIDTHS[p["width"]],
            "left": p["left"], "right": p["right"], "left_arm": arm(p["left"]), "right_arm": arm(p["right"]),
            "winner": p["winner"], "winner_run": win, "winner_arm": arm(win) if win else None,
            "note": p.get("note") or p.get("reason") or "",
        })
    by_screen, by_run = {}, {}
    for e in entries:
        by_screen.setdefault(e["screen"], {}).setdefault(e["device"], []).append(e)
        for side, other in (("left", "right"), ("right", "left")):
            label = e[side]
            result = "tie" if e["winner"] == "tie" else ("win" if e["winner_run"] == label else "loss")
            run = by_run.setdefault(label, {"arm": e[f"{side}_arm"], "entries": []})
            run["entries"].append({"screen": e["screen"], "device": e["device"], "against": e[other],
                                   "against_arm": e[f"{other}_arm"], "result": result, "by": e["by"], "note": e["note"]})
    by_arm = {}
    for label, run in by_run.items():
        by_arm.setdefault(run["arm"], {})[label] = run["entries"]
    return {"picks": len(entries), "by_screen": by_screen, "by_run": by_run, "by_arm": by_arm,
            "whole_run_picks": [p for p in data["picks"] if scope_of(p) == "run"]}


def export_markdown(exp):
    lines = ["# Taste picks", "", f"{exp['picks']} matchup pick(s); {len(exp['whole_run_picks'])} whole-run pick(s) not shown.", "",
             "## By screen", ""]
    for screen in sorted(exp["by_screen"]):
        lines += [f"### {screen}", ""]
        for device, es in sorted(exp["by_screen"][screen].items()):
            lines.append(f"**{device}**")
            for e in es:
                result = "tie" if e["winner"] == "tie" else f"{e['winner_run']} ({e['winner_arm']}) won"
                vs = f"{e['left']} vs {e['right']}"
                lines.append(f"- [{e['by']}] {vs}: {result}" + (f" — {e['note']}" if e["note"] else ""))
            lines.append("")
    lines += ["## By run", ""]
    for label in sorted(exp["by_run"]):
        run = exp["by_run"][label]
        lines += [f"### {label} ({run['arm']})", ""]
        for e in sorted(run["entries"], key=lambda e: (e["screen"], e["device"])):
            lines.append(f"- {e['screen']} {e['device']}: {e['result']} against {e['against']}"
                         + (f" — {e['note']}" if e["note"] else ""))
        lines.append("")
    return "\n".join(lines)


# --- the judge ------------------------------------------------------------------

JUDGE_PROMPT = """You are judging VISUAL DESIGN only: hierarchy (is the one thing to do on the
screen obvious), spacing rhythm, alignment, type scale and restraint with colour.
Ignore features, wording and data; judge how it looks. Don't read any source.

The screen is "{screen}" at {device} width ({width} px).
App A's screenshot: {a}
App B's screenshot: {b}

Decide which of the two looks better.

Reply with ONLY one JSON object, no other text:
{{"winner": "A" | "B" | "tie", "reason": "<one sentence naming what decided it>"}}"""


def judge_pair_id(a, b, screen, width):
    """`<anon a>.<anon b>.<screen>.<width>`: pool names only, no run labels."""
    return f"{a}.{b}.{screen}.{width}"


def parse_pair_id(pair_id):
    a, b, screen, width = pair_id.split(".", 3)
    if not (ANON.match(a) and ANON.match(b)) or int(width) not in WIDTHS:
        raise ValueError(f"bad pair id: {pair_id!r}")
    return a, b, screen, int(width)


def judge_prompts(pool, data):
    """One prompt per matchup the person has picked (whole-run picks have no screen to show)."""
    pool = Path(pool).resolve()
    key = read_json(pool / "key.json", {"runs": {}})
    by_label = {v["label"]: a for a, v in key["runs"].items()}
    out = []
    for pair, screen, width in sorted(matchup_counts(data["picks"], "human"), key=lambda k: (sorted(k[0]), k[1], k[2])):
        la, lb = sorted(pair)
        if la not in by_label or lb not in by_label:
            continue
        a, b = by_label[la], by_label[lb]
        shot = lambda anon: str(pool / anon / f"{screen}-{width}.png")
        out.append({"pair_id": judge_pair_id(a, b, screen, width), "prompt": JUDGE_PROMPT.format(
            screen=screen, device=WIDTHS[width], width=width, a=shot(a), b=shot(b))})
    return out


def parse_judge(reply):
    span = reply[reply.find("{"): reply.rfind("}") + 1] if "{" in reply else reply
    v = json.loads(span)
    winner = {"A": "left", "B": "right", "tie": "tie"}.get(str(v.get("winner")).strip())
    if winner is None:
        raise ValueError(f"winner must be A, B or tie: {v.get('winner')!r}")
    return winner, str(v.get("reason", ""))


def _agree_summary(keys, latest):
    decided = [k for k in keys if latest[("human", k)] is not None]
    agreed = sum(1 for k in decided if latest[("human", k)] == latest[("judge", k)])
    n = len(decided)
    low, high = wilson(agreed, n)
    return {"pairs": len(keys), "human_ties": len(keys) - n, "decided": n, "agreed": agreed,
            "rate": agreed / n if n else None, "wilson95": [low, high] if n else None}


def agreement(data, scope="matchup"):
    """On matchups both the person and the judge picked: how often they agree.

    The latest pick of each counts. Matchups the person called a tie are
    reported apart, since a judge forced to choose can't agree with one.
    For matchups, `by_screen` and `by_width` repeat the summary per screen
    and per width (a matchup key is `(pair, screen, width)`; whole-run
    picks, `scope="run"`, key on the pair alone).
    """
    latest = {}
    for p in data["picks"]:
        if scope_of(p) != scope:
            continue
        k = matchup_key(p) if scope == "matchup" else frozenset((p["left"], p["right"]))
        latest[(p["by"], k)] = winner_label(p)
    keys = {k for by, k in latest if by == "human"} & {k for by, k in latest if by == "judge"}
    out = _agree_summary(keys, latest)
    if scope == "matchup":
        out["by_screen"] = {s: _agree_summary({k for k in keys if k[1] == s}, latest) for s in sorted({k[1] for k in keys})}
        out["by_width"] = {WIDTHS[w]: _agree_summary({k for k in keys if k[2] == w}, latest) for w in sorted({k[2] for k in keys})}
    return out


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
  flex-wrap: wrap; align-items: center; border-bottom: 1px solid #e4e4e7; z-index: 1; }}
button {{ font: inherit; padding: 10px 16px; border-radius: 8px; border: 1px solid #a1a1aa; background: #fff; cursor: pointer; }}
button.on {{ background: #18181b; color: #fff; border-color: #18181b; }}
button:disabled {{ opacity: .5; cursor: default; }}
#note {{ font: inherit; padding: 9px 12px; border-radius: 8px; border: 1px solid #a1a1aa; flex: 1; min-width: 220px; }}
.cols {{ display: grid; grid-template-columns: 1fr 1fr; gap: 16px; padding: 16px; justify-items: center; }}
.col {{ width: 100%; text-align: center; }}
.col h2 {{ margin: 0 0 8px; font-size: 16px; }}
.col img {{ width: 100%; border: 1px solid #d4d4d8; background: #fff; }}
.col img.phone {{ max-width: 390px; }}
small {{ color: #52525b; }}
</style></head><body>
<header><strong>{screen} · {device} ({width} px)</strong><small>{progress}</small>
<button class="side" data-side="left" onclick="choose('left')">← Left</button>
<button class="side" data-side="tie" onclick="choose('tie')">About the same</button>
<button class="side" data-side="right" onclick="choose('right')">Right →</button>
<input id="note" type="text" maxlength="{note_max}" placeholder="Note: what you like or dislike (optional), Enter to submit" autocomplete="off">
<button id="go" onclick="submitPick()" disabled>Submit</button>
<small id="chosen">Pick a side: ← / → / space, then Enter.</small></header>
<div class="cols">{left}{right}</div>
<script>
let sent = false, side = null;
const note = document.getElementById('note'), go = document.getElementById('go');
const names = {{left: 'Left', right: 'Right', tie: 'About the same'}};
function choose(w) {{
  if (sent) return;
  side = w;
  document.querySelectorAll('button.side').forEach(b => b.classList.toggle('on', b.dataset.side === w));
  document.getElementById('chosen').textContent = names[w] + ' chosen. Enter submits.';
  go.disabled = false;
  note.focus();
}}
function submitPick() {{
  if (sent || !side) return;  // one pick per page; the server refuses a second anyway
  sent = true;
  document.querySelectorAll('button, input').forEach(b => b.disabled = true);
  fetch('/pick', {{method: 'POST', headers: {{'Content-Type': 'application/json'}},
    body: JSON.stringify({{token: '{token}', winner: side, note: note.value}})}}).then(() => location.reload());
}}
note.addEventListener('keydown', e => {{ if (e.key === 'Enter') {{ e.preventDefault(); submitPick(); }} }});
addEventListener('keydown', e => {{
  if (e.target === note) return;  // arrows and space belong to the text box while typing
  if (e.key === 'ArrowLeft') choose('left');
  if (e.key === 'ArrowRight') choose('right');
  if (e.key === ' ') {{ e.preventDefault(); choose('tie'); }}
  if (e.key === 'Enter') submitPick();
}});
</script></body></html>"""

DONE_PAGE = """<!doctype html><html><head><meta charset="utf-8"><title>Done</title>
<style>
body {{ font: 16px system-ui, sans-serif; background: #f4f4f5; color: #18181b; }}
.done {{ max-width: 520px; margin: 15vh auto; text-align: center; }}
</style></head><body><div class="done"><h1>Done</h1>
<p>Every one of the {total} matchup(s) has {per_pair} pick(s). {picks} pick(s) made in all.</p>
<p><a href="/?more=1">Keep going</a> to pick on the same matchups again.</p></div></body></html>"""


def column(anon, screen, width, side):
    cls = "phone" if width == 390 else "desk"
    return (f'<div class="col"><h2>{side}</h2><img class="{cls}" src="/img/{anon}/{screen}-{width}.png" '
            f'alt="{html.escape(screen)} at {width}"></div>')


class Taste:
    """The page and pick logic, apart from the HTTP plumbing.

    Each served page carries a one-time token bound to its matchup and to how
    many picks existed when it was served. A pick is taken only for a live
    token whose count still matches, so a double click, a second tab on the
    same matchup or a replayed request records nothing.
    """

    def __init__(self, pool, path, key, per_pair=1):
        self.pool, self.path, self.key, self.per_pair = Path(pool), path, key, per_pair
        self.matchups = pool_matchups(self.pool, key)
        self.lock = threading.Lock()
        self.tokens = {}

    def human_picks(self, data):
        return sum(1 for p in data["picks"] if p["by"] == "human")

    def page(self, more=False):
        with self.lock:
            data = load_picks(self.path, self.key["scenario"])
            reached, total, toward, picks = progress(self.key, data["picks"], self.per_pair, self.matchups)
            m = next_matchup(self.key, data["picks"], self.matchups, per_pair=None if more else self.per_pair)
            if m is None:
                return DONE_PAGE.format(total=total, per_pair=self.per_pair, picks=picks)
            left, right, screen, width = m
            token = secrets.token_hex(16)
            self.tokens[token] = (m, self.human_picks(data))
            if more:
                text = f"Extra pick {picks - toward + 1} past the target ({picks} so far). <a href='/'>Finish</a>"
            elif self.per_pair == 1:
                text = f"Matchup {toward + 1} of {total}."
            else:
                text = f"Pick {toward + 1} of {total * self.per_pair} ({self.per_pair} per matchup)."
            return PAGE.format(left=column(left, screen, width, "Left"), right=column(right, screen, width, "Right"),
                               screen=html.escape(screen), device=WIDTHS[width], width=width, token=token,
                               progress=text, note_max=NOTE_MAX)

    def submit(self, token, winner, note=""):
        """Record one pick for a page's token; returns (status, message)."""
        with self.lock:
            served = self.tokens.pop(token, None)
            if served is None:
                return 409, b"page already used or unknown"
            (left, right, screen, width), seen = served
            data = load_picks(self.path, self.key["scenario"])
            if self.human_picks(data) != seen:
                self.tokens.clear()
                return 409, b"page out of date"
            try:
                record(self.path, self.key["scenario"], self.key, left, right, winner, "human",
                       screen=screen, width=width, note=note)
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
                token, winner, note = str(body["token"]), body["winner"], str(body.get("note") or "")
            except (ValueError, KeyError, TypeError):
                return self.send(400, b"bad request", "text/plain")
            code, msg = state.submit(token, winner, note)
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
    s.add_argument("--per-pair", type=int, default=1, help="picks wanted on each matchup before the page says done")
    r = sub.add_parser("rank")
    r.add_argument("--by", choices=["human", "judge"], default="human")
    r.add_argument("--scope", choices=["matchup", "run"], default="matchup")
    ex = sub.add_parser("export")
    ex.add_argument("--out", help="output path prefix (default arena/results/taste-<scenario>-export)")
    jp = sub.add_parser("judge-prompts")
    jp.add_argument("pool")
    jr = sub.add_parser("judge-record")
    jr.add_argument("pool")
    jr.add_argument("pair_id")
    ag = sub.add_parser("agree")
    ag.add_argument("--scope", choices=["matchup", "run"], default="matchup")
    args = ap.parse_args(argv)
    path = picks_path(args, args.scenario)

    if args.cmd == "collect":
        added = collect(args.pool, args.runs, args.scenario)
        print(f"added {len(added)} run(s) to {args.pool}")
    elif args.cmd == "serve":
        serve(args.pool, path, args.port, args.per_pair)
    elif args.cmd == "rank":
        data = load_picks(path, args.scenario)
        print(rank_report(data, args.by) if args.scope == "matchup" else rank_table(data, args.by, "run"))
    elif args.cmd == "export":
        exp = export(load_picks(path, args.scenario))
        prefix = Path(args.out) if args.out else REPO / "arena" / "results" / f"taste-{args.scenario}-export"
        write_json(prefix.with_name(prefix.name + ".json"), exp)
        prefix.with_name(prefix.name + ".md").write_text(export_markdown(exp) + "\n")
        print(f"{exp['picks']} matchup pick(s) → {prefix}.json, {prefix}.md")
    elif args.cmd == "judge-prompts":
        print(json.dumps(judge_prompts(args.pool, load_picks(path, args.scenario)), indent=2))
    elif args.cmd == "judge-record":
        key = read_json(Path(args.pool) / "key.json", None)
        left, right, screen, width = parse_pair_id(args.pair_id)
        winner, reason = parse_judge(sys.stdin.read())
        record(path, key["scenario"], key, left, right, winner, "judge", reason, screen=screen, width=width)
        print(f"judge: {winner}")
    elif args.cmd == "agree":
        print(json.dumps(agreement(load_picks(path, args.scenario), args.scope), indent=2))


if __name__ == "__main__":
    main()
