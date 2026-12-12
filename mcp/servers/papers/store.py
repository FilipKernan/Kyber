"""Paper stores for the Kyber papers MCP server.

The server talks to a store through the small `PaperStore` interface, so the
backing system can change without touching bots or the gateway:

- `LocalStore`: one JSON file per paper in a folder. Default, so step 3 runs today.
- `SurfSenseStore`: placeholder. SurfSense's API changed in late 2026 (single-user
  app, password + session cookie, no API keys), so the adapter waits on a decision.

Stdlib only, so tests run without the MCP SDK.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
from dataclasses import asdict, dataclass, field
from datetime import datetime, timezone
from pathlib import Path
from typing import Protocol


@dataclass
class Paper:
    id: str
    title: str
    url: str = ""
    authors: list[str] = field(default_factory=list)
    year: int | None = None
    abstract: str = ""
    tags: list[str] = field(default_factory=list)
    added_by: str = ""
    added_at: str = ""

    def short(self) -> dict:
        return {"id": self.id, "title": self.title, "year": self.year, "url": self.url, "tags": self.tags}


class PaperStore(Protocol):
    def search(self, query: str, limit: int = 10) -> list[Paper]: ...
    def get(self, paper_id: str) -> Paper | None: ...
    def recent(self, limit: int = 10) -> list[Paper]: ...
    def add(self, paper: Paper) -> tuple[Paper, bool]: ...
    def tag(self, paper_id: str, tags: list[str]) -> Paper | None: ...


def paper_id_for(title: str, url: str) -> str:
    """Stable id: arXiv id when the URL has one, else a hash of the URL or title."""
    m = re.search(r"arxiv\.org/(?:abs|pdf)/([0-9]{4}\.[0-9]{4,5})", url or "")
    if m:
        return f"arxiv-{m.group(1)}"
    key = (url or title).strip().lower()
    return "p-" + hashlib.sha256(key.encode()).hexdigest()[:12]


def _words(text: str) -> list[str]:
    return re.findall(r"[a-z0-9]+", text.lower())


class LocalStore:
    """One `<id>.json` per paper under `root`. Writes are atomic (temp file + rename)."""

    def __init__(self, root: str | os.PathLike):
        self.root = Path(root)
        self.root.mkdir(parents=True, exist_ok=True)

    def _path(self, paper_id: str) -> Path:
        if not re.fullmatch(r"[A-Za-z0-9._-]+", paper_id):
            raise ValueError(f"bad paper id: {paper_id!r}")
        return self.root / f"{paper_id}.json"

    def _all(self) -> list[Paper]:
        out = []
        for p in sorted(self.root.glob("*.json")):
            try:
                out.append(Paper(**json.loads(p.read_text())))
            except (ValueError, TypeError):
                continue
        return out

    def _write(self, paper: Paper) -> None:
        path = self._path(paper.id)
        tmp = path.with_suffix(".json.tmp")
        tmp.write_text(json.dumps(asdict(paper), indent=2, ensure_ascii=False))
        tmp.replace(path)

    def search(self, query: str, limit: int = 10) -> list[Paper]:
        terms = _words(query)
        if not terms:
            return []
        scored = []
        for p in self._all():
            title, body = _words(p.title + " " + " ".join(p.tags)), _words(p.abstract + " " + " ".join(p.authors))
            score = sum(3 * title.count(t) + body.count(t) for t in terms)
            if score:
                scored.append((score, p.added_at, p))
        scored.sort(key=lambda s: s[1], reverse=True)  # newest first on ties
        scored.sort(key=lambda s: s[0], reverse=True)
        return [p for _, _, p in scored[:limit]]

    def get(self, paper_id: str) -> Paper | None:
        path = self._path(paper_id)
        return Paper(**json.loads(path.read_text())) if path.exists() else None

    def recent(self, limit: int = 10) -> list[Paper]:
        return sorted(self._all(), key=lambda p: p.added_at, reverse=True)[:limit]

    def add(self, paper: Paper) -> tuple[Paper, bool]:
        """Returns (paper, created). An existing id is left as it is (no overwrite)."""
        paper.id = paper.id or paper_id_for(paper.title, paper.url)
        existing = self.get(paper.id)
        if existing:
            return existing, False
        paper.added_at = paper.added_at or datetime.now(timezone.utc).isoformat(timespec="seconds")
        self._write(paper)
        return paper, True

    def tag(self, paper_id: str, tags: list[str]) -> Paper | None:
        paper = self.get(paper_id)
        if not paper:
            return None
        paper.tags = sorted(set(paper.tags) | {t.strip().lower() for t in tags if t.strip()})
        self._write(paper)
        return paper


class SurfSenseStore:
    """Placeholder until the SurfSense question is settled (see mcp/README.md)."""

    def __init__(self, *_args, **_kwargs):
        raise NotImplementedError(
            "SurfSense adapter not written yet: SurfSense now runs as a single-user app "
            "with password auth and no API keys. Use KYBER_PAPERS_STORE=local for now."
        )


def open_store(kind: str | None = None, root: str | None = None) -> PaperStore:
    kind = kind or os.environ.get("KYBER_PAPERS_STORE", "local")
    if kind == "local":
        return LocalStore(root or os.environ.get("KYBER_PAPERS_DIR", os.path.expanduser("~/.local/share/kyber/papers")))
    if kind == "surfsense":
        return SurfSenseStore()
    raise ValueError(f"unknown KYBER_PAPERS_STORE: {kind}")
