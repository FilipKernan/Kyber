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
if "sessions export" in a:
    sid = sys.argv[sys.argv.index("--session-id") + 1]
    with open(sys.argv[sys.argv.index("export") + 1], "w") as f:
        json.dump({"id": sid, "messages": [{"role": "assistant", "content": "", "finish_reason": "stop"}]}, f)
elif "largest" in a: print(os.environ.get("STUB_FILE_ANSWER", "big-one.log"))
elif "uname" in a:
    print(os.environ.get("STUB_KERNEL_ANSWER", os.uname().release))
    print("\\nsession_id: sess-42", file=sys.stderr)
    sys.exit(int(os.environ.get("STUB_KERNEL_EXIT", "0")))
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
        for name, body in (("llama-server", LLAMA), ("hermes", HERMES), ("cargo", CARGO), ("curl", CURL), ("hf", HF)):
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
                        REAL_CURL=shutil.which("curl"), STUB_DOWNLOADS=str(self.downloads), STUB_HF=str(self.hf),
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


if __name__ == "__main__":
    unittest.main()
