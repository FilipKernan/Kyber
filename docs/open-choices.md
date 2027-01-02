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

## 2. Task board: Gitea vs markdown queue (vs Hermes Kanban) (decided: markdown queue)

**Decided 2027-01-02: the markdown queue only.** The bots don't use Hermes Kanban.

| | Gitea issues | Markdown queue | Hermes Kanban (new option) |
|---|---|---|---|
| What it is | Self-hosted Git forge with issues | Folders of `.md` files: `tasks/task-<id>/` | SQLite board shared by all Hermes agents (`~/.hermes/kanban.db`) |
| Bots use it via | An MCP server / API | File tools | Built-in `kanban_*` tools |
| Same files as ICM stages | No | **Yes**: the queue *is* the stage folders | No; tasks can use `worktree:` workspaces |
| Routing by agent description | No | No | Yes: a decomposer assigns tasks by each agent's `--description` |
| Extra service | Gitea + DB | None | None (part of Hermes) |

Hermes Kanban wasn't in the spec. It could cover bot hand-offs (Hermes' side), with the markdown queue staying for Pi tasks (ICM side), which matches the spec's "Hermes keeps routing/hand-offs, ICM keeps sequential pipelines" split. Its description-based routing could also stand in for Laya until step 7.

**Question (answered above):** one board for everything, or Hermes Kanban for bots + markdown folders for Pi?

**Built so far (step 6):** the markdown queue, because it needs nothing new: `kyber-task list` and the read-only `kyber-tasks-mcp` read the task folders. It's the only board.

## 3. MCP gateway: MetaMCP vs Docker MCP Gateway (decided: Docker)

**Decided 2027-01-01: Docker MCP Gateway**, for one token per bot endpoint. `./scripts/kyber-up.sh mcp` sets it up.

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

**Question (answered above):** which one, given the rig is headless Linux?

## 4. Which local model serves Hermes

Hermes needs ≥ 64K context and structured tool calls; Hermes' docs list Llama 3.x, Qwen 2.5 (incl. Coder), Hermes 2/3, Mistral, DeepSeek and Functionary as having native llama.cpp tool-call support. `kyber-check-endpoint` (`hermes/check-endpoint/`) tests a candidate in under a minute.

**forge for small models (added 2026-12-15).** [forge](https://github.com/antoinezambelli/forge) (MIT, `pip install forge-guardrails`, 0.11.1 on PyPI) is a tool-calling reliability layer for self-hosted models. In proxy mode it sits between Hermes or Pi and llama-server and speaks the same OpenAI API, so nothing else changes:

```
Hermes / Pi ──► forge proxy 127.0.0.1:8081 ──► llama-server 127.0.0.1:8080
```

| forge does | Why it matters here |
|---|---|
| Checks every tool call against the request's tool list | Catches unknown tool names and bad arguments before Hermes sees them |
| Rescues tool calls in the wrong format (JSON in a code fence, Mistral `[TOOL_CALLS]`, Qwen `<tool_call>` XML) | The "tool call shows as JSON text" failure in step 1 |
| Retries with a correction, up to 3 times, as one request | Small models get a second try without Hermes knowing |
| Publishes an eval suite and per-model sampling defaults | A second test for picking the model, beside `kyber-check-endpoint` |

Its README reports an 8B model going from single digits to 84% on its own 26-scenario suite (their numbers, not measured here). Limits: the proxy returns streamed replies only after the whole answer is done, it doesn't compact history or enforce step order (that's its Python `WorkflowRunner`), and it doesn't authenticate callers, so it stays on 127.0.0.1. How to run it is in [`hermes/README.md`](../hermes/README.md#optional-forge-proxy-for-small-models).

**Question:** which small model for the step 1 desktop test (whatever fits your current GPU at Q4+), and which rig model for Hermes day-to-day? Log results in [`model-log.md`](model-log.md).

### Candidates as of 2026-12-15

Read from the model pages on 2026-12-15; nothing here has been run yet. Each still has to pass `kyber-check-endpoint` before Hermes uses it.

