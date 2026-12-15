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

**Question:** which one, given the rig is headless Linux? A 30-minute test of each on the desktop in step 3 would settle it.

## 4. Which local model serves Hermes

Hermes needs ≥ 64K context and structured tool calls; Hermes' docs list Llama 3.x, Qwen 2.5 (incl. Coder), Hermes 2/3, Mistral, DeepSeek and Functionary as having native llama.cpp tool-call support. `hermes/check_endpoint.py` tests a candidate in under a minute.

**forge for small models (added 2026-12-15).** [forge](https://github.com/antoinezambelli/forge) (MIT, `pip install forge-guardrails`, 0.11.1 on PyPI) is a tool-calling reliability layer for self-hosted models. In proxy mode it sits between Hermes or Pi and llama-server and speaks the same OpenAI API, so nothing else changes:

```
Hermes / Pi ──► forge proxy 127.0.0.1:8081 ──► llama-server 127.0.0.1:8080
```

| forge does | Why it matters here |
|---|---|
| Checks every tool call against the request's tool list | Catches unknown tool names and bad arguments before Hermes sees them |
| Rescues tool calls in the wrong format (JSON in a code fence, Mistral `[TOOL_CALLS]`, Qwen `<tool_call>` XML) | The "tool call shows as JSON text" failure in step 1 |
| Retries with a correction, up to 3 times, as one request | Small models get a second try without Hermes knowing |
| Publishes an eval suite and per-model sampling defaults | A second test for picking the model, beside `check_endpoint.py` |

Its README reports an 8B model going from single digits to 84% on its own 26-scenario suite (their numbers, not measured here). Limits: the proxy returns streamed replies only after the whole answer is done, it doesn't compact history or enforce step order (that's its Python `WorkflowRunner`), and it doesn't authenticate callers, so it stays on 127.0.0.1. How to run it is in [`hermes/README.md`](../hermes/README.md#optional-forge-proxy-for-small-models).

**Question:** which small model for the step 1 desktop test (whatever fits your current GPU at Q4+), and which rig model for Hermes day-to-day? Log results in [`model-log.md`](model-log.md).

## 5. ICM on the local model

The ICM paper's evidence is self-reported and tested only on Claude. Run one real Pi task through the stage folders on the step 1 model before making it the default.

**Question:** what counts as "holds up"? Suggested bar: the stage agent stays inside its stage contract and doesn't need files from other stages, on 3 of 3 small tasks.
