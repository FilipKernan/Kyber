"""Tests for scripts/kyber-models.sh, run against a stub cargo. Offline."""
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
SCRIPT = REPO / "scripts" / "kyber-models.sh"

# `cargo build` leaves a binary that records how it was called.
CARGO = """#!/bin/sh
[ "$1" = --version ] && { echo "cargo 1.101.0"; exit 0; }
echo "cargo $*" >>"$CALLS"
[ -n "$CARGO_FAILS" ] && exit 1
mkdir -p "$CARGO_TARGET_DIR/release"
printf '#!/bin/sh\\necho "kyber-models $*" >>"$CALLS"\\nexit 3\\n' >"$CARGO_TARGET_DIR/release/kyber-models"
chmod +x "$CARGO_TARGET_DIR/release/kyber-models"
"""


class KyberModelsScript(unittest.TestCase):
    def run_script(self, *args, **extra):
        with tempfile.TemporaryDirectory() as tmp:
            stub = Path(tmp) / "cargo"
            stub.write_text(CARGO)
            stub.chmod(0o755)
            calls = Path(tmp) / "calls"
            env = dict(os.environ, PATH=f"{tmp}:{os.environ['PATH']}", CALLS=str(calls),
                       CARGO_TARGET_DIR=f"{tmp}/target", **extra)
            done = subprocess.run([str(SCRIPT), *args], env=env, capture_output=True, text=True, cwd=tmp)
            return done, calls.read_text().splitlines()

    def test_no_arguments_means_setup(self):
        done, calls = self.run_script()
        self.assertIn(f"--locked --manifest-path {REPO}/models/Cargo.toml", calls[0])
        self.assertEqual(calls[1], "kyber-models setup")
        self.assertEqual(done.returncode, 3, "the tool's exit code comes through")

    def test_arguments_are_passed_on(self):
        _, calls = self.run_script("setup", "--profile", "rachel-lab")
        self.assertEqual(calls[1], "kyber-models setup --profile rachel-lab")

    def test_a_failed_build_runs_nothing(self):
        done, calls = self.run_script(CARGO_FAILS="1")
        self.assertNotEqual(done.returncode, 0)
        self.assertEqual(len(calls), 1)


if __name__ == "__main__":
    unittest.main()
