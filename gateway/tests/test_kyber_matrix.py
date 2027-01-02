"""Offline tests: a fake Synapse on localhost stands in for the real one."""
import hashlib
import hmac
import importlib
import io
import json
import os
import subprocess
import sys
import zipfile
import tempfile
import threading
import unittest
import urllib.parse
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent.parent
SECRET = "s3cret"


class FakeSynapse(BaseHTTPRequestHandler):
    users, rooms, sent = {}, [], []
    well_known = None
    refuse_room = None
    joined, invited = {}, {}  # room id -> set of user ids
    refuse_join = set()
    join_limit = 0  # how many joins to answer with 429
    account_data = {}  # user id -> m.direct content

    def _user(self):
        return "@" + self.headers["Authorization"].removeprefix("Bearer tok_") + ":kyber.test"

    def _json(self, code, body):
        data = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def _body(self):
        n = int(self.headers.get("Content-Length") or 0)
        return json.loads(self.rfile.read(n) or b"{}")

    def log_message(self, *a):
        pass

    def do_GET(self):
        if self.path == "/.well-known/matrix/client":
            if FakeSynapse.well_known:
                return self._json(200, FakeSynapse.well_known)
            return self._json(404, {"errcode": "M_NOT_FOUND", "error": ".well-known not available"})
        if self.path == "/_matrix/client/versions":
            return self._json(200, {"versions": ["v1.1"]})
        if self.path == "/_synapse/admin/v1/register":
            return self._json(200, {"nonce": "n1"})
        if self.path == "/_matrix/client/v3/joined_rooms":
            return self._json(200, {"joined_rooms": [r for r, who in self.joined.items() if self._user() in who]})
        if self.path.endswith("/account_data/m.direct"):
            if self._user() in self.account_data:
                return self._json(200, self.account_data[self._user()])
            return self._json(404, {"errcode": "M_NOT_FOUND", "error": "Account data not found"})
        room, _, what = self.path.removeprefix("/_matrix/client/v3/rooms/").partition("/")
        if what == "joined_members":
            return self._json(200, {"joined": {u: {} for u in self.joined[urllib.parse.unquote(room)]}})
        self._json(404, {})

    def do_POST(self):
        b = self._body()
        if self.path == "/_synapse/admin/v1/register":
            want = hmac.new(SECRET.encode(), digestmod=hashlib.sha1)
            want.update(b"\x00".join([b["nonce"].encode(), b["username"].encode(),
                                      b["password"].encode(),
                                      b"admin" if b["admin"] else b"notadmin"]))
            if b["mac"] != want.hexdigest():
                return self._json(403, {"error": "bad mac"})
            uid = f"@{b['username']}:kyber.test"
            self.users[uid] = b
            return self._json(200, {"user_id": uid, "access_token": "tok_" + b["username"],
                                    "device_id": "D1"})
        if self.path == "/_matrix/client/v3/createRoom":
            # Real Synapse (room version 12) gives the creator power itself and rejects a listed one.
            creator = self._user()
            if not b.get("is_direct") and (b.get("room_version") != "12"
                                           or creator in b["power_level_content_override"]["users"]):
                return self._json(400, {"errcode": "M_UNKNOWN", "error": "Creator must not appear in content.users"})
            if "name" in b and b["name"] == FakeSynapse.refuse_room:
                return self._json(400, {"errcode": "M_UNKNOWN", "error": "Cannot invite so many users at once"})
            self.rooms.append(b)
            room_id = f"!r{len(self.rooms)}:kyber.test"
            self.joined[room_id], self.invited[room_id] = {creator}, set(b["invite"])
            return self._json(200, {"room_id": room_id})
        if self.path.startswith("/_matrix/client/v3/join/"):
            room_id = urllib.parse.unquote(self.path.rsplit("/", 1)[1])
            user = self._user()
            if FakeSynapse.join_limit:
                FakeSynapse.join_limit -= 1
                return self._json(429, {"errcode": "M_LIMIT_EXCEEDED", "error": "Too Many Requests",
                                        "retry_after_ms": 5})
            if user in self.refuse_join or user not in self.invited[room_id] | self.joined[room_id]:
                return self._json(403, {"errcode": "M_FORBIDDEN", "error": "You are not invited to this room."})
            self.invited[room_id].discard(user)
            self.joined[room_id].add(user)
            return self._json(200, {"room_id": room_id})
        if self.path.startswith("/_matrix/client/v3/rooms/") and self.path.endswith("/invite"):
            room_id = urllib.parse.unquote(self.path.split("/")[-2])
            if b["user_id"] in self.joined[room_id]:
                return self._json(403, {"errcode": "M_FORBIDDEN", "error": "already in the room"})
            self.invited[room_id].add(b["user_id"])
            return self._json(200, {})
        self._json(404, {})

    def do_PUT(self):
        if self.path.endswith("/account_data/m.direct"):
            self.account_data[self._user()] = self._body()
            return self._json(200, {})
        self.sent.append((self.path, self.headers.get("Authorization"), self._body()))
        self._json(200, {"event_id": "$e"})


class KyberMatrixTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.srv = HTTPServer(("127.0.0.1", 0), FakeSynapse)
        threading.Thread(target=cls.srv.serve_forever, daemon=True).start()
        cls.tmp = tempfile.TemporaryDirectory()
        t = Path(cls.tmp.name)
        (t / "homeserver.yaml").write_text(
            'server_name: "kyber.test"\nregistration_shared_secret: "s3cret"\n')
        (t / "hermes/profiles/scout").mkdir(parents=True)
        (t / "hermes/profiles/scout/.env").write_text("OPENAI_API_KEY=x\nMATRIX_E2EE_MODE=required\n")
        cls.env = {
            "KYBER_SYNAPSE_LOCAL": f"http://127.0.0.1:{cls.srv.server_port}",
            "KYBER_MATRIX_SECRETS": str(t / "secrets"),
            "HERMES_HOME": str(t / "hermes"),
            "KYBER_HOMESERVER_YAML": str(t / "homeserver.yaml"),
        }
        with mock.patch.dict(os.environ, cls.env):
            sys.path.insert(0, str(HERE))
            cls.km = importlib.reload(importlib.import_module("kyber_matrix"))

    @classmethod
    def tearDownClass(cls):
        cls.srv.shutdown()
        cls.tmp.cleanup()

    def run_cli(self, *argv, stdin=""):
        return subprocess.run([sys.executable, str(HERE / "kyber_matrix.py"), *argv],
                              input=stdin, text=True, capture_output=True,
                              env={**os.environ, **self.env}, timeout=30)

    def test_mac_matches_synapse_doc_example(self):
        # printf '%s\0%s\0%s\0%s' thisisanonce pepper_roni pizza admin | openssl sha1 -hmac shared_secret
        mac = self.km.registration_mac("shared_secret", "thisisanonce", "pepper_roni", "pizza", True)
        want = hmac.new(b"shared_secret", b"thisisanonce\0pepper_roni\0pizza\0admin", hashlib.sha1)
        self.assertEqual(mac, want.hexdigest())

    def test_merge_env_keeps_other_lines(self):
        out = self.km.merge_env("A=1\n# MATRIX_USER_ID=old\nMATRIX_USER_ID=old\n",
                                {"MATRIX_USER_ID": "@x:y", "MATRIX_HOMESERVER": "https://h"})
        self.assertIn("A=1", out)
        self.assertIn("# MATRIX_USER_ID=old", out)
        self.assertIn("MATRIX_USER_ID=@x:y", out)
        self.assertIn("MATRIX_HOMESERVER=https://h", out)
        self.assertEqual(out.count("MATRIX_USER_ID=@x:y"), 1)

    def test_yaml_value(self):
        self.assertEqual(self.km.yaml_value('server_name: "a.b"  # c\n', "server_name"), "a.b")
        self.assertEqual(self.km.yaml_value("server_name: a.b\n", "server_name"), "a.b")

    def test_yaml_value_keeps_symbols_inside_quotes(self):
        # Synapse's generated secrets may hold '#', which starts a comment only outside quotes.
        text = 'registration_shared_secret: "a#b:c^d"  # note\n'
        self.assertEqual(self.km.yaml_value(text, "registration_shared_secret"), "a#b:c^d")

    def check(self, url=None):
        url = url or f"http://127.0.0.1:{self.srv.server_port}"
        with mock.patch.dict(self.env, {"KYBER_MATRIX_PUBLIC_URL": url}):
            return self.run_cli("check")

    def test_check_passes_when_both_urls_answer(self):
        self.addCleanup(setattr, FakeSynapse, "well_known", None)
        FakeSynapse.well_known = {"m.homeserver": {"base_url": "https://kyber.test/"}}
        r = self.check()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(r.stdout.count(" ok "), 2, r.stdout)

    def test_check_names_the_url_that_fails(self):
        r = self.check()
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertRegex(r.stdout, r"FAIL .*/\.well-known/matrix/client.*404")
        self.assertRegex(r.stdout, r" ok .*/_matrix/client/versions")

    def test_check_with_nothing_listening(self):
        r = self.check("http://127.0.0.1:1")
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertEqual(r.stdout.count("FAIL "), 2, r.stdout)
        self.assertNotIn("Traceback", r.stderr)

    def test_end_to_end(self):
        # filip is human: password comes from getpass, which reads the tty; patch via stdin is
        # not possible for getpass, so pre-create filip's saved account instead.
        secrets_dir = Path(self.env["KYBER_MATRIX_SECRETS"])
        secrets_dir.mkdir(parents=True, exist_ok=True)
        (secrets_dir / "filip.json").write_text(json.dumps(
            {"user_id": "@filip:kyber.test", "access_token": "tok_f", "device_id": "D0"}))
        r = self.run_cli("accounts")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("scout: registered @scout:kyber.test", r.stdout)
        self.assertIn("filip: already registered", r.stdout)
        self.assertEqual(oct((secrets_dir / "scout.json").stat().st_mode & 0o777), "0o600")

        r = self.run_cli("rooms")
        self.assertEqual(r.returncode, 0, r.stderr)
        kyber_room = FakeSynapse.rooms[0]
        self.assertIn("@scout:kyber.test", kyber_room["invite"])
        self.assertEqual(FakeSynapse.rooms[1]["invite"], ["@filip:kyber.test"])  # ops: you only

        r = self.run_cli("hermes-env")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("lab: skipped", r.stdout)   # no kyber-lab agent in this fake home
        env = (Path(self.env["HERMES_HOME"]) / "profiles/scout/.env").read_text()
        self.assertIn("OPENAI_API_KEY=x", env)
        self.assertIn("MATRIX_ACCESS_TOKEN=tok_scout", env)
        self.assertIn("MATRIX_ALLOWED_USERS=@filip:kyber.test", env)
        self.assertIn("MATRIX_E2EE_MODE=off", env)
        self.assertIn("MATRIX_HOME_ROOM=!r1:kyber.test", env)

        r = self.run_cli("send", stdin="🔴 GPU1 HBM 91 °C\n")
        self.assertEqual(r.returncode, 0, r.stderr)
        path, auth, body = FakeSynapse.sent[-1]
        self.assertIn("/rooms/%21r2%3Akyber.test/send/m.room.message/", path)
        self.assertEqual(auth, "Bearer tok_monitor")
        self.assertEqual(body, {"msgtype": "m.notice", "body": "🔴 GPU1 HBM 91 °C"})

        n = len(FakeSynapse.sent)
        self.assertEqual(self.run_cli("send", stdin="  \n").returncode, 0)
        self.assertEqual(len(FakeSynapse.sent), n)  # empty input sends nothing

    def test_rerun_after_a_failed_room_makes_no_duplicates(self):
        # First room is created, the second is refused; the rerun must only create the second.
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        secrets_dir = Path(tmp.name)
        for name in ("filip", "monitor"):
            (secrets_dir / f"{name}.json").write_text(json.dumps(
                {"user_id": f"@{name}:kyber.test", "access_token": f"tok_{name}", "device_id": "D0"}))
        FakeSynapse.rooms.clear()
        self.addCleanup(setattr, FakeSynapse, "refuse_room", None)
        env = {"KYBER_MATRIX_SECRETS": tmp.name}
        with mock.patch.dict(self.env, env):
            FakeSynapse.refuse_room = self.km.ROOMS["ops"]
            self.assertNotEqual(self.run_cli("rooms").returncode, 0)
            FakeSynapse.refuse_room = None
            r = self.run_cli("rooms")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual([room["name"] for room in FakeSynapse.rooms], list(self.km.ROOMS.values()))
        self.assertEqual(set(json.loads((secrets_dir / "rooms.json").read_text())), set(self.km.ROOMS))


    def saved_accounts(self, *names):
        """A fresh secrets folder holding these accounts, and an empty homeserver."""
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        for name in names:
            (Path(tmp.name) / f"{name}.json").write_text(json.dumps(
                {"user_id": f"@{name}:kyber.test", "access_token": f"tok_{name}", "device_id": "D0"}))
        FakeSynapse.rooms.clear()
        FakeSynapse.joined.clear()
        FakeSynapse.invited.clear()
        FakeSynapse.account_data.clear()
        # test_end_to_end expects to make the first room, so leave none behind.
        for store in (FakeSynapse.rooms, FakeSynapse.joined, FakeSynapse.invited, FakeSynapse.account_data):
            self.addCleanup(store.clear)
        self.addCleanup(FakeSynapse.refuse_join.clear)
        self.secrets = Path(tmp.name)
        self.hermes = self.secrets / "hermes"  # no agents yet, see add_agents
        patch = mock.patch.dict(self.env, {"KYBER_MATRIX_SECRETS": tmp.name, "HERMES_HOME": str(self.hermes)})
        patch.start()
        self.addCleanup(patch.stop)

    def members(self, name):
        return {u.split(":")[0].lstrip("@") for u in FakeSynapse.joined[name]}

    def test_rooms_joins_every_bot_with_its_own_token(self):
        # Hermes ignores invites from anyone but you, and @monitor sends them.
        self.saved_accounts("filip", "monitor", "lab", "scout")
        r = self.run_cli("rooms")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.members("!r1:kyber.test"), {"monitor", "lab", "scout"})  # not you
        self.assertEqual(self.members("!r2:kyber.test"), {"monitor"})  # ops: no bots

    def test_rerun_repairs_bots_that_are_not_in_an_existing_room(self):
        self.saved_accounts("filip", "monitor", "lab", "scout")
        self.assertEqual(self.run_cli("rooms").returncode, 0)
        room = "!r1:kyber.test"
        FakeSynapse.joined[room] -= {"@lab:kyber.test", "@scout:kyber.test"}
        FakeSynapse.invited[room].add("@lab:kyber.test")  # pending invite; scout has none left
        r = self.run_cli("rooms")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.members(room), {"monitor", "lab", "scout"})
        self.assertEqual(len(FakeSynapse.rooms), 2)

    def test_rooms_waits_when_synapse_says_too_many_joins(self):
        # Synapse limits joins per room: the 11th bot gets a 429 with retry_after_ms.
        self.saved_accounts("filip", "monitor", "lab", "scout")
        self.addCleanup(setattr, FakeSynapse, "join_limit", 0)
        FakeSynapse.join_limit = 3
        r = self.run_cli("rooms")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.members("!r1:kyber.test"), {"monitor", "lab", "scout"})

    def test_rooms_fails_and_names_a_bot_that_cannot_join(self):
        self.saved_accounts("filip", "monitor", "lab", "scout")
        FakeSynapse.refuse_join.add("@lab:kyber.test")
        r = self.run_cli("rooms")
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertRegex(r.stderr, r"lab.*not in #kyber")
        self.assertEqual(self.members("!r1:kyber.test"), {"monitor", "scout"})  # the others still join
        self.assertIn("ops", json.loads((Path(self.env["KYBER_MATRIX_SECRETS"]) / "rooms.json").read_text()))
        self.assertNotIn("Traceback", r.stderr)


    # ------------------------------------------------------------------ direct chats

    def add_agents(self, *profiles):
        for profile in profiles:
            (self.hermes / "profiles" / profile).mkdir(parents=True)

    def rooms_ok(self):
        r = self.run_cli("rooms")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        return json.loads((self.secrets / "rooms.json").read_text())

    def test_rooms_makes_an_unencrypted_direct_chat_with_each_bot_that_has_an_agent(self):
        self.saved_accounts("filip", "monitor", "lab", "scout")
        self.add_agents("scout")  # lab's Hermes agent doesn't exist: nothing would answer
        FakeSynapse.account_data["@filip:kyber.test"] = {"@friend:kyber.test": ["!old:kyber.test"]}
        saved = self.rooms_ok()
        self.assertEqual(list(saved["direct"]), ["scout"])
        room = saved["direct"]["scout"]
        self.assertEqual(self.members(room), {"filip", "scout"})  # two members is what Hermes calls a DM
        made = FakeSynapse.rooms[-1]
        self.assertTrue(made["is_direct"])
        self.assertNotIn("m.room.encryption", json.dumps(made))
        self.assertEqual(FakeSynapse.account_data["@filip:kyber.test"],
                         {"@friend:kyber.test": ["!old:kyber.test"], "@scout:kyber.test": [room]})

    def test_rerun_keeps_the_direct_chat_and_brings_the_bot_back(self):
        self.saved_accounts("filip", "monitor", "scout")
        self.add_agents("scout")
        room = self.rooms_ok()["direct"]["scout"]
        FakeSynapse.joined[room].discard("@scout:kyber.test")
        self.assertEqual(self.rooms_ok()["direct"]["scout"], room)
        self.assertEqual(self.members(room), {"filip", "scout"})
        self.assertEqual(len(FakeSynapse.rooms), 3)

    def test_rerun_replaces_a_direct_chat_you_left(self):
        self.saved_accounts("filip", "monitor", "scout")
        self.add_agents("scout")
        old = self.rooms_ok()["direct"]["scout"]
        FakeSynapse.joined[old].discard("@filip:kyber.test")
        new = self.rooms_ok()["direct"]["scout"]
        self.assertNotEqual(new, old)
        self.assertEqual(self.members(new), {"filip", "scout"})
        self.assertEqual(FakeSynapse.account_data["@filip:kyber.test"], {"@scout:kyber.test": [new]})

    def test_rooms_fails_and_names_a_bot_missing_from_its_direct_chat(self):
        self.saved_accounts("filip", "monitor", "scout")
        self.add_agents("scout")
        FakeSynapse.refuse_join.add("@scout:kyber.test")
        r = self.run_cli("rooms")
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertRegex(r.stderr, r"scout.*not in your direct chat")

    def test_a_bot_belongs_to_its_owner(self):
        # The second user gets their own bot: its chat, and who it obeys, are theirs, not yours.
        self.saved_accounts("filip", "monitor", "scout", "rachel", "rachel-lab")
        self.add_agents("scout", "rachel-lab")
        accounts = [{"name": "filip", "human": True}, {"name": "rachel", "human": True}, {"name": "monitor"},
                    {"name": "scout", "profile": "scout"},
                    {"name": "rachel-lab", "profile": "rachel-lab", "owner": "rachel"}]
        with mock.patch.object(self.km, "load_accounts", lambda: accounts), \
                mock.patch.object(self.km, "SECRETS", self.secrets), \
                mock.patch.object(self.km, "HERMES_HOME", self.hermes), \
                mock.patch.dict(os.environ, self.env), \
                mock.patch("sys.stdout", new_callable=io.StringIO):
            self.km.cmd_rooms(None)
            self.km.cmd_hermes_env(mock.Mock(names=[]))
        direct = json.loads((self.secrets / "rooms.json").read_text())["direct"]
        self.assertEqual(self.members(direct["rachel-lab"]), {"rachel", "rachel-lab"})
        self.assertEqual(self.members(direct["scout"]), {"filip", "scout"})
        env = (self.hermes / "profiles/rachel-lab/.env").read_text()
        self.assertIn("MATRIX_ALLOWED_USERS=@rachel:kyber.test\n", env)


