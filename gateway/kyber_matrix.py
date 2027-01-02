#!/usr/bin/env python3
"""Kyber Matrix helper: accounts, rooms, Hermes .env wiring, and notices.

Stdlib only (Python 3.11+). Talks to Synapse on 127.0.0.1 for admin calls.

  kyber_matrix.py check                 test the public URLs a phone uses
  kyber_matrix.py accounts              register every account in accounts.toml (skips existing)
  kyber_matrix.py rooms                 create "kyber", "kyber-ops" and one direct chat per bot, join the bots
  kyber_matrix.py hermes-env [NAME...]  write MATRIX_* into each bot's Hermes agent .env
  kyber_matrix.py send [--room ops]     post stdin as an m.notice (rig monitor alerts)
  kyber_matrix.py status                list saved accounts and rooms

Tokens live in ~/.config/kyber/matrix/ (mode 600), never in the repo.
"""
from __future__ import annotations

import argparse
import getpass
import hashlib
import hmac
import json
import os
import re
import secrets
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

try:
    import tomllib
except ImportError:  # Python < 3.11, e.g. Ubuntu 22.04's 3.10
    try:
        import tomli as tomllib
    except ImportError:  # fetch a pinned copy into Kyber's own folder
        sys.path.append(str(Path(__file__).resolve().parents[1] / "scripts"))
        import kyber_deps
        try:
            sys.path.append(str(kyber_deps.Deps().tomli_dir()))
        except kyber_deps.DepError as e:
            sys.exit(f"kyber_matrix.py needs a TOML reader on Python < 3.11: {e}")
        import tomli as tomllib

HERE = Path(__file__).resolve().parent
LOCAL_URL = os.environ.get("KYBER_SYNAPSE_LOCAL", "http://127.0.0.1:8008")
SECRETS = Path(os.environ.get("KYBER_MATRIX_SECRETS", "~/.config/kyber/matrix")).expanduser()
HERMES_HOME = Path(os.environ.get("HERMES_HOME", "~/.hermes")).expanduser()
HOMESERVER_YAML = Path(os.environ.get("KYBER_HOMESERVER_YAML", HERE / "data" / "homeserver.yaml"))
ROOMS = {"kyber": "Kyber bots", "ops": "Kyber ops (rig alerts)"}
OWNER = "filip"  # whose bot it is, unless accounts.toml gives the bot another "owner"


# --------------------------------------------------------------------------- helpers

def load_accounts(path: Path = HERE / "accounts.toml") -> list[dict]:
    return tomllib.loads(path.read_text())["account"]


def yaml_value(text: str, key: str) -> str | None:
    """Read a top-level scalar from homeserver.yaml without a YAML library."""
    # Quoted values may hold '#' (Synapse's generated secrets do); unquoted ones end at a comment.
    m = re.search(rf'^{re.escape(key)}:[ \t]*(?:"([^"\n]*)"|([^"\n#]+?))[ \t]*(#.*)?$', text, re.M)
    return (m.group(1) if m.group(1) is not None else m.group(2).strip()) if m else None


def server_name() -> str:
    name = os.environ.get("KYBER_MATRIX_FQDN") or yaml_value(HOMESERVER_YAML.read_text(), "server_name")
    if not name:
        sys.exit("server_name not found; run setup-homeserver.sh first")
    return name


def public_url() -> str:
    return os.environ.get("KYBER_MATRIX_PUBLIC_URL", f"https://{server_name()}")


def registration_mac(secret: str, nonce: str, user: str, password: str, admin: bool) -> str:
    mac = hmac.new(secret.encode(), digestmod=hashlib.sha1)
    for i, part in enumerate([nonce, user, password, "admin" if admin else "notadmin"]):
        if i:
            mac.update(b"\x00")
        mac.update(part.encode())
    return mac.hexdigest()


