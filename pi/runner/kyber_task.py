#!/usr/bin/env python3
"""Kyber task runner: one ICM task folder + one git worktree per code change.

  kyber_task.py new <id> "<title>" "<request>" --repo ~/code/robot [--base main] [--test "colcon test"]
  kyber_task.py list                    the queue: every task, its stage and what it waits on
  kyber_task.py show <id>               state + gate checks for the current stage
  kyber_task.py check <id>              gate checks only (exit 1 if any fail)
  kyber_task.py advance <id>            pass the gate: copy outputs forward, move to the next stage
  kyber_task.py pi <id> [--dry-run]     start Pi on the current stage, in the worktree, with the zone gate

Folders (override with env):
  KYBER_TASKS_DIR      ~/kyber/tasks/task-<id>/        CONTEXT.md, 01_brief/ … 05_merge/, state.json
  KYBER_WORKTREES_DIR  ~/kyber/worktrees/task-<id>/    the git worktree, branch kyber/task-<id>

Gates never pass on the agent's word: each stage's `## Gate` boxes are yours to tick,
and the runner adds checks it can do itself (zones, `// FB:` left, tests, predictions, quiz).
Stdlib only (Python 3.11+).
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import kyber_zones as kz  # noqa: E402

PI_DIR = Path(__file__).resolve().parent.parent
TEMPLATE = PI_DIR / "icm" / "template"
EXTENSION = PI_DIR / "extensions" / "zone-gate.ts"
HOOKS = PI_DIR / "hooks"
TASKS = Path(os.environ.get("KYBER_TASKS_DIR", Path.home() / "kyber" / "tasks"))
WORKTREES = Path(os.environ.get("KYBER_WORKTREES_DIR", Path.home() / "kyber" / "worktrees"))
PI_BIN = os.environ.get("KYBER_PI_BIN", "pi")

STAGES = ["01_brief", "02_scaffold", "03_impl", "04_quiz", "05_merge"]
COPY_IN = {  # stage -> [(from stage, name it gets here)]
    "02_scaffold": [("01_brief", "brief.md")],
    "03_impl": [("01_brief", "brief.md"), ("02_scaffold", "scaffold.md")],
    "04_quiz": [("01_brief", "brief.md")],
    "05_merge": [("01_brief", "brief.md"), ("02_scaffold", "scaffold.md"), ("03_impl", "impl.md"), ("04_quiz", "quiz.md")],
}
WAITS_ON = {"01_brief": "brief (Brief bot or you)", "02_scaffold": "Pi scaffold, then your review",
            "03_impl": "your HUMAN-OWNED code", "04_quiz": "your teach-back", "05_merge": "your merge", "done": "nothing"}
FB_RE = re.compile(r"(//|#|--|/\*|<!--)\s*FB:")
OK_WORDS = {"yes", "y", "ok", "pass", "passed", "✓", "✅", "x"}


def now() -> str:
    return datetime.now(timezone.utc).isoformat(timespec="seconds")


def git(repo: Path, *args: str, check: bool = True) -> str:
    r = subprocess.run(["git", "-C", str(repo), *args], capture_output=True, text=True)
    if check and r.returncode:
        raise RuntimeError(f"git {' '.join(args)}: {r.stderr.strip()}")
    return r.stdout


# --------------------------------------------------------------------------- task state

def task_dir(tid: str) -> Path:
    if not re.fullmatch(r"[A-Za-z0-9._-]+", tid):
        sys.exit("task id: letters, digits, . _ - only")
    return TASKS / f"task-{tid}"


def load(tid: str) -> dict:
    p = task_dir(tid) / "state.json"
    if not p.exists():
        sys.exit(f"no task {tid} (looked in {p.parent})")
    return json.loads(p.read_text())


def save(st: dict) -> None:
    (task_dir(st["id"]) / "state.json").write_text(json.dumps(st, indent=2) + "\n")


def fill(path: Path, subs: dict[str, str]) -> None:
    for p in path.rglob("*.md") if path.is_dir() else [path]:
        s = p.read_text()
        for k, v in subs.items():
            s = s.replace("{{" + k + "}}", v)
        p.write_text(s)


def set_current_stage(st: dict) -> None:
    ctx = task_dir(st["id"]) / "CONTEXT.md"
    s = re.sub(r"(\| Current stage \|) [^|]+\|", rf"\1 {st['stage']} |", ctx.read_text())
    ctx.write_text(s)


# --------------------------------------------------------------------------- parsing out.md

def field(text: str, name: str) -> str:
    m = re.search(rf"^\*\*{re.escape(name)}:\*\*[ \t]*(.*)$", text, re.M)
    return m.group(1).strip() if m else ""


def table_rows(text: str) -> list[list[str]]:
    """Body rows of the first Markdown table, as stripped cells."""
    rows, started = [], False
    for line in text.splitlines():
        if line.strip().startswith("|"):
            cells = [c.strip() for c in line.strip().strip("|").split("|")]
            if all(re.fullmatch(r":?-{2,}:?", c) for c in cells if c):
                started = True
                continue
            if started:
                rows.append(cells)
        elif started:
            break
    return [r for r in rows if any(r)]


def unticked(stage_ctx: str) -> list[str]:
    gate = stage_ctx.split("## Gate", 1)[1] if "## Gate" in stage_ctx else ""
    return [m.group(1).strip() for m in re.finditer(r"^- \[ \] (.+)$", gate, re.M)]


# --------------------------------------------------------------------------- gates

def brief_facts(st: dict) -> dict:
    out = (task_dir(st["id"]) / "01_brief" / "out.md").read_text()
    triage = field(out, "Triage").lower()
    paths = [r[0].strip("` ") for r in table_rows(out) if r and r[0].strip("` ")]
    zones = kz.load_zones(Path(st["worktree"]))
    real = {p: kz.zone_of(zones, p) for p in paths}
    return {"triage": triage, "paths": real, "spec": field(out, "Spec"),
            "claimed": {r[0].strip("` "): (r[1].lower() if len(r) > 1 else "") for r in table_rows(out) if r and r[0].strip("` ")}}


def changed_files(st: dict) -> list[str]:
    wt = Path(st["worktree"])
    files = set(git(wt, "diff", "--name-only", f"{st['base']}...HEAD").split())
    files |= set(git(wt, "diff", "--name-only", "HEAD").split())
    files |= set(git(wt, "ls-files", "--others", "--exclude-standard").split())
    return sorted(f for f in files if (wt / f).is_file())


def checks(st: dict) -> list[str]:
    """Problems that keep the current stage's gate shut. Empty list = gate open."""
    stage, tdir = st["stage"], task_dir(st["id"])
    if stage == "done":
        return []
    problems = [f"tick: {b}" for b in unticked((tdir / stage / "CONTEXT.md").read_text())]
    out = (tdir / stage / "out.md").read_text()
    wt = Path(st["worktree"])

    if stage == "01_brief":
        f = brief_facts(st)
        if f["triage"] not in ("trivial", "standard", "deep"):
            problems.append("brief: set **Triage:** to trivial, standard or deep")
        if not f["paths"]:
            problems.append("brief: list the paths this change touches")
        for p, z in f["paths"].items():
            if f["claimed"].get(p) and f["claimed"][p] != z:
                problems.append(f"brief: {p} is '{z}' in zones.yaml, not '{f['claimed'][p]}'")
        own = [p for p, z in f["paths"].items() if z == "own"]
        if own and (not f["spec"] or f["spec"].lower().startswith("n/a") or f["spec"].startswith("(")):
            problems.append(f"zone gate: own paths {own} need an approved spec linked in **Spec:**")
        if own and f["triage"] == "trivial":
            problems.append("brief: Own-zone changes can't be triaged trivial")

    elif stage == "02_scaffold":
        for rel in changed_files(st):
            for n, line in enumerate((wt / rel).read_text(errors="replace").splitlines(), 1):
                if FB_RE.search(line):
                    problems.append(f"scaffold review: unresolved FB at {rel}:{n}")

    elif stage == "03_impl":
        zones = kz.load_zones(wt)
        for rel in changed_files(st):
            if kz.zone_of(zones, rel) == "own":
                for label, body in kz.regions((wt / rel).read_text(errors="replace")).items():
                    inner = [l for l in body.splitlines()[1:-1] if l.strip()]
                    if not inner:
                        problems.append(f"impl: HUMAN-OWNED region '{label}' in {rel} is still empty")
        for r in table_rows(out):
            pred, conf, result = (r + ["", "", ""])[:3]
            if result and not (pred and conf):
                problems.append(f"impl: result '{result}' has no prediction and confidence logged")
        if st.get("test_cmd"):
            t = subprocess.run(st["test_cmd"], shell=True, cwd=wt, capture_output=True, text=True)
            if t.returncode:
                problems.append(f"impl: tests failed ({st['test_cmd']}, exit {t.returncode})")

    elif stage == "04_quiz":
        need = {"trivial": 0, "standard": 1, "deep": 3}.get(st.get("triage", "standard"), 1)
        if need == 0 and "SKIP: trivial" not in out and not table_rows(out):
            problems.append("quiz: write SKIP: trivial or answer the quiz")
        ok = [r for r in table_rows(out) if len(r) >= 3 and r[2].lower() in OK_WORDS]
        if len(ok) < need:
            problems.append(f"quiz: {len(ok)} of {need} required answers marked OK")
        if need and not field(out, "In my words"):
            problems.append("quiz: write the teach-back under **In my words:**")

    elif stage == "05_merge":
        if not field(out, "Merged") or field(out, "Merged").startswith("("):
            problems.append("merge: record the merge commit under **Merged:**")
        repo = Path(st["repo"])
        if subprocess.run(["git", "-C", str(repo), "merge-base", "--is-ancestor", st["branch"], st["base"]],
                          capture_output=True).returncode:
            problems.append(f"merge: {st['branch']} isn't merged into {st['base']} yet")
    return problems


