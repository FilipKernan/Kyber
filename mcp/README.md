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
| Tool matrix | One file, `tools.toml`, rendered by `kyber-mcp` | One place to see and change who gets what |
| Two tiers per bot | `tools` run freely; `ask` tools go through a second endpoint Hermes marks `trust: untrusted`, so every call waits for your approval | "Outbound needs approval" enforced by Hermes, not by the bot's good behaviour |
| Cron | Hermes denies `ask` tools in cron (`approvals.cron_mode: deny`) | Scout's nightly run can browse and file papers, but can't click or type |
| Two filter layers | Gateway endpoint filter + Hermes `tools.include` | A gateway misconfiguration alone doesn't widen a bot |
| Browser | Playwright MCP container, headless Chromium, `--isolated` | No saved logins; several bots can browse at once |
| Browser tools | Read-only set plain (navigate, snapshot, tabs, find); click/type/forms in `ask` | Clicking can submit forms |
| Paper store | Kyber's own `papers` MCP server with two stores: `local` (JSON files in a Docker volume, the default) and `surfsense` (notes in SurfSense) | Bots and gateway don't change when the store does |
| Upstream servers | `mcp/compose.yaml`, ports on `127.0.0.1` only | Nothing on the tailnet but Matrix |
| Language | Rust (`mcp/` is one crate: `kyber-mcp` renders, `kyber-papers` serves) | Your call on PR #3: speed, and the compiler and strict parsing catch matrix mistakes before Hermes does |
| MCP SDK | `rmcp` 3.16, the official Rust SDK | stdio and streamable HTTP, with the Host check on by default |

### Citations: what a paper cites

Each paper has a `cites` list: its reference list, one entry per cited paper with an `id`,
title, URL and year. The cited paper doesn't have to be in the store. Its `id` is the one it
has or would get there (the arXiv id when the URL has one), so the link resolves once someone
files it. Printed reference lists often have no link, so a reference also matches a stored paper
by title (ignoring case and punctuation, years at most one apart, never two different arXiv ids).

| Tool | Who | What |
|---|---|---|
| `add_paper` with `cites` | Scout | File a paper with its references |
| `add_citations` | Scout | Add references to a stored paper; repeats merge, so re-running is safe |
| `get_citations` | Scout, Librarian, lab | A paper's references (each marked `in_store`) and the stored papers that cite it |

In SurfSense the list also shows in the note as a "Cites" section. Papers filed before this
change just have no `cites`.

This is the reference list, not a citation count. Scout still reports counts (OpenAlex or
Semantic Scholar) in its run report, not in the store.

### SurfSense: headless in Docker, papers server talks to its API

SurfSense is Apache-2.0, so we can fork it if we ever need to. For now we don't: its own
Docker image runs the whole app headless, and the `surfsense` store uses its documents API.

- Each paper is a SurfSense note: readable text on top, Kyber's record in a fenced
  `kyber-paper` block at the bottom. Your own notes in SurfSense are left alone.
- Sign-in is off inside the container (`SURFSENSE_AUTH=none`). That's only safe because
  it's on its own Docker network with the papers server alone, not on `kyber-mcp` where
  the Playwright browser is, and its port is published on the rig's `127.0.0.1` only.
