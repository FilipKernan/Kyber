# Model roster

Which model fills which job on the rig. This matches the roster in the [rig plan](spec/kyber-rig-plan.md) (Dec 27, 2026), which has the numbers, gates and sources; log real runs in [`model-log.md`](model-log.md).

**Rig:** EPYC, 256 GB RAM, 2× V100 SXM2 32 GB, striped NVMe. Not bought yet, so no rig slot has been run.

**Rules for every slot:** each slot tracks a model family and takes its newest open release. Q4 floor for all weights, except DeepSeek V4.x Flash, where Unsloth Dynamic Q1/Q2 are allowed; Q8_0 for Engram and n-gram tables (Flash-Next's may go below Q8 if sFNX needs it). Engines stay within CUDA 12.6 to 12.9, because CUDA 13 dropped Volta.

| Slot | Job | Model | Quant | Engine | Fallback |
|---|---|---|---|---|---|
| **Daily driver** (default) | Every Hermes bot and Pi | **Qwen4-35B-A3B** (re-check when Qwen4-27B opens) | Baseline UD-Q4_K_XL, target Q8_0 | **sFNX, both V100s** | Strata, then llama.cpp + MTP |
| **Interactive heavy** (on demand) | Hard terminal-style tasks the router flags; preloaded while you give feedback | **Qwen3.8-Flash-Next** (until Qwen4-Flash opens) | UD-Q4_K_XL | **sFNX, both V100s** | Strata or Lapilli |
| **Overnight heavy** | Queued research prompts | **DeepSeek-V4.1-Flash-1214** | UD-Q2_K_XL + Q8_0 Engram table (`--ple`) | llama.cpp (Unsloth build), `--parallel 4` | Strata |
| **Edit prediction** | Zed's edit predictions | Latest Zeta | ≥ Q4 | llama.cpp | — |
| **Router** | Laya: picks a bot and predicts heavy-model need | Fine-tune once the routing log is big enough (step 7) | – | Small; CPU or spare GPU | – |
| **Desktop test** (before the rig) | Prove the Hermes plumbing | Ornith 1.0 9B, the [`kyber-up.sh`](../scripts/kyber-up.sh) default (Inkling 2 Mini with `KYBER_MODEL=inkling`) | UD-IQ3_XXS (your pick, below the floor) | llama.cpp | – |

## One model at a time

sFNX uses both cards for one model, so the daily driver and Flash-Next can't be loaded together. The router switches between three modes (Daily, Heavy, Overnight); see [rig plan section 4](spec/kyber-rig-plan.md#4-running-it-modes-and-agents). A round trip to Flash-Next and back takes about 3.5 minutes.

## Why Qwen 4 is the daily driver

- **Fast:** about 3B parameters active per token. All experts stay in VRAM on two V100s at every quant.
- **Built for agents:** native tool calls through its chat template, 1M context, and its authors ran it with the Pi coding agent. Apache-2.0.
- **Cheap long context:** it mixes Gated DeltaNet layers with sparse attention, so the KV cache stays small (~20 KB per token).
- **Not a heavy slot:** a 35B model with 3B active won't match Flash-Next or DeepSeek on deep reasoning, which is what those slots are for.

## Open points

- Whether direct card-to-card copies work on our SXM2 adapters. sFNX depends on it.
- Whether sFNX accepts a Q8_0 n-gram table with Flash-Next Q4 weights (if not, a smaller table is allowed).
- How fast DeepSeek UD-Q2_K_XL decodes on two V100s with NVMe.
- Whether Zeta fits beside Qwen4 without slowing it.