def api(method: str, path: str, body: dict | None = None, token: str | None = None,
        base: str = LOCAL_URL) -> dict:
    req = urllib.request.Request(base + path, method=method,
                                 data=json.dumps(body).encode() if body is not None else None)
    req.add_header("Content-Type", "application/json")
    if token:
        req.add_header("Authorization", f"Bearer {token}")
    for tries_left in reversed(range(5)):
        try:
            with urllib.request.urlopen(req, timeout=30) as r:
                return json.loads(r.read() or b"{}")
        except urllib.error.HTTPError as e:
            answer = e.read().decode(errors="replace")[:300]
            wait = re.search(r'"retry_after_ms":\s*(\d+)', answer)
            if e.code != 429 or not wait or not tries_left:
                raise SystemExit(f"{method} {path} -> {e.code}: {answer}")
            time.sleep(min(int(wait.group(1)) / 1000 + 0.1, 30))  # rate limited: Synapse says how long


def save_json(path: Path, data: dict) -> None:
    SECRETS.mkdir(parents=True, exist_ok=True, mode=0o700)
    path.write_text(json.dumps(data, indent=2))
    path.chmod(0o600)


def account_file(name: str) -> Path:
    return SECRETS / f"{name}.json"


def load_account(name: str) -> dict:
    p = account_file(name)
    if not p.exists():
        sys.exit(f"no saved account '{name}'; run: kyber_matrix.py accounts")
    return json.loads(p.read_text())


def merge_env(text: str, values: dict[str, str]) -> str:
    """Set KEY=value lines in a .env text, keeping every other line as it was."""
    lines, seen = [], set()
    for line in text.splitlines():
        key = line.split("=", 1)[0].strip()
        if key in values and not line.lstrip().startswith("#"):
            lines.append(f"{key}={values[key]}")
            seen.add(key)
        else:
            lines.append(line)
    missing = [k for k in values if k not in seen]
    if missing:
        if lines and lines[-1].strip():
            lines.append("")
        lines.append("# --- Matrix (written by gateway/kyber_matrix.py)")
        lines += [f"{k}={values[k]}" for k in missing]
    return "\n".join(lines) + "\n"


def agent_env_path(profile: str) -> Path:
    return HERMES_HOME / ".env" if profile == "default" else HERMES_HOME / "profiles" / profile / ".env"


# --------------------------------------------------------------------------- commands

def cmd_accounts(_args) -> None:
    secret = yaml_value(HOMESERVER_YAML.read_text(), "registration_shared_secret")
    if not secret:
        sys.exit("registration_shared_secret missing from homeserver.yaml")
    for acct in load_accounts():
        name = acct["name"]
        if account_file(name).exists():
            print(f"  {name}: already registered")
            continue
        if acct.get("human"):
            password = getpass.getpass(f"Password for @{name} (you'll use it in Element): ")
        else:
            password = secrets.token_urlsafe(24)  # never stored; the token is what the bot uses
        nonce = api("GET", "/_synapse/admin/v1/register")["nonce"]
        admin = bool(acct.get("admin"))
        res = api("POST", "/_synapse/admin/v1/register", {
            "nonce": nonce, "username": name, "password": password, "admin": admin,
            "displayname": name.capitalize(),
            "mac": registration_mac(secret, nonce, name, password, admin),
        })
        save_json(account_file(name), {k: res[k] for k in ("user_id", "access_token", "device_id")})
        print(f"  {name}: registered {res['user_id']}")


def owner_of(acct: dict) -> dict:
    return load_account(acct.get("owner", OWNER))


def join_bots(room: str, names: list[str], inviter_token: str, where: str = "#kyber") -> list[str]:
    """Join each bot to the room with its own token; returns why any of them is still outside.

    An invite isn't enough: Hermes only accepts one from MATRIX_ALLOWED_USERS (you), and
    @monitor sends ours. Joining is a no-op for a bot that's already in.
    """
    path = f"/_matrix/client/v3/rooms/{urllib.parse.quote(room)}"
    why = {}
    for name in names:
        bot = load_account(name)

        def join():
            api("POST", f"/_matrix/client/v3/join/{urllib.parse.quote(room)}", {}, token=bot["access_token"])

        try:
            join()
        except SystemExit:
            try:  # no invite waiting (an earlier one was declined, or the bot is new)
                api("POST", f"{path}/invite", {"user_id": bot["user_id"]}, token=inviter_token)
                join()
            except SystemExit as e:
                why[name] = f" ({e})"
    inside = api("GET", f"{path}/joined_members", token=inviter_token)["joined"]
    return [f"{n}: not in {where}{why.get(n, '')}" for n in names if load_account(n)["user_id"] not in inside]


