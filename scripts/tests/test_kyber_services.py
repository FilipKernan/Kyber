"""Tests for scripts/kyber_services.py (`kyber-up.sh service`), with stub systemctl, cargo and hermes. Offline."""
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]

# Records every call. STUB_ACTIVE: running units. STUB_ENABLED: enabled system units.
# STUB_HERMES_UNIT: set when hermes-gateway.service exists.
SYSTEMCTL = """
import os, sys
a = sys.argv[1:]
with open(os.environ["STUB_CALLS"], "a") as f: f.write("systemctl " + " ".join(a) + "\\n")
if "is-active" in a: sys.exit(0 if a[-1] in os.environ.get("STUB_ACTIVE", "").split() else 3)
if "is-enabled" in a: sys.exit(0 if a[-1] in os.environ.get("STUB_ENABLED", "").split() else 1)
if "cat" in a: sys.exit(0 if os.environ.get("STUB_HERMES_UNIT") else 1)
"""

RECORD = """
import os, sys
name = os.path.basename(sys.argv[0])
with open(os.environ["STUB_CALLS"], "a") as f: f.write(name + " " + " ".join(sys.argv[1:]) + "\\n")
"""


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class ServiceTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.root = self.tmp / "repo"
        shutil.copytree(REPO / "scripts", self.root / "scripts", ignore=shutil.ignore_patterns("tests"))
        (self.root / "models").mkdir()
        self.proxy_port = free_port()
        (self.root / "models" / "roster.yaml").write_text(f"listen: 127.0.0.1:{self.proxy_port}\n")
        self.bin = self.tmp / "bin"
        self.bin.mkdir()
        for name, body in (("systemctl", SYSTEMCTL), ("loginctl", RECORD), ("cargo", RECORD), ("hermes", RECORD),
                           ("llama-server", RECORD), ("docker", RECORD), ("sudo", RECORD)):
            self.stub(name, body)
        self.calls_file = self.tmp / "calls"
        self.port = free_port()
        self.units = self.tmp / "config" / "systemd" / "user"
        self.env_file = self.tmp / "config" / "kyber" / "service.env"
        self.env = {"PATH": f"{self.bin}:/usr/bin:/bin", "HOME": str(self.tmp), "USER": "filip",
                    "XDG_CONFIG_HOME": str(self.tmp / "config"), "XDG_STATE_HOME": str(self.tmp / "state"),
                    "KYBER_PORT": str(self.port), "STUB_CALLS": str(self.calls_file),
                    "STUB_ENABLED": "docker.service tailscaled.service"}

    def stub(self, name, body):
        p = self.bin / name
        p.write_text(f"#!{sys.executable}\n{textwrap.dedent(body)}")
        p.chmod(0o755)

    def run_cmd(self, *args, **env):
        return subprocess.run(["bash", str(self.root / "scripts" / "kyber-up.sh"), "service", *args],
                              capture_output=True, text=True, env=dict(self.env, **env), timeout=60)

    def install(self, **env):
        r = self.run_cmd(**env)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        return r

    def calls(self):
        return self.calls_file.read_text().splitlines() if self.calls_file.exists() else []

    def unit(self, name):
        return (self.units / name).read_text()

    def env_values(self):
        return dict(line.split("=", 1) for line in self.env_file.read_text().splitlines())

    def with_gateway(self):
        out = self.root / "mcp" / "out" / "docker"
        out.mkdir(parents=True)
        (out / "run.sh").write_text("#!/bin/sh\n# --port %d\n" % free_port())
        (out / "run.sh").chmod(0o755)

    def with_monitor(self):
        (self.root / "rig" / "monitor").mkdir(parents=True)
        (self.root / "rig" / "monitor" / "config.toml").write_text("host = 'htpc'\n")

    def test_installs_the_model_server_and_names_proxy_to_start_at_boot(self):
        r = self.install()
        llama = self.unit("kyber-llama.service")
        self.assertIn(f'ExecStart=/usr/bin/env bash "{self.root}/scripts/kyber-up.sh" serve', llama)
        self.assertIn(f"EnvironmentFile={self.env_file}", llama)
        proxy = self.unit("kyber-models.service")
        self.assertIn(f'ExecStart="{self.root}/models/target/release/kyber-models" serve', proxy)
        self.assertIn(f'Environment="KYBER_ROSTER={self.root}/models/roster.yaml"', proxy)
        for text in (llama, proxy):
            self.assertIn("Restart=always", text)
            self.assertIn("StartLimitIntervalSec=0", text)
            self.assertIn("WantedBy=default.target", text)
        calls = self.calls()
        self.assertIn("systemctl --user daemon-reload", calls)
        self.assertIn("systemctl --user enable kyber-llama.service kyber-models.service", calls)
        self.assertIn("systemctl --user restart kyber-llama.service kyber-models.service", calls)
        self.assertIn("loginctl enable-linger filip", calls)
        self.assertTrue([c for c in calls if c.startswith("cargo build") and "models/Cargo.toml" in c])
        # Not set up on this machine yet, so not installed, and it says so.
        self.assertFalse((self.units / "kyber-mcp-gateway.service").exists())
        self.assertFalse((self.units / "kyber-monitor.timer").exists())
        self.assertIn("kyber-up.sh mcp", r.stdout)
        self.assertIn("rig/monitor/config.toml", r.stdout)

    def test_keeps_the_model_settings_across_reruns(self):
        self.install(KYBER_MODEL="inkling", KYBER_CTX="70000")
        values = self.env_values()
        self.assertEqual((values["KYBER_MODEL"], values["KYBER_CTX"]), ("inkling", "70000"))
        self.assertEqual(values["LLAMA_SERVER"], str(self.bin / "llama-server"))
        self.assertIn(str(self.bin), values["PATH"])
        self.install()
        self.assertEqual(self.env_values()["KYBER_MODEL"], "inkling")
        self.install(KYBER_MODEL="ornith")
        self.assertEqual(self.env_values()["KYBER_MODEL"], "ornith")

    def test_takes_over_the_model_kyber_up_is_running(self):
        state = self.tmp / "state" / "kyber"
        state.mkdir(parents=True)
        (state / "llama-server.model").write_text("hf://o/r/Big-Inkling.gguf +dspark\n")
        self.install()
        values = self.env_values()
        self.assertEqual((values["KYBER_MODEL"], values["KYBER_DSPARK"]), ("hf://o/r/Big-Inkling.gguf", "1"))

    def test_does_not_carry_marlin_over_to_boot(self):
        marlin = "hf://SimeronAI/Marlin-4B/Marlin-4B-Q4_K_M.gguf"
        state = self.tmp / "state" / "kyber"
        state.mkdir(parents=True)
        (state / "llama-server.model").write_text(marlin + "\n")   # tried by hand
        r = self.install()
        self.assertNotIn("KYBER_MODEL", self.env_values())
        self.assertIn("Ornith", r.stdout)
        # Nor what an earlier install saved.
        self.env_file.write_text(self.env_file.read_text() + f"KYBER_MODEL={marlin}\n")
        self.install()
        self.assertNotIn("KYBER_MODEL", self.env_values())

    def test_keeps_marlin_when_this_shell_asks_for_it(self):
        self.install(KYBER_MODEL="marlin")
        self.assertEqual(self.env_values()["KYBER_MODEL"], "marlin")

    def test_installs_the_mcp_gateway_once_step_3_has_run(self):
        self.with_gateway()
        self.install()
        unit = self.unit("kyber-mcp-gateway.service")
        self.assertIn(f'ExecStart="{self.root}/mcp/out/docker/run.sh"', unit)
        self.assertIn(f'Environment="KYBER_MCP={self.root}/mcp/target/release/kyber-mcp"', unit)
        self.assertIn("Restart=always", unit)
        self.assertTrue([c for c in self.calls() if c.startswith("cargo build") and "mcp/Cargo.toml" in c])

    def test_runs_the_rig_monitor_every_minute_once_it_has_a_config(self):
        self.with_monitor()
        self.install()
        service = self.unit("kyber-monitor.service")
        self.assertIn("Type=oneshot", service)
        self.assertIn("SuccessExitStatus=1 2", service)  # warn and crit are results, not failures
        self.assertIn(f"WorkingDirectory={self.root}", service)
        self.assertIn("--once", service)
        timer = self.unit("kyber-monitor.timer")
        self.assertIn("OnUnitActiveSec=1min", timer)
        self.assertIn("WantedBy=timers.target", timer)
        self.assertIn("systemctl --user restart kyber-llama.service kyber-models.service kyber-monitor.timer",
                      self.calls())

    def test_no_llama_server_changes_nothing(self):
        (self.bin / "llama-server").unlink()
        r = self.run_cmd()
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertIn("llama-server", r.stderr)
        self.assertFalse(self.units.exists())

    def test_a_port_someone_else_holds_stops_the_install(self):
        with socket.socket() as s:
            s.bind(("127.0.0.1", self.port))
            s.listen()
            r = self.run_cmd()
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertIn(str(self.port), r.stderr)
        self.assertFalse([c for c in self.calls() if " enable " in c])

    def test_our_own_running_service_does_not_count_as_a_taken_port(self):
        with socket.socket() as s:
            s.bind(("127.0.0.1", self.port))
            s.listen()
            self.install(STUB_ACTIVE="kyber-llama.service")

    def test_sets_up_the_hermes_gateway_service_when_there_is_none(self):
        self.install()
        self.assertIn("hermes gateway install --start-now --start-on-login", self.calls())

    def test_keeps_the_hermes_service_that_is_already_there(self):
        self.install(STUB_HERMES_UNIT="1")
        calls = self.calls()
        self.assertFalse([c for c in calls if "gateway install" in c])
        self.assertIn("systemctl --user enable --now hermes-gateway.service", calls)
        self.assertFalse((self.units / "hermes-gateway.service").exists())

    def test_says_when_docker_or_tailscale_would_not_start_at_boot(self):
        r = self.install(STUB_ENABLED="docker.service")
        self.assertIn("sudo systemctl enable --now tailscaled", r.stdout)
        self.assertNotIn("enable --now docker", r.stdout)

    def with_matrix(self):
        (self.root / "gateway" / "data").mkdir(parents=True)
        (self.root / "gateway" / "data" / "homeserver.yaml").write_text("server_name: htpc\n")

    def docker_ups(self):
        return [c for c in self.calls() if c.startswith("docker compose") and " up -d" in c]

    # `restart: unless-stopped` doesn't bring back a container someone stopped by hand.
    def test_starts_the_containers_that_were_set_up(self):
        self.with_matrix()
        self.with_gateway()
        self.install()
        self.assertEqual(self.docker_ups(), [
            f"docker compose -f {self.root}/gateway/compose.yaml up -d",
            f"docker compose -f {self.root}/mcp/compose.yaml up -d playwright papers"])

    def test_starts_no_containers_that_were_never_set_up(self):
        self.install()
        self.assertEqual(self.docker_ups(), [])

    def test_status_shows_matrix_and_its_tailnet_address(self):
        self.with_matrix()
        self.stub("docker", """
            import sys
            print("true" if "kyber-synapse" in sys.argv else "false")
        """)
        self.stub("tailscale", """
            print("https://htpc.example.ts.net (tailnet only)\\n|-- / proxy http://localhost:8008")
        """)
        lines = {l.split()[0]: l for l in self.run_cmd("status").stdout.splitlines() if l.strip()}
        self.assertTrue(lines["kyber-synapse"].endswith(" running"), lines["kyber-synapse"])
        self.assertTrue(lines["tailscale-serve"].endswith(" running"), lines["tailscale-serve"])

    def test_status_says_when_matrix_is_down_and_how_to_fix_it(self):
        self.with_matrix()
        self.stub("docker", "raise SystemExit(1)\n")
        self.stub("tailscale", "print('No serve config')\n")
        out = self.run_cmd("status").stdout
        self.assertIn("docker compose -f", out)
        self.assertIn("sudo tailscale serve --bg --https=443 localhost:8008", out)

    def test_uninstall_removes_kybers_units_only(self):
        self.with_monitor()
        self.install()
        self.units.joinpath("hermes-gateway.service").write_text("[Service]\n")
        r = self.run_cmd("uninstall")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual([p.name for p in self.units.iterdir()], ["hermes-gateway.service"])
        self.assertIn("systemctl --user disable --now kyber-llama.service kyber-models.service "
                      "kyber-monitor.service kyber-monitor.timer", self.calls())

    def test_status_names_each_part(self):
        self.install()
        r = self.run_cmd("status", STUB_ACTIVE="kyber-llama.service")
        lines = {line.split()[0]: line for line in r.stdout.splitlines() if line.strip()}
        self.assertIn("running", lines["kyber-llama.service"])
        self.assertIn("not running", lines["kyber-models.service"])
        self.assertIn("not installed", lines["kyber-mcp-gateway.service"])

    @unittest.skipUnless(shutil.which("systemd-analyze"), "needs systemd-analyze")
    def test_systemd_accepts_the_units(self):
        self.with_gateway()
        self.with_monitor()
        for path in ("mcp/target/release/kyber-mcp", "models/target/release/kyber-models",
                     "rig/monitor/target/release/kyber-monitor"):
            p = self.root / path
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text("#!/bin/sh\n")
            p.chmod(0o755)
        self.install()
        files = sorted(str(p) for p in self.units.iterdir())
        runtime = self.tmp / "runtime"
        runtime.mkdir(mode=0o700)
        r = subprocess.run(["systemd-analyze", "--user", "verify", *files], capture_output=True, text=True,
                           env={"PATH": "/usr/bin:/bin", "HOME": str(self.tmp), "XDG_RUNTIME_DIR": str(runtime)})
        self.assertEqual((r.returncode, [l for l in r.stderr.splitlines() if "kyber-" in l]), (0, []), r.stderr)


if __name__ == "__main__":
    unittest.main()
