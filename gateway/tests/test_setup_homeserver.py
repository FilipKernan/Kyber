"""Tests for gateway/setup-homeserver.sh, with stub docker, tailscale, curl and id. Offline."""
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent
FQDN = "htpc.tail-test.ts.net"
FEDERATION = "federation_domain_whitelist: []"

# Records each call. `docker run ... generate` writes a minimal homeserver.yaml like Synapse does.
DOCKER = """
import os, sys
a = " ".join(sys.argv[1:])
with open(os.environ["STUB_LOG"], "a") as f: f.write(a + "\\n")
if a.endswith("generate"):
    os.makedirs("data", exist_ok=True)
    with open("data/homeserver.yaml", "w") as f: f.write('server_name: "generated.example"\\n')
"""
TAILSCALE = f"""
import sys
if "--json" in sys.argv: print('{{"Self": {{"DNSName": "{FQDN}."}}}}')
"""
# STUB_UID makes the files on disk look like another user's, as Synapse's 991 does.
ID = """
import os, sys
print(os.environ.get("STUB_UID", str(os.getuid())) if "-u" in sys.argv else os.getgid())
"""
# Fails the first STUB_CURL_FAILS health checks, as a Synapse that is still starting does.
CURL = """
import os, sys
count = os.environ["STUB_LOG"] + ".curl"
n = int(open(count).read()) if os.path.exists(count) else 0
open(count, "w").write(str(n + 1))
sys.exit(7 if n < int(os.environ.get("STUB_CURL_FAILS", "0")) else 0)
"""


class SetupHomeserverTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.gateway = self.tmp / "gateway"
        shutil.copytree(HERE, self.gateway, ignore=shutil.ignore_patterns("data", "tests", ".env", "__pycache__"))
        bin_dir = self.tmp / "bin"
        bin_dir.mkdir()
        for name, body in (("docker", DOCKER), ("tailscale", TAILSCALE), ("curl", CURL), ("id", ID), ("sleep", "")):
            p = bin_dir / name
            p.write_text(f"#!{sys.executable}\n{body}")
            p.chmod(0o755)
        self.log = self.tmp / "docker.log"
        self.env = dict(os.environ, PATH=f"{bin_dir}{os.pathsep}{os.environ['PATH']}", STUB_LOG=str(self.log))
        self.env.pop("KYBER_MATRIX_FQDN", None)
        self.yaml = self.gateway / "data" / "homeserver.yaml"

    def setup_homeserver(self, **env):
        r = subprocess.run(["bash", str(self.gateway / "setup-homeserver.sh")], text=True,
                           capture_output=True, env=dict(self.env, **env), timeout=60)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        return self.log.read_text().splitlines()

    def test_synapse_generates_and_runs_as_the_host_user(self):
        calls = self.setup_homeserver()
        uid, gid = os.getuid(), os.getgid()
        generate = next(c for c in calls if c.endswith("generate"))
        self.assertIn(f"-e UID={uid} -e GID={gid}", generate)
        self.assertEqual((self.gateway / ".env").read_text(), f"KYBER_UID={uid}\nKYBER_GID={gid}\n")
        compose = (self.gateway / "compose.yaml").read_text()
        self.assertIn("UID: ${KYBER_UID:-991}", compose)
        self.assertIn("GID: ${KYBER_GID:-991}", compose)
        self.assertFalse(any("chown" in c for c in calls))
        self.assertIn(FEDERATION, self.yaml.read_text())

    def test_half_finished_setup_is_repaired(self):
        # What a run that died after `generate` leaves behind: another user's files, no Kyber settings.
        self.yaml.parent.mkdir()
        self.yaml.write_text('server_name: "kept.example"\n')
        uid = os.getuid() + 1
        calls = self.setup_homeserver(STUB_UID=str(uid))
        chown = next(i for i, c in enumerate(calls) if "--entrypoint chown" in c)
        self.assertTrue(calls[chown].endswith(f"-R {uid}:{os.getgid()} /data"), calls[chown])
        self.assertLess(chown, calls.index("compose up -d --force-recreate"))
        self.assertFalse(any(c.endswith("generate") for c in calls))
        self.assertIn('server_name: "kept.example"', self.yaml.read_text())
        self.assertIn(FEDERATION, self.yaml.read_text())

    def test_the_monitor_may_invite_every_bot_at_once(self):
        # Synapse's default refuses more than 10 invites in one createRoom; #kyber invites more.
        self.setup_homeserver()
        self.setup_homeserver()
        text = self.yaml.read_text()
        self.assertEqual(text.count("\nrc_invites:"), 1)
        for part in ("per_room:", "per_issuer:", "burst_count: 100"):
            self.assertIn(part, text)

    def test_rerun_changes_nothing(self):
        self.setup_homeserver()
        before = self.yaml.read_text()
        self.log.unlink()
        calls = self.setup_homeserver()
        self.assertEqual(self.yaml.read_text(), before)
        # Restarted every time, so a setting written by an interrupted run is still read.
        self.assertIn("compose up -d --force-recreate", calls)

    def test_synapse_is_told_its_public_address(self):
        # Without public_baseurl, Synapse answers /.well-known/matrix/client with 404.
        self.setup_homeserver()
        self.setup_homeserver()
        lines = [l for l in self.yaml.read_text().splitlines() if l.startswith("public_baseurl:")]
        self.assertEqual(lines, [f'public_baseurl: "https://{FQDN}/"'])

    def test_waits_for_a_slow_synapse(self):
        self.env["STUB_CURL_FAILS"] = "50"
        r = subprocess.run(["bash", str(self.gateway / "setup-homeserver.sh")], text=True,
                           capture_output=True, env=self.env, timeout=60)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("synapse healthy", r.stdout)


if __name__ == "__main__":
    unittest.main()
