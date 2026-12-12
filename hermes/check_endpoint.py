#!/usr/bin/env python3
"""Build step 1 preflight: is this local endpoint good enough for Hermes?

Checks, in order:
  1. /v1/models answers           -> prints the model id to pass to setup-profile.sh
  2. context window >= 64,000     -> Hermes refuses smaller windows (llama.cpp /props only)
  3. a forced tool call comes back as `tool_calls`, not as JSON text in `content`

Usage:  python3 check_endpoint.py [--base-url http://127.0.0.1:8080/v1] [--model ID] [--tries 5]
Exit code 0 only if every check that could run passed. Stdlib only.
"""
from __future__ import annotations

import argparse
import json
import sys
import urllib.error
import urllib.request

HERMES_MIN_CTX = 64_000

WEATHER_TOOL = {
    "type": "function",
    "function": {
        "name": "get_weather",
        "description": "Get the current weather for a city.",
        "parameters": {
            "type": "object",
            "properties": {"city": {"type": "string"}},
            "required": ["city"],
        },
    },
}


def _req(url: str, body: dict | None = None, timeout: float = 120.0) -> dict:
    data = json.dumps(body).encode() if body is not None else None
    headers = {"Content-Type": "application/json", "Authorization": "Bearer local"}
    req = urllib.request.Request(url, data=data, headers=headers)
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return json.loads(resp.read())


def server_root(base_url: str) -> str:
    base = base_url.rstrip("/")
    return base[: -len("/v1")] if base.endswith("/v1") else base


def ctx_from_props(props: dict) -> int | None:
    """llama.cpp reports n_ctx under default_generation_settings (and sometimes top level)."""
    for src in (props.get("default_generation_settings", {}), props):
        n = src.get("n_ctx")
        if isinstance(n, int):
            return n
    return None


def is_real_tool_call(choice: dict, name: str) -> bool:
    calls = choice.get("message", {}).get("tool_calls") or []
    return any(c.get("function", {}).get("name") == name for c in calls)


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--base-url", default="http://127.0.0.1:8080/v1")
    ap.add_argument("--model", help="model id (default: first from /v1/models)")
    ap.add_argument("--tries", type=int, default=5, help="tool-call attempts; reliability matters more than one pass")
    args = ap.parse_args(argv)

    ok = True

    # 1. models
    try:
        models = [m["id"] for m in _req(f"{args.base_url.rstrip('/')}/models").get("data", [])]
    except (urllib.error.URLError, OSError, ValueError) as e:
        print(f"FAIL  /v1/models unreachable: {e}")
        return 1
    if not models:
        print("FAIL  /v1/models returned no models")
        return 1
    model = args.model or models[0]
    print(f"PASS  /v1/models -> {models}  (using '{model}')")

    # 2. context window (llama.cpp only; other servers: check their own flag)
    try:
        n_ctx = ctx_from_props(_req(f"{server_root(args.base_url)}/props", timeout=10))
    except (urllib.error.URLError, OSError, ValueError):
        n_ctx = None
    if n_ctx is None:
        print("SKIP  context window: no /props (not llama.cpp?) - check the server's context flag by hand")
    elif n_ctx < HERMES_MIN_CTX:
        print(f"FAIL  context window {n_ctx} < {HERMES_MIN_CTX}: raise -c (and keep -np 1)")
        ok = False
    else:
        print(f"PASS  context window {n_ctx}")

    # 3. tool calling, several times
    body = {
        "model": model,
        "messages": [{"role": "user", "content": "What's the weather in Denver right now? Use the tool."}],
        "tools": [WEATHER_TOOL],
        "tool_choice": "auto",
        "temperature": 0.2,
        "max_tokens": 256,
    }
    hits = 0
    for _ in range(max(1, args.tries)):
        try:
            resp = _req(f"{args.base_url.rstrip('/')}/chat/completions", body)
            hits += is_real_tool_call(resp["choices"][0], "get_weather")
        except (urllib.error.URLError, OSError, ValueError, KeyError, IndexError) as e:
            print(f"      tool-call request failed: {e}")
    status = "PASS" if hits == args.tries else "FAIL"
    ok &= hits == args.tries
    print(f"{status}  structured tool calls {hits}/{args.tries}"
          + ("" if hits else "  (JSON in plain text? start llama-server with --jinja)"))

    print("\nReady for Hermes." if ok else "\nNot ready: fix the FAIL lines first.")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
