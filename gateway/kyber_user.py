#!/usr/bin/env python3
"""Add another person to Kyber, kept apart from you: their own Linux user, Hermes agent,
memory, Matrix login and room. Only the model server is shared.

  kyber_user.py add NAME      set NAME up (safe to re-run); run as yourself, not as root
  kyber_user.py verify NAME   check that the two of you are still kept apart

Stdlib only (Python 3.11+, like kyber_matrix.py). Run on the machine that has Synapse.
"""
from __future__ import annotations

import argparse
import getpass
import json
import os
import pwd
import re
import secrets
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

import kyber_matrix as km

ROOT = Path(__file__).resolve().parent.parent
MODEL_URL = f"http://127.0.0.1:{os.environ.get('KYBER_PORT', '8080')}"
# Any of these lets a user become root, or read other people's files.
PRIVILEGED = {"root", "sudo", "wheel", "adm", "disk", "docker", "lxd", "incus-admin"}
# Step 3 services that listen on 127.0.0.1 with no login: every user on the machine reaches them.
OPEN_SERVICES = {4929: "SurfSense (your paper store)", 8940: "papers server",
                 8931: "Playwright browser"}
# --non-interactive: no questions, no setup wizard, and no gateway service (add() installs that).
INSTALL_HERMES = "curl -fsSL https://hermes-agent.nousresearch.com/install.sh | bash -s -- --non-interactive"
# The installer writes its marker last, so a checkout without one stopped part way.
HERMES_READY = ('command -v hermes >/dev/null || exit 1; d="$HOME/.hermes/hermes-agent"; '
                '[ ! -d "$d" ] || [ -e "$d/.hermes-bootstrap-complete" ]')

PROFILE = "default"        # their own ~/.hermes: Hermes runs one gateway per user, from the default agent
MIN_PASSWORD = 8


def bot_of(name: str) -> str:
    return f"{name}-bot"


def env_path(machine, name: str) -> str:
    return f"{machine.home(name)}/.hermes/.env"


def state_path(machine, name: str) -> str:
    """Kept in their home, so their bot's token never lands in yours."""
    return f"{machine.home(name)}/.config/kyber/user.json"


def load_state(machine, name: str) -> dict:
    return json.loads(machine.read(name, state_path(machine, name)) or "{}")


def check_name(name: str, me: str) -> None:
    if not re.fullmatch(r"[a-z][a-z0-9]{1,30}", name):
        raise SystemExit(f"'{name}': use 2-31 lowercase letters and digits, starting with a letter")
    taken = {a["name"] for a in km.load_accounts()} | {"root", me}
    if name in taken:
        raise SystemExit(f"'{name}' is already used by Kyber or this machine; pick another name")


def new_password(name: str, ask) -> str:
    password = ask(f"Password for @{name} (they type it; used in Element): ")
    if len(password) < MIN_PASSWORD:
        raise SystemExit(f"use at least {MIN_PASSWORD} characters")
    if ask("Same password again: ") != password:
        raise SystemExit("the two passwords differ; nothing was created, run it again")
    return password


def register(user: str, password: str, display: str) -> dict:
    secret = km.yaml_value(km.HOMESERVER_YAML.read_text(), "registration_shared_secret")
    if not secret:
        raise SystemExit("registration_shared_secret missing from homeserver.yaml")
    nonce = km.api("GET", "/_synapse/admin/v1/register")["nonce"]
    return km.api("POST", "/_synapse/admin/v1/register", {
        "nonce": nonce, "username": user, "password": password, "admin": False,
        "displayname": display,
        "mac": km.registration_mac(secret, nonce, user, password, False),
    })


def matrix_setup(machine, name: str, ask=getpass.getpass) -> None:
    """Their account, their bot, and a room with only those two. Each step is saved as it's done."""
    state = load_state(machine, name)

    def save() -> None:
        machine.write(name, state_path(machine, name), json.dumps(state, indent=2))

    if "user_id" not in state:
        res = register(name, new_password(name, ask), name.capitalize())
        state["user_id"] = res["user_id"]
        save()
        km.api("POST", "/_matrix/client/v3/logout", {}, token=res["access_token"])  # we don't keep theirs
    if "bot" not in state:
        res = register(bot_of(name), secrets.token_urlsafe(24), f"{name.capitalize()}'s bot")
        state["bot"] = {k: res[k] for k in ("user_id", "access_token")}
        save()
    bot = state["bot"]
    if "room" not in state:
        # Their bot creates it, so no account of yours is ever inside.
        state["room"] = km.api("POST", "/_matrix/client/v3/createRoom", {
            "name": f"{name.capitalize()}'s Kyber", "preset": "private_chat", "is_direct": True,
            "invite": [state["user_id"]], "room_version": "12",
            "power_level_content_override": {"users": {state["user_id"]: 100}},
        }, token=bot["access_token"])["room_id"]
        save()
    path = env_path(machine, name)
    machine.write(name, path, km.merge_env(machine.read(name, path) or "", {
        "MATRIX_HOMESERVER": km.public_url(),
        "MATRIX_ACCESS_TOKEN": bot["access_token"],
        "MATRIX_USER_ID": bot["user_id"],
        "MATRIX_ALLOWED_USERS": state["user_id"],      # only them
        "MATRIX_ALLOWED_ROOMS": state["room"],
        "MATRIX_HOME_ROOM": state["room"],
        "MATRIX_E2EE_MODE": "off",
    }))


