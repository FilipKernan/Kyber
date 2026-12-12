#!/usr/bin/env python3
"""Create Kyber's bots as Hermes agents and keep them in sync with this folder.

  setup.py                   show what would change for every bot (no writes)
  setup.py apply             do it: create agents, write SOUL.md, merge config.yaml, add cron jobs
  setup.py apply scout bench only those bots

Per bot, config.yaml gets these layers, in order:
  1. profiles/common.yaml              approvals, no cron-made cron, memory
  2. sandbox/out/<bot>.yaml            step 4 Docker sandbox, if rendered
  3. ../mcp/out/hermes/<bot>.yaml      step 3 MCP tools, if rendered
  4. profiles/<bot>/overlay.yaml       bot-specific extras
Dicts merge key by key; lists are replaced, except approvals.deny, which is the union.
The old config.yaml and SOUL.md are kept as *.bak-<time> before any change.

Cron jobs from bots.toml are created paused (resume with `hermes -p <agent> cron resume <name>`).
An existing job with the same name is left alone.

Needs PyYAML (`python3 -m pip install pyyaml`) and the `hermes` command.
"""

from __future__ import annotations

import argparse
import copy
import difflib
import json
import os
import shutil
import subprocess
import sys
import time
import tomllib
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent
HERMES_HOME = Path(os.environ.get("HERMES_HOME", Path.home() / ".hermes"))
HERMES = os.environ.get("KYBER_HERMES_BIN", "hermes")
TIMEZONE = os.environ.get("KYBER_TIMEZONE", "America/Denver")
UNION_LISTS = {("approvals", "deny")}

try:
    import yaml
except ImportError:  # plan still explains what's missing
    yaml = None


def need_yaml():
    if yaml is None:
        sys.exit("PyYAML is needed: python3 -m pip install pyyaml")


# --------------------------------------------------------------------------- pure helpers

def deep_merge(base: dict, over: dict, path: tuple = ()) -> dict:
    out = copy.deepcopy(base)
    for k, v in (over or {}).items():
        here = path + (k,)
        if isinstance(v, dict) and isinstance(out.get(k), dict):
            out[k] = deep_merge(out[k], v, here)
        elif here in UNION_LISTS and isinstance(v, list) and isinstance(out.get(k), list):
            out[k] = out[k] + [x for x in v if x not in out[k]]
        else:
            out[k] = copy.deepcopy(v)
    return out


def agent_of(bots: dict, bot: str) -> str:
    return bots[bot].get("agent", bot)


def agent_dir(agent: str) -> Path:
    return HERMES_HOME if agent == "default" else HERMES_HOME / "profiles" / agent


def cron_create_cmd(agent: str, job: dict) -> list[str]:
    cmd = [HERMES, "-p", agent, "cron", "create", job["schedule"], job["prompt"],
           "--name", job["name"], "--deliver", job.get("deliver", "matrix"),
           "--timezone", job.get("timezone", TIMEZONE),
           "--paused", "--paused-reason", "Created by Kyber setup; resume when ready"]
    for skill in job.get("skills", []):
        cmd += ["--skill", skill]
    if job.get("workdir"):
        cmd += ["--workdir", job["workdir"]]
    return cmd


def existing_job_names(agent: str) -> set[str]:
    path = agent_dir(agent) / "cron" / "jobs.json"
    if not path.exists():
        return set()
    try:
        data = json.loads(path.read_text())
    except ValueError:
        return set()
    jobs = data.get("jobs", data) if isinstance(data, dict) else data
    return {j.get("name") for j in jobs if isinstance(j, dict)}


# --------------------------------------------------------------------------- layers

def read_yaml(path: Path) -> dict:
    if not path.exists():
        return {}
    need_yaml()
    return yaml.safe_load(path.read_text()) or {}


