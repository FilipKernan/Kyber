#!/usr/bin/env python3
"""Routing log for the Laya router (build step 7 scaffold).

Until a router exists, you route by hand: you DM a bot or @mention it in #kyber. Each of
those messages is a labelled example ("this text went to scout"). This tool collects them,
lets a plain prompt-based router guess on the same messages, and exports the training set.

  kyber_route.py harvest               pull your messages to bots from Matrix into the log
  kyber_route.py add "<text>" --bot scout [--heavy yes|no]     a labelled example by hand
  kyber_route.py label <id> [--bot X] [--heavy yes|no]         fix or complete an entry
  kyber_route.py route "<text>" [--log]                         baseline guess from the local model
  kyber_route.py eval [--limit N]      baseline accuracy on what's logged
  kyber_route.py stats                 counts per bot, and whether there's enough to fine-tune
  kyber_route.py export [--out DIR]    train.jsonl + eval.jsonl in chat fine-tune format

The log is ~/kyber/routing/decisions.jsonl (KYBER_ROUTING_DIR), one JSON object per line,
private to you (mode 600). It holds your own messages, so it stays on the rig.
Stdlib only (Python 3.11+).
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import random
import re
import sys
import tomllib
import urllib.error
import urllib.parse
import urllib.request
from collections import Counter
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DIR = Path(os.environ.get("KYBER_ROUTING_DIR", Path.home() / "kyber" / "routing"))
LOG = DIR / "decisions.jsonl"
BOTS_TOML = Path(os.environ.get("KYBER_BOTS_TOML", ROOT / "bots" / "profiles" / "bots.toml"))
MATRIX_SECRETS = Path(os.environ.get("KYBER_MATRIX_SECRETS", "~/.config/kyber/matrix")).expanduser()
SYNAPSE = os.environ.get("KYBER_SYNAPSE_LOCAL", "http://127.0.0.1:8008")
LLM_URL = os.environ.get("KYBER_LLM_URL", "http://127.0.0.1:8080/v1")
LLM_MODEL = os.environ.get("KYBER_LLM_MODEL", "")
SKIP_BOTS = {"lab"}          # the step 1 test agent isn't a routing target
MIN_PER_BOT = int(os.environ.get("KYBER_ROUTING_MIN_PER_BOT", "30"))

SCHEMA = 1
# Record fields:
#   id         stable id (Matrix event id, or "manual-<hash>")
#   ts         when the message was sent, ISO UTC
#   source     "matrix-dm" | "matrix-mention" | "manual" | "router"
#   text       the message, mentions stripped
#   bot        your pick (the label), or null for a router-only guess
#   heavy      did it need the heavy model? true/false/null (unknown until you label it)
#   router     {"bot", "heavy", "model"} when the baseline router guessed, else null
#   catalog    hash of the bot descriptions the example was routed against


# --------------------------------------------------------------------------- bots + log

def load_bots(path: Path = BOTS_TOML) -> dict[str, str]:
    if not path.exists():
        sys.exit(f"no bot list at {path} (set KYBER_BOTS_TOML; it comes with the step 5 PR)")
    bots = tomllib.loads(path.read_text())["bots"]
    return {name: b["description"] for name, b in bots.items() if name not in SKIP_BOTS}


def catalog_hash(bots: dict[str, str]) -> str:
    return hashlib.sha1(json.dumps(bots, sort_keys=True).encode()).hexdigest()[:10]


def now() -> str:
    return datetime.now(timezone.utc).isoformat(timespec="seconds")


def read_log() -> list[dict]:
    if not LOG.exists():
        return []
    return [json.loads(l) for l in LOG.read_text().splitlines() if l.strip()]


def write_log(rows: list[dict]) -> None:
    DIR.mkdir(parents=True, exist_ok=True, mode=0o700)
    tmp = LOG.with_suffix(".tmp")
    tmp.write_text("".join(json.dumps(r, ensure_ascii=False) + "\n" for r in rows))
    tmp.chmod(0o600)
    tmp.replace(LOG)


def record(id_: str, text: str, source: str, bot: str | None, heavy: bool | None, catalog: str,
           ts: str | None = None, router: dict | None = None) -> dict:
    return {"schema": SCHEMA, "id": id_, "ts": ts or now(), "source": source, "text": text,
            "bot": bot, "heavy": heavy, "router": router, "catalog": catalog}


def yes_no(v: str | None) -> bool | None:
    return None if v is None else v.lower() in ("y", "yes", "true", "1")


# --------------------------------------------------------------------------- the prompt

def system_prompt(bots: dict[str, str]) -> str:
    lines = "\n".join(f"- {name}: {desc}" for name, desc in sorted(bots.items()))
    return ("You route Filip's messages to one of his bots. Pick the bot whose description fits best.\n"
            "Also say whether answering needs the heavy model (long multi-step reasoning, design, "
            "or large documents) so it can be preloaded.\n\n"
            f"Bots:\n{lines}\n\n"
            'Answer with JSON only: {"bot": "<name>", "heavy": true|false}')


def parse_answer(text: str, bots: dict[str, str]) -> dict:
    m = re.search(r"\{.*\}", text, re.S)
    try:
        ans = json.loads(m.group(0)) if m else {}
    except json.JSONDecodeError:
        ans = {}
    bot = ans.get("bot") if ans.get("bot") in bots else None
    heavy = ans.get("heavy") if isinstance(ans.get("heavy"), bool) else None
    return {"bot": bot, "heavy": heavy}


def chat(messages: list[dict]) -> tuple[str, str]:
    body = {"messages": messages, "temperature": 0, "max_tokens": 60}
    if LLM_MODEL:
        body["model"] = LLM_MODEL
    req = urllib.request.Request(LLM_URL.rstrip("/") + "/chat/completions", data=json.dumps(body).encode(),
                                 headers={"Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(req, timeout=120) as r:
            res = json.loads(r.read())
    except (urllib.error.URLError, TimeoutError) as e:
        sys.exit(f"local model at {LLM_URL} didn't answer: {e}")
    return res["choices"][0]["message"]["content"] or "", res.get("model", LLM_MODEL)


def baseline(text: str, bots: dict[str, str]) -> dict:
    content, model = chat([{"role": "system", "content": system_prompt(bots)}, {"role": "user", "content": text}])
    return {**parse_answer(content, bots), "model": model}


# --------------------------------------------------------------------------- Matrix harvest

def matrix(path: str, token: str) -> dict:
    req = urllib.request.Request(SYNAPSE + path, headers={"Authorization": f"Bearer {token}"})
    with urllib.request.urlopen(req, timeout=30) as r:
        return json.loads(r.read())


def label_message(body: str, mentions: list[str], members: set[str], me: str,
                  bot_ids: dict[str, str]) -> tuple[str | None, str, str]:
    """(bot, source, cleaned text) for one of your messages, or bot None if it's not routable."""
    others = [bot_ids[m] for m in members - {me} if m in bot_ids]
    named = [bot_ids[m] for m in mentions if m in bot_ids]
    if not named:  # older clients put mentions only in the body
        named = [b for uid, b in bot_ids.items() if uid in body or re.search(rf"(?<!\w)@?{re.escape(b)}\b:", body)]
    clean = re.sub(r"@[\w.=/-]+:[\w.-]+(:\d+)?:?\s*", "", body)
    clean = re.sub(r"^\s*(%s)\s*:\s*" % "|".join(map(re.escape, bot_ids.values())), "", clean).strip()
    if len(members) == 2 and len(others) == 1:
        return others[0], "matrix-dm", clean
    if len(set(named)) == 1:
        return named[0], "matrix-mention", clean
    return None, "", clean  # no bot, or several: not a clean label