def list_as_direct(person: dict, bot_id: str, room: str, old: str | None) -> None:
    """Record the room in the person's m.direct, which is what files it under People in Element."""
    path = f"/_matrix/client/v3/user/{urllib.parse.quote(person['user_id'])}/account_data/m.direct"
    try:
        direct = api("GET", path, token=person["access_token"])
    except SystemExit as e:
        if "-> 404" not in str(e):  # anything else, and writing would drop their other chats
            raise
        direct = {}
    have = direct.get(bot_id, [])
    want = [r for r in have if r not in (old, room)] + [room]
    if want != have:
        api("PUT", path, {**direct, bot_id: want}, token=person["access_token"])


def direct_chat(acct: dict, rooms: dict, rooms_path: Path) -> list[str]:
    """A two-person, unencrypted room for the bot and its owner; returns what's wrong with it.

    Element encrypts the direct chats it makes, which the bots (E2EE off) can't read. So we make
    the room here, as the owner, and Element reuses it when they message the bot.
    """
    name = acct["name"]
    person, bot = owner_of(acct), load_account(name)
    saved = rooms.setdefault("direct", {})
    old = saved.get(name)
    mine = api("GET", "/_matrix/client/v3/joined_rooms", token=person["access_token"])["joined_rooms"]
    if old not in mine:  # never made, or you left it
        saved[name] = api("POST", "/_matrix/client/v3/createRoom", {
            "preset": "private_chat", "is_direct": True, "invite": [bot["user_id"]],
        }, token=person["access_token"])["room_id"]
        save_json(rooms_path, rooms)  # now, so a rerun after a later failure doesn't make it twice
        print(f"  {name}: created a direct chat {saved[name]}")
    wrong = join_bots(saved[name], [name], person["access_token"], where="your direct chat")
    list_as_direct(person, bot["user_id"], saved[name], old)
    return wrong


def cmd_rooms(_args) -> None:
    rooms_path = SECRETS / "rooms.json"
    rooms = json.loads(rooms_path.read_text()) if rooms_path.exists() else {}
    owner = load_account("monitor")
    filip = load_account(OWNER)["user_id"]
    accounts = [a for a in load_accounts() if a.get("profile") and account_file(a["name"]).exists()]
    names = [a["name"] for a in accounts]
    bots = [load_account(n)["user_id"] for n in names]
    for key, title in ROOMS.items():
        if key in rooms:
            print(f"  {key}: exists {rooms[key]}")
            continue
        invite = [filip] + (bots if key == "kyber" else [])
        res = api("POST", "/_matrix/client/v3/createRoom", {
            "name": title, "preset": "private_chat", "invite": invite,
            # In room version 12 the creator (monitor) has full power and may not be listed.
            "room_version": "12",
            "power_level_content_override": {"users": {filip: 100}},
        }, token=owner["access_token"])
        rooms[key] = res["room_id"]
        save_json(rooms_path, rooms)  # now, so a rerun after a later failure doesn't make it twice
        print(f"  {key}: created {res['room_id']} (accept the invite in Element)")
    # Every run, so a rerun repairs a room whose bots never got in.
    outside = join_bots(rooms["kyber"], names, owner["access_token"])
    if not outside:
        print(f"  kyber: {len(names)} bots joined")
    # Only bots whose Hermes agent exists: nothing would answer the others.
    for acct in accounts:
        if agent_env_path(acct["profile"]).parent.exists():
            outside += direct_chat(acct, rooms, rooms_path)
        else:
            print(f"  {acct['name']}: no direct chat yet, Hermes agent '{acct['profile']}' doesn't exist")
    if outside:
        sys.exit("\n".join(outside))