# --------------------------------------------------------------------------- commands

def cmd_new(a) -> None:
    tdir = task_dir(a.id)
    if tdir.exists():
        sys.exit(f"exists: {tdir}")
    repo = Path(a.repo).expanduser().resolve()
    git(repo, "rev-parse", "--git-dir")
    branch, wt = f"kyber/task-{a.id}", WORKTREES / f"task-{a.id}"
    TASKS.mkdir(parents=True, exist_ok=True)
    WORKTREES.mkdir(parents=True, exist_ok=True)
    shutil.copytree(TEMPLATE, tdir)
    git(repo, "worktree", "add", "-b", branch, str(wt), a.base)
    git(wt, "config", "extensions.worktreeConfig", "true")
    git(wt, "config", "--worktree", "core.hooksPath", str(HOOKS))
    fill(tdir, {"TASK_ID": a.id, "TITLE": a.title, "REQUEST": a.request, "REPO": str(repo), "BRANCH": branch,
                "MODEL": a.model})
    st = {"id": a.id, "title": a.title, "repo": str(repo), "base": a.base, "branch": branch, "worktree": str(wt),
          "stage": "01_brief", "triage": "", "zone": "", "spec": "", "spec_approved": False,
          "test_cmd": a.test or "", "model": a.model, "created": now(), "history": [{"stage": "01_brief", "at": now()}]}
    save(st)
    print(f"task {a.id}: {tdir}\nworktree: {wt} ({branch} from {a.base})")


