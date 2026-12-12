#!/usr/bin/env python3
"""Read-only MCP server over the markdown task queue, for Dispatcher and the morning cron.

Tools: list_tasks, show_task. No tool creates, advances or changes a task: those stay
with you and kyber_task.py, so a bot can report the queue but never move a gate.

  python3 pi/runner/tasks_mcp.py                 stdio (Hermes or Pi spawns it)
  python3 pi/runner/tasks_mcp.py --http 8941     streamable HTTP on 127.0.0.1:8941/mcp

Needs: pip install "mcp>=2.3,<3". Reads KYBER_TASKS_DIR like the runner.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import kyber_task as kt  # noqa: E402


def list_tasks(include_done: bool = False) -> list[dict]:
    out = []
    for p in sorted(kt.TASKS.glob("task-*/state.json")):
        st = json.loads(p.read_text())
        if st["stage"] == "done" and not include_done:
            continue
        out.append({"id": st["id"], "title": st["title"], "stage": st["stage"],
                    "triage": st.get("triage") or None, "waits_on": kt.WAITS_ON.get(st["stage"], ""),
                    "since": st["history"][-1]["at"]})
    return out


def show_task(task_id: str) -> dict:
    if not kt.re.fullmatch(r"[A-Za-z0-9._-]+", task_id):
        return {"error": "task id: letters, digits, . _ - only"}
    p = kt.task_dir(task_id) / "state.json"
    if not p.exists():
        return {"error": f"no task {task_id}"}
    st = json.loads(p.read_text())
    try:
        problems = kt.checks(st)
    except Exception as e:  # a half-filled out.md shouldn't break the report
        problems = [f"couldn't run gate checks: {e}"]
    keep = ("id", "title", "stage", "triage", "zone", "branch", "history")
    return {**{k: st.get(k) for k in keep}, "gate_open": not problems, "gate_problems": problems}


def main() -> None:
    from mcp.server.mcpserver import MCPServer

    ap = argparse.ArgumentParser()
    ap.add_argument("--http", type=int, metavar="PORT")
    a = ap.parse_args()
    server = MCPServer("kyber-tasks")
    server.tool(description="List Pi code tasks in the queue: stage, triage and what each waits on.")(list_tasks)
    server.tool(description="One task's state and what still keeps its current gate shut.")(show_task)
    if a.http:
        server.run("streamable-http", host="127.0.0.1", port=a.http)
    else:
        server.run("stdio")


if __name__ == "__main__":
    main()