def cmd_hermes_env(args) -> None:
    rooms_path = SECRETS / "rooms.json"
    rooms = json.loads(rooms_path.read_text()) if rooms_path.exists() else {}
    wanted = set(args.names)
    for acct in load_accounts():
        profile = acct.get("profile")
        if not profile or (wanted and acct["name"] not in wanted):
            continue
        env_path = agent_env_path(profile)
        if not env_path.parent.exists():
            print(f"  {acct['name']}: skipped, Hermes agent '{profile}' doesn't exist yet")
            continue
        a = load_account(acct["name"])
        values = {
            "MATRIX_HOMESERVER": public_url(),
            "MATRIX_ACCESS_TOKEN": a["access_token"],
            "MATRIX_USER_ID": a["user_id"],
            "MATRIX_ALLOWED_USERS": owner_of(acct)["user_id"],  # only its owner can start a turn
            "MATRIX_E2EE_MODE": "off",              # tailnet + TLS already; see README
        }
        if "kyber" in rooms:
            values["MATRIX_ALLOWED_ROOMS"] = rooms["kyber"]  # DMs stay allowed
            values["MATRIX_HOME_ROOM"] = rooms["kyber"]      # cron "matrix" delivery lands here
        old = env_path.read_text() if env_path.exists() else ""
        env_path.write_text(merge_env(old, values))
        env_path.chmod(0o600)
        print(f"  {acct['name']}: wrote {env_path}")


def build_notice(text: str) -> dict:
    return {"msgtype": "m.notice", "body": text}


def cmd_send(args) -> None:
    text = sys.stdin.read().strip()
    if not text:
        return
    rooms = json.loads((SECRETS / "rooms.json").read_text())
    room = rooms[args.room]
    a = load_account(args.account)
    txn = f"kyber-{int(time.time() * 1000)}-{secrets.token_hex(4)}"
    path = (f"/_matrix/client/v3/rooms/{urllib.parse.quote(room)}"
            f"/send/m.room.message/{txn}")
    api("PUT", path, build_notice(text), token=a["access_token"])


def cmd_status(_args) -> None:
    for acct in load_accounts():
        p = account_file(acct["name"])
        uid = json.loads(p.read_text())["user_id"] if p.exists() else "—"
        print(f"  {acct['name']:<11} {uid:<40} agent: {acct.get('profile', '—')}")
    rp = SECRETS / "rooms.json"
    print("  rooms:", json.loads(rp.read_text()) if rp.exists() else "none yet")


def cmd_check(_args) -> None:
    """What a phone needs from the public address: discovery and the client API."""
    base = public_url().rstrip("/")
    failed = False
    for path, key in (("/.well-known/matrix/client", "m.homeserver"), ("/_matrix/client/versions", "versions")):
        try:
            with urllib.request.urlopen(base + path, timeout=30) as r:
                problem = "" if key in json.loads(r.read()) else f"answered without '{key}'"
        except (OSError, ValueError) as e:  # HTTPError and URLError are OSErrors
            problem = str(e)
        print(f"  FAIL {base + path}: {problem}" if problem else f"   ok  {base + path}")
        failed = failed or bool(problem)
    if failed:
        sys.exit(1)


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("accounts").set_defaults(fn=cmd_accounts)
    sub.add_parser("rooms").set_defaults(fn=cmd_rooms)
    p = sub.add_parser("hermes-env")
    p.add_argument("names", nargs="*", help="account names (default: all with a profile)")
    p.set_defaults(fn=cmd_hermes_env)
    p = sub.add_parser("send")
    p.add_argument("--room", default="ops", choices=list(ROOMS))
    p.add_argument("--account", default="monitor")
    p.set_defaults(fn=cmd_send)
    sub.add_parser("status").set_defaults(fn=cmd_status)
    sub.add_parser("check").set_defaults(fn=cmd_check)
    args = ap.parse_args()
    args.fn(args)


if __name__ == "__main__":
    main()