# --------------------------------------------------------------------------- the machine

class Machine:
    """The real one. Commands run as another user go through sudo."""

    def __init__(self):
        self.me = pwd.getpwuid(os.getuid()).pw_name

    def exists(self, user: str) -> bool:
        try:
            pwd.getpwnam(user)
            return True
        except KeyError:
            return False

    def account(self, user: str) -> tuple[int, str]:
        entry = pwd.getpwnam(user)
        return entry.pw_uid, entry.pw_dir

    def home(self, user: str) -> str:
        return self.account(user)[1]

    def profiles(self, user: str) -> list[str]:
        """Every Hermes agent's .env file in that user's home."""
        code, out = self.run(["sh", "-c", 'ls -1 "$1"/.env "$1"/profiles/*/.env 2>/dev/null; true', "_",
                              f"{self.home(user)}/.hermes"], user)
        return sorted(out.split()) if not code else []

    def _argv(self, argv: list[str], user: str) -> list[str]:
        if user == self.me:
            return argv
        # A clean login-like environment: nothing of yours (tokens, HERMES_HOME) goes across.
        # Only root has no home to set up a PATH in.
        home = "/root" if user == "root" else self.home(user)
        env = [f"HOME={home}", f"USER={user}", f"LOGNAME={user}",
               f"PATH={home}/.local/bin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"]
        if user != "root":
            env.append(f"XDG_RUNTIME_DIR=/run/user/{pwd.getpwnam(user).pw_uid}")
        return ["sudo", "-u", user, "env", "-i", *env, *argv]

    def run(self, argv: list[str], user: str | None = None, show: bool = False) -> tuple[int, str]:
        """(exit code, output). With show, the output goes to your terminal instead."""
        done = subprocess.run(self._argv(argv, user or self.me), cwd="/", text=True,
                              stdout=None if show else subprocess.PIPE)
        return done.returncode, done.stdout or ""

    def read(self, user: str, path: str) -> str | None:
        code, out = self.run(["sh", "-c", 'test -f "$1" || exit 3; cat "$1"', "_", path], user)
        if code == 3:
            return None
        if code:
            raise SystemExit(f"couldn't read {path} as {user}")
        return out

    def write(self, user: str, path: str, text: str) -> None:
        # Through stdin, so tokens never show in the process list. Mode 600.
        script = 'umask 077; mkdir -p "$(dirname "$1")" && cat >"$1" && chmod 600 "$1"'
        done = subprocess.run(self._argv(["sh", "-c", script, "_", path], user), cwd="/", text=True, input=text)
        if done.returncode:
            raise SystemExit(f"couldn't write {path} as {user}")

    def get(self, url: str) -> str | None:
        """The body of a local URL; "" for any HTTP error, None if nothing is listening."""
        try:
            with urllib.request.urlopen(url, timeout=10) as r:
                return r.read().decode(errors="replace")
        except urllib.error.HTTPError:
            return ""
        except OSError:
            return None


# --------------------------------------------------------------------------- add

def must(machine, argv: list[str], user: str, show: bool = False) -> str:
    code, out = machine.run(argv, user=user, show=show)
    if code:
        raise SystemExit(f"failed as {user}: {' '.join(argv)[:200]}")
    return out


def served_model(machine) -> str:
    body = machine.get(f"{MODEL_URL}/v1/models")
    try:
        return json.loads(body)["data"][0]["id"]
    except (TypeError, ValueError, LookupError):
        raise SystemExit(f"no model server on {MODEL_URL}; start it first (scripts/kyber-up.sh desktop)")


def privileged_groups(machine, name: str) -> set[str]:
    return set(must(machine, ["id", "-nG", name], machine.me).split()) & (PRIVILEGED | {machine.me})


