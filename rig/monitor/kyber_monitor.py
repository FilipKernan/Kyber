#!/usr/bin/env python3
"""Kyber rig monitor: plain checks, no LLM.

Watches GPU temps (core + HBM), VRAM, ECC errors, PCIe link, disk space,
pinned driver/CUDA versions, and whether the expected models are loaded on
the local endpoint. Sends an alert when a check starts failing and again when
it clears, so a stuck problem doesn't spam your phone.

Usage:
    python3 kyber_monitor.py --config config.toml --once      # cron / systemd timer
    python3 kyber_monitor.py --config config.toml --interval 60
    python3 kyber_monitor.py --config config.toml --once --dry-run

Stdlib only (Python 3.11+ for tomllib).
"""
from __future__ import annotations

import argparse
import csv
import io
import json
import re
import shutil
import subprocess
import sys
import time
import tomllib
import urllib.request
from dataclasses import dataclass, field
from pathlib import Path

# --------------------------------------------------------------------------- data

SMI_FIELDS = [
    "index",
    "name",
    "temperature.gpu",
    "temperature.memory",          # HBM temperature on V100
    "memory.used",
    "memory.total",
    "pcie.link.gen.current",
    "pcie.link.width.current",
    "ecc.errors.corrected.volatile.total",
    "ecc.errors.uncorrected.volatile.total",
    "driver_version",
]


@dataclass
class Gpu:
    index: int
    name: str
    temp_c: float | None
    hbm_temp_c: float | None
    mem_used_mib: float | None
    mem_total_mib: float | None
    pcie_gen: int | None
    pcie_width: int | None
    ecc_corrected: int | None
    ecc_uncorrected: int | None
    driver: str | None

    @property
    def vram_pct(self) -> float | None:
        if self.mem_used_mib is None or not self.mem_total_mib:
            return None
        return 100.0 * self.mem_used_mib / self.mem_total_mib


@dataclass(frozen=True)
class Alert:
    key: str          # stable id, used for de-duplication
    level: str        # "warn" | "crit"
    message: str


@dataclass
class Snapshot:
    gpus: list[Gpu] = field(default_factory=list)
    disks: dict[str, float] = field(default_factory=dict)      # mount -> free %
    models: list[str] | None = None                            # None = endpoint unreachable
    cuda_toolkit: str | None = None
    errors: list[str] = field(default_factory=list)            # collector failures


# --------------------------------------------------------------------------- parsing

def _num(v: str, cast=float):
    v = v.strip()
    if not v or v.startswith("[") or v.upper() in {"N/A", "NOT SUPPORTED"}:
        return None
    try:
        return cast(v)
    except ValueError:
        return None


def parse_smi_csv(text: str) -> list[Gpu]:
    """Parse `nvidia-smi --query-gpu=<SMI_FIELDS> --format=csv,noheader,nounits`."""
    gpus = []
    for row in csv.reader(io.StringIO(text)):
        if not row or not row[0].strip():
            continue
        r = [c.strip() for c in row]
        if len(r) < len(SMI_FIELDS):
            continue
        gpus.append(Gpu(
            index=int(r[0]),
            name=r[1],
            temp_c=_num(r[2]),
            hbm_temp_c=_num(r[3]),
            mem_used_mib=_num(r[4]),
            mem_total_mib=_num(r[5]),
            pcie_gen=_num(r[6], int),
            pcie_width=_num(r[7], int),
            ecc_corrected=_num(r[8], int),
            ecc_uncorrected=_num(r[9], int),
            driver=r[10] or None,
        ))
    return gpus


def parse_nvcc_version(text: str) -> str | None:
    m = re.search(r"release (\d+\.\d+)", text)
    return m.group(1) if m else None


# --------------------------------------------------------------------------- collectors

