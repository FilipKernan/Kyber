#!/usr/bin/env python3
"""Run Kyber as systemd user services, so it starts at boot and restarts after a crash.

  kyber_services.py install     install or update the services and start them (safe to re-run)
  kyber_services.py status      what is running
  kyber_services.py uninstall   stop and remove Kyber's services (not Hermes' own)

Run as `scripts/kyber-up.sh service [status|uninstall]`. Stdlib only (Python 3.10+).
"""
from __future__ import annotations

import getpass
import os
import re
import shutil
import socket
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
HOME = Path.home()
CONFIG = Path(os.environ.get("XDG_CONFIG_HOME") or HOME / ".config")
STATE = Path(os.environ.get("XDG_STATE_HOME") or HOME / ".local" / "state") / "kyber"
UNITS = CONFIG / "systemd" / "user"
ENV_FILE = CONFIG / "kyber" / "service.env"
# Settings of `kyber-up.sh desktop` that the services have to keep.
KEPT = ("KYBER_MODEL", "KYBER_MODELS", "KYBER_ALIAS", "KYBER_PORT", "KYBER_CTX", "KYBER_DSPARK",
        "LLAMA_SERVER", "LD_LIBRARY_PATH", "XDG_STATE_HOME")
LLAMA, PROXY, GATEWAY = "kyber-llama.service", "kyber-models.service", "kyber-mcp-gateway.service"
MONITOR, TIMER = "kyber-monitor.service", "kyber-monitor.timer"
HERMES = "hermes-gateway.service"   # Hermes writes and owns this one
OURS = (LLAMA, PROXY, GATEWAY, MONITOR, TIMER)
GATEWAY_RUN = ROOT / "mcp" / "out" / "docker" / "run.sh"
MONITOR_CONFIG = ROOT / "rig" / "monitor" / "config.toml"
MATRIX_COMPOSE = ROOT / "gateway" / "compose.yaml"
MCP_COMPOSE = ROOT / "mcp" / "compose.yaml"


def say(text: str) -> None:
    print(f"   {text}", flush=True)


def die(text: str):
    sys.exit(f"   stop {text}")


def run(*argv: str, **kw) -> int:
    return subprocess.run(argv, **kw).returncode


def systemctl(*args: str) -> None:
    if run("systemctl", "--user", *args):
        die(f"systemctl --user {' '.join(args)} failed (above)")


def active(unit: str) -> bool:
    return run("systemctl", "--user", "is-active", "--quiet", unit) == 0


# --------------------------------------------------------------------------- settings

def settings() -> dict[str, str]:
    """This shell's settings win, then the last install's, then what kyber-up is running now."""
    values = {}
    running = STATE / "llama-server.model"
    if running.is_file():
        model = running.read_text().strip()
        values["KYBER_MODEL"] = model.removesuffix(" +dspark")
        if model.endswith(" +dspark"):
            values["KYBER_DSPARK"] = "1"
    if ENV_FILE.is_file():
        values.update(line.split("=", 1) for line in ENV_FILE.read_text().splitlines() if "=" in line)
    # Marlin fails at tool calls (docs/model-roster.md): boot it only when this shell says so.
    if "marlin" in values.get("KYBER_MODEL", "").lower() and not os.environ.get("KYBER_MODEL"):
        del values["KYBER_MODEL"]
        say("note: Marlin was the last model, and it fails at tool calls, so the services get Ornith. "
            "To boot Marlin anyway: KYBER_MODEL=marlin kyber-up.sh service")
    values.update({k: os.environ[k] for k in KEPT if os.environ.get(k)})
    wanted = values.get("LLAMA_SERVER", "llama-server")
    found = shutil.which(wanted)
    if not found:
        die(f"{wanted} not found; put it on PATH or set LLAMA_SERVER to the binary, then re-run")
    values["LLAMA_SERVER"] = os.path.abspath(found)
    values["PATH"] = os.environ["PATH"]   # services start with a bare PATH
    return values


def save_settings(values: dict[str, str]) -> None:
    ENV_FILE.parent.mkdir(parents=True, exist_ok=True)
    ENV_FILE.write_text("".join(f"{k}={v}\n" for k, v in values.items()))
    ENV_FILE.chmod(0o600)


# --------------------------------------------------------------------------- units

def literal(value) -> str:
    return str(value).replace("%", "%%")


def quoted(value) -> str:
    return '"' + literal(value).replace("\\", "\\\\").replace('"', '\\"') + '"'