- The UI from your laptop: `ssh -L 4929:127.0.0.1:4929 <rig>`, then open http://localhost:4929
  (or the same port over Tailscale if you'd rather).
- In the UI, pick an embedding model once before the first paper goes in; SurfSense
  won't create notes without one.
- Pin `SURFSENSE_VERSION` once it works, since its API isn't a frozen contract. We fork
  only if it breaks something we rely on.

## Run it

```bash
# 0. the two binaries (Rust 1.85+)
cargo install --path mcp --locked           # kyber-mcp and kyber-papers

# 1. upstream servers (add --profile surfsense and KYBER_PAPERS_STORE=surfsense for SurfSense)
docker compose -f mcp/compose.yaml up -d --build

# 2a. MetaMCP backend (default)
mcp/backends/metamcp/setup.sh               # clones MetaMCP, fresh secrets, 127.0.0.1 only
kyber-mcp --config mcp/tools.toml --out mcp/out                    # writes mcp/out/
#    then follow mcp/out/metamcp/SETUP.md in the UI and make one API key
kyber-mcp --config mcp/tools.toml hermes-env --metamcp-key-file ~/.config/kyber/mcp/metamcp.key

# 2b. or Docker MCP Gateway backend
kyber-mcp --config mcp/tools.toml --out mcp/out --backend docker
kyber-mcp --config mcp/tools.toml keys      # one token per endpoint, ~/.config/kyber/mcp/tokens.json
mcp/out/docker/setup.sh && mcp/out/docker/run.sh
kyber-mcp --config mcp/tools.toml --backend docker hermes-env

# 3. paste mcp/out/hermes/<bot>.yaml into that bot's config.yaml,
#    then run /mcp in a chat with that bot to see its tools
```

From inside the repo, `cargo run --manifest-path mcp/Cargo.toml --bin kyber-mcp -- …` works too,
and then `--config` and `--out` default to `mcp/tools.toml` and `mcp/out`.

Upstream secrets (later: work connectors) go in MetaMCP's server settings, or in
`mcp/secrets.env` for the Docker backend. Both are outside every bot's `.env`.

## Done when

- [ ] `kyber-lab` lists `mcp__kyber__browser_navigate` and `mcp__kyber__search_papers`
- [ ] lab can open an arXiv listing but has no `add_paper`; `librarian` sees only the four paper read tools
- [ ] a `browser_click` from lab waits for your approval in Matrix
- [ ] `scout`'s nightly cron can add a paper but a click is denied

## Verify on first run (I couldn't test these here)

- MetaMCP's tool-name prefix (`server__tool`). If Hermes shows no tools, check the names in MetaMCP and fix `tool_name()` in `src/render.rs`.
- The Docker gateway's `remote` server entry `transport_type` (`streamable-http`) and its HTTP path (`/mcp`).
- SurfSense's API against the real image: the store is tested against a fake server built from SurfSense's own route code (Dec 18), not the container. Check `SURFSENSE_ALLOWED_HOSTS` and the workspace name on first run.
- The papers image build (`docker compose build papers`): no Docker daemon here, so only `docker compose config` was checked.
- Tested here: `cargo test --manifest-path mcp/Cargo.toml` (renderer, bad-matrix cases, the CLI, both stores including citations, the server's tool list), plus the papers server by hand over streamable HTTP (add, search, wrong Host refused) and over stdio (add with cites, add_citations, get_citations).

## Files

| File | What |
|---|---|
| `tools.toml` | Who gets which tool, plain or ask |
| `src/matrix.rs`, `src/render.rs`, `src/bin/kyber-mcp.rs` | `kyber-mcp`: checks the matrix, renders Hermes snippets, MetaMCP checklist, Docker profiles, keys, `.env` |
| `src/papers/`, `src/bin/kyber-papers.rs` | `kyber-papers`: the papers MCP server and its `local` and `surfsense` stores |
| `tests/` | Rust tests (`cargo test`) |
| `Dockerfile` | Builds the papers server image |
| `compose.yaml` | Playwright MCP, the papers server, SurfSense (optional profile) |
| `backends/metamcp/` | MetaMCP install script and Kyber's compose override |
| `backends/docker/` | Notes for the Docker MCP Gateway backend |

Docs: [Hermes MCP config](https://github.com/NousResearch/hermes-agent) (`mcp_servers`, `trust`, `tools.include`),
[MetaMCP](https://github.com/metatool-ai/metamcp), [Docker MCP Gateway](https://github.com/docker/mcp-gateway),
[Playwright MCP](https://github.com/microsoft/playwright-mcp).