def collect(cfg: dict) -> Snapshot:
    snap = Snapshot()

    smi = cfg.get("nvidia_smi", "nvidia-smi")
    try:
        out = subprocess.run(
            [smi, f"--query-gpu={','.join(SMI_FIELDS)}", "--format=csv,noheader,nounits"],
            capture_output=True, text=True, timeout=20, check=True,
        ).stdout
        snap.gpus = parse_smi_csv(out)
    except (OSError, subprocess.SubprocessError) as e:
        snap.errors.append(f"nvidia-smi failed: {e}")

    for mount in cfg.get("disk", {}).get("mounts", ["/"]):
        try:
            u = shutil.disk_usage(mount)
            snap.disks[mount] = 100.0 * u.free / u.total
        except OSError as e:
            snap.errors.append(f"disk {mount}: {e}")

    ep = cfg.get("endpoint", {})
    if ep.get("base_url"):
        try:
            with urllib.request.urlopen(ep["base_url"].rstrip("/") + "/models", timeout=5) as r:
                snap.models = [m["id"] for m in json.loads(r.read()).get("data", [])]
        except (OSError, ValueError, KeyError):
            snap.models = None

    if cfg.get("pins", {}).get("cuda_toolkit"):
        try:
            out = subprocess.run(["nvcc", "--version"], capture_output=True, text=True, timeout=10).stdout
            snap.cuda_toolkit = parse_nvcc_version(out)
        except (OSError, subprocess.SubprocessError):
            snap.errors.append("nvcc not found")

    return snap


# --------------------------------------------------------------------------- checks

def check(snap: Snapshot, cfg: dict) -> list[Alert]:
    t = cfg.get("thresholds", {})
    pins = cfg.get("pins", {})
    alerts: list[Alert] = []

    for err in snap.errors:
        alerts.append(Alert(f"collector:{err.split(':')[0]}", "warn", err))

    expected = cfg.get("gpu", {}).get("expected_count")
    if expected is not None and len(snap.gpus) != expected and not any("nvidia-smi" in e for e in snap.errors):
        alerts.append(Alert("gpu:count", "crit", f"{len(snap.gpus)} GPUs visible, expected {expected}"))

    for g in snap.gpus:
        p = f"gpu{g.index}"
        if g.temp_c is not None and g.temp_c >= t.get("gpu_temp_crit_c", 85):
            alerts.append(Alert(f"{p}:temp", "crit", f"GPU{g.index} core {g.temp_c:.0f}°C"))
        elif g.temp_c is not None and g.temp_c >= t.get("gpu_temp_warn_c", 80):
            alerts.append(Alert(f"{p}:temp", "warn", f"GPU{g.index} core {g.temp_c:.0f}°C"))

        if g.hbm_temp_c is not None and g.hbm_temp_c >= t.get("hbm_temp_crit_c", 90):
            alerts.append(Alert(f"{p}:hbm", "crit", f"GPU{g.index} HBM {g.hbm_temp_c:.0f}°C"))
        elif g.hbm_temp_c is not None and g.hbm_temp_c >= t.get("hbm_temp_warn_c", 85):
            alerts.append(Alert(f"{p}:hbm", "warn", f"GPU{g.index} HBM {g.hbm_temp_c:.0f}°C"))

        if g.vram_pct is not None and g.vram_pct >= t.get("vram_warn_pct", 97):
            alerts.append(Alert(f"{p}:vram", "warn", f"GPU{g.index} VRAM {g.vram_pct:.0f}% used"))

        if g.ecc_uncorrected:
            alerts.append(Alert(f"{p}:ecc_unc", "crit",
                                f"GPU{g.index} {g.ecc_uncorrected} uncorrected ECC errors (HBM overclock? roll back)"))
        if g.ecc_corrected and g.ecc_corrected >= t.get("ecc_corrected_warn", 1):
            alerts.append(Alert(f"{p}:ecc_cor", "warn", f"GPU{g.index} {g.ecc_corrected} corrected ECC errors"))

        want_gen, want_w = t.get("pcie_gen_min"), t.get("pcie_width_min")
        # Idle GPUs drop link gen to save power; only width is a reliable idle signal.
        if want_w and g.pcie_width is not None and g.pcie_width < want_w:
            alerts.append(Alert(f"{p}:pcie", "warn", f"GPU{g.index} PCIe x{g.pcie_width}, expected x{want_w}"))
        if want_gen and g.pcie_gen is not None and g.pcie_gen < want_gen and (g.vram_pct or 0) > 50:
            alerts.append(Alert(f"{p}:pciegen", "warn", f"GPU{g.index} PCIe Gen{g.pcie_gen} under load"))

        if pins.get("driver") and g.driver and g.driver != pins["driver"]:
            alerts.append(Alert("pin:driver", "crit", f"Driver {g.driver}, pinned {pins['driver']}"))

    for mount, free in snap.disks.items():
        if free <= t.get("disk_free_crit_pct", 5):
            alerts.append(Alert(f"disk:{mount}", "crit", f"{mount} {free:.1f}% free"))
        elif free <= t.get("disk_free_warn_pct", 10):
            alerts.append(Alert(f"disk:{mount}", "warn", f"{mount} {free:.1f}% free"))

    if pins.get("cuda_toolkit") and snap.cuda_toolkit and snap.cuda_toolkit != pins["cuda_toolkit"]:
        alerts.append(Alert("pin:cuda", "crit", f"CUDA toolkit {snap.cuda_toolkit}, pinned {pins['cuda_toolkit']}"))

    ep = cfg.get("endpoint", {})
    if ep.get("base_url"):
        if snap.models is None:
            alerts.append(Alert("endpoint:down", "crit", f"Model endpoint {ep['base_url']} unreachable"))
        else:
            for m in ep.get("expected_models", []):
                if m not in snap.models:
                    alerts.append(Alert(f"endpoint:model:{m}", "warn", f"Model '{m}' not loaded"))

    return alerts