def cmd_list(_a) -> None:
    rows = []
    for p in sorted(TASKS.glob("task-*/state.json")):
        st = json.loads(p.read_text())
        rows.append((st["id"], st["title"][:40], st["stage"], st.get("triage") or "-", WAITS_ON.get(st["stage"], "")))
    if not rows:
        print(f"no tasks in {TASKS}")
        return
    w = [max(len(r[i]) for r in rows + [("id", "title", "stage", "triage", "waits on")]) for i in range(5)]
    for r in [("id", "title", "stage", "triage", "waits on")] + rows:
        print("  ".join(c.ljust(w[i]) for i, c in enumerate(r)))


def cmd_show(a) -> None:
    st = load(a.id)
    print(f"task {st['id']}: {st['title']}\n  stage {st['stage']}  triage {st.get('triage') or '-'}  "
          f"zone {st.get('zone') or '-'}\n  worktree {st['worktree']}")
    cmd_check(a, quiet_ok=False)


def cmd_check(a, quiet_ok: bool = False) -> None:
    st = load(a.id)
    problems = checks(st)
    if problems:
        print(f"gate for {st['stage']} is shut:")
        for p in problems:
            print(f"  - {p}")
        sys.exit(1)
    if not quiet_ok:
        print(f"gate for {st['stage']} is open")


