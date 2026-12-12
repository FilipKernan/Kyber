# Step 3: MCP gateway, Playwright, papers server

Every bot reaches tools through one gateway. The gateway holds the upstream
credentials; a bot's `.env` holds only a gateway key, and each bot sees only the
tools [`tools.toml`](tools.toml) gives it.

```mermaid
flowchart LR
  subgraph Hermes["Hermes (one gateway, many agents)"]
    S[scout] & L[librarian] & X[lab]
  end
  S -- "kyber (plain)" --> G
  S -- "kyber_ask (approval)" --> G
  L --> G
  X --> G
  G["MCP gateway<br/>MetaMCP or Docker MCP Gateway<br/>credentials live here"] --> P["playwright<br/>headless Chromium"]
  G --> D["papers<br/>paper store"]
  G -. "later steps" .-> T["tasks · rigjobs · work · laya"]
```

## Defaults I picked (change any of them in `tools.toml` or here)

| Choice | Default | Why |
|---|---|---|
| Gateway | `backend = "metamcp"` | Open choice 3 is still yours; flip to `docker` and re-render. Both are generated from the same matrix. |
| Tool matrix | One file, `tools.toml`, rendered by `render.py` | One place to see and change who gets what |
| Two tiers per bot | `tools` run freely; `ask` tools go through a second endpoint Hermes marks `trust: untrusted`, so every call waits for your approval | "Outbound needs approval" enforced by Hermes, not by the bot's good behaviour |
| Cron | Hermes denies `ask` tools in cron (`approvals.cron_mode: deny`) | Scout's nightly run can browse and file papers, but can't click or type |
| Two filter layers | Gateway endpoint filter + Hermes `tools.include` | A gateway misconfiguration alone doesn't widen a bot |
| Browser | Playwright MCP container, headless Chromium, `--isolated` | No saved logins; several bots can browse at once |
| Browser tools | Read-only set plain (navigate, snapshot, tabs, find); click/type/forms in `ask` | Clicking can submit forms |
| Paper store | Kyber's own `papers` MCP server with a pluggable store; `local` (JSON files in a Docker volume) for now | SurfSense changed (see below); bots and gateway won't change when the store does |
| Upstream servers | `mcp/compose.yaml`, ports on `127.0.0.1` only | Nothing on the tailnet but Matrix |
| Python MCP SDK | `mcp>=2.3,<3` | 2.x renamed FastMCP to `MCPServer` |

### SurfSense: needs your call

SurfSense is no longer the multi-user service the spec assumed. Since 27 Nov 2026 it's a
single-user app (desktop, or one Docker image) with one password and a session cookie,
no API keys, and no official knowledge-base MCP server. Its hosted service is off.
So the `papers` server stores papers itself for now (`KYBER_PAPERS_STORE=local`), and
`SurfSenseStore` is a stub. Either we write that adapter against SurfSense's new API,
or the paper store moves somewhere else (Zotero, or keep this local store).

## Run it

```bash
# 1. upstream servers
docker compose -f mcp/compose.yaml up -d --build

# 2a. MetaMCP backend (default)
mcp/backends/metamcp/setup.sh               # clones MetaMCP, fresh secrets, 127.0.0.1 only
python3 mcp/render.py                       # writes mcp/out/
#    then follow mcp/out/metamcp/SETUP.md in the UI and make one API key
python3 mcp/render.py hermes-env --metamcp-key-file ~/.config/kyber/mcp/metamcp.key

# 2b. or Docker MCP Gateway backend
python3 mcp/render.py --backend docker
python3 mcp/render.py keys                  # one token per endpoint, ~/.config/kyber/mcp/tokens.json
mcp/out/docker/setup.sh && mcp/out/docker/run.sh
python3 mcp/render.py hermes-env --backend docker

# 3. paste mcp/out/hermes/<bot>.yaml into that bot's config.yaml,
#    then run /mcp in a chat with that bot to see its tools
```

Upstream secrets (later: work connectors) go in MetaMCP's server settings, or in
`mcp/secrets.env` for the Docker backend. Both are outside every bot's `.env`.

## Done when

- [ ] `kyber-lab` lists `mcp__kyber__browser_navigate` and `mcp__kyber__search_papers`
- [ ] lab can open an arXiv listing but has no `add_paper`; `librarian` sees only the three paper read tools
- [ ] a `browser_click` from lab waits for your approval in Matrix
- [ ] `scout`'s nightly cron can add a paper but a click is denied

## Verify on first run (I couldn't test these here)

- MetaMCP's tool-name prefix (`server__tool`). If Hermes shows no tools, check the names in MetaMCP and fix `tool_name()` in `render.py`.
- The Docker gateway's `remote` server entry `transport_type` (`streamable-http`) and its HTTP path (`/mcp`).
- Tested here: `render.py` and the papers server (stdio and streamable HTTP, Host check) with `python3 -m unittest discover -s mcp/tests`.

## Files

| File | What |
|---|---|
| `tools.toml` | Who gets which tool, plain or ask |
| `render.py` | Renders the matrix: Hermes snippets, MetaMCP checklist, Docker profiles, keys, `.env` |
| `compose.yaml` | Playwright MCP and the papers server |
| `servers/papers/` | Papers MCP server (`papers_mcp.py`) and stores (`store.py`) |
| `backends/metamcp/` | MetaMCP install script and Kyber's compose override |
| `backends/docker/` | Notes for the Docker MCP Gateway backend |

Docs: [Hermes MCP config](https://github.com/NousResearch/hermes-agent) (`mcp_servers`, `trust`, `tools.include`),
[MetaMCP](https://github.com/metatool-ai/metamcp), [Docker MCP Gateway](https://github.com/docker/mcp-gateway),
[Playwright MCP](https://github.com/microsoft/playwright-mcp).