# --------------------------------------------------------------------------- de-dup + sinks

def diff_alerts(active: dict[str, str], current: list[Alert]) -> tuple[list[Alert], list[str]]:
    """Return (new or changed alerts, keys that cleared). `active` maps key -> last message."""
    cur = {a.key: a for a in current}
    fired = [a for a in current if active.get(a.key) != f"{a.level}|{a.message}"]
    cleared = [k for k in active if k not in cur]
    return fired, cleared


def format_message(fired: list[Alert], cleared: list[str], host: str) -> str:
    lines = [f"[kyber-rig {host}]"]
    for a in sorted(fired, key=lambda a: (a.level != "crit", a.key)):
        lines.append(f"{'🔴' if a.level == 'crit' else '🟡'} {a.message}")
    for k in sorted(cleared):
        lines.append(f"🟢 cleared: {k}")
    return "\n".join(lines)


def send(message: str, cfg: dict, dry_run: bool) -> None:
    print(message, flush=True)
    cmd = cfg.get("alerts", {}).get("command")
    if dry_run or not cmd:
        return
    # e.g. ["hermes", "send", "--to", "matrix", "--quiet"]; message goes on stdin.
    try:
        subprocess.run(cmd, input=message, text=True, timeout=30, check=True)
    except (OSError, subprocess.SubprocessError) as e:
        print(f"alert command failed: {e}", file=sys.stderr)


# --------------------------------------------------------------------------- main

def run_once(cfg: dict, state_path: Path, dry_run: bool) -> int:
    active = json.loads(state_path.read_text()) if state_path.exists() else {}
    alerts = check(collect(cfg), cfg)
    fired, cleared = diff_alerts(active, alerts)
    if fired or cleared:
        send(format_message(fired, cleared, cfg.get("host", "rig")), cfg, dry_run)
    if not dry_run:
        state_path.parent.mkdir(parents=True, exist_ok=True)
        state_path.write_text(json.dumps({a.key: f"{a.level}|{a.message}" for a in alerts}))
    return 2 if any(a.level == "crit" for a in alerts) else (1 if alerts else 0)


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--config", type=Path, default=Path(__file__).with_name("config.toml"))
    ap.add_argument("--state", type=Path, default=Path.home() / ".local/state/kyber-monitor/active.json")
    mode = ap.add_mutually_exclusive_group()
    mode.add_argument("--once", action="store_true", help="one pass, exit code 0 ok / 1 warn / 2 crit")
    mode.add_argument("--interval", type=int, help="seconds between passes")
    ap.add_argument("--dry-run", action="store_true", help="print only; don't send or save state")
    args = ap.parse_args(argv)

    cfg = tomllib.loads(args.config.read_text())
    if args.interval:
        while True:
            run_once(cfg, args.state, args.dry_run)
            time.sleep(args.interval)
    return run_once(cfg, args.state, args.dry_run)


if __name__ == "__main__":
    sys.exit(main())
