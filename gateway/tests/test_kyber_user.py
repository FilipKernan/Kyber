"""Offline tests for adding another person: a fake Synapse and a fake machine."""
import json
import os
import subprocess
import sys
import tempfile
import threading
import unittest
from http.server import HTTPServer
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent.parent
sys.path[:0] = [str(HERE), str(HERE / "tests")]
import kyber_matrix as km  # noqa: E402
from test_kyber_matrix import FakeSynapse  # noqa: E402


class Synapse(FakeSynapse):
    logged_out = []

    def do_POST(self):
        if self.path == "/_matrix/client/v3/logout":
            Synapse.logged_out.append(self._user())
            return self._json(200, {})
        super().do_POST()

    def do_GET(self):
        if self.path == "/_matrix/client/v3/joined_rooms":
            return self._json(200, {"joined_rooms": [r for r, m in self.joined.items() if self._user() in m]})
        super().do_GET()


class FakeMachine:
    """Files by (user, path); no real users, sudo or processes. "filip" is running the tool."""

    me = "filip"

    def __init__(self):
        self.files, self.ran = {}, []
        self.users, self.groups = {"filip"}, {}
        self.readable = set()   # (user, path) that `test` says that user can read
        self.has_hermes = False
        self.accounts, self.no_sudo, self.shown = {}, False, []
        self.no_bus = False
        self.urls = {"http://127.0.0.1:8080/v1/models": '{"data": [{"id": "ornith-1.0-9b"}]}',
                     "http://127.0.0.1:8080/slots": '[{"id": 0, "is_processing": false}]'}

    def exists(self, user):
        return user in self.users

    def account(self, user):
        return self.accounts.get(user, (1001, f"/home/{user}"))

    def get(self, url):
        return self.urls.get(url)

    def profiles(self, user):
        return [p for (u, p) in self.files if u == user and p.endswith("/.env")]

    def run(self, argv, user=None, show=False):
        """Returns (exit code, output). Records (user, argv)."""
        self.ran.append((user, argv))
        if show:
            self.shown.append(" ".join(argv))
        if self.no_sudo and user == "rachel":
            return 1, ""
        if argv[0] == "useradd":
            self.users.add(argv[-1])
        if argv[:2] == ["id", "-nG"]:
            return 0, " ".join([argv[2], *self.groups.get(argv[2], [])])
        if argv[:2] == ["test", "-S"]:
            return (1 if self.no_bus else 0), ""
        if argv[0] == "test":
            return (0 if (user, argv[2]) in self.readable else 1), ""
        if "command -v hermes" in argv[-1]:
            return (0 if self.has_hermes else 1), ""
        if "install.sh" in argv[-1]:
            self.has_hermes = True
        return 0, ""

    def home(self, user):
        return f"/home/{user}"

    def read(self, user, path):
        return self.files.get((user, path))

    def write(self, user, path, text):
        self.files[(user, path)] = text


def env_of(text):
    return dict(l.split("=", 1) for l in text.splitlines() if "=" in l and not l.startswith("#"))