def harvest(bots: dict[str, str]) -> tuple[int, int]:
    acct = MATRIX_SECRETS / "filip.json"
    if not acct.exists():
        sys.exit(f"no {acct}; run gateway/kyber_matrix.py accounts first (step 2)")
    me_acct = json.loads(acct.read_text())
    token, me = me_acct["access_token"], me_acct["user_id"]
    server = me.split(":", 1)[1]
    bot_ids = {f"@{b}:{server}": b for b in bots}
    rows = read_log()
    seen = {r["id"] for r in rows}
    cat, added, skipped = catalog_hash(bots), 0, 0
    for room in matrix("/_matrix/client/v3/joined_rooms", token)["joined_rooms"]:
        q = urllib.parse.quote(room)
        members = set(matrix(f"/_matrix/client/v3/rooms/{q}/joined_members", token)["joined"])
        if not members & set(bot_ids):
            continue
        filt = urllib.parse.quote(json.dumps({"types": ["m.room.message"], "senders": [me]}))
        frm = ""
        while True:
            page = matrix(f"/_matrix/client/v3/rooms/{q}/messages?dir=b&limit=100&filter={filt}{frm}", token)
            for ev in page.get("chunk", []):
                c = ev.get("content", {})
                if ev["event_id"] in seen or c.get("msgtype") != "m.text" or "m.relates_to" in c and \
                        c["m.relates_to"].get("rel_type") == "m.replace":
                    continue
                bot, source, text = label_message(c.get("body", ""), c.get("m.mentions", {}).get("user_ids", []),
                                                  members, me, bot_ids)
                if not bot or not text:
                    skipped += 1
                    continue
                ts = datetime.fromtimestamp(ev["origin_server_ts"] / 1000, timezone.utc).isoformat(timespec="seconds")
                rows.append(record(ev["event_id"], text, source, bot, None, cat, ts=ts))
                seen.add(ev["event_id"])
                added += 1
            if not page.get("end") or not page.get("chunk"):
                break
            frm = "&from=" + urllib.parse.quote(page["end"])
    rows.sort(key=lambda r: r["ts"])
    write_log(rows)
    return added, skipped