def service(what: str, exec_start: str, env: dict | None = None) -> str:
    """A long-running unit that is restarted forever, whatever way it ended."""
    lines = ["[Unit]", f"Description={what}", "StartLimitIntervalSec=0", "", "[Service]",
             f"EnvironmentFile={literal(ENV_FILE)}",
             *(f"Environment={quoted(f'{k}={v}')}" for k, v in (env or {}).items()),
             f"WorkingDirectory={literal(ROOT)}", f"ExecStart={exec_start}",
             "Restart=always", "RestartSec=10", "", "[Install]", "WantedBy=default.target"]
    return "\n".join(lines) + "\n"


def units() -> dict[str, str]:
    """The units for what is set up on this machine."""
    proxy = ROOT / "models" / "target" / "release" / "kyber-models"
    out = {
        LLAMA: service("Kyber model server (llama-server)",
                       f"/usr/bin/env bash {quoted(ROOT / 'scripts' / 'kyber-up.sh')} serve"),
        PROXY: service("Kyber fixed model names", f"{quoted(proxy)} serve",
                       {"KYBER_ROSTER": ROOT / "models" / "roster.yaml"}),
    }
    if GATEWAY_RUN.is_file():
        out[GATEWAY] = service("Kyber MCP gateway (Docker MCP Gateway)", quoted(GATEWAY_RUN),
                               {"KYBER_MCP": ROOT / "mcp" / "target" / "release" / "kyber-mcp"})
    else:
        say("skip MCP gateway: not set up yet. Run: kyber-up.sh mcp, then kyber-up.sh service again")
    if MONITOR_CONFIG.is_file():
        monitor = ROOT / "rig" / "monitor" / "target" / "release" / "kyber-monitor"
        out[MONITOR] = "\n".join([
            "[Unit]", "Description=Kyber rig monitor, one pass", "", "[Service]", "Type=oneshot",
            f"EnvironmentFile={literal(ENV_FILE)}", f"WorkingDirectory={literal(ROOT)}",
            f"ExecStart={quoted(monitor)} --once --config {quoted(MONITOR_CONFIG)}",
            "SuccessExitStatus=1 2"]) + "\n"
        out[TIMER] = "\n".join([
            "[Unit]", "Description=Kyber rig monitor, every minute", "", "[Timer]", "OnStartupSec=1min",
            "OnUnitActiveSec=1min", "", "[Install]", "WantedBy=timers.target"]) + "\n"
    else:
        say("skip rig monitor: no rig/monitor/config.toml (copy config.example.toml there and edit it)")
    return out


def build(planned: dict[str, str]) -> None:
    crates = {PROXY: ["models"], GATEWAY: ["mcp", "--bin", "kyber-mcp"], MONITOR: ["rig/monitor"]}
    env = {k: v for k, v in os.environ.items() if k != "CARGO_TARGET_DIR"}
    for unit, (crate, *extra) in crates.items():
        if unit in planned:
            say(f"building {crate} (a few minutes the first time)")
            if run("cargo", "build", "-q", "--release", "--locked", "--manifest-path",
                   str(ROOT / crate / "Cargo.toml"), *extra, env=env):
                die(f"{crate} didn't build (above)")


# --------------------------------------------------------------------------- install

def ports(planned: dict[str, str], values: dict[str, str]) -> dict[str, list[int]]:
    out = {LLAMA: [int(values.get("KYBER_PORT", "8080"))]}
    roster = (ROOT / "models" / "roster.yaml").read_text()
    out[PROXY] = [int(p) for p in re.findall(r"^listen:.*:(\d+)\s*$", roster, re.M)]
    if GATEWAY in planned:
        out[GATEWAY] = sorted({int(p) for p in re.findall(r"--port (\d+)", GATEWAY_RUN.read_text())})
    return out


def listening(port: int) -> bool:
    with socket.socket() as s:
        s.settimeout(1)
        return s.connect_ex(("127.0.0.1", port)) == 0


def free_the_ports(planned: dict[str, str], values: dict[str, str]) -> None:
    """Stop what kyber-up and kyber-models started by hand; refuse if anyone else holds a port."""
    run("bash", str(ROOT / "scripts" / "kyber-up.sh"), "stop-manual", env={**os.environ, **values})
    proxy = ROOT / "models" / "target" / "release" / "kyber-models"
    if proxy.is_file() and not active(PROXY):
        run(str(proxy), "stop")
    for unit, wanted in ports(planned, values).items():
        if active(unit):
            continue   # it's ours
        for port in wanted:
            for _ in range(10):
                if not listening(port):
                    break
                time.sleep(0.5)
            else:
                die(f"something else is listening on :{port}, which {unit} needs. "
                    f"Stop it (see: ss -ltnp 'sport = :{port}') and re-run.")