| | Qwen4-35B-A3B | DeepSeek-V4.1-Flash-1214 |
|---|---|---|
| Slot ([roster](model-roster.md)) | Daily driver: the always-on model for Hermes and Pi | Overnight heavy, replacing GLM-5.3 |
| Released | 2026-12-04, Apache-2.0 | 2026-12-14 (an update of V4.1-Flash-1017) |
| Size | MoE, ~35B main + ~20.5B n-gram table, ~3.8B active per token | MoE, 552B backbone + 196B Engram table |
| Context | 1M native | 1M native |
| Tool calls | Yes, through the chat template (`--jinja`) | Yes, and the 1214 update adds parallel tool calls |
| GGUF | `ggml-org/Qwen4-35B-A3B-GGUF` (Q4_K_M 32.9 GB, Q8_0 49 GB) or `unsloth/Qwen4-35B-A3B-GGUF` (UD-Q4_K_XL 36.2 GB) | `unsloth/DeepSeek-V4.1-Flash-1214-GGUF`: UD-IQ3_XXS is 394.7 GB on disk, 233.5 GB without the table; UD-Q4_K_XL is 297.9 GB without it |
| llama.cpp | Mainline names the architecture `qwen4exp` | A build with DeepSeek-V4.1 support; `--ple` needs b12233 or newer |
| Sampling | Thinking: temp 1.0, top_p 0.95, top_k 20, min_p 0 | temp 1.0, top_p 1.0, `--top-k 0 --min-p 0.0` |
| Fit | Rig: ~21 GB of weights at Q4 fits one V100, table on NVMe. Too big for the current desktop (8 GB GPU, 16 GB RAM) | Rig: UD-Q4_K_XL with the Q8_0 table; the table and the overflow page from NVMe (your pick, Dec 18). UD-IQ3_XXS would fit in RAM but breaks the Q4 floor |

Not confirmed yet:
- That llama-server's tool-call parsing handles either model's format. Run `kyber-check-endpoint` first.
- That the new DeepSeek-V4.1 and Qwen 4 kernels run on V100s (compute 7.0). The rig plan's Basalt notes show some new paths skip V100.
- Whether Qwen 4 has a 27B. Only the 35B-A3B is out; Qwen4-Max is API only.

### 8-bit n-gram (Engram) tables

Both models carry a big n-gram lookup table beside the normal weights (`per_layer_token_embd.weight`). llama.cpp memory-maps it and reads only the rows each token needs, so its precision costs disk and page cache more than VRAM. That makes a high-precision table cheap next to a high-precision backbone.

- **Rule:** keep the table at Q8_0 (8-bit, about one byte per weight), even when the backbone is Q4. I read your "8 byte" as this 8-bit quant. Exception (2027-01-02): Flash-Next's table may go below Q8 if sFNX needs it.
- **DeepSeek:** Unsloth's UD-Q3_K_XL, UD-Q4_K_XL and Q8_0 already ship a Q8_0 table. Smaller quants drop it to Q6_K, Q5_K or IQ4_NL. Relative error against BF16 is 0.0055 for Q8_0 vs 0.0762 for IQ4_NL, and the Q8_0 table is 208.9 GB. Any quant can take the Q8_0 table from the repo's `engram/` folder with `--ple <table file>` (b12233+), adding `-nr` on CPU-only machines.
- **Avoid MXFP8 tables:** mainline llama.cpp b12818+ refuses them, and b12233 to b12817 load them but give wrong output with no error. Use Q8_0, or BF16 (393.2 GB) for lossless.
- **Qwen 4:** ggml-org says its ~20B table is IQ4_NL in both Q4_K_M and Q8_0 (another line on the same page says Q8_0, so check the GGUF metadata). Nobody publishes a separate Q8_0 table yet, so an 8-bit table there means requantizing it ourselves (~21 GB). In mainline, `--ple` is an alias of `--shard` and loads any extra GGUF file, so it isn't tied to one model.

Current picks are in the [model roster](model-roster.md), updated Dec 27; the table above is the Dec 15 reading, and its fit notes predate sFNX. DeepSeek is MIT, with 8B parameters active per prompt token and 16B per generated token.

Sources: [Qwen 4 blog](https://huggingface.co/blog/qwen4), [ggml-org Qwen4 GGUF](https://huggingface.co/ggml-org/Qwen4-35B-A3B-GGUF), [Unsloth Qwen4 GGUF](https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF), [Unsloth DeepSeek-V4.1-Flash guide](https://unsloth.ai/docs/models/deepseek-v4.1-flash), [Unsloth Engram table README](https://huggingface.co/unsloth/DeepSeek-V4.1-Flash-1214-GGUF/blob/main/engram/README.md).

## 5. ICM on the local model

The ICM paper's evidence is self-reported and tested only on Claude. Run one real Pi task through the stage folders on the step 1 model before making it the default.

**Question:** what counts as "holds up"? Suggested bar: the stage agent stays inside its stage contract and doesn't need files from other stages, on 3 of 3 small tasks.
