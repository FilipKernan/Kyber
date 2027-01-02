"""Tests for scripts/kyber_steps.py: the parts of kyber-up.sh's steps that need more than shell."""
import hashlib
import http.server
import io
import json
import shutil
import sys
import tarfile
import tempfile
import textwrap
import threading
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import kyber_steps as steps  # noqa: E402


class FakeGateway(http.server.BaseHTTPRequestHandler):
    """Just enough streamable HTTP: a session, then tools/call answered as an SSE event."""

    answers = {}  # tool -> (text, is_error)
    calls = []

    def log_message(self, *a):
        pass

    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if self.headers.get("Authorization") != "Bearer good":
            self.send_response(401)
            self.end_headers()
            return
        if "id" not in req:
            self.send_response(202)
            self.end_headers()
            return
        result = {}
        if req["method"] == "tools/call":
            self.calls.append((req["params"]["name"], req["params"]["arguments"]))
            text, bad = self.answers[req["params"]["name"]]
            result = {"content": [{"type": "text", "text": text}], "isError": bad}
        body = f"event: message\ndata: {json.dumps({'jsonrpc': '2.0', 'id': req['id'], 'result': result})}\n\n"
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Mcp-Session-Id", "s1")
        self.send_header("Content-Length", str(len(body.encode())))
        self.end_headers()
        self.wfile.write(body.encode())


class Tmp(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp, True)


class GatewayTests(Tmp):
    def setUp(self):
        super().setUp()
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), FakeGateway)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        self.url = f"http://127.0.0.1:{server.server_port}/mcp"
        FakeGateway.calls.clear()

    def test_arxiv_page_title(self):
        FakeGateway.answers = {"browser_navigate": ("- Page Title: [1707.02342] Information Theoretic MPC\n", False)}
        title = steps.arxiv_title(self.url, "good", "https://arxiv.org/abs/1707.02342")
        self.assertEqual(title, "Information Theoretic MPC")
        self.assertEqual(FakeGateway.calls, [("browser_navigate", {"url": "https://arxiv.org/abs/1707.02342"})])

    def test_browser_error_names_the_network(self):
        FakeGateway.answers = {"browser_navigate": ("net::ERR_NAME_NOT_RESOLVED", True)}
        with self.assertRaisesRegex(steps.StepError, "(?s)ERR_NAME_NOT_RESOLVED.*network"):
            steps.arxiv_title(self.url, "good", "https://arxiv.org/abs/1707.02342")

    def test_a_page_that_is_not_the_paper_fails(self):
        FakeGateway.answers = {"browser_navigate": ("- Page Title: Article not found\n", False)}
        with self.assertRaisesRegex(steps.StepError, "Article not found"):
            steps.arxiv_title(self.url, "good", "https://arxiv.org/abs/1707.02342")

    def test_wrong_token_names_the_key(self):
        with self.assertRaisesRegex(steps.StepError, "token"):
            steps.call_tool(self.url, "bad", "get_paper", {})

    def test_gateway_down_says_so(self):
        with self.assertRaisesRegex(steps.StepError, "gateway isn't answering"):
            steps.call_tool("http://127.0.0.1:1/mcp", "good", "get_paper", {})

    def test_has_paper(self):
        FakeGateway.answers = {"get_paper": ('{"id": "arxiv-1707.02342", "title": "IT-MPC"}', False)}
        self.assertEqual(steps.paper_title(self.url, "good", "https://arxiv.org/abs/1707.02342v2"), "IT-MPC")
        self.assertEqual(FakeGateway.calls[-1], ("get_paper", {"paper_id": "arxiv-1707.02342"}))

    def test_missing_paper_is_none(self):
        FakeGateway.answers = {"get_paper": ("no paper with that id", True)}
        self.assertIsNone(steps.paper_title(self.url, "good", "https://arxiv.org/abs/1707.02342"))


