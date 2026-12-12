import io
import json
import os
import sys
import tempfile
import threading
import unittest
from contextlib import redirect_stdout
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlparse

TMP = Path(tempfile.mkdtemp())
BOTS = TMP / "bots.toml"
BOTS.write_text('[bots.lab]\ndescription = "test"\n[bots.scout]\ndescription = "papers"\n'
                '[bots.bench]\ndescription = "rosbag replays"\n')
SECRETS = TMP / "matrix"
SECRETS.mkdir()
(SECRETS / "filip.json").write_text(json.dumps({"user_id": "@filip:kyber", "access_token": "T"}))

ME, SCOUT, BENCH = "@filip:kyber", "@scout:kyber", "@bench:kyber"
ROOMS = {
    "!dm": {"members": [ME, SCOUT], "events": [
        {"event_id": "$1", "body": "find new MPC papers", "ts": 1000},
        {"event_id": "$2", "body": "fix typo", "ts": 1001, "replace": True}]},
    "!kyber": {"members": [ME, SCOUT, BENCH, "@monitor:kyber"], "events": [
        {"event_id": "$3", "body": "bench: replay yesterday's bag", "ts": 2000, "mentions": [BENCH]},
        {"event_id": "$4", "body": "morning all", "ts": 2001},
        {"event_id": "$5", "body": "@scout:kyber and @bench:kyber both look", "ts": 2002,
         "mentions": [SCOUT, BENCH]}]},
    "!other": {"members": [ME, "@friend:kyber"], "events": [{"event_id": "$6", "body": "hi", "ts": 3000}]},
}


class Fake(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def send(self, obj):
        b = json.dumps(obj).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(b)))
        self.end_headers()
        self.wfile.write(b)

    def do_GET(self):
        assert self.headers["Authorization"] == "Bearer T"
        u = urlparse(self.path)
        if u.path.endswith("/joined_rooms"):
            return self.send({"joined_rooms": list(ROOMS)})
        room = u.path.split("/rooms/")[1].split("/")[0].replace("%21", "!")
        if u.path.endswith("/joined_members"):
            return self.send({"joined": {m: {} for m in ROOMS[room]["members"]}})
        first = "from" not in parse_qs(u.query)  # one page, then an empty one
        chunk = []
        for e in ROOMS[room]["events"] if first else []:
            c = {"msgtype": "m.text", "body": e["body"]}
            if e.get("mentions"):
                c["m.mentions"] = {"user_ids": e["mentions"]}
            if e.get("replace"):
                c["m.relates_to"] = {"rel_type": "m.replace"}
            chunk.append({"event_id": e["event_id"], "origin_server_ts": e["ts"], "content": c, "sender": ME})
        self.send({"chunk": chunk, "end": "next" if first else None})

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        text = body["messages"][1]["content"]
        bot = "scout" if "paper" in text else "bench"
        self.send({"model": "fake", "choices": [{"message": {"content": f'Sure: {{"bot": "{bot}", "heavy": false}}'}}]})


srv = HTTPServer(("127.0.0.1", 0), Fake)
threading.Thread(target=srv.serve_forever, daemon=True).start()
URL = f"http://127.0.0.1:{srv.server_port}"
os.environ.update(KYBER_ROUTING_DIR=str(TMP / "routing"), KYBER_BOTS_TOML=str(BOTS),
                  KYBER_MATRIX_SECRETS=str(SECRETS), KYBER_SYNAPSE_LOCAL=URL, KYBER_LLM_URL=URL + "/v1")
sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
import kyber_route as kr  # noqa: E402


def run(*argv):
    out = io.StringIO()
    with redirect_stdout(out):
        kr.main(list(argv))
    return out.getvalue()


class RouteTest(unittest.TestCase):
    def test_flow(self):
        self.assertNotIn("lab", kr.load_bots())
        self.assertIn("added 2 messages", run("harvest"))
        self.assertIn("added 0 messages", run("harvest"))  # second run adds nothing
        rows = kr.read_log()
        self.assertEqual([(r["id"], r["bot"], r["source"]) for r in rows],
                         [("$1", "scout", "matrix-dm"), ("$3", "bench", "matrix-mention")])
        self.assertEqual(rows[1]["text"], "replay yesterday's bag")
        self.assertEqual(oct(kr.LOG.stat().st_mode & 0o777), "0o600")

        rid = run("add", "summarize the new SLAM paper", "--bot", "scout", "--heavy", "yes").strip()
        run("label", "$3", "--heavy", "no")
        self.assertIn('"bot": "scout"', run("route", "any good papers?"))
        self.assertIn("bot: 3/3 right", run("eval"))
        self.assertIn("needs", run("stats"))

        out = TMP / "export"
        self.assertIn("1 with unknown heavy", run("export", "--out", str(out), "--eval-frac", "0"))
        ex = [json.loads(l) for l in (out / "train.jsonl").read_text().splitlines()]
        self.assertEqual(len(ex), 3)
        self.assertEqual(json.loads(ex[-1]["messages"][2]["content"]), {"bot": "scout", "heavy": True})
        self.assertIn("rosbag replays", ex[0]["messages"][0]["content"])
        run("export", "--out", str(out), "--heavy-unknown", "skip", "--eval-frac", "0")
        self.assertEqual(len((out / "train.jsonl").read_text().splitlines()), 2)
        self.assertTrue(rid.startswith("manual-"))

    def test_parse_answer(self):
        bots = {"scout": "", "bench": ""}
        self.assertEqual(kr.parse_answer('{"bot": "scout", "heavy": true}', bots), {"bot": "scout", "heavy": True})
        self.assertEqual(kr.parse_answer('{"bot": "nobody"}', bots), {"bot": None, "heavy": None})
        self.assertEqual(kr.parse_answer("no json", bots), {"bot": None, "heavy": None})

    def test_split_is_stable(self):
        r = {"id": "$abc"}
        self.assertEqual(kr.split_of(r, 0.5), kr.split_of(r, 0.5))


if __name__ == "__main__":
    unittest.main()
