# Routing log for Laya (build step 7 scaffold)

The spec's step 7 is to fine-tune the Laya router "once there is enough logged routing traffic". This folder makes the traffic: until a router exists, **you** route, by DMing a bot or @mentioning it in `#kyber`. Each of those messages is a labelled example. Nothing here trains a model yet.

```mermaid
flowchart LR
  M["Your DMs and @mentions<br/>(Matrix, step 2)"] -- harvest --> L[("decisions.jsonl")]
  A["add / label<br/>(by hand)"] --> L
  L -- eval --> B["Baseline: local model<br/>+ bot descriptions"]
  L -- export --> T["train.jsonl / eval.jsonl<br/>chat fine-tune format"]
```

## Use

```bash
cargo install --path router --locked    # once: puts kyber-route in ~/.cargo/bin
R=kyber-route
$R harvest                          # run any time; only adds messages it hasn't seen
$R label '$eventid' --heavy yes     # mark the ones that needed the heavy model
$R stats                            # per-bot counts and whether there's enough
$R eval                             # how often a plain prompt to the local model agrees with you
$R export                           # ~/kyber/routing/export/{train,eval}.jsonl
```

`route "<text>"` asks the baseline for one message. The same prompt (bot descriptions from `bots/profiles/bots.toml`, JSON answer `{"bot", "heavy"}`) is the system message in every exported example, so the fine-tuned model is a drop-in for the baseline. `heavy` is the spec's "predict heavy-model need so the big model can be preloaded".

## What counts as a label

| Message | Label |
|---|---|
| DM to one bot | that bot |
| `#kyber` with exactly one bot @mentioned | that bot |
| No bot, several bots, edits, other rooms | skipped |
| `add "<text>" --bot X` | X |

`lab` (the step 1 test agent) isn't a routing target. Bot descriptions are hashed into each entry, so `stats` warns when you've edited them since.

## Defaults I picked

| Choice | Default |
|---|---|
| Log | `~/kyber/routing/decisions.jsonl` (`KYBER_ROUTING_DIR`), mode 600. It holds your own messages, so it stays on the rig |
| Enough data | 30 labelled messages per bot (`KYBER_ROUTING_MIN_PER_BOT`) |
| Eval split | 20%, by a hash of the message id, so it doesn't change between exports |
| Unknown `heavy` | exported as false; `--heavy-unknown skip` leaves those out |
| Endpoint | the step 1 server, `KYBER_LLM_URL=http://127.0.0.1:8080/v1`; `KYBER_LLM_MODEL` if it serves several |

## Later, not built
- The fine-tune itself: base model and method wait until `stats` says ready and `eval` shows where the baseline misses.
- Training recipe: look at [SWE-Decision](https://swedecision.com/) first. Its routing data picks between LLMs, not bots, so it's no direct fit for Laya, but its soft-label recipe and checkpoints may help with the heavy flag. Plan and verdict: [`docs/decision-models.md`](../docs/decision-models.md).
- Putting the router in front of the bots (a front-door account that forwards to the picked bot), and the `laya` server in `mcp/tools.toml` that Archivist uses.

## Tests

```bash
cargo test --manifest-path router/Cargo.toml    # fake Synapse and fake model endpoint
```
