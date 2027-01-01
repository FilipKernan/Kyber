"""Tests for .claude/hooks/tdd-nudge.sh, run against a throwaway git repo."""
import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

HOOK = Path(__file__).resolve().parents[1] / "tdd-nudge.sh"


def git(repo, *args):
    subprocess.run(["git", "-C", str(repo), *args], check=True, capture_output=True)


@unittest.skipUnless(shutil.which("jq") and shutil.which("git"), "needs jq and git")
class TddNudgeTests(unittest.TestCase):
    def setUp(self):
        self.repo = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.repo)
        git(self.repo, "init", "-q")
        git(self.repo, "config", "user.email", "t@example.com")
        git(self.repo, "config", "user.name", "t")
        self.write("crate/src/lib.rs", "pub fn f() -> u8 { 1 }\n")
        self.write("crate/tests/f.rs", "#[test]\nfn f() { assert_eq!(crate::f(), 1); }\n")
        self.write("README.md", "hi\n")
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-qm", "init")

    def write(self, rel, text):
        p = self.repo / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text)

    def run_hook(self, rel, **env):
        payload = {"cwd": str(self.repo), "tool_name": "Edit",
                   "tool_input": {"file_path": str(self.repo / rel)}}
        full_env = {k: v for k, v in os.environ.items() if k != "KYBER_TDD_NUDGE"}
        full_env.update(CLAUDE_PROJECT_DIR=str(self.repo), **env)
        return subprocess.run(["sh", str(HOOK)], input=json.dumps(payload), text=True,
                              capture_output=True, env=full_env)

    def test_code_edit_without_test_change_nudges(self):
        self.write("crate/src/lib.rs", "pub fn f() -> u8 { 2 }\n")
        r = self.run_hook("crate/src/lib.rs")
        self.assertEqual(r.returncode, 2)
        self.assertIn("failing test", r.stderr)
        self.assertIn("crate/src/lib.rs", r.stderr)

    def test_changed_test_file_is_quiet(self):
        self.write("crate/tests/f.rs", "#[test]\nfn f() { assert_eq!(crate::f(), 2); }\n")
        self.write("crate/src/lib.rs", "pub fn f() -> u8 { 2 }\n")
        self.assertEqual(self.run_hook("crate/src/lib.rs").returncode, 0)

    def test_new_untracked_test_file_is_quiet(self):
        self.write("gateway/tests/test_new.py", "import unittest\n")
        self.write("gateway/tool.py", "X = 1\n")
        self.assertEqual(self.run_hook("gateway/tool.py").returncode, 0)

    def test_inline_rust_test_is_quiet(self):
        self.write("crate/src/lib.rs",
                   "pub fn f() -> u8 { 2 }\n#[cfg(test)]\nmod t {\n    #[test]\n    fn two() { assert_eq!(super::f(), 2); }\n}\n")
        self.assertEqual(self.run_hook("crate/src/lib.rs").returncode, 0)

    def test_ts_test_counts(self):
        self.write("pi/tests/zone.test.ts", "// new case\n")
        self.write("pi/extensions/zone.ts", "export const x = 1;\n")
        self.assertEqual(self.run_hook("pi/extensions/zone.ts").returncode, 0)

    def test_editing_a_test_is_quiet(self):
        self.write("crate/tests/f.rs", "#[test]\nfn f() { assert_eq!(crate::f(), 3); }\n")
        self.assertEqual(self.run_hook("crate/tests/f.rs").returncode, 0)

    def test_docs_edit_is_quiet(self):
        self.write("README.md", "changed\n")
        self.assertEqual(self.run_hook("README.md").returncode, 0)

    def test_can_be_switched_off(self):
        self.write("crate/src/lib.rs", "pub fn f() -> u8 { 2 }\n")
        self.assertEqual(self.run_hook("crate/src/lib.rs", KYBER_TDD_NUDGE="0").returncode, 0)

    def test_outside_git_is_quiet(self):
        shutil.rmtree(self.repo / ".git")
        self.write("crate/src/lib.rs", "pub fn f() -> u8 { 2 }\n")
        self.assertEqual(self.run_hook("crate/src/lib.rs").returncode, 0)


if __name__ == "__main__":
    unittest.main()
