#!/usr/bin/env python3
"""Catch docs that have drifted from the repo.

    python3 scripts/check_docs.py
    python3 scripts/check_docs.py --plan /path/to/current/kyber-rig-plan.md

Checks: relative links, documented commands (kyber-* binaries, ./ scripts,
`cargo install --path`, kyber-up.sh subcommands), "Not started" steps that have
code, and the roster's model picks against the rig plan. With --plan it also
compares the repo's rig plan with another copy.

It can't tell whether a sentence is true, whether anything ran on real hardware,
whether command flags still exist, or (without --plan) whether a newer plan exists
outside the repo.
"""
import argparse
import re
import sys
from pathlib import Path

PLAN = "docs/spec/kyber-rig-plan.md"
ROSTER = "docs/model-roster.md"
SKIP_DIRS = {".git", "target", "node_modules"}
CODE_FILES = {".rs", ".py", ".ts", ".sh", ".toml", ".yaml", ".yml"}


def files(root, pattern):
    return [p for p in sorted(root.rglob(pattern)) if not SKIP_DIRS & set(p.relative_to(root).parts)]


def split_fences(text):
    """Return (prose lines, lines inside ``` blocks)."""
    prose, code, inside = [], [], False
    for line in text.splitlines():
        if line.lstrip().startswith("```"):
            inside = not inside
        else:
            (code if inside else prose).append(line)
    return prose, code


def binaries(root):
    names = set()
    for manifest in files(root, "Cargo.toml"):
        text, crate = manifest.read_text(encoding="utf-8"), manifest.parent
        for block in re.findall(r"^\[\[bin\]\]\n((?:(?!\[).*\n?)*)", text, re.M):
            names.update(re.findall(r'^name\s*=\s*"([^"]+)"', block, re.M))
        names.update(p.stem for p in crate.glob("src/bin/*.rs"))
        package = re.search(r'^\[package\][^\[]*?^name\s*=\s*"([^"]+)"', text, re.M)
        if package and (crate / "src/main.rs").exists():
            names.add(package.group(1))
    return names


def check_links(doc, rel, prose):
    for line in prose:
        for target in re.findall(r"\]\(([^)\s]+)\)", re.sub(r"`[^`]*`", "", line)):
            path = target.split("#")[0]
            if path and "://" not in target and not target.startswith("mailto:"):
                if not (doc.parent / path).exists():
                    yield f"{rel}: link to {path}, which doesn't exist"


def check_commands(root, doc, rel, code, bins):
    up = root / "scripts/kyber-up.sh"
    script = up.read_text(encoding="utf-8") if up.exists() else ""
    # Most are `case` arms; one that has to run before the settings are read is an `if` on $1.
    subcommands = set(re.findall(r"^\s+([a-z]+)\)", script, re.M))
    subcommands |= set(re.findall(r'\$\{1:-\}" == ([a-z]+) ', script))
    for line in code:
        words = line.strip().removeprefix("$ ").split()
        if not words:
            continue
        first = words[0]
        if re.fullmatch(r"kyber-[a-z-]+", first) and first not in bins:
            yield f"{rel}: command {first} isn't built by any crate"
        if first.startswith("./") and first.endswith((".sh", ".py")):
            # Docs give paths from the repo root or from their own folder.
            if not ((root / first).exists() or (doc.parent / first).exists()):
                yield f"{rel}: script {first} doesn't exist"
            elif first.endswith("kyber-up.sh") and len(words) > 1 and words[1] not in subcommands:
                yield f"{rel}: kyber-up.sh has no subcommand '{words[1]}'"
        install = re.search(r"\bcargo install --path (\S+)", line)
        if install and not (root / install.group(1) / "Cargo.toml").exists():
            yield f"{rel}: no crate at {install.group(1)} (cargo install --path)"


def check_status(root):
    readme = root / "README.md"
    for line in readme.read_text(encoding="utf-8").splitlines() if readme.exists() else []:
        cells = [c.strip() for c in line.strip("|").split("|")]
        if len(cells) < 4 or "not started" not in cells[-1].lower():
            continue
        for folder in re.findall(r"\]\(([^)]+/)\)", cells[-2]):
            if any(p.suffix in CODE_FILES for p in files(root / folder, "*")):
                yield f"README.md: says 'Not started' for {folder}, which has code"


def picks(path, column):
    """Slot -> model from the first table whose header has `column` as its third cell."""
    found, inside = {}, False
    for line in path.read_text(encoding="utf-8").splitlines():
        cells = [c.strip().replace("*", "") for c in line.strip().strip("|").split("|")]
        if not line.startswith("|"):
            inside = False
        elif len(cells) > 2 and cells[0] == "Slot" and cells[2] == column:
            inside = True
        elif inside and len(cells) > 2 and not set(cells[0]) <= set("-: "):
            slot = re.split(r"[:,(]", cells[0])[0].strip()
            found[slot] = cells[2].split(" (")[0].strip()
    return found


def check_roster(root):
    plan, roster = root / PLAN, root / ROSTER
    if not (plan.exists() and roster.exists()):
        return
    planned, listed = picks(plan, "Current pick"), picks(roster, "Model")
    if not planned or not listed:
        yield f"{ROSTER}: couldn't find the slot tables to compare with the rig plan"
    for slot, model in planned.items():
        if slot in listed and listed[slot] != model:
            yield f"{ROSTER}: {slot} is '{listed[slot]}', the rig plan says '{model}'"
        elif slot not in listed:
            yield f"{ROSTER}: no row for the rig plan's {slot} slot"


def normalized(path):
    """A plan's text without the repo's "Copied from" note, and without
    "### Possibility:" sections, which the repo copy may leave out."""
    text = path.read_text(encoding="utf-8")
    text = re.sub(r"^### Possibility:.*?(?=^#{2,3} |\Z)", "", text, flags=re.M | re.S)
    return [line.rstrip() for line in text.splitlines() if line.strip() and not line.startswith(">")]


def check(root, plan=None):
    root = Path(root)
    bins, problems = binaries(root), []
    for doc in files(root, "*.md"):
        rel = doc.relative_to(root).as_posix()
        prose, code = split_fences(doc.read_text(encoding="utf-8"))
        problems += check_links(doc, rel, prose)
        problems += check_commands(root, doc, rel, code, bins)
    problems += check_status(root)
    problems += check_roster(root)
    if plan and normalized(root / PLAN) != normalized(Path(plan)):
        problems.append(f"{PLAN}: differs from {plan}")
    return problems


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--root", default=Path(__file__).resolve().parents[1])
    parser.add_argument("--plan", help="a current copy of the rig plan to compare with")
    args = parser.parse_args()
    problems = check(args.root, args.plan)
    for problem in problems:
        print(problem)
    print(f"{len(problems)} problem(s)" if problems else "docs match the repo")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
