# Kyber — Bot Layer (Hermes) + Code Layer (Pi)

> Copied from the "Kyber Workflow" project (`kyber-bot-layer.md`) on 2026-12-12. This file is the source of truth for the build; edit it here from now on.

**Decision (2026-11-09):** Recreate Grok Bot's features locally instead of using Grok Bot.
- **Hermes Agent** (Nous Research, MIT) = bot layer: messaging, routines, skills, memory, connectors
- **Pi** = coding harness. Zone gate, scaffold review and quiz gate are unchanged.
- Everything runs on the rig (or the current desktop until the rig arrives). No cloud agents.

## Architecture

```
Phone / desktop ──(Matrix over Tailscale, VoiceStudio for voice)──► Hermes gateway
                                                                     │
                                                   Laya router (picks a bot by its description)
                                                                     │
                          ┌──────────────┬──────────────┬────────────┴─────┐
                        Bot A          Bot B          Bot C            …   (each: profile + Docker container w/ persistent volume)
                          └──────────────┴──────┬───────┴──────────────────┘
                                                │
                                MCP gateway (credentials stored once, tools filtered per bot)
                                │        │          │            │
                           Playwright  SurfSense  Task board   Mail, etc.
                                                    │
                        Code tasks ─► Pi in a git-worktree container ─► zone gate ─► Zed scaffold review ─► quiz gate ─► merge
```

Models: Hermes and Pi both point at the rig's local OpenAI-compatible endpoint. The router predicts heavy-model need so the big model can be preloaded. Which model fills which slot: [`docs/model-roster.md`](../model-roster.md).

## Grok Bot feature → Kyber equivalent

| Grok Bot | Kyber | Tool |
|---|---|---|
| Named specialist bots | One profile per bot: persona, skills, memory, allowed tools | Hermes profiles |
| Routing between bots by description | Router classifies the request and picks a bot | Laya, fine-tuned on logged routing decisions |
| Persistent computer per bot | Docker container with a persistent volume, plus a headless browser | Hermes Docker backend + Playwright MCP |
| "Teach a task" | Record a session → agent writes a SKILL.md → you review it | agentskills.io SKILL.md format (works in both Hermes and Pi) |
| Routines | Scheduled runs that send results to your phone; heavy jobs go into the overnight queue | Hermes cron |
| Shared connectors | Credentials stored once, tools filtered per bot | MetaMCP or Docker MCP Gateway |
| Memory | One MEMORY.md per bot; papers only in SurfSense | Hermes memory |
| Chat from phone or desktop | Self-hosted Matrix over Tailscale | Hermes gateway |
| Forward emails to a bot | Dedicated mailbox that a bot reads | Hermes Email platform |
| Hand-off to Cursor cloud agents | Pi working in a git worktree inside a container | Pi + task board |
| Approvals | Drafts and outbound actions wait for your yes | Hermes command approval + zone gate |
| Bots handing work to each other | Shared task board | Gitea issues or a markdown queue |

## Boundaries
- Bots never edit Own-zone code. All code changes go through Pi and the zone gate.
- Bots draft; anything outbound (send, push, post, buy) needs approval.
- A cron session cannot create new cron jobs, which prevents runaway loops.
- Credentials live only in the MCP gateway; each bot sees only its allowed tools.
- SurfSense is the single source of truth for papers. Bots write into it and keep no parallel paper store.

## Bots

