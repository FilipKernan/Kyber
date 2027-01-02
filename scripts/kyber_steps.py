#!/usr/bin/env python3
"""The parts of kyber-up.sh's steps that need more than shell. Stdlib only, Python 3.10+.

  kyber_steps.py chat PROFILE TURNS                      a multi-turn chat in one Hermes session
  kyber_steps.py arxiv ENDPOINT URL                      open a paper page through a bot's MCP endpoint
  kyber_steps.py paper ENDPOINT URL                      print the paper's title if the store has it
  kyber_steps.py pi-config DIR BASE_URL MODEL CTX        Pi settings that only know the local model
  kyber_steps.py install-plugin URL SHA256 DIR           fetch and check the `docker mcp` plugin

ENDPOINT is a name like kyber-lab. Its port comes from mcp/out/docker/run.sh and its token from
~/.config/kyber/mcp/tokens.json (or KYBER_MCP_TOKENS).
"""
from __future__ import annotations

import hashlib
import io
import json
import os
import re
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CHAT_PROMPTS = [
    "Remember the word 'teal'. Reply with OK.",
    "What is 17 + 25? Reply with the number only.",
    "Name one sorting algorithm.",
    "What word did I ask you to remember?",
    "Write one sentence about rivers.",
    "Make that sentence shorter.",
    "What is the capital of Japan?",
    "List three prime numbers.",
    "What was the first thing I asked you?",
    "Summarize this chat in two sentences.",
]
CONTEXT_ERROR = re.compile(r"context.{0,40}(length|window|size).{0,40}(exceed|too|overflow)|"
                           r"(exceed|overflow)\w*.{0,40}context|exceed_context_size", re.I)


class StepError(Exception):
    """A step failed; the message names the likely cause."""


# ------------------------------------------------------------------------------- chat

def chat(profile, turns, hermes="hermes", env=None, out=sys.stdout, timeout=600):
    session = None
    full_env = dict(os.environ, **(env or {}))
    with tempfile.TemporaryDirectory() as work:
        for turn in range(1, turns + 1):
            cmd = [hermes, "-p", profile, "chat", "-Q", "-t", "file", "-q",
                   CHAT_PROMPTS[(turn - 1) % len(CHAT_PROMPTS)]]
            if session:
                cmd += ["--resume", session]
            start = time.monotonic()
            try:
                r = subprocess.run(cmd, cwd=work, env=full_env, capture_output=True, text=True, timeout=timeout)
                said, err, rc = r.stdout, r.stderr, r.returncode
            except subprocess.TimeoutExpired:
                said, err, rc = "", "", 124
            took = int(time.monotonic() - start)
            found = re.findall(r"^session_id: *(\S+)", said + "\n" + err, re.M)
            session = found[-1] if found else session
            reply = re.sub(r"^session_id:.*$", "", said, flags=re.M).strip()
            why = None
            if CONTEXT_ERROR.search(said + err):
                why = "context window error: Hermes' context is larger than what llama-server serves (KYBER_CTX, -np 1)"
            elif rc == 124:
                why = f"no reply within {timeout}s: the model is looping or the machine is too slow"
            elif rc != 0:
                why = f"hermes exited with status {rc}"
            elif not reply:
                why = "empty reply"
            elif turn == 1 and turns > 1 and not session:
                why = "hermes printed no session_id, so later turns can't continue this chat"
            if why:
                print(f"turn {turn}/{turns} failed after {took}s: {why}", file=out)
                if (said + err).strip():
                    print("\n".join((said + err).strip().splitlines()[-5:]), file=out)
                return False
            print(f"turn {turn}/{turns} ok ({took}s)", file=out, flush=True)
    print(f"{turns}/{turns} turns, no context error", file=out)
    return True


# ------------------------------------------------------------------------------- MCP

def _post(url, token, body, session=None, timeout=120):
    headers = {"Content-Type": "application/json", "Accept": "application/json, text/event-stream",
               "Authorization": f"Bearer {token}"}
    if session:
        headers["Mcp-Session-Id"] = session
    req = urllib.request.Request(url, json.dumps(body).encode(), headers)
    # The gateway is on this machine; a proxy from the environment must not see it.
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    try:
        with opener.open(req, timeout=timeout) as r:
            return r.headers.get("Mcp-Session-Id"), r.read().decode()
    except urllib.error.HTTPError as e:
        if e.code == 401:
            raise StepError(f"{url} refused the token: the gateway was started with older keys. "
                            "Restart it: kyber-up.sh stop, then kyber-up.sh mcp") from None
        raise StepError(f"{url} answered HTTP {e.code}; see the gateway logs in mcp/out/docker/logs/") from None
    except OSError as e:
        raise StepError(f"the MCP gateway isn't answering at {url} ({e}). "
                        "Start it: kyber-up.sh mcp; logs are in mcp/out/docker/logs/") from None


