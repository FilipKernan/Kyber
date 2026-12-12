import json
import os
import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE))
import render  # noqa: E402

MINI = """
[gateway]
backend = "metamcp"
[servers.web]
url = "http://web:1/mcp"
host_url = "http://127.0.0.1:1/mcp"
[servers.later]
status = "later"
[bots.a]
profile = "agent-a"
tools = ["web:read", "later:*"]
ask = ["web:write"]
[bots.b]
tools = ["later:*"]
"""


class RenderTest(unittest.TestCase):
    def cfg(self, text=MINI):
        with tempfile.NamedTemporaryFile("w", suffix=".toml", delete=False) as f:
            f.write(text)
        return render.load(Path(f.name))

    def test_repo_matrix_loads(self):
        cfg = render.load(HERE / "tools.toml")
        names = [e["name"] for e in render.endpoints(cfg)]
        self.assertIn("kyber-scout", names)
        self.assertNotIn("kyber-bench", names)

    def test_later_servers_dropped_and_ports_stable(self):
        eps = render.endpoints(self.cfg())
        self.assertEqual([(e["name"], e["port"]) for e in eps], [("kyber-a", 8811), ("kyber-a-ask", 8812)])
        self.assertEqual(eps[0]["tools"], [("web", "read")])

    def test_bad_entries_rejected(self):
        with self.assertRaises(ValueError):
            self.cfg(MINI.replace('"web:read"', '"nope:read"'))
        with self.assertRaises(ValueError):
            self.cfg(MINI.replace('ask = ["web:write"]', 'ask = ["web:read"]'))
        with self.assertRaises(ValueError):
            self.cfg(MINI.replace('"web:read"', '"webread"'))

    def test_hermes_snippet_tiers(self):
        cfg = self.cfg()
        meta = render.hermes_snippet(cfg, "metamcp", "a")
        self.assertIn('url: "http://127.0.0.1:12008/metamcp/kyber-a/mcp"', meta)
        self.assertIn('include: ["web__read"]', meta)
        self.assertIn("trust: untrusted", meta)
        self.assertIn('"Bearer ${KYBER_MCP_ASK_KEY}"', meta)
        dock = render.hermes_snippet(cfg, "docker", "a")
        self.assertIn('url: "http://127.0.0.1:8812/mcp"', dock)
        self.assertIn('include: ["write"]', dock)
        self.assertIsNone(render.hermes_snippet(cfg, "docker", "b"))

    def test_docker_setup_uses_host_url(self):
        setup, run, entries = render.docker_setup(self.cfg())
        self.assertIn('url: "http://127.0.0.1:1/mcp"', entries["web"])
        self.assertIn("--enable web.read", setup)
        self.assertIn("--profile kyber-a-ask", run)
        self.assertIn("--port 8812", run)

    def test_merge_env_keeps_other_lines(self):
        out = render.merge_env("A=1\n# KYBER_MCP_KEY=old\nKYBER_MCP_KEY=old\n", {"KYBER_MCP_KEY": "new", "X": "2"}, "# h")
        self.assertEqual(out, "A=1\n# KYBER_MCP_KEY=old\nKYBER_MCP_KEY=new\n\n# h\nX=2\n")

    def test_cli_keys_and_hermes_env(self):
        with tempfile.TemporaryDirectory() as d:
            d = Path(d)
            (d / "toml").write_text(MINI)
            (d / "hermes/profiles/agent-a").mkdir(parents=True)
            env = {**os.environ, "HERMES_HOME": str(d / "hermes"), "KYBER_MCP_TOKENS": str(d / "tokens.json")}
            run = lambda *a: subprocess.run([sys.executable, str(HERE / "render.py"), *a, "--config", str(d / "toml")],
                                            env=env, check=True, capture_output=True, text=True)
            run("--backend", "docker", "--out", str(d / "out"))
            self.assertTrue((d / "out/docker/run.sh").exists())
            run("keys")
            tokens = json.loads((d / "tokens.json").read_text())
            self.assertEqual(sorted(tokens), ["kyber-a", "kyber-a-ask"])
            self.assertEqual(oct((d / "tokens.json").stat().st_mode & 0o777), "0o600")
            run("hermes-env", "--backend", "docker")
            text = (d / "hermes/profiles/agent-a/.env").read_text()
            self.assertIn(f"KYBER_MCP_KEY={tokens['kyber-a']}", text)
            self.assertIn(f"KYBER_MCP_ASK_KEY={tokens['kyber-a-ask']}", text)


if __name__ == "__main__":
    unittest.main()