class OldPythonTests(unittest.TestCase):
    """Ubuntu 22.04 ships Python 3.10, which has no tomllib; apt's python3-tomli stands in."""

    def load(self, tomli_source, env=None):
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / "tomli.py").write_text(tomli_source)
            code = ("import sys; sys.modules['tomllib'] = None; sys.path[:0] = [sys.argv[1], sys.argv[2]]; "
                    "import kyber_matrix; print(kyber_matrix.load_accounts())")
            env = dict(os.environ, XDG_STATE_HOME=str(Path(tmp) / "state"), **(env or {}))
            return subprocess.run([sys.executable, "-c", code, tmp, str(HERE)], text=True,
                                  capture_output=True, env=env)

    def test_tomli_is_used_without_tomllib(self):
        r = self.load("def loads(text): return {'account': [{'user': 'from-tomli'}]}\n")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("from-tomli", r.stdout)

    # "No tomli" here is a tomli that fails to import once, then the fetched copy is found.
    def fetched(self, url_of):
        with tempfile.TemporaryDirectory() as tmp:
            wheel = Path(tmp) / "tomli.whl"
            with zipfile.ZipFile(wheel, "w") as z:
                z.writestr("tomli/__init__.py", "def loads(text): return {'account': [{'user': 'fetched'}]}\n")
            pins = Path(tmp) / "pins.json"
            pins.write_text(json.dumps({"tomli": {"version": "9", "any": {
                "url": url_of(wheel), "sha256": hashlib.sha256(wheel.read_bytes()).hexdigest()}}}))
            code = ("import sys; sys.modules['tomllib'] = None; sys.path.insert(0, sys.argv[1]); "
                    "sys.path = [p for p in sys.path if 'site-packages' not in p and 'dist-packages' not in p]; "
                    "import kyber_matrix; print(kyber_matrix.load_accounts())")
            env = dict(os.environ, XDG_STATE_HOME=str(Path(tmp) / "state"), KYBER_DEPS_PINS=str(pins))
            return subprocess.run([sys.executable, "-c", code, str(HERE)], text=True, capture_output=True, env=env)

    def test_without_either_a_pinned_copy_is_fetched(self):
        r = self.fetched(lambda wheel: wheel.as_uri())
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("fetched", r.stdout)

    def test_a_failed_fetch_is_a_message_not_a_traceback(self):
        r = self.fetched(lambda wheel: wheel.as_uri() + ".gone")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("couldn't download", r.stderr)
        self.assertNotIn("Traceback", r.stderr)


if __name__ == "__main__":
    unittest.main()
