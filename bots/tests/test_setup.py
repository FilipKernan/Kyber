import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE))
import setup  # noqa: E402

HAVE_YAML = importlib.util.find_spec("yaml") is not None


class PureTest(unittest.TestCase):
    def test_deep_merge(self):
        base = {"approvals": {"mode": "smart", "deny": ["a"]}, "x": [1], "keep": 1}
        over = {"approvals": {"deny": ["a", "b"]}, "x": [2], "new": {"k": 1}}
        out = setup.deep_merge(base, over)
        self.assertEqual(out["approvals"], {"mode": "smart", "deny": ["a", "b"]})
        self.assertEqual(out["x"], [2])
        self.assertEqual(out["keep"], 1)
        self.assertEqual(base["approvals"]["deny"], ["a"])  # input untouched

    def test_cron_cmd_is_paused_and_delivers_to_matrix(self):
        cmd = setup.cron_create_cmd("scout", {"name": "n", "schedule": "0 2 * * *", "prompt": "p", "skills": ["s"]})
        self.assertIn("--paused", cmd)
        self.assertEqual(cmd[cmd.index("--deliver") + 1], "matrix")
        self.assertEqual(cmd[cmd.index("--timezone") + 1], "America/Denver")
        self.assertEqual(cmd[1:3], ["-p", "scout"])

    def test_repo_bots_complete(self):
        import tomllib
        bots = tomllib.loads((HERE / "profiles" / "bots.toml").read_text())["bots"]
        self.assertEqual(len(bots), 8)
        for bot, spec in bots.items():
            self.assertTrue((HERE / "profiles" / bot / "SOUL.md").exists(), bot)
            self.assertTrue((HERE / "profiles" / bot / "overlay.yaml").exists(), bot)
            self.assertTrue(spec["description"])
            for job in spec.get("cron", []):
                self.assertTrue({"name", "schedule", "prompt"} <= set(job))


@unittest.skipUnless(HAVE_YAML, "PyYAML not installed")
class ApplyTest(unittest.TestCase):
    def test_apply_with_fake_hermes(self):
        import yaml
        with tempfile.TemporaryDirectory() as d:
            d = Path(d)
            log = d / "calls.jsonl"
            fake = d / "hermes"
            fake.write_text(textwrap.dedent(f"""\
                #!{sys.executable}
                import json, os, sys, pathlib
                open({str(log)!r}, "a").write(json.dumps(sys.argv[1:]) + "\\n")
                if sys.argv[1:3] == ["profile", "create"]:
                    p = pathlib.Path(os.environ["HERMES_HOME"]) / "profiles" / sys.argv[3]
                    p.mkdir(parents=True)
                    (p / "config.yaml").write_text("model: local/x\\napprovals:\\n  deny: ['mine*']\\n")
                """))
            fake.chmod(0o755)
            env = {**os.environ, "HERMES_HOME": str(d / "h"), "KYBER_HERMES_BIN": str(fake)}
            subprocess.run([sys.executable, str(HERE / "setup.py"), "plan", "scout"], env=env, check=True, capture_output=True)
            self.assertFalse((d / "h/profiles/scout").exists())
            subprocess.run([sys.executable, str(HERE / "setup.py"), "apply", "scout", "reporter"], env=env,
                           check=True, capture_output=True)
            calls = [json.loads(l) for l in log.read_text().splitlines()]
            self.assertIn(["profile", "create", "scout", "--description",
                           setup.tomllib.loads((HERE / "profiles/bots.toml").read_text())["bots"]["scout"]["description"]], calls)
            self.assertTrue(any(c[:4] == ["-p", "scout", "cron", "create"] for c in calls))
            cfg = yaml.safe_load((d / "h/profiles/reporter/config.yaml").read_text())
            self.assertEqual(cfg["model"], "local/x")
            self.assertEqual(cfg["cron"]["allow_agent_scheduling"], False)
            self.assertIn("mine*", cfg["approvals"]["deny"])
            self.assertIn("git commit*", cfg["approvals"]["deny"])
            self.assertIn("Reporter", (d / "h/profiles/reporter/SOUL.md").read_text())


if __name__ == "__main__":
    unittest.main()