def guardrails(config: str) -> str:
    """config with every setting of bots/profiles/common.yaml (what every bot gets) it lacks.

    A setting that's already there keeps its value. Hermes' installer fills config.yaml from an
    example that has some of the sections, so this goes key by key. Both files indent by two.
    """
    common = (ROOT / "bots" / "profiles" / "common.yaml").read_text()
    lines = [re.sub(r"\s+#.*$", "", line) for line in common.splitlines() if not line.startswith("#")]
    for block in re.split(r"(?m)^(?=\S)", "\n".join(lines) + "\n"):
        if not block:
            continue
        key = block.split(":", 1)[0]
        there = re.search(rf"(?m)^{key}:[ \t]*(?:\{{\}})?[ \t]*(?:#.*)?$\n?((?:(?:[ \t#].*)?(?:\n|$))*)", config)
        if not there:
            config = config.rstrip("\n") + "\n" + block
            continue
        missing = "".join(
            child for child in re.split(r"(?m)^(?=  \S)", block.split("\n", 1)[1])
            if child.strip() and not re.search(rf"(?m)^  {child.split(':', 1)[0].strip()}:", there.group(1)))
        if missing:
            config = config[:there.start()] + f"{key}:\n{missing}" + there.group(1) + config[there.end():]
    return config


def start_user_session(machine, name: str) -> None:
    """Their own systemd, running without a login. Hermes' service needs it, also while installing."""
    uid = machine.account(name)[0]
    must(machine, ["loginctl", "enable-linger", name], "root")
    must(machine, ["systemctl", "start", f"user@{uid}.service"], "root")  # returns once it's up
    if machine.run(["test", "-S", f"/run/user/{uid}/bus"], user=name)[0]:
        raise SystemExit(f"{name} has no user D-Bus. Run: sudo apt install dbus-user-session && "
                         f"sudo systemctl restart user@{uid}.service, then run this again.")


def add(machine, name: str, ask=getpass.getpass, confirm=None) -> None:
    confirm = confirm or (lambda q: input(f"{q} [y/N] ").strip().lower() == "y")
    me = machine.me
    if me == "root":
        raise SystemExit("run this as yourself (it uses sudo where it needs to), not as root")
    check_name(name, me=me)
    model = served_model(machine)  # before anything changes

    if machine.exists(name):
        uid, home = machine.account(name)
        if uid < 1000 or home != f"/home/{name}":  # we're about to chmod this folder
            raise SystemExit(f"{name} is an existing system account (uid {uid}, {home}); pick another name")
    if not machine.exists(name):
        print(f"Linux user {name}: creating (no login password; set one with: sudo passwd {name})")
        must(machine, ["useradd", "--create-home", "--shell", "/bin/bash", name], "root")
    bad = privileged_groups(machine, name)
    if bad:
        raise SystemExit(f"{name} is in {', '.join(sorted(bad))}, so could read your files. "
                         f"Remove it (sudo gpasswd -d {name} <group>) and run this again.")
    print(f"Closing {machine.home(name)} and {machine.home(me)} to other users (mode 700)")
    must(machine, ["chmod", "700", machine.home(name)], "root")
    must(machine, ["chmod", "700", machine.home(me)], me)
    data = km.HOMESERVER_YAML.parent
    if data.is_dir():  # Matrix database and admin secret, wherever the checkout is
        must(machine, ["chmod", "700", str(data)], me)

    start_user_session(machine, name)
    if machine.run(["sh", "-c", HERMES_READY], user=name)[0]:
        if not confirm(f"Hermes isn't fully installed for {name}. Run its official installer as {name}?"):
            raise SystemExit("Hermes is needed; run this again when ready")
        must(machine, ["bash", "-c", f"set -o pipefail; {INSTALL_HERMES}"], name, show=True)
    setup = (ROOT / "hermes" / "setup-profile.sh").read_text()
    must(machine, ["env", f"KYBER_PROFILE={PROFILE}", "bash", "-c", setup, "setup-profile",
                   model, f"{MODEL_URL}/v1"], name, show=True)
    config_path = env_path(machine, name).removesuffix(".env") + "config.yaml"
    config = machine.read(name, config_path) or ""
    if guardrails(config) != config:
        machine.write(name, config_path, guardrails(config))

    matrix_setup(machine, name, ask)

    # Their own gateway process, which keeps running when nobody is logged in.
    must(machine, ["hermes", "gateway", "install", "--start-now", "--start-on-login"], name, show=True)
    must(machine, ["hermes", "gateway", "restart"], name, show=True)


# --------------------------------------------------------------------------- verify

