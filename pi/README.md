# Pi code layer (build step 6, templates now)

Every code change goes through Pi in a git worktree, one ICM task folder per change. The folder is the contract: one stage agent reads the global `CONTEXT.md` plus its own stage folder, nothing else, and writes an `out.md` you can edit before the next stage.

```mermaid
flowchart LR
  B[01_brief] -- "zone gate<br/>Own paths need an approved spec" --> S[02_scaffold]
  S -- "scaffold review<br/>Zed batch view, // FB: resolved" --> I[03_impl]
  I -- "tests pass<br/>predictions logged" --> Q[04_quiz]
  Q -- "quiz gate /merge<br/>scaled by triage" --> M[05_merge]
```

| Triage | Zone gate | Scaffold review | Quiz |
|---|---|---|---|
| trivial | only if Own paths | skim | none |
| standard | yes | yes | 1–2 questions |
| deep | yes, spec required | yes | full teach-back |

## What's here

| Path | What |
|---|---|
| `icm/template/` | Stage folders `01_brief` … `05_merge`, each with a `CONTEXT.md` contract and an `out.md` |
| `icm/new-task.sh` | `pi/icm/new-task.sh <id> "<title>" "<request>"` → `~/kyber/tasks/task-<id>/` |
| `zones.example.yaml` | Own vs delegate paths per repo; copy into each code repo as `zones.yaml` |
| `models.example.json` | Points Pi at the same local endpoint as Hermes; merge into `~/.pi/agent/models.json` |

## Try it with the step 1 endpoint

```bash
# Pi (Node 22.19+). Installer pins deps; npm route: npm install -g --ignore-scripts @earendil-works/pi-coding-agent
curl -fsSL https://pi.dev/install.sh | sh
cp pi/models.example.json ~/.pi/agent/models.json   # or merge, then set the model id
pi/icm/new-task.sh 001 "ICM dry run" "Add a --version flag to rig/monitor/kyber_monitor.py"
cd ~/kyber/tasks/task-001 && pi   # /model → kyber-local; ask it to do stage 01 only
```

This is the spec's open ICM question: does stage-scoped context hold up on the local model? Log what you see in [`docs/model-log.md`](../docs/model-log.md).

## Not built yet (step 6)
- Worktree runner: creates the worktree + container, copies the previous `out.md` into the next stage, enforces gates.
- `zone-gate.ts` Pi extension + a git pre-commit backstop (agents can bypass edit hooks through shell commands).
- Pi MCP extension (Pi has no built-in MCP).

Docs used: Pi [README](https://github.com/earendil-works/pi/blob/main/packages/coding-agent/README.md), [models](https://github.com/earendil-works/pi/blob/main/packages/coding-agent/docs/models.md), [configuration](https://github.com/earendil-works/pi/blob/main/packages/coding-agent/docs/configuration.md).