def _result(text):
    """The JSON-RPC answer, sent either as JSON or as server-sent events."""
    data = [line[5:].strip() for line in text.splitlines() if line.startswith("data:")] or [text]
    for item in data:
        try:
            msg = json.loads(item)
        except ValueError:
            continue
        if "error" in msg:
            raise StepError(f"the gateway returned an error: {msg['error'].get('message')}")
        if "result" in msg:
            return msg["result"]
    raise StepError(f"unreadable answer from the gateway: {text[:200]}")


def call_tool(url, token, tool, arguments):
    """Calls one tool and returns (text, is_error)."""
    session, _ = _post(url, token, {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "kyber-up", "version": "1"}}})
    _post(url, token, {"jsonrpc": "2.0", "method": "notifications/initialized"}, session)
    _, text = _post(url, token, {"jsonrpc": "2.0", "id": 2, "method": "tools/call",
                                 "params": {"name": tool, "arguments": arguments}}, session)
    result = _result(text)
    said = "\n".join(c.get("text", "") for c in result.get("content", []))
    return said, bool(result.get("isError"))


def arxiv_id(url):
    found = re.search(r"arxiv\.org/(?:abs|pdf)/(\d{4}\.\d{4,5})", url)
    if not found:
        raise StepError(f"not an arXiv paper link: {url}")
    return found.group(1)


def arxiv_title(endpoint_url, token, page):
    wanted = arxiv_id(page)
    text, bad = call_tool(endpoint_url, token, "browser_navigate", {"url": page})
    if bad:
        raise StepError(f"the browser couldn't open {page}: {' '.join(text.split())[:300]}\n"
                        "Likely cause: the kyber-playwright container has no network (docker logs kyber-playwright).")
    title = re.search(r"Page Title: *(.+)", text)
    title = title.group(1).strip() if title else ""
    if not title.startswith(f"[{wanted}"):
        raise StepError(f"the browser opened something else: page title {title!r}. "
                        "Check the link, or arXiv may be refusing the request.")
    return title.split("]", 1)[1].strip()


def paper_title(endpoint_url, token, page):
    """The stored paper's title, or None if the store doesn't have it."""
    text, bad = call_tool(endpoint_url, token, "get_paper", {"paper_id": f"arxiv-{arxiv_id(page)}"})
    if bad:
        return None
    return json.loads(text)["title"]


def endpoint(name, run_sh=ROOT / "mcp/out/docker/run.sh"):
    """(url, token) for an endpoint the gateway serves."""
    run = run_sh.read_text() if run_sh.is_file() else ""
    port = re.search(rf"--profile {re.escape(name)} .*--port (\d+)", run)
    tokens = Path(os.environ.get("KYBER_MCP_TOKENS") or "~/.config/kyber/mcp/tokens.json").expanduser()
    token = json.loads(tokens.read_text()).get(name) if tokens.is_file() else None
    if not port or not token:
        raise StepError(f"no {name} endpoint yet; run: kyber-up.sh mcp")
    return f"http://127.0.0.1:{port.group(1)}/mcp", token


# ------------------------------------------------------------------------------- Pi, plugin

def pi_config(folder, base_url, model, ctx):
    folder.mkdir(parents=True, exist_ok=True)
    models = {"providers": {"kyber-local": {
        "baseUrl": base_url, "api": "openai-completions", "apiKey": "local",
        "models": [{"id": model, "contextWindow": ctx}]}}}
    (folder / "models.json").write_text(json.dumps(models, indent=2) + "\n")
    settings = {"defaultProvider": "kyber-local", "defaultModel": model}
    (folder / "settings.json").write_text(json.dumps(settings, indent=2) + "\n")


def install_plugin(url, sha256, folder):
    try:
        with urllib.request.urlopen(url, timeout=300) as r:
            data = r.read()
    except OSError as e:
        raise StepError(f"couldn't download {url} ({e}). Check the internet connection.") from None
    got = hashlib.sha256(data).hexdigest()
    if got != sha256:
        raise StepError(f"checksum mismatch for {url}: expected {sha256}, got {got}. Nothing was installed.")
    folder.mkdir(parents=True, exist_ok=True)
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as tar:
        member = tar.extractfile("docker-mcp")
        (folder / "docker-mcp").write_bytes(member.read())
    (folder / "docker-mcp").chmod(0o755)


def main(argv):
    cmd, args = argv[0], argv[1:]
    if cmd == "chat":
        return 0 if chat(args[0], int(args[1])) else 1
    if cmd == "arxiv":
        print(arxiv_title(*endpoint(args[0]), args[1]))
    elif cmd == "paper":
        title = paper_title(*endpoint(args[0]), args[1])
        if title is None:
            return 1
        print(title)
    elif cmd == "pi-config":
        pi_config(Path(args[0]), args[1], args[2], int(args[3]))
    elif cmd == "install-plugin":
        install_plugin(args[0], args[1], Path(args[2]))
    else:
        raise StepError(f"unknown command: {cmd}")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except StepError as e:
        print(e, file=sys.stderr)
        # 2, so a caller can tell "the check failed" from "the paper isn't there".
        sys.exit(2)
