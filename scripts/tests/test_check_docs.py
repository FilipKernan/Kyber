"""Tests for scripts/check_docs.py, run against a small throwaway repo."""
import shutil
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import check_docs  # noqa: E402

PLAN = """# Rig Plan

## 3. Model roster

| Slot | Family | Current pick | Quant |
|---|---|---|---|
| Daily driver: Hermes + Pi | Qwen4 | Qwen4-35B-A3B (re-check later) | Q4 |
| Overnight heavy | DeepSeek | DeepSeek-V4.1-Flash-1214 | Q2 |
"""
ROSTER = """# Model roster

| Slot | Job | Model |
|---|---|---|
| **Daily driver** (always on) | bots | **Qwen4-35B-A3B** |
| **Overnight heavy** | queue | **DeepSeek-V4.1-Flash-1214** |
"""
README = """# Kyber

See the [plan](docs/spec/kyber-rig-plan.md).

| Step | What | Folder | Status |
|---|---|---|---|
| 1 | Runner | [`pi/`](pi/) | Built |
| 2 | Later | [`later/`](later/) | Not started |
"""


class Base(unittest.TestCase):
    def setUp(self):
        self.root = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.root)
        self.write("README.md", README)
        self.write("docs/spec/kyber-rig-plan.md", PLAN)
        self.write("docs/model-roster.md", ROSTER)
        self.write("pi/runner/Cargo.toml", '[package]\nname = "runner"\n[[bin]]\nname = "kyber-task"\n')
        self.write("later/README.md", "later\n")

    def write(self, rel, text):
        path = self.root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def problems(self, **kw):
        return "\n".join(check_docs.check(self.root, **kw))


class CheckDocsTests(Base):
    def test_clean_repo_has_no_problems(self):
        self.assertEqual(self.problems(), "")

    def test_broken_relative_link(self):
        self.write("pi/README.md", "[x](gone.md) [ok](../README.md#top) [web](https://e.com/a)\n")
        self.assertEqual(self.problems(), "pi/README.md: link to gone.md, which doesn't exist")

    def test_links_inside_code_blocks_are_ignored(self):
        self.write("pi/README.md", "```\n[x](gone.md)\n```\n")
        self.assertEqual(self.problems(), "")

    def test_documented_binary_that_no_crate_builds(self):
        self.write("pi/README.md", "```bash\nkyber-task list\n$ kyber-gone --x\n```\n")
        self.assertEqual(self.problems(), "pi/README.md: command kyber-gone isn't built by any crate")

    def test_binaries_from_src_bin_and_package_name(self):
        self.write("a/Cargo.toml", '[package]\nname = "kyber-a"\n')
        self.write("a/src/main.rs", "")
        self.write("a/src/bin/kyber-b.rs", "")
        self.write("pi/README.md", "```bash\nkyber-a\nkyber-b\n```\n")
        self.assertEqual(self.problems(), "")

    def test_documented_script_and_install_path_that_are_gone(self):
        self.write("pi/README.md", "```bash\n./scripts/gone.sh x\ncargo install --path nowhere --locked\n```\n")
        self.assertEqual(
            self.problems(),
            "pi/README.md: script ./scripts/gone.sh doesn't exist\n"
            "pi/README.md: no crate at nowhere (cargo install --path)",
        )

    def test_unknown_kyber_up_subcommand(self):
        self.write("scripts/kyber-up.sh", 'case "$1" in\n  desktop) a ;;\n  stop) b ;;\nesac\n')
        self.write("pi/README.md", "```bash\n./scripts/kyber-up.sh desktop\n./scripts/kyber-up.sh fly\n```\n")
        self.assertEqual(self.problems(), "pi/README.md: kyber-up.sh has no subcommand 'fly'")

    def test_subcommand_dispatched_before_the_case_is_known(self):
        self.write("scripts/kyber-up.sh", 'if [[ "${1:-}" == service ]]; then exec x; fi\ncase "$1" in\n  stop) b ;;\nesac\n')
        self.write("pi/README.md", "```bash\n./scripts/kyber-up.sh service\n```\n")
        self.assertEqual(self.problems(), "")

    def test_status_says_not_started_but_folder_has_code(self):
        self.write("later/main.py", "")
        self.assertEqual(self.problems(), "README.md: says 'Not started' for later/, which has code")

    def test_roster_pick_differs_from_rig_plan(self):
        self.write("docs/model-roster.md", ROSTER.replace("DeepSeek-V4.1-Flash-1214", "DeepSeek-V4"))
        self.assertEqual(
            self.problems(),
            "docs/model-roster.md: Overnight heavy is 'DeepSeek-V4', the rig plan says 'DeepSeek-V4.1-Flash-1214'",
        )

    def test_plan_compared_with_outside_copy(self):
        outside = self.root / "outside.txt"
        outside.write_text(PLAN + "\n### Possibility: Extra\n\nnot in the repo\n", encoding="utf-8")
        self.write("docs/spec/kyber-rig-plan.md", PLAN.replace("# Rig Plan\n", "# Rig Plan\n\n> Copied from x.\n"))
        self.assertEqual(self.problems(plan=outside), "")
        outside.write_text(PLAN.replace("| Q2 |", "| Q4 |"), encoding="utf-8")
        self.assertIn("docs/spec/kyber-rig-plan.md: differs from", self.problems(plan=outside))


class ThisRepoTests(unittest.TestCase):
    def test_docs_match_the_repo(self):
        self.assertEqual(check_docs.check(Path(__file__).resolve().parents[2]), [])


if __name__ == "__main__":
    unittest.main()
