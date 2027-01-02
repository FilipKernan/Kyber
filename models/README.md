# Fixed model names

Hermes, Pi and the bots ask for `kyber-daily`, `kyber-heavy` or `kyber-overnight`. Only [`roster.yaml`](roster.yaml) knows which engine is behind each, so moving to the rig changes nothing in them ([rig plan](../docs/spec/kyber-rig-plan.md), phase 0).

```mermaid
flowchart LR
  H[Hermes bots] & P[Pi] --> X["kyber-models<br/>127.0.0.1:8090"]
  X -- kyber-daily --> L["llama-server :8080<br/>(or forge :8081)"]
  X -. "heavy, overnight" .-> E["404 with the reason"]
```

| Name | Today | On the rig |
|---|---|---|
| `kyber-daily` | the model server on :8080 | sFNX |
| `kyber-heavy` | refused at once: needs the rig | sFNX, swapped in (not built) |
| `kyber-overnight` | refused at once: needs the rig | llama.cpp DeepSeek (not built) |

## Use

```bash
./scripts/kyber-up.sh desktop   # first: the model server and the kyber-lab agent
./scripts/kyber-models.sh       # start the proxy, point Hermes and Pi at it, check
```

| Command | Does |
|---|---|
| `kyber-models.sh` | setup; safe to re-run |
| `kyber-models.sh check` | each name answers or refuses; context window; which profiles use the names |
| `kyber-models.sh stop` | stops the proxy |
| `kyber-models.sh setup --profile NAME` | also switches that Hermes profile |

## What setup changes

- **Hermes:** the profiles named in `bots/profiles/bots.toml` that already exist. It switches a profile with no provider set, or one pointing at the daily backend or the proxy. Anything else is left alone and listed.
- **Pi:** the `kyber-local` provider in `~/.pi/agent/models.json` (old file kept as `models.json.bak`). Pick `kyber-daily` with `/model`.
- **New bots:** run it again after `kyber-bots apply`.

## Things to know

- To have the proxy start at boot, run `./scripts/kyber-up.sh service`. Without that, run setup again after a reboot.
- To go back without the proxy: `KYBER_PROFILE=kyber-lab ./hermes/setup-profile.sh <model-id> http://127.0.0.1:8080/v1`.
- Behind forge: set `kyber-daily`'s `backend` to `http://127.0.0.1:8081/v1` and run setup again.
- Log: `~/.local/state/kyber/models.log`.
- Not built: model swapping, lane caps and queueing.