class Base(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.srv = HTTPServer(("127.0.0.1", 0), Synapse)
        threading.Thread(target=cls.srv.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.srv.shutdown()
        cls.srv.server_close()

    def setUp(self):
        Synapse.users, Synapse.rooms, Synapse.logged_out = {}, [], []
        Synapse.joined, Synapse.invited = {}, {}
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        yaml = Path(tmp.name) / "homeserver.yaml"
        yaml.write_text('server_name: "kyber.test"\nregistration_shared_secret: "s3cret"\n')
        base = f"http://127.0.0.1:{self.srv.server_port}"
        for p in (mock.patch.object(km, "HOMESERVER_YAML", yaml),
                  mock.patch.object(km, "SECRETS", Path(tmp.name) / "secrets"),
                  mock.patch.object(km, "api", self.bound(km.api, base))):
            p.start()
            self.addCleanup(p.stop)
        import kyber_user
        self.ku = kyber_user
        self.machine = FakeMachine()
        self.asked = []

    @staticmethod
    def bound(api, base):
        return lambda method, path, body=None, token=None: api(method, path, body, token, base=base)

    def password(self, prompt):
        self.asked.append(prompt)
        return "correct horse battery"


class Matrix(Base):
    ENV = ("rachel", "/home/rachel/.hermes/.env")
    STATE = ("rachel", "/home/rachel/.config/kyber/user.json")

    def add(self):
        self.ku.matrix_setup(self.machine, "rachel", self.password)

    def test_registers_her_and_her_bot_without_admin(self):
        self.add()
        self.assertEqual(sorted(Synapse.users), ["@rachel-bot:kyber.test", "@rachel:kyber.test"])
        self.assertEqual([u["admin"] for u in Synapse.users.values()], [False, False])
        self.assertEqual(Synapse.users["@rachel:kyber.test"]["password"], "correct horse battery")

    def test_her_password_and_token_are_not_kept(self):
        self.add()
        kept = "".join(self.machine.files.values())
        self.assertNotIn("correct horse battery", kept)
        self.assertNotIn("tok_rachel\"", kept)
        self.assertEqual(Synapse.logged_out, ["@rachel:kyber.test"])

    def test_room_holds_only_her_and_her_bot(self):
        self.add()
        (room,) = Synapse.rooms
        self.assertEqual(room["invite"], ["@rachel:kyber.test"])
        self.assertTrue(room["is_direct"])
        self.assertEqual(Synapse.joined["!r1:kyber.test"], {"@rachel-bot:kyber.test"})
        self.assertNotIn("filip", json.dumps(room))

    def test_her_agent_obeys_only_her(self):
        self.add()
        env = env_of(self.machine.files[self.ENV])
        self.assertEqual(env["MATRIX_ALLOWED_USERS"], "@rachel:kyber.test")
        self.assertEqual(env["MATRIX_ACCESS_TOKEN"], "tok_rachel-bot")
        self.assertEqual(env["MATRIX_USER_ID"], "@rachel-bot:kyber.test")
        self.assertEqual(env["MATRIX_ALLOWED_ROOMS"], "!r1:kyber.test")
        self.assertEqual(env["MATRIX_HOME_ROOM"], "!r1:kyber.test")

    def test_rerun_asks_nothing_and_makes_nothing_new(self):
        self.add()
        self.machine.files[self.ENV] += "OPENAI_API_KEY=x\n"
        self.add()
        self.assertEqual(len(self.asked), 2)  # password and its confirmation, once
        self.assertEqual(len(Synapse.rooms), 1)
        self.assertIn("OPENAI_API_KEY=x", self.machine.files[self.ENV])

    def test_mistyped_password_registers_nobody(self):
        answers = iter(["correct horse battery", "correct horse batterz"])
        with self.assertRaises(SystemExit):
            self.ku.matrix_setup(self.machine, "rachel", lambda _: next(answers))
        self.assertEqual(Synapse.users, {})

    def test_short_password_is_refused(self):
        with self.assertRaises(SystemExit):
            self.ku.matrix_setup(self.machine, "rachel", lambda _: "abc")
        self.assertEqual(Synapse.users, {})

    def test_names_kyber_already_uses_are_refused(self):
        for name in ("filip", "scout", "lab", "root", "Rachel", "a b", "x/../y", "rachel-bot"):
            with self.subTest(name), self.assertRaises(SystemExit):
                self.ku.check_name(name, me="filip")
        self.ku.check_name("rachel", me="filip")
        with self.assertRaises(SystemExit):
            self.ku.check_name("fk", me="fk")  # the person running it


class Add(Base):
    CONFIG = ("rachel", "/home/rachel/.hermes/config.yaml")

    def add(self, answer="y"):
        self.ku.add(self.machine, "rachel", ask=self.password, confirm=lambda _: answer == "y")

    def ran(self, word):
        return [(u, a) for u, a in self.machine.ran if word in " ".join(a)]

    def test_makes_a_linux_user_and_closes_both_homes(self):
        self.add()
        self.assertIn(("root", ["useradd", "--create-home", "--shell", "/bin/bash", "rachel"]), self.machine.ran)
        self.assertIn(("root", ["chmod", "700", "/home/rachel"]), self.machine.ran)
        self.assertIn(("filip", ["chmod", "700", "/home/filip"]), self.machine.ran)

    def test_rerun_keeps_the_linux_user(self):
        self.add()
        self.add()
        self.assertEqual(len(self.ran("useradd")), 1)

    def test_refuses_a_system_account_before_touching_it(self):
        for account in ((2, "/bin"), (33, "/var/www"), (1002, "/srv/x")):
            with self.subTest(account):
                self.machine.users.add("rachel")
                self.machine.accounts["rachel"] = account
                with self.assertRaises(SystemExit):
                    self.add()
                self.assertEqual(self.ran("chmod"), [])

    def test_refuses_a_user_who_could_read_your_files(self):
        for group in ("docker", "sudo", "filip"):
            with self.subTest(group):
                self.machine.groups["rachel"] = [group]
                with self.assertRaises(SystemExit):
                    self.add()
                self.assertEqual(Synapse.users, {})

    def test_installs_hermes_for_them_only_after_a_yes(self):
        with self.assertRaises(SystemExit):
            self.add(answer="n")
        self.assertEqual(self.ran("install.sh"), [])
        self.add()
        self.assertEqual([u for u, _ in self.ran("install.sh")], ["rachel"])

    def order(self, *words):
        lines = [" ".join(a) for _, a in self.machine.ran]
        return [next(i for i, line in enumerate(lines) if w in line) for w in words]

    def test_their_systemd_session_is_up_before_hermes_runs(self):
        self.add()
        linger, session, install = self.order("enable-linger", "systemctl start user@1001.service", "install.sh")
        self.assertLess(linger, session)
        self.assertLess(session, install)

    def test_no_user_bus_stops_before_the_installer(self):
        self.machine.no_bus = True
        with self.assertRaisesRegex(SystemExit, "dbus-user-session"):
            self.add()
        self.assertEqual(self.ran("install.sh"), [])

    def test_the_installer_asks_nothing(self):
        self.add()
        ((_, argv),) = self.ran("install.sh")
        self.assertIn("bash -s -- --non-interactive", argv[-1])

    def test_guardrails_reach_a_config_the_installer_already_filled(self):
        # Hermes' installer copies an example config that already has cron: and memory:
        self.machine.files[self.CONFIG] = (
            "cron:\n  catch_up_missed: true\n\nterminal:\n  backend: local\n"
            "memory:\n  memory_enabled: false\n  nudge_interval: 10\n")
        self.add()
        self.add()
        config = self.machine.files[self.CONFIG]
        self.assertEqual(config.count("\napprovals:"), 1)
        self.assertIn('- "git push*"', config)
        self.assertIn("cron:\n  allow_agent_scheduling: false\n  catch_up_missed: true\n", config)
        self.assertEqual(config.count("allow_agent_scheduling"), 1)
        self.assertEqual(config.count("cron:\n"), 1)
        self.assertEqual(config.count("memory_enabled"), 1)  # theirs is left as it is

    def test_their_agent_uses_the_served_model(self):
        self.add()
        ((user, argv),) = self.ran("setup-profile")
        self.assertEqual(user, "rachel")
        self.assertIn("KYBER_PROFILE=default", argv)  # their whole ~/.hermes: one gateway serves it
        self.assertEqual(argv[-2:], ["ornith-1.0-9b", "http://127.0.0.1:8080/v1"])

    def test_no_model_server_stops_before_anything_changes(self):
        self.machine.urls.clear()
        with self.assertRaises(SystemExit):
            self.add()
        self.assertEqual(self.machine.ran, [])

    def test_their_agent_gets_the_shared_guardrails_once(self):
        self.machine.files[self.CONFIG] = "model:\n  provider: custom\n"
        self.add()
        self.add()
        config = self.machine.files[self.CONFIG]
        self.assertTrue(config.startswith("model:\n  provider: custom\n"))
        self.assertEqual(config.count("\napprovals:"), 1)
        self.assertIn('- "git push*"', config)
        self.assertNotIn("Filip", config)  # the comments in common.yaml are about the first user

    def test_long_steps_show_their_output(self):
        self.add()
        for word in ("install.sh", "setup-profile", "gateway install"):
            self.assertIn(word, " ".join(self.machine.shown), word)

    def test_starts_their_own_gateway(self):
        self.add()
        self.assertIn(("root", ["loginctl", "enable-linger", "rachel"]), self.machine.ran)
        self.assertEqual({u for u, _ in self.ran("gateway restart")}, {"rachel"})
        # Hermes refuses a gateway for a named profile (one per user, from the default one).
        self.assertNotIn("-p", self.ran("gateway install")[0][1])


class Verify(Base):
    def setUp(self):
        super().setUp()
        self.ku.add(self.machine, "rachel", ask=self.password, confirm=lambda _: True)

    def failures(self):
        return [text for level, text in self.ku.verify(self.machine, "rachel") if level == "FAIL"]

    def test_a_fresh_setup_passes(self):
        self.assertEqual(self.failures(), [])

    def test_fails_if_they_can_read_your_files(self):
        self.machine.readable.add(("rachel", "/home/filip/.hermes"))
        self.assertIn("/home/filip/.hermes", " ".join(self.failures()))

    def test_fails_if_it_cannot_run_as_them(self):
        self.machine.no_sudo = True
        self.assertIn("couldn't run", " ".join(self.failures()))

    def test_fails_if_you_can_read_theirs_without_sudo(self):
        self.machine.readable.add(("filip", "/home/rachel"))
        self.assertIn("/home/rachel", " ".join(self.failures()))

    def test_fails_if_one_of_your_agents_obeys_them(self):
        self.machine.files[("filip", "/home/filip/.hermes/profiles/scout/.env")] = (
            "MATRIX_ALLOWED_USERS=@filip:kyber.test,@rachel:kyber.test\n")
        self.assertIn("scout", " ".join(self.failures()))

    def test_fails_if_their_agent_obeys_anyone_else(self):
        key = ("rachel", "/home/rachel/.hermes/.env")
        self.machine.files[key] += "MATRIX_ALLOWED_USERS=@rachel:kyber.test,@filip:kyber.test\n"
        self.assertTrue(self.failures())

    def test_fails_if_someone_else_is_in_their_room(self):
        Synapse.joined["!r1:kyber.test"].add("@filip:kyber.test")
        self.assertIn("@filip:kyber.test", " ".join(self.failures()))

    def test_fails_if_the_model_server_shows_prompts(self):
        self.machine.urls["http://127.0.0.1:8080/slots"] = '[{"id": 0, "prompt": "secret"}]'
        self.assertIn("--no-slots", " ".join(self.failures()))

    def test_warns_about_local_services_without_a_login(self):
        self.machine.urls["http://127.0.0.1:8940/"] = ""
        warned = [t for level, t in self.ku.verify(self.machine, "rachel") if level == "WARN"]
        self.assertIn("8940", " ".join(warned))


class HermesReady(unittest.TestCase):
    """The shell check that decides whether the installer still has to run."""

    def ready(self, *made):
        import kyber_user
        with tempfile.TemporaryDirectory() as home:
            for path in made:
                p = Path(home) / path
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text("#!/bin/sh\n")
                p.chmod(0o755)
            env = {"HOME": home, "PATH": f"{home}/.local/bin:/usr/bin:/bin"}
            return subprocess.run(["sh", "-c", kyber_user.HERMES_READY], env=env).returncode == 0

    def test_states(self):
        hermes = ".local/bin/hermes"
        checkout = ".hermes/hermes-agent/README.md"
        done = ".hermes/hermes-agent/.hermes-bootstrap-complete"
        self.assertFalse(self.ready())
        self.assertFalse(self.ready(hermes, checkout))  # the installer stopped part way
        self.assertTrue(self.ready(hermes, checkout, done))
        self.assertTrue(self.ready(hermes))  # installed some other way (pip)


class RealMachine(unittest.TestCase):
    """The parts that don't need sudo."""

    def setUp(self):
        import kyber_user
        self.machine = kyber_user.Machine()
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.dir = Path(tmp.name)
        self.machine.home = lambda user: str(self.dir)

    def test_writes_private_files_and_reads_them_back(self):
        path = str(self.dir / "a" / "b.env")
        self.assertIsNone(self.machine.read(self.machine.me, path))
        self.machine.write(self.machine.me, path, "X=1\n")
        self.assertEqual(self.machine.read(self.machine.me, path), "X=1\n")
        self.assertEqual(os.stat(path).st_mode & 0o777, 0o600)

    def test_finds_every_hermes_env_file(self):
        for rel in (".hermes/.env", ".hermes/profiles/scout/.env"):
            self.machine.write(self.machine.me, str(self.dir / rel), "")
        self.assertEqual(self.machine.profiles(self.machine.me),
                         [str(self.dir / ".hermes/.env"), str(self.dir / ".hermes/profiles/scout/.env")])

    def test_another_user_gets_a_clean_environment_through_sudo(self):
        self.machine.home = lambda user: f"/home/{user}"
        with mock.patch("pwd.getpwnam", return_value=mock.Mock(pw_uid=1001)):
            argv = self.machine._argv(["hermes", "x"], "rachel")
        self.assertEqual(argv[:5], ["sudo", "-u", "rachel", "env", "-i"])
        self.assertIn("HOME=/home/rachel", argv)
        self.assertIn("XDG_RUNTIME_DIR=/run/user/1001", argv)
        self.assertEqual(argv[-2:], ["hermes", "x"])


if __name__ == "__main__":
    unittest.main()
