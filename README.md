# Kyber

A local, phone-reachable bot layer (**Hermes Agent**) plus a gated coding harness (**Pi**), running on the rig or, until it arrives, the desktop. No cloud agents.

Spec: [`docs/spec/kyber-bot-layer.md`](docs/spec/kyber-bot-layer.md) · Rig background: [`docs/spec/kyber-rig-plan.md`](docs/spec/kyber-rig-plan.md) · Decisions waiting on you: [`docs/open-choices.md`](docs/open-choices.md)

```mermaid
flowchart TB
  phone([Phone / desktop]) -- "Matrix over Tailscale (step 2)" --> GW[Hermes gateway]
  GW --> R{"Router (Laya, step 7)"}
  R --> B1[Scout] & B2[Dispatcher] & B3[Brief] & B4["Bench / Reporter / …"]
  B1 & B2 & B3 & B4 -- "Hermes profile + Docker volume (steps 4–5)" --> MCP["MCP gateway (step 3)<br/>credentials once, tools per bot"]
  MCP --> T1[Playwright] & T2[SurfSense] & T3[Task board] & T4[Mail]
  T3 --> PI["Pi in git worktree (step 6)"]
  PI --> G1{zone gate} --> G2{scaffold review} --> G3{quiz gate} --> MERGE([merge])
  LLM[("Local OpenAI-compatible endpoint<br/>(step 1)")] -.-> GW & PI
  MON["Rig monitor (plain checks, Rust)"] -. alerts .-> GW
```

## Quick start

```bash
./scripts/kyber-up.sh desktop   # step 1, on the desktop
./scripts/kyber-up.sh matrix    # step 2, on the machine that keeps the gateway
```

Both are safe to re-run. Defaults and overrides are at the top of [`scripts/kyber-up.sh`](scripts/kyber-up.sh).

## Build order

As of Jan 1, 2027. "Working" means it has run on real hardware (`htpc`, a GTX 1060 6 GB desktop). "Built" means the code and its tests are on `main`, but it hasn't run for real.

| Step | What | Folder | Status |
|---|---|---|---|
| 1 | Hermes → small local model | [`hermes/`](hermes/) | **Partly working:** Ornith 9B serves and `@lab` answers. Endpoint check, smoke tests and 10-turn chat not confirmed |
| 2 | Matrix + Tailscale gateway | [`gateway/`](gateway/) | **Working:** `@lab` answers in `#kyber`. Outside-the-tailnet, other-account and alert checks still open |
| 3 | MCP gateway + Playwright + SurfSense | [`mcp/`](mcp/) | Built, not run. Gateway [choice 3](docs/open-choices.md#3-mcp-gateway-metamcp-vs-docker-mcp-gateway) open |
| 4 | Docker backend per bot | [`bots/sandbox/`](bots/sandbox/) | Built, not run |
| 5 | Bots + cron | [`bots/`](bots/) | Built, not run. Cron jobs start paused |
| 6 | Task board + Pi worktree runner + Pi extension | [`pi/`](pi/) | Built, no real task run. Pi runs on the host |
| 7 | Fine-tune Laya router | [`router/`](router/) | Routing log built, not run. No fine-tune yet |
| — | Rig monitor (not a bot) | [`rig/monitor/`](rig/monitor/) | Built, not run |

## Layout

```
docs/        spec, open choices, model roster and log, decision-models plan
scripts/     kyber-up.sh (steps 1 and 2), check_docs.py
hermes/      step 1: serve a model, preflight it, create the kyber-lab Hermes agent
gateway/     step 2: Synapse, accounts, rooms
mcp/         step 3: gateway config renderer and the paper store server
bots/        steps 4–5: sandboxes, personas, bot setup
pi/          step 6: task runner, zone gate, ICM stage template
router/      step 7: routing log and baseline router
rig/monitor/ GPU/HBM/ECC/PCIe/disk/pin/model checks, alert de-dup
```

## Checking the docs

```bash
python3 scripts/check_docs.py                  # links, documented commands, status table, roster vs rig plan
python3 scripts/check_docs.py --plan FILE      # also compare the repo's rig plan with a newer copy
```

CI runs the first one through `scripts/tests/`. It can't tell whether a sentence is true, whether anything ran on real hardware, or whether a newer plan exists outside the repo.

## Boundaries (from the spec)
- Bots never edit Own-zone code; all code goes through Pi and the zone gate.
- Bots draft; anything outbound (send, push, post, buy) waits for your yes.
- A cron session can't create cron jobs.
- Credentials live only in the MCP gateway; each bot sees only its own tools.
- SurfSense is the only paper store.
