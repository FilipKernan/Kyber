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
./scripts/kyber-up.sh mcp       # step 3: browser, paper store, MCP gateway; lab opens an arXiv page
./scripts/kyber-up.sh scout     # Scout joins Matrix and files one paper
./scripts/kyber-up.sh pi        # one tiny task through Pi; re-run after each stage
./scripts/kyber-models.sh       # after step 1: kyber-daily / heavy / overnight
./scripts/kyber-up.sh service   # start at boot and restart after a crash (run last)
```

All are safe to re-run. Defaults and overrides are at the top of [`scripts/kyber-up.sh`](scripts/kyber-up.sh).

## Keep it running

`./scripts/kyber-up.sh service` turns what is set up on this machine into systemd user services. Run it again after setting up a new part, or after changing a setting (`KYBER_MODEL=... ./scripts/kyber-up.sh service`).

| Part | Started at boot by | Installed when |
|---|---|---|
| Model server | `kyber-llama.service` | always |
| Fixed model names | `kyber-models.service` | always |
| MCP gateway | `kyber-mcp-gateway.service` | after `kyber-up.sh mcp` |
| Rig monitor | `kyber-monitor.timer` (every minute) | `rig/monitor/config.toml` exists; remove your cron line |
| Hermes (Matrix bots) | `hermes-gateway.service` (Hermes' own) | Hermes is installed |
| Matrix server (Synapse) | Docker (`restart: unless-stopped`) | step 2 has run |
| Matrix HTTPS on the tailnet | `tailscale serve --bg` (step 2) | step 2 has run |
| Playwright, papers | Docker (`restart: unless-stopped`) | step 3 has run |

- `kyber-up.sh service status` shows what is running; `journalctl --user -u kyber-llama -f` follows a log.
- `kyber-up.sh stop` stops the model server and gateway until the next boot; `kyber-up.sh service uninstall` removes the services.
- Settings are kept in `~/.config/kyber/service.env`.
- A crashed process is restarted. A hung one isn't; the rig monitor reports a model server that stops answering.

## Build order

| Step | What | Folder | Status |
|---|---|---|---|
| 1 | Hermes on the desktop → small local model | [`hermes/`](hermes/) | **Ready for you to run** |
| 2 | Matrix + Tailscale gateway | [`gateway/`](gateway/) | Not started; chat app decided: Matrix |
| 3 | MCP gateway + Playwright + SurfSense | [`mcp/`](mcp/) | Script ready (Docker gateway, local paper store); SurfSense not included |
| 4 | Docker backend per bot | [`bots/`](bots/) | Not started |
| 5 | Bots + cron | [`bots/`](bots/) | Not started |
| 6 | Task board + Pi worktree runner + Pi MCP extension | [`pi/`](pi/) | Runner built; script ready for one tiny task |
| 7 | Fine-tune Laya router | [`router/`](router/) | After routing logs exist |
| — | Rig monitor (not a bot) | [`rig/monitor/`](rig/monitor/) | Skeleton + tests; alerts to stdout until step 2 |

## Layout

```
docs/        spec, open choices, model log
hermes/      step 1: serve a model, preflight it, create the kyber-lab Hermes agent
pi/          ICM stage-folder template, zones example, Pi models.json example
models/      fixed model names: roster.yaml, proxy, setup and check
rig/monitor/ GPU/HBM/ECC/PCIe/disk/pin/model checks, alert de-dup, tests
gateway/ mcp/ bots/ router/   later steps (READMEs only)
```

## Boundaries (from the spec)
- Bots never edit Own-zone code; all code goes through Pi and the zone gate.
- Bots draft; anything outbound (send, push, post, buy) waits for your yes.
- A cron session can't create cron jobs.
- Credentials live only in the MCP gateway; each bot sees only its own tools.
- SurfSense is the only paper store.