# --------------------------------------------------------------------------- export + stats

def split_of(rec: dict, eval_frac: float) -> str:
    h = int(hashlib.sha1(rec["id"].encode()).hexdigest()[:8], 16) / 0xFFFFFFFF
    return "eval" if h < eval_frac else "train"


def to_example(rec: dict, bots: dict[str, str]) -> dict:
    answer = {"bot": rec["bot"], "heavy": bool(rec["heavy"])}
    return {"messages": [{"role": "system", "content": system_prompt(bots)},
                         {"role": "user", "content": rec["text"]},
                         {"role": "assistant", "content": json.dumps(answer)}]}


def labelled(rows: list[dict], bots: dict[str, str]) -> list[dict]:
    return [r for r in rows if r.get("bot") in bots and r.get("text")]


def cmd_harvest(_a) -> None:
    added, skipped = harvest(load_bots())
    print(f"added {added} messages; skipped {skipped} that went to no bot or several")


def cmd_add(a) -> None:
    bots = load_bots()
    if a.bot not in bots:
        sys.exit(f"unknown bot {a.bot}; one of {', '.join(sorted(bots))}")
    rows = read_log()
    rid = "manual-" + hashlib.sha1(f"{a.text}|{now()}".encode()).hexdigest()[:12]
    rows.append(record(rid, a.text, "manual", a.bot, yes_no(a.heavy), catalog_hash(bots)))
    write_log(rows)
    print(rid)


def cmd_label(a) -> None:
    bots, rows = load_bots(), read_log()
    hit = [r for r in rows if r["id"] == a.id]
    if not hit:
        sys.exit(f"no entry {a.id}")
    if a.bot:
        if a.bot not in bots:
            sys.exit(f"unknown bot {a.bot}")
        hit[0]["bot"] = a.bot
    if a.heavy is not None:
        hit[0]["heavy"] = yes_no(a.heavy)
    write_log(rows)
    print(json.dumps(hit[0], ensure_ascii=False))


def cmd_route(a) -> None:
    bots = load_bots()
    guess = baseline(a.text, bots)
    print(json.dumps(guess))
    if a.log:
        rows = read_log()
        rid = "router-" + hashlib.sha1(f"{a.text}|{now()}".encode()).hexdigest()[:12]
        rows.append(record(rid, a.text, "router", None, None, catalog_hash(bots), router=guess))
        write_log(rows)


