#!/usr/bin/env python3
"""Says why a Hermes smoke test in kyber-up.sh failed.

Usage: smoke_diagnose.py EXIT_STATUS SECONDS [SESSION_EXPORT.jsonl]
       smoke_diagnose.py --trace SESSION_EXPORT.jsonl     every model call, to spot a loop

The export is `hermes sessions export`: one JSON object per session, with its `messages`.
It only explains; kyber-up.sh has already decided that the test failed.
"""
import json
import sys
from pathlib import Path

# What a tool call looks like when the server or Hermes didn't parse it.
MARKUP = ("<tool_call", "<|message_model|>", '"arguments"')


def messages(export):
    try:
        return json.loads(export.strip().splitlines()[0])["messages"]
    except (AttributeError, IndexError, KeyError, TypeError, ValueError):
        return None


def short(text):
    return " ".join(str(text).split())[:200]


def diagnose(rc, seconds, export):
    said = messages(export)
    turns = [m for m in said or [] if m.get("role") != "user"]
    tools = [c["function"]["name"] for m in turns for c in m.get("tool_calls") or []]
    ran = ", ".join(dict.fromkeys(tools))
    if rc == 124:
        so_far = f"; it had called {ran}" if ran else ""
        return f"cause: timed out after {seconds}s{so_far}. The model or machine is too slow for the limit."
    if rc != 0:
        return f"cause: hermes exited with status {rc} after {seconds}s; see its output above."
    if said is None:
        return f"cause: unknown, there is no session export to read (the test took {seconds}s)."

    last = turns[-1] if turns else {}
    reply = (last.get("content") or "").strip()
    thought = (last.get("reasoning_content") or last.get("reasoning") or "").strip()
    lines = []
    if not tools and any(mark in reply + thought for mark in MARKUP):
        why = "a tool call came out as text, so nothing ran (llama.cpp or Hermes didn't parse it)"
    elif last.get("role") == "tool" or last.get("tool_calls"):
        why = "there is no reply after the tool ran"
    elif not reply:
        why = f"the model ran {ran}, then replied with nothing" if tools else "there was no tool call and no reply"
        if thought:
            why += " (it produced only reasoning)"
    elif not tools:
        why = "the model answered without calling a tool"
    else:
        why = f"the model ran {ran} and answered, but not with what the test expects"
    lines.append(f"cause: {why}. The test took {seconds}s.")
    results = [m.get("content") for m in turns if m.get("role") == "tool"]
    if results:
        lines.append(f"last tool result: {short(results[-1])}")
    if reply:
        lines.append(f"reply: {short(reply)}")
    return "\n".join(lines)


# A tiny task needs a call or two; past this something is wrong even without exact repeats.
LONG = 6


def trace(export):
    said = messages(export)
    if said is None:
        return "no session export to read"
    results = {m.get("tool_call_id"): m.get("content") for m in said if m.get("role") == "tool"}
    in_order = [m.get("content") for m in said if m.get("role") == "tool"]
    lines, seen, calls, models = [], {}, 0, 0
    for m in said:
        if m.get("role") != "assistant":
            continue
        models += 1
        for call in m.get("tool_calls") or []:
            name, args = call["function"]["name"], call["function"].get("arguments", "")
            result = results.get(call.get("id")) if call.get("id") else None
            if result is None and calls < len(in_order):
                result = in_order[calls]
            calls += 1
            seen[(name, args)] = seen.get((name, args), 0) + 1
            lines.append(f"{calls}. {name} {short(args)[:100]} -> {short(result)[:100]}")
    lines.append(f"{models} model calls, {calls} tool calls")
    for (name, _), times in seen.items():
        if times >= 3:
            lines.append(f"loop: {name} was called {times} times with the same arguments")
    if models > LONG:
        lines.append(f"long: more than {LONG} model calls")
    return "\n".join(lines)


def read(path):
    path = Path(path)
    return path.read_text(encoding="utf-8", errors="replace") if path.is_file() else None


def main(argv):
    if argv[0] == "--trace":
        print(trace(read(argv[1])))
        return
    rc, seconds = int(argv[0]), int(argv[1])
    print(diagnose(rc, seconds, read(argv[2]) if len(argv) > 2 else None))


if __name__ == "__main__":
    main(sys.argv[1:])