def allowed_users(env_text: str) -> set[str] | None:
    found = re.findall(r"^MATRIX_ALLOWED_USERS=(.*)$", env_text, re.M)
    return {u.strip() for u in found[-1].split(",") if u.strip()} if found else None


def my_agent_envs(machine) -> dict[str, str]:
    home = f"{machine.home(machine.me)}/.hermes"
    return {path: machine.read(machine.me, path) or "" for path in machine.profiles(machine.me)
            if path.startswith(home)}


def room_ids(value) -> set[str]:
    if isinstance(value, dict):
        return set().union(*map(room_ids, value.values())) if value else set()
    return {value}


def verify(machine, name: str) -> list[tuple[str, str]]:
    """What the separation rests on, checked now. Levels: ok, WARN, FAIL."""
    me, out = machine.me, []

    def check(good: bool, text: str, bad: str, level: str = "FAIL") -> None:
        out.append(("ok", text) if good else (level, bad))

    def can_read(user: str, path: str) -> bool:
        return any(machine.run(["test", flag, path], user=user)[0] == 0 for flag in ("-r", "-x"))

    state = load_state(machine, name)
    if not {"user_id", "bot", "room"} <= state.keys():
        return [("FAIL", f"{name} isn't fully set up; run: kyber_user.py add {name}")]
    them, bot = state["user_id"], state["bot"]

    if machine.run(["true"], user=name)[0]:
        return [("FAIL", f"couldn't run a command as {name} (sudo), so nothing could be checked")]
    bad = privileged_groups(machine, name)
    check(not bad, f"{name} has no privileged group", f"{name} is in {', '.join(sorted(bad))}")
    mine = machine.home(me)
    for path in (mine, f"{mine}/.hermes", f"{mine}/.config/kyber", str(km.HOMESERVER_YAML)):
        check(not can_read(name, path), f"{name} can't read {path}", f"{name} can read {path}")
    theirs = machine.home(name)
    check(not can_read(me, theirs), f"you can't read {theirs} without sudo",
          f"you can read {theirs}; run: sudo chmod 700 {theirs}")

    check(allowed_users(machine.read(name, env_path(machine, name)) or "") == {them},
          f"their agent obeys only {them}", f"their agent doesn't obey exactly {them}")
    for path, text in my_agent_envs(machine).items():
        users = allowed_users(text)
        if "MATRIX_ACCESS_TOKEN=" in text or users is not None:
            check(bool(users) and them not in users, f"{path} ignores {them}",
                  f"{path} would obey {them} (MATRIX_ALLOWED_USERS empty or naming them)")

    token = bot["access_token"]
    rooms_file = km.SECRETS / "rooms.json"
    your_rooms = room_ids(json.loads(rooms_file.read_text())) if rooms_file.exists() else set()
    joined = set(km.api("GET", "/_matrix/client/v3/joined_rooms", token=token)["joined_rooms"])
    check(not joined & your_rooms, "their bot is in none of your rooms",
          f"their bot is in your rooms: {', '.join(sorted(joined & your_rooms))}")
    members = km.api("GET", f"/_matrix/client/v3/rooms/{urllib.parse.quote(state['room'])}/joined_members",
                     token=token)["joined"]
    extra = set(members) - {them, bot["user_id"]}
    check(not extra, "only they and their bot are in their room",
          f"also in their room: {', '.join(sorted(extra))}")

    slots = machine.get(f"{MODEL_URL}/slots")
    check('"prompt"' not in (slots or ""), "the model server doesn't show prompts",
          f"{MODEL_URL}/slots shows prompts to every user; restart llama-server with --no-slots")
    for port, what in OPEN_SERVICES.items():
        if machine.get(f"http://127.0.0.1:{port}/") is not None:
            out.append(("WARN", f"{what} on port {port} has no login: {name} can reach it"))
    return out


def report(machine, name: str) -> None:
    results = verify(machine, name)
    for level, text in results:
        print(f"  {level:>4}  {text}")
    if any(level == "FAIL" for level, _ in results):
        sys.exit(1)


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("cmd", choices=["add", "verify"])
    ap.add_argument("name", help="lowercase; becomes their Linux user and Matrix login")
    args = ap.parse_args()
    machine = Machine()
    check_name(args.name, me=machine.me)
    if args.cmd == "add":
        add(machine, args.name)
        print(f"\n{args.name} is set up. Checking the separation:")
    report(machine, args.name)
    if args.cmd == "add":
        print(f"\nOn their phone: Element, homeserver {km.public_url()}, user {args.name}, their password."
              f"\nAccept the invite to '{args.name.capitalize()}'s Kyber' and say hello. "
              "Their phone also has to be able to reach this machine on the tailnet.")


if __name__ == "__main__":
    main()
