# Open choices

The spec leaves these open. Each step that depends on one says so; decided ones are marked below. Facts below are from each project's own docs, read 2026-12-12.

| # | Question | Blocks step | Leaning in spec |
|---|---|---|---|
| 1 | Matrix or Signal for chat? | 2 | **Decided: Matrix** (2026-12-12) |
| 2 | Gitea, markdown queue, or Hermes Kanban for the task board? | 5–6 | markdown queue (ICM) |
| 3 | MetaMCP or Docker MCP Gateway? | 3 | none |
| 4 | Which local model serves Hermes? | 1 (small model), rig | needs reliable tool calls |
| 5 | Does stage-scoped ICM context hold up on the local model? | 6 | validate first |

## 1. Chat: Matrix vs Signal (decided: Matrix)

**Decision, 2026-12-12:** Matrix. Step 2 runs a self-hosted homeserver on the tailnet with a Hermes bot account; the Signal column stays for the record.

| | Matrix | Signal |
|---|---|---|
| Hermes support | Built in (`mautrix`), rooms, threads, reaction approvals | Built in, via `signal-cli` daemon (Java 17+) |
| You host | A homeserver (Synapse / Conduit / Dendrite) on the tailnet | `signal-cli` only; Signal's servers carry the messages |
| Identity | Bot account on your homeserver | A phone number, linked as a secondary device |
| Encryption | Optional E2EE, per deployment | E2EE always |
| Fits the spec's "nothing leaves the rig" | Yes, fully self-hosted | Messages transit Signal's servers (encrypted) |

## 2. Task board: Gitea vs markdown queue (vs Hermes Kanban)

| | Gitea issues | Markdown queue | Hermes Kanban (new option) |
|---|---|---|---|
| What it is | Self-hosted Git forge with issues | Folders of `.md` files: `tasks/task-<id>/` | SQLite board shared by all Hermes agents (`~/.hermes/kanban.db`) |
| Bots use it via | An MCP server / API | File tools | Built-in `kanban_*` tools |
| Same files as ICM stages | No | **Yes**: the queue *is* the stage folders | No; tasks can use `worktree:` workspaces |
| Routing by agent description | No | No | Yes: a decomposer assigns tasks by each agent's `--description` |
| Extra service | Gitea + DB | None | None (part of Hermes) |

Hermes Kanban wasn't in the spec. It could cover bot hand-offs (Hermes' side), with the markdown queue staying for Pi tasks (ICM side), which matches the spec's "Hermes keeps routing/hand-offs, ICM keeps sequential pipelines" split. Its description-based routing could also stand in for Laya until step 7.

**Question:** one board for everything, or Hermes Kanban for bots + markdown folders for Pi?

## 3. MCP gateway: MetaMCP vs Docker MCP Gateway

| | MetaMCP | Docker MCP Gateway |
|---|---|---|
| License | MIT | Open source |
| Per-bot tool filtering | Namespaces → one endpoint per namespace, tools can be hidden or renamed | Profiles group servers; filter tools per client |
| Credentials | Stored in MetaMCP (Postgres); endpoints use API-key or OAuth auth | Secrets injected only into the target server's container |
| Runs as | `docker compose` (app + Postgres), web UI | `docker mcp` CLI plugin; secrets/profiles are smoothest with Docker Desktop (profiles need `docker mcp feature enable profiles` elsewhere) |
| Watch out | Author notes slower maintenance lately | Headless Linux (the rig) without Docker Desktop: check secrets support first |

Found while building step 3 (2026-12-12):

- Docker MCP Gateway runs on headless Linux without Docker Desktop (`DOCKER_MCP_IN_CONTAINER=1`), and reads secrets from a plain `.env` (`--secrets ./secrets.env`). The "check secrets support" worry above is answered.
- MetaMCP API keys belong to a user, so one key opens every endpoint: per-bot filtering there guards against mistakes, not against a bot using another bot's endpoint. Docker gives each endpoint its own token.
- Step 3 renders both from one tool matrix (`mcp/tools.toml`), so this choice only flips `backend =` there.

**Question:** which one, given the rig is headless Linux? A 30-minute test of each on the desktop in step 3 would settle it.

## 4. Which local model serves Hermes

Hermes needs ≥ 64K context and structured tool calls; Hermes' docs list Llama 3.x, Qwen 2.5 (incl. Coder), Hermes 2/3, Mistral, DeepSeek and Functionary as having native llama.cpp tool-call support. `hermes/check_endpoint.py` tests a candidate in under a minute.

**Question:** which small model for the step 1 desktop test (whatever fits your current GPU at Q4+), and which rig model for Hermes day-to-day? Log results in [`model-log.md`](model-log.md).

## 5. ICM on the local model

The ICM paper's evidence is self-reported and tested only on Claude. Run one real Pi task through the stage folders on the step 1 model before making it the default.

**Question:** what counts as "holds up"? Suggested bar: the stage agent stays inside its stage contract and doesn't need files from other stages, on 3 of 3 small tasks.