| Bot | Job | Trigger | Tools | Guardrail |
|---|---|---|---|---|
| Scout | Finds new papers on your topics and adds them to SurfSense | Nightly | Browser, SurfSense | Doesn't summarize in place of reading |
| Dispatcher | Phone front door: queues overnight jobs and reports results | On demand | Task board, rig job queue | Code tasks go to Pi, not run directly |
| Brief | Gathers work context and turns it into a coding brief for Pi or Claude Code | On demand | Work connectors (read-only) | No solutions for Own-zone code |
| Archivist | Automated archive step using the decision model | After a task closes | Task board, Laya | No permanent deletes without approval |
| Librarian | Approach mode: after you dictate your own solution, finds textbook and paper references | On demand | SurfSense | References only, no agent-written solutions |
| Bench | Builds diagnostic instruments: rosbag replays, sim runs, plots, Foxglove layouts | On demand, after you've made your prediction | Sim/replay sandbox, plotting, Foxglove | Never interprets results; you read them |
| Reporter | Makes the visual report for each commit: trajectory overlays, metric cards, before/after plots | After each commit | Repo (read-only), plotting | Read-only on code |

## Not bots
- **Rig monitoring:** a plain Python script (GPU temps, VRAM, disk, model preload, pinned driver/CUDA versions) that pushes alerts through the Matrix gateway. No LLM needed.
- **Gap Finder:** parked. Interesting, but unlikely to work reliably for now.

## Stage-folder convention (ICM)

Source: *Interpretable Context Methodology: Folder Structure as Agent Architecture* (Van Clief & McDermott, arXiv 2603.16021, MIT, repo RinDig/Interpretable-Context-Methodology-ICM-). Added 2026-12-04.

**Idea:** a workflow is a set of numbered stage folders. Each stage has a `CONTEXT.md` (the stage contract) plus inputs and outputs as markdown files. One agent reads only the current stage's files. Each output is a file you can edit before the next stage runs. Non-AI steps are plain scripts.

**Use it for (sequential, human-reviewed pipelines):**
- **Pi worktree tasks:** `01_brief/ → 02_scaffold/ → 03_impl/ → 04_quiz/ → 05_merge/`, with zone gate, scaffold review and quiz gate as stage boundaries
- **Bench and Reporter jobs:** each instrument or report is one fixed sequence of steps with an artifact at every step
- **Overnight rig queue:** small stage context (the authors estimate 2–8k tokens, against 30–50k for one big prompt) cuts slow prefill on SSD-streamed models

**Don't use it for:** Hermes routing, cron, bots handing work to each other, or anything concurrent or branching on AI decisions. Hermes keeps those.

**Layout (per task):**
```
task-<id>/
  CONTEXT.md          # global identity + routing
  01_brief/CONTEXT.md # stage contract
  01_brief/ref/       # reference material (SurfSense exports, specs)
  01_brief/out.md     # artifact, editable before next stage
  02_scaffold/...
```

**Checked cycle (2027-01-02):** inside `03_impl`, shell checks move each test case through red, green and refactor, and later independent cases can run in parallel. Design, conflicts and build order: [`pi-state-machine.md`](pi-state-machine.md).

**Caveats:**
- Evidence is weak: self-reported practitioner data, no controlled comparison.
- Tested only on Claude (Opus/Sonnet 4.6). Validate with the Hermes/Pi local model first.
- SKILL.md files sit alongside it without conflict.

## Build order
1. Hermes on the current desktop, pointed at a small local model, to validate the plumbing (harness first, before the rig)
2. Matrix + Tailscale gateway
3. MCP gateway + Playwright MCP + SurfSense connector
4. Docker backend per bot
5. Bots + cron
6. Task board + Pi worktree runner (ICM stage folders) + Pi MCP extension (Pi has no built-in MCP); then the checked red-green cycle
7. Fine-tune the Laya router once there is enough logged routing traffic (plan, incl. SWE-Decision: [`docs/decision-models.md`](../decision-models.md))

## Open choices
- Chat: Matrix vs Signal
- Task board: Gitea vs markdown queue (ICM leans toward a markdown queue: task board and stage folders would be the same files)
- MCP gateway: MetaMCP vs Docker MCP Gateway
- Which local model serves Hermes (it needs reliable tool calling); for small models, put the [forge](https://github.com/antoinezambelli/forge) proxy in front of llama-server (setup in hermes/README.md)
- ICM: confirm that stage-scoped context holds up with the local model before using it for all Pi tasks
