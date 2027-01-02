"""Tests for scripts/kyber-up.sh, run against stub hermes, llama-server and cargo. Offline."""
import json
import os
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import textwrap
import time
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
MODEL = "hf://unsloth/Ornith-1.0-9B-GGUF/Ornith-1.0-9B-UD-IQ3_XXS.gguf"
ORNITH_FILE = "Ornith-1.0-9B-UD-IQ3_XXS.gguf"
INKLING_FILE = "Inkling-2-Mini-UD-Q3_K_XL.gguf"
MARLIN_FILE = "Marlin-4B-Q4_K_M.gguf"

# A llama-server that answers just enough for the script and the preflight.
LLAMA = """
import json, os, sys, time, http.server
args = sys.argv[1:]
if args == ["--version"]:
    print(os.environ.get("STUB_VERSION", "version: 1.2.0 (build 13368, commit abc1234)"), file=sys.stderr)
    sys.exit(0)
def opt(name): return args[args.index(name) + 1]
with open(os.environ["STUB_STARTS"], "a") as f: f.write("start\\n")
with open(os.environ["STUB_STARTS"] + ".args", "w") as f: json.dump(args, f)
time.sleep(float(os.environ.get("STUB_LOAD_SECONDS", "0")))
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def out(self, o):
        b = json.dumps(o).encode()
        self.send_response(200); self.send_header("Content-Length", str(len(b))); self.end_headers()
        self.wfile.write(b)
    def do_GET(self):
        if self.path == "/props": return self.out({"default_generation_settings": {"n_ctx": 65536}})
        self.out({"data": [{"id": os.environ.get("STUB_MODEL_ID") or opt("--alias")}]})
    def do_POST(self):
        self.rfile.read(int(self.headers["Content-Length"]))
        self.out({"choices": [{"message": {"tool_calls": [{"function": {"name": "get_weather"}}]}}],
                  "timings": {"predicted_per_second": 10}})
http.server.HTTPServer(("127.0.0.1", int(opt("--port"))), H).serve_forever()
"""

HERMES = """
import json, os, sys
a = " ".join(sys.argv[1:])
if os.environ.get("STUB_HLOG"):
    with open(os.environ["STUB_HLOG"], "a") as f: f.write(a + "\\n")
if "config get model.base_url" in a:
    lab = os.environ.get("STUB_LAB_URL") if "-p kyber-lab " in a else None
    print(lab or os.environ.get("STUB_BASE_URL", ""))
elif "sessions export" in a:
    sid = sys.argv[sys.argv.index("--session-id") + 1]
    with open(sys.argv[sys.argv.index("export") + 1], "w") as f:
        msgs = [{"role": "assistant", "content": "", "finish_reason": "stop"}]
        if sid == "sess-paper":
            call = {"function": {"name": "mcp__kyber__browser_navigate", "arguments": "{}"}}
            msgs = [{"role": "assistant", "content": "", "tool_calls": [call]}] + msgs
        json.dump({"id": sid, "messages": msgs}, f)
elif "mcp test" in a: print(os.environ.get("STUB_MCP_TEST", "Connected (9ms)"))
elif "add_paper" in a:
    open(os.environ["STUB_FILED"], "w").close() if not os.environ.get("STUB_NO_FILE") else None
    print("filed"); print("\\nsession_id: sess-paper", file=sys.stderr)
elif "page title" in a:
    print(os.environ.get("STUB_TITLE_ANSWER", "[1707.02342] Information Theoretic MPC"))
    print("\\nsession_id: sess-paper", file=sys.stderr)
elif "largest" in a:
    print(os.environ.get("STUB_FILE_ANSWER", "big-one.log"))
    print("\\nsession_id: sess-41", file=sys.stderr)
elif "uname" in a:
    print(os.environ.get("STUB_KERNEL_ANSWER", os.uname().release))
    print("\\nsession_id: sess-42", file=sys.stderr)
    sys.exit(int(os.environ.get("STUB_KERNEL_EXIT", "0")))
elif " chat " in f" {a} ":
    print(os.environ.get("STUB_CHAT_ANSWER", "ok"))
    print("\\nsession_id: sess-chat", file=sys.stderr)
"""

CARGO = """
print("PASS  structured tool calls 5/5")
print("\\nReady for Hermes.")
"""

# Fakes the one download (the drafter) and hands every other request to the real curl.
CURL = """
import os, sys
a = sys.argv[1:]
url = next((x for x in a if x.startswith("https://huggingface.co/")), None)
if url is None: os.execv(os.environ["REAL_CURL"], ["curl"] + a)
with open(os.environ["STUB_DOWNLOADS"], "a") as f: f.write(url + "\\n")
with open(a[a.index("-o") + 1], "w") as f: f.write("drafter")
sys.exit(int(os.environ.get("STUB_DOWNLOAD_EXIT", "0")))
"""

# `hf download REPO FILE --local-dir DIR` leaves the file at DIR/FILE.
HF = """
import os, sys
a = sys.argv[1:]
with open(os.environ["STUB_HF"], "a") as f: f.write(" ".join(a) + "\\n")
if int(os.environ.get("STUB_HF_EXIT", "0")): sys.exit(1)
d = a[a.index("--local-dir") + 1]
os.makedirs(d, exist_ok=True)
with open(os.path.join(d, a[2]), "w") as f: f.write("weights")
"""