# Logs its arguments; answers by turn number so a test can break one.
HERMES = """
import os, sys
a = sys.argv[1:]
with open(os.environ["STUB_LOG"], "a") as f: f.write(" ".join(a) + "\\n")
turn = sum(1 for _ in open(os.environ["STUB_LOG"]))
if str(turn) == os.environ.get("STUB_BAD_TURN"):
    print(os.environ.get("STUB_BAD_TEXT", ""))
    sys.exit(int(os.environ.get("STUB_BAD_EXIT", "0")))
print(f"answer {turn}")
print("\\nsession_id: sess-7", file=sys.stderr)
"""


class ChatTests(Tmp):
    def setUp(self):
        super().setUp()
        self.log = self.tmp / "log"
        self.hermes = self.tmp / "hermes"
        self.hermes.write_text(f"#!{sys.executable}\n{textwrap.dedent(HERMES)}")
        self.hermes.chmod(0o755)

    def chat(self, turns=3, **env):
        out = io.StringIO()
        ok = steps.chat("lab", turns, hermes=str(self.hermes), env={"STUB_LOG": str(self.log), **env}, out=out)
        return ok, out.getvalue()

    def test_later_turns_resume_the_same_session(self):
        ok, out = self.chat()
        self.assertTrue(ok, out)
        first, second, third = self.log.read_text().splitlines()
        self.assertNotIn("--resume", first)
        self.assertIn("--resume sess-7", second)
        self.assertIn("--resume sess-7", third)
        self.assertIn("3/3 turns", out)

    def test_context_error_stops_and_is_named(self):
        ok, out = self.chat(STUB_BAD_TURN="2", STUB_BAD_TEXT="Error: context length exceeded")
        self.assertFalse(ok)
        self.assertIn("turn 2", out)
        self.assertIn("context window", out)
        self.assertEqual(len(self.log.read_text().splitlines()), 2)

    def test_empty_reply_fails(self):
        ok, out = self.chat(STUB_BAD_TURN="1")
        self.assertFalse(ok)
        self.assertIn("turn 1", out)
        self.assertIn("empty reply", out)

    def test_crash_fails(self):
        ok, out = self.chat(STUB_BAD_TURN="3", STUB_BAD_TEXT="boom", STUB_BAD_EXIT="1")
        self.assertFalse(ok)
        self.assertIn("status 1", out)


class PiConfigTests(Tmp):
    def test_writes_a_local_only_config(self):
        steps.pi_config(self.tmp / "agent", "http://127.0.0.1:8080/v1", "ornith-1.0-9b", 65536)
        models = json.loads((self.tmp / "agent/models.json").read_text())
        provider = models["providers"]["kyber-local"]
        self.assertEqual(provider["baseUrl"], "http://127.0.0.1:8080/v1")
        self.assertEqual(provider["models"], [{"id": "ornith-1.0-9b", "contextWindow": 65536}])
        settings = json.loads((self.tmp / "agent/settings.json").read_text())
        self.assertEqual((settings["defaultProvider"], settings["defaultModel"]), ("kyber-local", "ornith-1.0-9b"))


class PluginTests(Tmp):
    def tarball(self):
        data = io.BytesIO()
        with tarfile.open(fileobj=data, mode="w:gz") as tar:
            info = tarfile.TarInfo("docker-mcp")
            info.size, info.mode = 6, 0o755
            tar.addfile(info, io.BytesIO(b"plugin"))
        path = self.tmp / "docker-mcp.tar.gz"
        path.write_bytes(data.getvalue())
        return path

    def test_installs_the_plugin_when_the_checksum_matches(self):
        src = self.tarball()
        digest = hashlib.sha256(src.read_bytes()).hexdigest()
        steps.install_plugin(src.as_uri(), digest, self.tmp / "plugins")
        dst = self.tmp / "plugins/docker-mcp"
        self.assertEqual(dst.read_bytes(), b"plugin")
        self.assertTrue(dst.stat().st_mode & 0o100)

    def test_wrong_checksum_installs_nothing(self):
        with self.assertRaisesRegex(steps.StepError, "checksum"):
            steps.install_plugin(self.tarball().as_uri(), "0" * 64, self.tmp / "plugins")
        self.assertFalse((self.tmp / "plugins/docker-mcp").exists())


if __name__ == "__main__":
    unittest.main()