def cmd_eval(a) -> None:
    bots, rows = load_bots(), read_log()
    data = labelled(rows, bots)[-a.limit:] if a.limit else labelled(rows, bots)
    if not data:
        sys.exit("nothing labelled yet; run harvest or add")
    hits, heavy_hits, heavy_n, misses = 0, 0, 0, Counter()
    for r in data:
        g = baseline(r["text"], bots)
        r["router"] = g
        hits += g["bot"] == r["bot"]
        if g["bot"] != r["bot"]:
            misses[(r["bot"], g["bot"])] += 1
        if r.get("heavy") is not None:
            heavy_n += 1
            heavy_hits += g["heavy"] == r["heavy"]
    write_log(rows)  # keeps the latest guesses next to your labels
    print(f"bot: {hits}/{len(data)} right ({hits / len(data):.0%})")
    if heavy_n:
        print(f"heavy: {heavy_hits}/{heavy_n} right")
    for (want, got), n in misses.most_common(5):
        print(f"  {n}x went to {got or 'nothing'} instead of {want}")


def cmd_stats(_a) -> None:
    bots, rows = load_bots(), read_log()
    data = labelled(rows, bots)
    per = Counter(r["bot"] for r in data)
    print(f"{len(rows)} entries, {len(data)} labelled, {sum(r.get('heavy') is not None for r in data)} with heavy set")
    for b in sorted(bots):
        mark = "ok" if per[b] >= MIN_PER_BOT else f"needs {MIN_PER_BOT - per[b]} more"
        print(f"  {b:<11} {per[b]:>4}  {mark}")
    cats = {r["catalog"] for r in data}
    if len(cats) > 1:
        print(f"note: examples span {len(cats)} versions of the bot descriptions; export uses today's")
    ready = all(per[b] >= MIN_PER_BOT for b in bots)
    print("ready to fine-tune" if ready else f"not ready: aim for {MIN_PER_BOT} per bot (KYBER_ROUTING_MIN_PER_BOT)")


def cmd_export(a) -> None:
    bots, rows = load_bots(), read_log()
    data = labelled(rows, bots)
    out = Path(a.out).expanduser()
    out.mkdir(parents=True, exist_ok=True, mode=0o700)
    files = {s: (out / f"{s}.jsonl").open("w") for s in ("train", "eval")}
    n = Counter()
    if a.heavy_unknown == "skip":
        data = [r for r in data if r.get("heavy") is not None]
    for r in data:
        s = split_of(r, a.eval_frac)
        files[s].write(json.dumps(to_example(r, bots), ensure_ascii=False) + "\n")
        n[s] += 1
    for s, f in files.items():
        f.close()
        (out / f"{s}.jsonl").chmod(0o600)
    unknown = sum(r.get("heavy") is None for r in data)
    print(f"{out}/train.jsonl: {n['train']}, eval.jsonl: {n['eval']}"
          + (f" ({unknown} with unknown heavy exported as false)" if unknown else ""))


def main(argv: list[str] | None = None) -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("harvest")
    p = sub.add_parser("add")
    p.add_argument("text")
    p.add_argument("--bot", required=True)
    p.add_argument("--heavy")
    p = sub.add_parser("label")
    p.add_argument("id")
    p.add_argument("--bot")
    p.add_argument("--heavy")
    p = sub.add_parser("route")
    p.add_argument("text")
    p.add_argument("--log", action="store_true")
    p = sub.add_parser("eval")
    p.add_argument("--limit", type=int)
    sub.add_parser("stats")
    p = sub.add_parser("export")
    p.add_argument("--out", default=str(DIR / "export"))
    p.add_argument("--eval-frac", type=float, default=0.2)
    p.add_argument("--heavy-unknown", choices=["false", "skip"], default="false",
                   help="entries whose heavy you never set: export as false, or leave out")
    a = ap.parse_args(argv)
    {"harvest": cmd_harvest, "add": cmd_add, "label": cmd_label, "route": cmd_route,
     "eval": cmd_eval, "stats": cmd_stats, "export": cmd_export}[a.cmd](a)


if __name__ == "__main__":
    main()