def cmd_advance(a) -> None:
    st = load(a.id)
    if st["stage"] == "done":
        sys.exit("task is done")
    problems = checks(st)
    if problems:
        cmd_check(a)
    tdir, cur = task_dir(st["id"]), st["stage"]
    if cur == "01_brief":
        f = brief_facts(st)
        st["triage"] = f["triage"]
        st["zone"] = "own" if "own" in f["paths"].values() else "delegate"
        st["spec"] = f["spec"]
        st["spec_approved"] = st["zone"] == "own"  # you ticked the spec box to pass this gate
        fill(tdir / "CONTEXT.md", {"TRIAGE": st["triage"], "ZONE": st["zone"]})
    nxt = STAGES[STAGES.index(cur) + 1] if cur != STAGES[-1] else "done"
    for src, name in COPY_IN.get(nxt, []):
        shutil.copyfile(tdir / src / "out.md", tdir / nxt / name)
    if nxt == "04_quiz":
        (tdir / nxt / "diff.patch").write_text(git(Path(st["worktree"]), "diff", f"{st['base']}...HEAD"))
    st["stage"] = nxt
    st["history"].append({"stage": nxt, "at": now()})
    save(st)
    if nxt != "done":
        set_current_stage(st)
    else:
        git(Path(st["repo"]), "worktree", "remove", st["worktree"], check=False)
    print(f"task {st['id']}: {cur} -> {nxt}")


def pi_command(st: dict) -> tuple[list[str], dict, Path]:
    tdir, stage = task_dir(st["id"]), st["stage"]
    files = [tdir / "CONTEXT.md", tdir / stage / "CONTEXT.md"]
    files += [tdir / stage / n for _, n in COPY_IN.get(stage, [])]
    if stage == "04_quiz":
        files.append(tdir / stage / "diff.patch")
    msg = (f"Do stage {stage} of task {st['id']} only, following its CONTEXT.md. "
           f"Write your result to {tdir / stage / 'out.md'}. Don't open other stage folders.")
    cmd = [PI_BIN, "-e", str(EXTENSION), *[f"@{f}" for f in files if f.exists()], msg]
    env = {"KYBER_TASK_DIR": str(tdir), "KYBER_STAGE": stage, "KYBER_AGENT": "1",
           "KYBER_SPEC_APPROVED": "1" if st.get("spec_approved") else "0"}
    return cmd, env, Path(st["worktree"])


def cmd_pi(a) -> None:
    st = load(a.id)
    if st["stage"] == "done":
        sys.exit("task is done")
    cmd, env, cwd = pi_command(st)
    print("cd " + str(cwd) + " && " + " ".join(f"{k}={v}" for k, v in env.items()) + " " +
          " ".join(json.dumps(c) if " " in c else c for c in cmd))
    if not a.dry_run:
        os.chdir(cwd)
        os.execvpe(cmd[0], cmd, {**os.environ, **env})


def main(argv: list[str] | None = None) -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    n = sub.add_parser("new")
    n.add_argument("id")
    n.add_argument("title")
    n.add_argument("request")
    n.add_argument("--repo", required=True)
    n.add_argument("--base", default="main")
    n.add_argument("--test", help="test command run in the worktree at the 03 gate")
    n.add_argument("--model", default="kyber-local")
    sub.add_parser("list")
    for name in ("show", "check", "advance"):
        sub.add_parser(name).add_argument("id")
    p = sub.add_parser("pi")
    p.add_argument("id")
    p.add_argument("--dry-run", action="store_true")
    a = ap.parse_args(argv)
    {"new": cmd_new, "list": cmd_list, "show": cmd_show, "check": cmd_check,
     "advance": cmd_advance, "pi": cmd_pi}[a.cmd](a)


if __name__ == "__main__":
    main()
