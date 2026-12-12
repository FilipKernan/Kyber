#!/usr/bin/env python3
"""Kyber papers MCP server.

Read tools: search_papers, get_paper, recent_papers.
Write tools: add_paper, tag_paper (internal to the paper store, never outbound).

Runs behind the MCP gateway; bots never reach it directly.
  stdio (default):     python3 papers_mcp.py
  streamable HTTP:     python3 papers_mcp.py --http --host 0.0.0.0 --port 8940

Needs the MCP Python SDK 2.x (`pip install -r requirements.txt`).
"""

from __future__ import annotations

import argparse
import os

from mcp.server.mcpserver import MCPServer
from mcp.server.transport_security import TransportSecuritySettings

from store import Paper, open_store

server = MCPServer(
    name="kyber-papers",
    instructions=(
        "Kyber's paper store. Search before adding; add_paper never overwrites. "
        "Return references, not summaries written in place of reading."
    ),
)
_store = None


def store():
    global _store
    if _store is None:
        _store = open_store()
    return _store


@server.tool(description="Search stored papers by words in title, tags, abstract and authors.")
def search_papers(query: str, limit: int = 10) -> list[dict]:
    return [p.short() for p in store().search(query, max(1, min(limit, 50)))]


@server.tool(description="Get one stored paper by id, with abstract and authors.")
def get_paper(paper_id: str) -> dict:
    p = store().get(paper_id)
    return vars(p) if p else {"error": f"no paper {paper_id}"}


@server.tool(description="List the most recently added papers.")
def recent_papers(limit: int = 10) -> list[dict]:
    return [p.short() for p in store().recent(max(1, min(limit, 50)))]


@server.tool(description="Add a paper. Leaves an existing paper with the same id unchanged.")
def add_paper(
    title: str,
    url: str = "",
    authors: list[str] | None = None,
    year: int | None = None,
    abstract: str = "",
    tags: list[str] | None = None,
    added_by: str = "",
) -> dict:
    paper, created = store().add(
        Paper(id="", title=title, url=url, authors=authors or [], year=year, abstract=abstract,
              tags=[t.lower() for t in (tags or [])], added_by=added_by)
    )
    return {"created": created, "paper": paper.short()}


@server.tool(description="Add tags to a stored paper.")
def tag_paper(paper_id: str, tags: list[str]) -> dict:
    p = store().tag(paper_id, tags)
    return p.short() if p else {"error": f"no paper {paper_id}"}


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--http", action="store_true", help="serve streamable HTTP instead of stdio")
    ap.add_argument("--host", default=os.environ.get("KYBER_PAPERS_HOST", "127.0.0.1"))
    ap.add_argument("--port", type=int, default=int(os.environ.get("KYBER_PAPERS_PORT", "8940")))
    args = ap.parse_args()
    if not args.http:
        server.run("stdio")
        return
    allowed = os.environ.get("KYBER_PAPERS_ALLOWED_HOSTS", "papers:*,localhost:*,127.0.0.1:*").split(",")
    server.run(
        "streamable-http",
        host=args.host,
        port=args.port,
        transport_security=TransportSecuritySettings(allowed_hosts=[h.strip() for h in allowed if h.strip()]),
    )


if __name__ == "__main__":
    main()