# `systemctl --user ...`: the units named in STUB_ACTIVE are running; every call is recorded.
SYSTEMCTL = """
import os, sys
a = sys.argv[1:]
with open(os.environ["STUB_SYSTEMCTL"], "a") as f: f.write(" ".join(a) + "\\n")
if "is-active" in a: sys.exit(0 if a[-1] in os.environ.get("STUB_ACTIVE", "").split() else 3)
"""


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class KyberUpTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.root = self.tmp / "repo"
        shutil.copytree(REPO / "scripts", self.root / "scripts", ignore=shutil.ignore_patterns("tests"))
        shutil.copytree(REPO / "hermes", self.root / "hermes", ignore=shutil.ignore_patterns("target"))
        (self.root / "docs").mkdir()
        self.log = self.root / "docs" / "model-log.md"
        self.log.write_text("| Date | Model |\n|---|---|\n")
        bin_dir = self.tmp / "bin"
        bin_dir.mkdir()
        for name, body in (("llama-server", LLAMA), ("hermes", HERMES), ("cargo", CARGO), ("curl", CURL), ("hf", HF),
                           ("systemctl", SYSTEMCTL)):
            p = bin_dir / name
            p.write_text(f"#!{sys.executable}\n{textwrap.dedent(body)}")
            p.chmod(0o755)
        self.port = free_port()
        self.starts = self.tmp / "starts"
        self.downloads = self.tmp / "downloads"
        self.hf = self.tmp / "hf-calls"
        self.models = self.tmp / "models"
        self.env = dict(os.environ, PATH=f"{bin_dir}{os.pathsep}{os.environ['PATH']}",
                        HOME=str(self.tmp), XDG_STATE_HOME=str(self.tmp / "state"),
                        KYBER_PORT=str(self.port), STUB_STARTS=str(self.starts),
                        REAL_CURL=shutil.which("curl"), STUB_SYSTEMCTL=str(self.tmp / "systemctl-calls"), STUB_ACTIVE="", STUB_DOWNLOADS=str(self.downloads), STUB_HF=str(self.hf),
                        no_proxy="127.0.0.1,localhost", NO_PROXY="127.0.0.1,localhost")
        for k in ("KYBER_MODEL", "KYBER_ALIAS", "KYBER_PROFILE", "KYBER_DSPARK", "KYBER_MODELS", "LLAMA_SERVER"):
            self.env.pop(k, None)
        self.addCleanup(self.kill_servers)

    def kill_servers(self):
        subprocess.run(["pkill", "-f", f"llama-server .*--port {self.port}"], check=False)

    def up(self, cmd="desktop", **env):
        return subprocess.run(["bash", str(self.root / "scripts" / "kyber-up.sh"), cmd], text=True,
                              capture_output=True, env=dict(self.env, **env), timeout=90)

    def rows(self):
        return [l for l in self.log.read_text().splitlines() if "kyber-up.sh" in l]

    def test_inkling_by_name_serves_with_its_own_settings(self):
        r = self.up(KYBER_MODEL="inkling")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        args = json.loads(Path(f"{self.starts}.args").read_text())
        opt = lambda name: args[args.index(name) + 1]
        self.assertEqual((opt("-m"), opt("--alias")), (str(self.models / INKLING_FILE), "inkling-2-mini"))
        self.assertEqual(json.loads(opt("--chat-template-kwargs")), {"reasoning_effort": "none"})
        self.assertEqual((opt("--temp"), opt("--top-p"), opt("--top-k")), ("1.0", "1.0", "0"))
        self.assertNotIn("--presence-penalty", args)
        # Experts stay in system RAM; op offload would put a ~7 GB buffer on the card.
        self.assertIn("--cpu-moe", args)
        self.assertIn("--no-op-offload", args)
        self.assertNotIn("--spec-type", args)
        self.assertFalse(self.downloads.exists())

    def started_with(self, **env):
        r = self.up(**env)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        return json.loads(Path(f"{self.starts}.args").read_text())

    def assert_ornith_settings(self, args):
        opt = lambda name: args[args.index(name) + 1]
        self.assertEqual(opt("--alias"), "ornith-1.0-9b")
        self.assertEqual((opt("--temp"), opt("--top-p"), opt("--top-k")), ("0.6", "0.95", "20"))
        self.assertEqual((opt("-ctk"), opt("-ctv"), opt("-c")), ("q8_0", "q8_0", "65536"))
        # llama.cpp picks how many layers fit on the card; Inkling's placement flags don't apply.
        for flag in ("-ngl", "--cpu-moe", "--no-op-offload", "--chat-template-kwargs"):
            self.assertNotIn(flag, args)

    def test_ornith_is_the_default(self):
        args = self.started_with()
        self.assertEqual(args[args.index("-m") + 1], str(self.models / ORNITH_FILE))
        self.assertNotIn("-hf", args)
        self.assert_ornith_settings(args)

    def test_ornith_by_name(self):
        args = self.started_with(KYBER_MODEL="ornith")
        self.assertEqual(args[args.index("-m") + 1], str(self.models / ORNITH_FILE))
        self.assert_ornith_settings(args)

    def test_ornith_from_a_downloaded_file(self):
        path = str(self.tmp / "Ornith-1.0-9B-UD-Q4_K_XL.gguf")
        args = self.started_with(KYBER_MODEL=path)
        self.assertEqual(args[args.index("-m") + 1], path)
        self.assert_ornith_settings(args)

    def hf_calls(self):
        return self.hf.read_text().splitlines() if self.hf.exists() else []

    def test_marlin_by_name_is_fetched_and_served_with_its_own_settings(self):
        args = self.started_with(KYBER_MODEL="marlin")
        opt = lambda name: args[args.index(name) + 1]
        self.assertEqual(self.hf_calls(), [
            f"download SimeronAI/Marlin-4B {MARLIN_FILE} --local-dir {self.models}"])
        self.assertEqual((opt("-m"), opt("--alias")), (str(self.models / MARLIN_FILE), "marlin-4b"))
        self.assertEqual((opt("--temp"), opt("--reasoning-format"), opt("--reasoning-budget")),
                         ("0", "deepseek", "512"))
        self.assertEqual((opt("-ctk"), opt("-ctv"), opt("-c")), ("q8_0", "q8_0", "65536"))

    def test_marlin_warns_that_its_tool_calls_fail(self):
        r = self.up(KYBER_MODEL="marlin")
        self.assertIn("often fails to call tools", r.stdout)
        r = self.up("stop")
        r = self.up()
        self.assertNotIn("often fails to call tools", r.stdout)

    def test_marlin_stops_on_a_llama_cpp_build_that_is_too_old(self):
        # Both ways llama-server prints its build number.
        for version in ("version: 12774 (abc1234)", "version: 1.1.0 (build 12774, commit abc1234)"):
            with self.subTest(version):
                r = self.up(KYBER_MODEL="marlin", STUB_VERSION=version)
                self.assertNotEqual(r.returncode, 0, r.stdout)
                self.assertIn("13368", r.stderr)
                self.assertIn("12774", r.stderr)
                self.assertFalse(self.starts.exists())
                self.assertEqual(self.hf_calls(), [])

    def test_marlin_warns_and_goes_on_when_the_build_cannot_be_read(self):
        r = self.up(KYBER_MODEL="marlin", STUB_VERSION="something else")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("13368", r.stdout)

    def test_marlin_does_not_trust_the_build_number_of_a_shallow_clone(self):
        # llama.cpp counts commits for its build number, so a --depth 1 clone calls itself 1.
        r = self.up(KYBER_MODEL="marlin", STUB_VERSION="version: 1 (abc1234)")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("13368", r.stdout)

    def test_the_build_floor_is_only_for_marlin(self):
        self.started_with(STUB_VERSION="version: 12774 (abc1234)")

    def test_model_is_fetched_with_hf_download(self):
        self.started_with()
        self.assertEqual(self.hf_calls(), [
            f"download unsloth/Ornith-1.0-9B-GGUF {ORNITH_FILE} --local-dir {self.models}"])

    def test_downloaded_model_needs_no_hf(self):
        self.models.mkdir()
        (self.models / ORNITH_FILE).write_text("weights")
        (self.tmp / "bin" / "hf").unlink()
        self.started_with(PATH=f"{self.tmp / 'bin'}:/usr/bin:/bin")
        self.assertEqual(self.hf_calls(), [])

    def test_missing_hf_says_what_to_install(self):
        (self.tmp / "bin" / "hf").unlink()
        r = self.up(PATH=f"{self.tmp / 'bin'}:/usr/bin:/bin")
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertIn("pipx install huggingface_hub", r.stderr)
        self.assertFalse(self.starts.exists())

    def test_failed_model_download_starts_nothing(self):
        r = self.up(STUB_HF_EXIT="1")
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertIn("couldn't download", r.stderr)
        self.assertFalse(self.starts.exists())

    def test_any_hf_url_and_models_folder(self):
        other = self.tmp / "elsewhere"
        args = self.started_with(KYBER_MODEL="hf://someone/repo/Tiny-Q4.gguf", KYBER_MODELS=str(other),
                                 KYBER_ALIAS="tiny")
        self.assertEqual(args[args.index("-m") + 1], str(other / "Tiny-Q4.gguf"))
        self.assertEqual(self.hf_calls(), [f"download someone/repo Tiny-Q4.gguf --local-dir {other}"])

    def systemctl_calls(self):
        log = self.tmp / "systemctl-calls"
        return log.read_text().splitlines() if log.exists() else []

    # What kyber-llama.service runs: the same server, in the foreground.
    def test_serve_runs_the_model_server_in_the_foreground(self):
        server = subprocess.Popen(["bash", str(self.root / "scripts" / "kyber-up.sh"), "serve"], env=self.env,
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        self.addCleanup(server.communicate)
        self.addCleanup(server.kill)
        args_file = Path(f"{self.starts}.args")
        for _ in range(100):
            if args_file.exists() or server.poll() is not None:
                break
            time.sleep(0.1)
        self.assertIsNone(server.poll(), "serve must stay in the foreground")
        self.assert_ornith_settings(json.loads(args_file.read_text()))
        self.assertFalse((self.tmp / "state" / "kyber" / "llama-server.pid").exists())

    def test_desktop_waits_for_the_service_instead_of_starting_a_second_server(self):
        later = subprocess.Popen(["sh", "-c", 'sleep 2; exec "$0" --alias ornith-1.0-9b --port "$1"',
                                  str(self.tmp / "bin" / "llama-server"), str(self.port)], env=self.env)
        self.addCleanup(later.wait)
        self.addCleanup(later.kill)
        r = self.up(STUB_ACTIVE="kyber-llama.service")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(len(self.starts.read_text().split()), 1, "only the service's server")

    def test_stop_stops_the_services(self):
        r = self.up("stop", STUB_ACTIVE="kyber-llama.service kyber-mcp-gateway.service")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("--user stop kyber-llama.service", self.systemctl_calls())
        self.assertIn("--user stop kyber-mcp-gateway.service", self.systemctl_calls())

    def test_matrix_step_restarts_a_running_hermes_service(self):
        r = self.matrix(STUB_ACTIVE="hermes-gateway.service")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("--user restart hermes-gateway.service", self.systemctl_calls())
        self.assertNotIn("hermes gateway run", r.stdout)

    def test_dspark_is_refused_for_ornith(self):
        r = self.up(KYBER_MODEL="ornith", KYBER_DSPARK="1")
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertIn("Inkling 2 Mini only", r.stderr)
        self.assertFalse(self.starts.exists())

    def matrix(self, **env):
        gateway = self.root / "gateway"
        gateway.mkdir()
        (gateway / "setup-homeserver.sh").write_text("#!/bin/sh\n")
        (gateway / "setup-homeserver.sh").chmod(0o755)
        (gateway / "kyber_matrix.py").write_text(
            "import os, sys\nsys.exit(int(os.environ.get('STUB_CHECK_EXIT', '0')) if sys.argv[1] == 'check' else 0)\n")
        for name in ("docker", "tailscale"):
            p = self.tmp / "bin" / name
            p.write_text("#!/bin/sh\n")
            p.chmod(0o755)
        return self.up("matrix", **env)

    def test_matrix_step_is_done_when_the_server_checks_out(self):
        r = self.matrix()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("Step 2 done", r.stdout)

    def test_matrix_step_is_not_done_when_a_url_fails(self):
        r = self.matrix(STUB_CHECK_EXIT="1")
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertNotIn("Step 2 done", r.stdout)
        self.assertIn("phone", r.stderr)

    def test_usage_shows_the_whole_header(self):
        r = self.up("help")
        self.assertIn("only for that model", r.stdout)
        self.assertIn("4.2 GB file", r.stdout)
        self.assertIn("KYBER_MODELS", r.stdout)
        self.assertIn("KYBER_MODEL=inkling", r.stdout)
        self.assertIn("KYBER_MODEL=marlin", r.stdout)
        self.assertNotIn("set -euo", r.stdout)

    def test_dspark_adds_the_drafter(self):
        r = self.up(KYBER_MODEL="inkling", KYBER_DSPARK="1")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        args = json.loads(Path(f"{self.starts}.args").read_text())
        opt = lambda name: args[args.index(name) + 1]
        self.assertEqual((opt("--spec-type"), opt("--spec-draft-n-max"), opt("-ngld")), ("draft-dspark", "3", "99"))
        drafter = Path(opt("-md"))
        self.assertEqual((drafter.name, drafter.read_text()), ("dspark-Inkling-2-Mini-Q8_0.gguf", "drafter"))
        self.assertEqual(self.downloads.read_text().split(), [
            "https://huggingface.co/unsloth/Inkling-2-Mini-GGUF/resolve/main/dspark-Inkling-2-Mini-Q8_0.gguf"])
        self.assertIn("+dspark", self.rows()[0])

    def test_dspark_drafter_is_downloaded_once(self):
        self.up(KYBER_MODEL="inkling", KYBER_DSPARK="1")
        self.up("stop")
        r = self.up(KYBER_MODEL="inkling", KYBER_DSPARK="1")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(len(self.downloads.read_text().split()), 1)

    def test_failed_drafter_download_starts_nothing(self):
        r = self.up(KYBER_MODEL="inkling", KYBER_DSPARK="1", STUB_DOWNLOAD_EXIT="22")
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertIn("drafter", r.stderr)
        self.assertFalse(self.starts.exists())
        # The half file isn't taken for a finished one on the next run.
        self.assertEqual(self.up(KYBER_MODEL="inkling", KYBER_DSPARK="1").returncode, 0)
        self.assertEqual(len(self.downloads.read_text().split()), 2)

    def test_turning_dspark_on_while_ours_is_running_stops_the_run(self):
        self.assertEqual(self.up(KYBER_MODEL="inkling").returncode, 0)
        r = self.up(KYBER_MODEL="inkling", KYBER_DSPARK="1")
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertIn("already running", r.stderr)

    def test_all_passing_run_succeeds(self):
        r = self.up()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("Step 1 done", r.stdout)
        self.assertIn("file: pass, terminal: pass", self.rows()[0])

    def test_wrong_file_named_as_largest_fails(self):
        r = self.up(STUB_FILE_ANSWER="notes.txt, big-one.log, data.csv. The largest is notes.txt.")
        self.assertIn("file: fail", self.rows()[0], r.stdout)

    def test_failed_smoke_test_is_not_done(self):
        r = self.up(STUB_KERNEL_ANSWER="I could not run it.")
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertNotIn("Step 1 done", r.stdout)
        self.assertIn("terminal: fail", self.rows()[0])

    def test_failed_smoke_test_exports_the_session_and_says_why(self):
        r = self.up(STUB_KERNEL_ANSWER="")
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertIn("no tool call and no reply", r.stdout)
        saved = self.tmp / "state" / "kyber" / "smoke-terminal.jsonl"
        self.assertEqual(json.loads(saved.read_text())["id"], "sess-42")
        self.assertIn(str(saved), r.stdout)

    def test_smoke_test_timeout_is_reported_as_one(self):
        r = self.up(STUB_KERNEL_ANSWER="", STUB_KERNEL_EXIT="124")
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertIn("timed out after", r.stdout)

    def test_rerun_replaces_todays_row(self):
        self.up(STUB_KERNEL_ANSWER="no")
        self.up()
        self.assertEqual(len(self.rows()), 1)
        self.assertIn("terminal: pass", self.rows()[0])

    def test_someone_elses_model_on_the_port_stops_the_run(self):
        server = subprocess.Popen([str(self.tmp / "bin" / "llama-server"), "--alias", "other-model",
                                   "--port", str(self.port)], env=self.env)
        self.addCleanup(server.wait)
        self.addCleanup(server.kill)
        time.sleep(1)
        r = self.up()
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertIn("other-model", r.stdout + r.stderr)
        self.assertEqual(self.rows(), [])

    def test_changed_model_while_ours_is_running_stops_the_run(self):
        self.assertEqual(self.up().returncode, 0)
        r = self.up(KYBER_MODEL="someone/else:Q4")
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertIn(MODEL, r.stdout + r.stderr)

    def test_stop_leaves_an_unrelated_process_with_a_stale_pid(self):
        other = subprocess.Popen(["sleep", "60"])
        self.addCleanup(other.wait)
        self.addCleanup(other.kill)
        state = self.tmp / "state" / "kyber"
        state.mkdir(parents=True)
        (state / "llama-server.pid").write_text(str(other.pid))
        self.up("stop")
        time.sleep(0.5)
        self.assertIsNone(other.poll(), "stop killed a process it didn't start")

    def test_stop_stops_our_server(self):
        self.assertEqual(self.up().returncode, 0)
        r = self.up("stop")
        self.assertIn("stopped llama-server", r.stdout)

    def test_rerun_while_the_model_loads_does_not_start_a_second_server(self):
        env = dict(self.env, STUB_LOAD_SECONDS="6")
        first = subprocess.Popen(["bash", str(self.root / "scripts" / "kyber-up.sh"), "desktop"], env=env,
                                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
        for _ in range(50):
            if self.starts.exists():
                break
            time.sleep(0.1)
        os.killpg(first.pid, signal.SIGINT)  # Ctrl-C during the download
        first.wait()
        r = self.up()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(self.starts.read_text().count("start"), 1)

    def hermes_calls(self):
        log = self.tmp / "hermes-calls"
        return log.read_text().splitlines() if log.exists() else []

    def test_desktop_runs_a_ten_turn_chat(self):
        r = self.up(STUB_HLOG=str(self.tmp / "hermes-calls"))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("10/10 turns", r.stdout)
        self.assertEqual(sum("--resume sess-chat" in c for c in self.hermes_calls()), 9)
        self.assertIn("10-turn: pass", self.rows()[0])

    def test_failed_chat_is_not_done(self):
        r = self.up(STUB_CHAT_ANSWER="")
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertNotIn("Step 1 done", r.stdout)
        self.assertIn("10-turn: fail", self.rows()[0])

    def test_smoke_tests_show_their_model_calls(self):
        r = self.up()
        self.assertIn("file tool: 1 model calls, 0 tool calls", r.stdout)
        self.assertTrue((self.tmp / "state/kyber/smoke-terminal.jsonl").exists())

    def test_trace_prints_a_saved_session(self):
        self.up()
        r = self.up("trace")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("smoke-file.jsonl", r.stdout)
        self.assertIn("1 model calls, 0 tool calls", r.stdout)

    def test_agent_pointed_at_the_endpoint_proxy_is_left_alone(self):
        r = self.up(STUB_HLOG=str(self.tmp / "hermes-calls"), STUB_BASE_URL="http://127.0.0.1:8090/v1")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertFalse([c for c in self.hermes_calls() if "config set model." in c])
        self.assertIn("8090", r.stdout)

    def test_agent_otherwise_points_at_this_server_without_tool_search(self):
        self.up(STUB_HLOG=str(self.tmp / "hermes-calls"))
        calls = self.hermes_calls()
        self.assertIn(f"-p kyber-lab config set model.base_url http://127.0.0.1:{self.port}/v1", calls)
        self.assertIn("-p kyber-lab config set tools.tool_search.enabled off", calls)


# kyber-mcp: renders a run.sh that starts a stand-in gateway, and "keys" writes the tokens.
KYBER_MCP = """
import json, os, sys
a = sys.argv[1:]
with open(os.environ["STUB_TOOLS"], "a") as f: f.write("kyber-mcp " + " ".join(a) + "\\n")
repo = os.environ["STUB_REPO"]
port = os.environ["STUB_MCP_PORT"]
if "keys" in a:
    path = os.environ["KYBER_MCP_TOKENS"]
    json.dump({"kyber-lab": "good", "kyber-scout": "good"}, open(path, "w"))
elif "hermes-env" not in a:
    out = os.path.join(repo, "mcp/out/docker")
    os.makedirs(out, exist_ok=True)
    open(os.path.join(out, "setup.sh"), "w").write("#!/bin/sh\\n")
    run = "#!/bin/sh\\n"
    for name in ("kyber-lab", "kyber-scout"):
        run += f"# --profile {name} --port {port}\\n"
    run += f'exec {sys.executable} {os.environ["STUB_GATEWAY"]} {port}\\n'
    open(os.path.join(out, "run.sh"), "w").write(run)
    for f in ("setup.sh", "run.sh"): os.chmod(os.path.join(out, f), 0o755)
"""

KYBER_BOTS = """
import os, sys
with open(os.environ["STUB_TOOLS"], "a") as f: f.write("kyber-bots " + " ".join(sys.argv[1:]) + "\\n")
"""

DOCKER = """
import os, sys
with open(os.environ["STUB_TOOLS"], "a") as f: f.write("docker " + " ".join(sys.argv[1:]) + "\\n")
"""

GATEWAY = """
import json, os, sys, http.server
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        name = req.get("params", {}).get("name")
        text, bad = "", False
        if name == "browser_navigate":
            text = "- Page Title: " + os.environ.get("STUB_PAGE", "[1707.02342] Information Theoretic MPC")
        if name == "get_paper":
            bad = not os.path.exists(os.environ["STUB_FILED"])
            text = '{"title": "Information Theoretic MPC"}'
        result = {"content": [{"type": "text", "text": text}], "isError": bad}
        body = json.dumps({"jsonrpc": "2.0", "id": req.get("id"), "result": result}).encode()
        self.send_response(200); self.send_header("Content-Length", str(len(body))); self.end_headers()
        self.wfile.write(body)
http.server.HTTPServer(("127.0.0.1", int(sys.argv[1])), H).serve_forever()
"""


class StepTests(KyberUpTests):
    """`mcp`, `scout` and `pi`, on a machine where step 1 is done."""

    def setUp(self):
        super().setUp()
        for name, body in (("kyber-mcp", KYBER_MCP), ("kyber-bots", KYBER_BOTS), ("docker", DOCKER)):
            p = self.tmp / "bin" / name
            p.write_text(f"#!{sys.executable}\n{textwrap.dedent(body)}")
            p.chmod(0o755)
        gateway = self.tmp / "gateway.py"
        gateway.write_text(GATEWAY)
        (self.tmp / ".hermes/profiles/kyber-lab").mkdir(parents=True)
        self.tools = self.tmp / "tools"
        self.filed = self.tmp / "filed"
        self.env.update(STUB_TOOLS=str(self.tools), STUB_REPO=str(self.root), STUB_MCP_PORT=str(free_port()),
                        STUB_GATEWAY=str(gateway), STUB_FILED=str(self.filed),
                        STUB_HLOG=str(self.tmp / "hermes-calls"),
                        KYBER_MCP=str(self.tmp / "bin/kyber-mcp"), KYBER_BOTS=str(self.tmp / "bin/kyber-bots"),
                        KYBER_MCP_TOKENS=str(self.tmp / "tokens.json"), HERMES_HOME=str(self.tmp / ".hermes"),
                        KYBER_MATRIX_SECRETS=str(self.tmp / "matrix"))
        self.addCleanup(self.up, "stop")

    def tool_calls(self):
        return self.tools.read_text().splitlines() if self.tools.exists() else []

    def started(self):
        r = self.up()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def mcp(self, **env):
        self.started()
        return self.up("mcp", **env)

    def test_mcp_sets_up_the_gateway_and_lab_opens_the_page(self):
        r = self.mcp()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("Step 3 done", r.stdout)
        self.assertIn("Information Theoretic MPC", r.stdout)
        calls = self.tool_calls()
        self.assertIn(f"docker compose -f {self.root}/mcp/compose.yaml up -d --build playwright papers", calls)
        self.assertIn("kyber-bots apply lab", calls)
        self.assertTrue([c for c in calls if c.startswith("kyber-mcp") and "hermes-env" in c])

    # A running Hermes gateway keeps the config it started with, so new tools never appear in it.
    def test_mcp_and_scout_stop_a_running_hermes_gateway_after_configuring(self):
        self.assertEqual(self.mcp().returncode, 0)
        calls = self.tmp / "hermes-calls"
        after = lambda text: calls.read_text().split("config set " + text, 1)[1]
        self.assertIn("gateway stop", after("tools.tool_search.enabled off"))
        calls.write_text("")
        self.up("scout")
        self.assertIn("gateway stop", calls.read_text().split("tools disable --platform cron", 1)[1])

    # With the services installed, `gateway stop` would leave the bots down until a reboot.
    def test_mcp_restarts_the_services_instead_of_stopping_them(self):
        self.started()
        # The "service" gateway: already listening, as systemd would have it.
        gateway = subprocess.Popen([sys.executable, self.env["STUB_GATEWAY"], self.env["STUB_MCP_PORT"]], env=self.env)
        self.addCleanup(gateway.wait)
        self.addCleanup(gateway.kill)
        r = self.up("mcp", STUB_ACTIVE="kyber-mcp-gateway.service hermes-gateway.service",
                    STUB_HLOG=str(self.tmp / "hermes-calls"))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        calls = self.systemctl_calls()
        self.assertIn("--user restart kyber-mcp-gateway.service", calls)
        self.assertIn("--user restart hermes-gateway.service", calls)
        self.assertNotIn("gateway stop", (self.tmp / "hermes-calls").read_text())

    # On a busy machine the gateway isn't in its own process group yet when it's first checked.
    def test_mcp_waits_for_a_gateway_that_is_slow_to_start(self):
        setsid = self.tmp / "bin" / "setsid"
        setsid.write_text(f'#!/bin/sh\nsleep 2\nexec {shutil.which("setsid")} "$@"\n')
        setsid.chmod(0o755)
        r = self.mcp()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def test_mcp_needs_step_1_first(self):
        r = self.up("mcp")
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertIn("desktop", r.stderr)
        self.assertEqual(self.tool_calls(), [])

    def test_mcp_fails_when_the_browser_opens_something_else(self):
        r = self.mcp(STUB_PAGE="Article not found")
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertNotIn("Step 3 done", r.stdout)

    def test_mcp_names_the_missing_hermes_package(self):
        r = self.mcp(STUB_MCP_TEST="requires the 'mcp' Python SDK, but it is not installed")
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertIn("hermes pm install --extra mcp", r.stderr)

    def test_mcp_fails_when_lab_answers_without_the_title(self):
        r = self.mcp(STUB_TITLE_ANSWER="I cannot browse.")
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertNotIn("Step 3 done", r.stdout)

    def with_matrix(self):
        (self.root / "gateway").mkdir()
        (self.root / "gateway/kyber_matrix.py").write_text(
            "import os, sys\nopen(os.environ['STUB_TOOLS'], 'a').write('matrix ' + ' '.join(sys.argv[1:]) + '\\n')\n")
        (self.tmp / "matrix").mkdir()
        (self.tmp / "matrix/filip.json").write_text("{}")

    def test_scout_without_matrix_accounts_files_but_is_not_done(self):
        self.assertEqual(self.mcp().returncode, 0)
        r = self.up("scout")
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertIn("filed: Information Theoretic MPC", r.stdout)
        self.assertIn("kyber-up.sh matrix", r.stdout)

    def test_scout_files_a_paper(self):
        self.assertEqual(self.mcp().returncode, 0)
        self.with_matrix()
        r = self.up("scout")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("filed: Information Theoretic MPC", r.stdout)
        self.assertIn("kyber-bots apply scout", self.tool_calls())
        calls = self.tmp / "hermes-calls"
        self.assertIn("-p scout config set model.default ornith-1.0-9b", calls.read_text())
        # No shell or file access for the bot that reads web pages.
        self.assertIn("-p scout tools disable --platform matrix terminal code_execution file", calls.read_text())
        self.assertIn("matrix hermes-env scout", self.tool_calls())

    # With fixed names set up (kyber-lab on the proxy), a new Scout must not go round them.
    def test_scout_follows_lab_onto_the_fixed_names(self):
        self.assertEqual(self.mcp().returncode, 0)
        self.with_matrix()
        r = self.up("scout", STUB_LAB_URL="http://127.0.0.1:8090/v1")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        calls = (self.tmp / "hermes-calls").read_text()
        self.assertIn("-p scout config set model.base_url http://127.0.0.1:8090/v1", calls)
        self.assertIn("-p scout config set model.default kyber-daily", calls)

    def test_scout_is_not_done_when_nothing_was_stored(self):
        self.assertEqual(self.mcp().returncode, 0)
        r = self.up("scout", STUB_NO_FILE="1")
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertIn("isn't in the store", r.stderr)

    def test_scout_needs_step_3_first(self):
        self.started()
        r = self.up("scout")
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertIn("kyber-up.sh mcp", r.stderr)

    def test_stop_stops_the_gateway(self):
        self.assertEqual(self.mcp().returncode, 0)
        r = self.up("stop")
        self.assertIn("stopped the MCP gateway", r.stdout)


# The task runner: `check` is shut until the file STUB_GATE exists.
KYBER_TASK = """
import json, os, sys
from pathlib import Path
a = sys.argv[1:]
with open(os.environ["STUB_TOOLS"], "a") as f: f.write("kyber-task " + " ".join(a) + "\\n")
state = Path(os.environ["KYBER_TASKS_DIR"]) / "task-smoke1/state.json"
stages = ["01_brief", "02_scaffold", "03_impl", "04_quiz", "05_merge", "done"]
if a[0] == "new":
    state.parent.mkdir(parents=True)
    state.write_text(json.dumps({"stage": stages[0]}))
    sys.exit(0)
now = json.loads(state.read_text())["stage"]
gate = Path(os.environ["STUB_GATE"])
if a[0] == "check":
    if gate.exists(): sys.exit(0)
    print(f"gate for {now} is shut:\\n  - tick: Every touched path is classified"); sys.exit(1)
if a[0] == "advance":
    gate.unlink()
    state.write_text(json.dumps({"stage": stages[stages.index(now) + 1]}))
if a[0] == "pi":
    with open(os.environ["STUB_TOOLS"], "a") as f: f.write("pi-dir " + os.environ["PI_CODING_AGENT_DIR"] + "\\n")
    sys.exit(int(os.environ.get("STUB_PI_EXIT", "0")))
"""


class PiTests(KyberUpTests):
    def setUp(self):
        super().setUp()
        for name, body in (("kyber-task", KYBER_TASK), ("pi", "pass"), ("node", "print('v22.24.0')")):
            p = self.tmp / "bin" / name
            p.write_text(f"#!{sys.executable}\n{textwrap.dedent(body)}")
            p.chmod(0o755)
        self.tools = self.tmp / "tools"
        self.gate = self.tmp / "gate"
        self.env.update(STUB_TOOLS=str(self.tools), STUB_GATE=str(self.gate),
                        KYBER_TASK=str(self.tmp / "bin/kyber-task"), KYBER_TASKS_DIR=str(self.tmp / "tasks"),
                        KYBER_PI_SMOKE_REPO=str(self.tmp / "smoke-repo"))

    def pi(self, *args, **env):
        if not self.starts.exists():
            self.assertEqual(self.up().returncode, 0)
        return subprocess.run(["bash", str(self.root / "scripts/kyber-up.sh"), "pi", *args], text=True,
                              capture_output=True, env=dict(self.env, **env), timeout=90)

    def task_calls(self):
        return [l for l in self.tools.read_text().splitlines() if l.startswith("kyber-task ")]

    def pi_runs(self):
        return sum(l.startswith("kyber-task pi ") for l in self.task_calls())

    def test_first_run_makes_a_repo_and_a_task_and_runs_the_first_stage(self):
        r = self.pi()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        repo = self.tmp / "smoke-repo"
        self.assertTrue((repo / "zones.yaml").exists())
        log = subprocess.run(["git", "-C", str(repo), "log", "--oneline"], capture_output=True, text=True)
        self.assertEqual(len(log.stdout.splitlines()), 1)
        self.assertTrue(self.task_calls()[0].startswith("kyber-task new smoke1 "))
        self.assertEqual(self.pi_runs(), 1)
        agent = self.tmp / "state/kyber/pi-agent"
        self.assertIn(f"pi-dir {agent}", self.tools.read_text())
        self.assertIn(str(self.port), (agent / "models.json").read_text())
        self.assertIn("tick: Every touched path", r.stdout)
        self.assertIn("task-smoke1/01_brief", r.stdout)

    def test_pi_uses_the_fixed_names_when_lab_does(self):
        r = self.pi(STUB_LAB_URL="http://127.0.0.1:8090/v1")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        models = json.loads((self.tmp / "state/kyber/pi-agent/models.json").read_text())
        provider = models["providers"]["kyber-local"]
        self.assertEqual(provider["baseUrl"], "http://127.0.0.1:8090/v1")
        self.assertEqual(provider["models"][0]["id"], "kyber-daily")

    def test_rerun_with_the_gate_shut_does_not_run_the_stage_again(self):
        self.pi()
        r = self.pi()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(self.pi_runs(), 1)
        self.assertIn("pi again", r.stdout)

    def test_again_runs_the_stage_again(self):
        self.pi()
        self.pi("again")
        self.assertEqual(self.pi_runs(), 2)

    def test_open_gate_moves_on_and_runs_the_next_stage(self):
        self.pi()
        self.gate.touch()
        r = self.pi()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("kyber-task advance smoke1", self.task_calls())
        self.assertEqual(self.pi_runs(), 2)
        self.assertIn("02_scaffold", r.stdout)

    def test_a_pi_that_failed_is_run_again_next_time(self):
        self.assertNotEqual(self.pi(STUB_PI_EXIT="1").returncode, 0)
        self.assertEqual(self.pi().returncode, 0)
        self.assertEqual(self.pi_runs(), 2)

    def test_old_node_is_named(self):
        (self.tmp / "bin/node").write_text("#!/bin/sh\necho v18.0.0\n")
        r = self.pi()
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertIn("22.19", r.stderr)


# Only StepTests' own tests should run in it.
for _name in [n for n in dir(KyberUpTests) if n.startswith("test_")]:
    setattr(StepTests, _name, None)
    setattr(PiTests, _name, None)


if __name__ == "__main__":
    unittest.main()
