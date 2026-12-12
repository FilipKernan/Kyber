"""zones.yaml and HUMAN-OWNED regions, shared by the task runner and the git hook.

Same rules as pi/extensions/zone-core.ts:
- zones.yaml: `default:` plus `zones: { own: [...], delegate: [...] }`; first matching
  pattern wins in file order; `**` crosses folders, `*` and `?` don't.
- A region starts on a line containing `HUMAN-OWNED` and ends on the next line
  containing `END HUMAN-OWNED`. Agents may add regions, never change or remove one.

Stdlib only.
"""

from __future__ import annotations

import re
from pathlib import Path


def parse_zones(text: str) -> dict:
    """Parse the small zones.yaml schema without a YAML library."""
    out = {"default": "delegate", "rules": [], "solution_options": "off"}
    section = None
    for raw in text.splitlines():
        line = raw.split(" #", 1)[0].rstrip() if not raw.lstrip().startswith("#") else ""
        if not line.strip():
            continue
        indent = len(line) - len(line.lstrip())
        s = line.strip()
        if indent == 0:
            key, _, val = s.partition(":")
            val = val.strip().strip("'\"")
            section = None
            if key == "default" and val in ("own", "delegate"):
                out["default"] = val
            elif key == "solution_options":
                out["solution_options"] = val
        elif s.endswith(":") and s[:-1] in ("own", "delegate"):
            section = s[:-1]
        elif s.startswith("- ") and section:
            out["rules"].append((section, s[2:].strip().strip("'\"")))
    return out


def glob_to_regex(pattern: str) -> re.Pattern:
    i, rx = 0, ""
    while i < len(pattern):
        c = pattern[i]
        if pattern.startswith("**/", i):
            rx += "(?:.*/)?"
            i += 3
            continue
        if pattern.startswith("**", i):
            rx += ".*"
            i += 2
            continue
        rx += {"*": "[^/]*", "?": "[^/]"}.get(c, re.escape(c))
        i += 1
    return re.compile(rf"^{rx}$")


def zone_of(zones: dict, rel_path: str) -> str:
    p = rel_path.replace("\\", "/")
    while p.startswith("./"):
        p = p[2:]
    for zone, pat in zones["rules"]:
        if glob_to_regex(pat).match(p) or (pat.endswith("/**") and p == pat[:-3]):
            return zone
    return zones["default"]


def load_zones(repo: Path) -> dict:
    f = Path(repo) / "zones.yaml"
    return parse_zones(f.read_text()) if f.exists() else {"default": "delegate", "rules": [], "solution_options": "off"}


def regions(text: str) -> dict[str, str]:
    """Map region label -> full region text (markers included). Unclosed regions run to EOF."""
    found, lines, i = {}, text.splitlines(keepends=True), 0
    while i < len(lines):
        if "HUMAN-OWNED" in lines[i] and "END HUMAN-OWNED" not in lines[i]:
            label = lines[i].split("HUMAN-OWNED", 1)[1].strip(" :-*/#\r\n") or "unlabeled"
            j = i + 1
            while j < len(lines) and "END HUMAN-OWNED" not in lines[j]:
                j += 1
            key, n = label, 1
            while key in found:  # repeated labels count up, so moving code around keeps keys stable
                n += 1
                key = f"{label}#{n}"
            found[key] = "".join(lines[i:j + 1])
            i = j + 1
        else:
            i += 1
    return found


def regions_preserved(before: str, after: str) -> list[str]:
    """Labels of regions in `before` that are missing or changed in `after`."""
    a = regions(after)
    return [k for k, v in regions(before).items() if a.get(k) != v]