def linger() -> None:
    """Without this, user services only run while you're logged in."""
    user = getpass.getuser()
    if run("loginctl", "enable-linger", user) and run("sudo", "loginctl", "enable-linger", user):
        say(f"warn couldn't turn on lingering; run: sudo loginctl enable-linger {user}")


def hermes_gateway() -> None:
    if run("systemctl", "--user", "cat", HERMES, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) == 0:
        systemctl("enable", "--now", HERMES)
    elif shutil.which("hermes"):
        run("hermes", "gateway", "stop")   # one started by hand would clash with the service
        if run("hermes", "gateway", "install", "--start-now", "--start-on-login"):
            say("warn Hermes couldn't install its gateway service (above)")
    else:
        say("skip Hermes gateway: hermes isn't installed")


def containers() -> list[tuple[Path, list[str], list[str]]]:
    """(compose file, services to name, container names) for what was set up here."""
    out = []
    if (ROOT / "gateway" / "data" / "homeserver.yaml").is_file():
        out.append((MATRIX_COMPOSE, [], ["kyber-synapse"]))
    if GATEWAY_RUN.is_file():
        out.append((MCP_COMPOSE, ["playwright", "papers"], ["kyber-playwright", "kyber-papers"]))
    return out


def start_containers() -> None:
    """Docker restarts them after a crash or reboot, but not one that was stopped by hand."""
    for compose, services, names in containers():
        if run("docker", "compose", "-f", str(compose), "up", "-d", *services):
            say(f"warn couldn't start {' '.join(names)} (above)")


def output(*argv: str) -> str:
    try:
        return subprocess.run(argv, capture_output=True, text=True).stdout
    except FileNotFoundError:
        return ""


def container_status() -> None:
    for compose, services, names in containers():
        for name in names:
            up = output("docker", "inspect", "-f", "{{.State.Running}}", name).strip() == "true"
            fix = " ".join(["docker compose -f", str(compose), "up -d", *services])
            print(f"   {name:<26} {'running' if up else f'not running ({fix})'}")
        if compose == MATRIX_COMPOSE:
            # Your phone reaches Synapse through this. `--bg` keeps it across reboots.
            up = "localhost:8008" in output("tailscale", "serve", "status")
            fix = "sudo tailscale serve --bg --https=443 localhost:8008"
            print(f"   {'tailscale-serve':<26} {'running' if up else f'not running ({fix})'}")


def check_system_services() -> None:
    """Synapse and the MCP containers need Docker at boot; your phone needs Tailscale."""
    for name in ("docker", "tailscaled"):
        if run("systemctl", "is-enabled", "--quiet", f"{name}.service"):
            say(f"warn {name} doesn't start at boot; run: sudo systemctl enable --now {name}")


def install() -> None:
    values = settings()
    planned = units()
    build(planned)
    free_the_ports(planned, values)
    save_settings(values)
    UNITS.mkdir(parents=True, exist_ok=True)
    for name, text in planned.items():
        (UNITS / name).write_text(text)
    start = [n for n in planned if n != MONITOR]   # the timer runs that one
    systemctl("daemon-reload")
    systemctl("enable", *start)
    systemctl("restart", *start)
    linger()
    start_containers()
    hermes_gateway()
    check_system_services()
    say(f"ok   installed: {' '.join(planned)}")
    say(f"     settings are in {ENV_FILE}; logs: journalctl --user -u kyber-llama -f")
    say("     the model takes a while to load; check with: kyber-up.sh service status")


def status() -> None:
    for unit in (*OURS, HERMES):
        if unit == MONITOR:
            continue   # runs for a moment each minute; the timer is what matters
        if unit != HERMES and not (UNITS / unit).is_file():
            state = "not installed"
        else:
            state = "running" if active(unit) else f"not running (journalctl --user -u {unit})"
        print(f"   {unit:<26} {state}")
    container_status()


def uninstall() -> None:
    present = [n for n in OURS if (UNITS / n).is_file()]
    if present:
        systemctl("disable", "--now", *present)
        for name in present:
            (UNITS / name).unlink()
        systemctl("daemon-reload")
    say(f"removed: {' '.join(present) or 'nothing was installed'} (Hermes' own service is untouched)")


def main(argv: list[str]) -> None:
    commands = {"install": install, "status": status, "uninstall": uninstall}
    name = argv[0] if argv else "install"
    if name not in commands or len(argv) > 1:
        sys.exit(__doc__)
    commands[name]()


if __name__ == "__main__":
    main(sys.argv[1:])
