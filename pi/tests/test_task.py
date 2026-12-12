"""End to end: a task through all five stages in a throwaway git repo, plus the pre-commit hook."""
import json
import os
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

PI = Path(__file__).resolve().parent.parent
RUNNER = PI / "runner" / "kyber_task.py"
ZONES = 'default: delegate\nzones:\n  own:\n    - "src/planning/**"\n  delegate:\n    - "tools/**"\n'


class TaskFlowTest(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.env = {**os.environ, "KYBER_TASKS_DIR": str(self.tmp / "tasks"),
                    "KYBER_WORKTREES_DIR": str(self.tmp / "wt"), "KYBER_PI_BIN": "pi",
                    "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@t", "GIT_COMMITTER_NAME": "t",
                    "GIT_COMMITTER_EMAIL": "t@t"}
        for k in ("KYBER_AGENT", "KYBER_STAGE", "KYBER_SPEC_APPROVED"):
            self.env.pop(k, None)
        self.repo = self.tmp / "repo"
        self.repo.mkdir()
        self.git(self.repo, "init", "-q", "-b", "main")
        (self.repo / "zones.yaml").write_text(ZONES)
        (self.repo / "tools").mkdir()
        (self.repo / "tools" / "x.py").write_text("# HUMAN-OWNED: keep\nA = 1\n# END HUMAN-OWNED\n")
        self.git(self.repo, "add", "-A")
        self.git(self.repo, "commit", "-qm", "init")

    def git(self, cwd, *a, env=None, check=True):
        r = subprocess.run(["git", "-C", str(cwd), *a], capture_output=True, text=True, env=env or self.env)
        if check and r.returncode:
            raise AssertionError(r.stderr)
        return r

    def run_task(self, *a, ok=True):
        r = subprocess.run([sys.executable, str(RUNNER), *a], capture_output=True, text=True, env=self.env)
        if ok and r.returncode:
            raise AssertionError(r.stdout + r.stderr)
        return r

    def tdir(self, *p):
        return self.tmp / "tasks" / "task-1" / Path(*p)

    def tick(self, stage):
        f = self.tdir(stage, "CONTEXT.md")
        f.write_text(f.read_text().replace("- [ ]", "- [x]"))

    def agent_env(self, stage, spec):
        return {**self.env, "KYBER_AGENT": "1", "KYBER_STAGE": stage, "KYBER_SPEC_APPROVED": "1" if spec else "0"}

    def test_full_flow(self):
        self.run_task("new", "1", "Tune planner", "Make the planner cost tunable", "--repo", str(self.repo),
                      "--test", "test -f tools/x.py")
        wt = self.tmp / "wt" / "task-1"
        self.assertTrue((wt / "zones.yaml").exists())
        self.assertIn("Make the planner cost tunable", self.tdir("01_brief", "CONTEXT.md").read_text())

        # 01 -> 02: zone gate
        r = self.run_task("check", "1", ok=False)
        self.assertEqual(r.returncode, 1)
        self.assertIn("tick:", r.stdout)
        self.assertIn("Triage", r.stdout)
        brief = self.tdir("01_brief", "out.md")
        b = brief.read_text().replace("| | |", "| src/planning/cost.cpp | own |\n| tools/x.py | delegate |")
        b = b.replace("**Triage:** trivial / standard / deep", "**Triage:** standard")
        brief.write_text(b)
        self.tick("01_brief")
        r = self.run_task("check", "1", ok=False)
        self.assertIn("need an approved spec", r.stdout)
        brief.write_text(re.sub(r"\*\*Spec:\*\*.*", "**Spec:** docs/design/cost.md", brief.read_text()))
        self.run_task("advance", "1")
        st = json.loads(self.tdir("state.json").read_text())
        self.assertEqual((st["stage"], st["zone"], st["triage"], st["spec_approved"]), ("02_scaffold", "own", "standard", True))
        self.assertTrue(self.tdir("02_scaffold", "brief.md").exists())
        self.assertIn("| Current stage | 02_scaffold |", self.tdir("CONTEXT.md").read_text())

        # 02: scaffold, committed as the agent; FB comments hold the gate
        (wt / "src" / "planning").mkdir(parents=True)
        cost = wt / "src" / "planning" / "cost.cpp"
        cost.write_text("double cost() {\n  // HUMAN-OWNED: cost terms\n  // END HUMAN-OWNED\n}\n// FB: weights?\n")
        self.git(wt, "add", "-A")
        self.git(wt, "commit", "-qm", "scaffold", env=self.agent_env("02_scaffold", True))
        self.tick("02_scaffold")
        r = self.run_task("check", "1", ok=False)
        self.assertIn("unresolved FB at src/planning/cost.cpp:5", r.stdout)
        cost.write_text(cost.read_text().replace("// FB: weights?\n", ""))
        self.git(wt, "commit", "-qam", "answer FB", env=self.agent_env("02_scaffold", True))
        self.run_task("advance", "1")

        # 03: the hook stops agent commits to Own-zone files and to regions
        cost.write_text(cost.read_text().replace("  // END", "  return 1.0;\n  // END"))
        self.git(wt, "add", "-A")
        r = self.git(wt, "commit", "-qm", "agent fills core", env=self.agent_env("03_impl", True), check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("Own-zone", r.stderr)
        self.git(wt, "reset", "-q")
        x = wt / "tools" / "x.py"
        x.write_text(x.read_text().replace("A = 1", "A = 2"))
        self.git(wt, "add", "tools/x.py")
        r = self.git(wt, "commit", "-qm", "agent edits region", env=self.agent_env("03_impl", True), check=False)
        self.assertIn("HUMAN-OWNED region(s) changed", r.stderr)
        self.git(wt, "checkout", "-q", "HEAD", "--", "tools/x.py")
        (wt / "tools" / "y.py").write_text("B = 1\n")
        self.git(wt, "add", "tools/y.py")
        self.git(wt, "commit", "-qm", "agent delegate code", env=self.agent_env("03_impl", True))
        self.git(wt, "add", "-A")
        self.git(wt, "commit", "-qm", "my core")  # your own commit: no KYBER_AGENT

        self.tick("03_impl")
        impl = self.tdir("03_impl", "out.md")
        impl.write_text(impl.read_text().replace("| | | | |", "| | | cost drops 10% | |"))
        r = self.run_task("check", "1", ok=False)
        self.assertIn("no prediction", r.stdout)
        impl.write_text(impl.read_text().replace("| | | cost drops 10% | |", "| drops | 0.6 | cost drops 10% | yes |"))
        self.run_task("advance", "1")
        self.assertIn("cost terms", self.tdir("04_quiz", "diff.patch").read_text())

        # 04: standard triage needs one OK answer and a teach-back
        r = self.run_task("check", "1", ok=False)
        self.assertIn("0 of 1", r.stdout)
        quiz = self.tdir("04_quiz", "out.md")
        q = quiz.read_text().replace("**In my words:**", "**In my words:** cost is a weighted sum")
        quiz.write_text(q.replace("| | | |", "| why 1.0? | placeholder weight | OK |"))
        self.tick("04_quiz")
        self.run_task("advance", "1")

        # 05: done only once the branch is in main
        merge = self.tdir("05_merge", "out.md")
        merge.write_text(merge.read_text().replace("**Merged:** (commit)", "**Merged:** abc123"))
        r = self.run_task("check", "1", ok=False)
        self.assertIn("isn't merged", r.stdout)
        self.git(self.repo, "merge", "-q", "--ff-only", "kyber/task-1")
        self.run_task("advance", "1")
        self.assertEqual(json.loads(self.tdir("state.json").read_text())["stage"], "done")
        self.assertFalse(wt.exists())
        self.assertIn("done", self.run_task("list").stdout)

    def test_pi_command(self):
        self.run_task("new", "1", "T", "R", "--repo", str(self.repo))
        out = self.run_task("pi", "1", "--dry-run").stdout
        self.assertIn("zone-gate.ts", out)
        self.assertIn("KYBER_STAGE=01_brief", out)
        self.assertIn("@" + str(self.tdir("01_brief", "CONTEXT.md")), out)
        self.assertNotIn("02_scaffold", out)


if __name__ == "__main__":
    unittest.main()