def layers(bot: str) -> list[tuple[str, Path]]:
    return [
        ("common", HERE / "profiles" / "common.yaml"),
        ("sandbox", HERE / "sandbox" / "out" / f"{bot}.yaml"),
        ("mcp", REPO / "mcp" / "out" / "hermes" / f"{bot}.yaml"),
        ("overlay", HERE / "profiles" / bot / "overlay.yaml"),
    ]


def desired_config(bot: str, current: dict) -> tuple[dict, list[str]]:
    cfg, used = current, []
    for name, path in layers(bot):
        if path.exists():
            cfg = deep_merge(cfg, read_yaml(path))
            used.append(name)
    return cfg, used


def dump(d: dict) -> str:
    need_yaml()
    return yaml.safe_dump(d, sort_keys=False, default_flow_style=False, allow_unicode=True)


def backup(path: Path) -> None:
    if path.exists():
        shutil.copy2(path, path.with_name(f"{path.name}.bak-{time.strftime('%Y%m%d-%H%M%S')}"))


# --------------------------------------------------------------------------- run

def run(cmd: list[str], dry: bool) -> None:
    print("  $ " + " ".join(json.dumps(c) if " " in c else c for c in cmd))
    if not dry:
        subprocess.run(cmd, check=True)


def sync(bot: str, bots: dict, dry: bool) -> None:
    spec, agent = bots[bot], agent_of(bots, bot)
    home = agent_dir(agent)
    print(f"\n== {bot} (Hermes agent '{agent}')")

    if not home.exists():
        run([HERMES, "profile", "create", agent, "--description", spec["description"]], dry)
    if dry and not home.exists():
        print("  (agent doesn't exist yet: SOUL.md, config.yaml and cron follow once it's created)")
        for job in spec.get("cron", []):
            print("  would add paused cron job:", job["name"], job["schedule"])
        return

    soul_src = HERE / "profiles" / bot / "SOUL.md"
    soul_dst = home / "SOUL.md"
    if not soul_dst.exists() or soul_dst.read_text() != soul_src.read_text():
        print(f"  SOUL.md -> {soul_dst}")
        if not dry:
            backup(soul_dst)
            shutil.copyfile(soul_src, soul_dst)

    cfg_path = home / "config.yaml"
    current = read_yaml(cfg_path)
    want, used = desired_config(bot, current)
    print(f"  config layers: {', '.join(used)}")
    missing = [n for n, p in layers(bot) if not p.exists() and n in ("sandbox", "mcp")]
    if missing:
        print(f"  not rendered yet (skipped): {', '.join(missing)}")
    if want != current:
        diff = difflib.unified_diff(dump(current).splitlines(), dump(want).splitlines(),
                                    "config.yaml (now)", "config.yaml (after)", lineterm="", n=1)
        for line in diff:
            print("    " + line)
        if not dry:
            backup(cfg_path)
            cfg_path.write_text("# Managed in part by Kyber bots/setup.py; edits to managed keys are overwritten.\n" + dump(want))
    else:
        print("  config.yaml already up to date")

    have = existing_job_names(agent)
    for job in spec.get("cron", []):
        if job["name"] in have:
            print(f"  cron job {job['name']} already exists (left as is)")
        else:
            run(cron_create_cmd(agent, job), dry)


def main(argv: list[str] | None = None) -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("command", nargs="?", default="plan", choices=["plan", "apply"])
    ap.add_argument("bots", nargs="*")
    ap.add_argument("--config", type=Path, default=HERE / "profiles" / "bots.toml")
    args = ap.parse_args(argv)
    bots = tomllib.loads(args.config.read_text())["bots"]
    names = args.bots or list(bots)
    unknown = [b for b in names if b not in bots]
    if unknown:
        sys.exit(f"unknown bot(s): {', '.join(unknown)}")
    need_yaml()
    for bot in names:
        sync(bot, bots, dry=args.command == "plan")
    if args.command == "plan":
        print("\nNothing was changed. Run `bots/setup.py apply` to do it.")
    else:
        print("\nDone. Restart the gateway so every agent reloads: hermes gateway restart")


if __name__ == "__main__":
    main()
