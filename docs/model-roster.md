# Model roster

Which model fills which job on the rig. Picks come from [open choice 4](open-choices.md#4-which-local-model-serves-hermes); log real runs in [`model-log.md`](model-log.md).

**Assumed rig:** EPYC, 256 GB RAM, 2× V100 32 GB, NVMe, as in the [rig plan](spec/kyber-rig-plan.md). If the rig is the HP Z840 (1× V100 + 2× P40) instead, the heavy slot needs rechecking. Nothing below has been run yet.

| Slot | Job | Model | Where it runs | Status |
|---|---|---|---|---|
| **Agent** (always on) | Default model for every Hermes bot and Pi: tool calls, ≥ 64K context, quick replies | **Qwen4-35B-A3B**, Q4_K_M, llama.cpp (`--jinja`) | One V100 (~21 GB of weights plus cache); n-gram table memory-mapped from NVMe | New (2026-12-16), untested |
| **Heavy, interactive** | Deep tasks the router flags; preloaded while you give feedback | Qwen3.8-Flash-Next UD-Q4_K_XL via Lapilli, or DeepSeek-V4.1-Flash-1214 UD-IQ3_XXS via llama.cpp | Flash-Next: both V100s + 115 GB RAM. DeepSeek: experts in RAM (234 GB), table on NVMe | Candidates; one at a time |
| **Heavy, overnight** | Long overnight-queue jobs where speed matters less | GLM-5.3 via Strata | Streams from SSD | From the rig plan |
| **Specialists** | Narrow, single-purpose jobs | Not picked yet | llama.cpp + DSpine | From the rig plan |
| **Router** | Laya: picks a bot and predicts heavy-model need | Fine-tune once the routing log is big enough (step 7) | Small; CPU or spare GPU | Later |
| **Desktop test** (step 1) | Prove the Hermes plumbing before the rig | Any small tool-calling model that fits 8 GB VRAM + 16 GB RAM | Current desktop | Qwen 4 is too big for it |

## Why Qwen 4 takes the agent slot

- **Fast and small to keep loaded:** about 3B parameters active per token, and its weights fit on one V100 at Q4. That leaves the other card and nearly all the RAM for the heavy slot.
- **Built for agents:** native tool calls through its chat template, 1M context, and its authors ran it with the Pi coding agent. Apache-2.0.
- **Cheap long context:** it mixes Gated DeltaNet layers with sparse attention, so the KV cache stays small. My estimate, not measured: 64K of context should fit beside the weights on one card, more with a quantized cache.
- **Not the heavy slot:** a 35B model with 3B active won't match Flash-Next or DeepSeek on deep reasoning, which is what that slot is for.

## Setup notes

- **Serve:** `llama-server -hf ggml-org/Qwen4-35B-A3B-GGUF:Q4_K_M --jinja -ngl 99 -ot "per_layer_token_embd.weight=CPU" --load-mode mmap -c 65536`, pinned to one card with `CUDA_VISIBLE_DEVICES=0`. Check it with `hermes/check_endpoint.py` first.
- **Sampling (thinking on):** temp 1.0, top_p 0.95, top_k 20, min_p 0.
- **8-bit n-gram table:** the published GGUFs carry it at 4-bit (IQ4_NL). An 8-bit copy (~22 GB on NVMe) means requantizing it ourselves and loading it with `--ple`.
- **8-bit weights:** Q8_0 (~40 GB of weights) needs both V100s, so use it only while the heavy slot is idle.
- **Build:** llama.cpp with CUDA 12 (it builds for V100 by default). Mainline names the architecture `qwen4exp`.

## Open points

- Whether Qwen 4's tool calls parse cleanly in llama-server. `check_endpoint.py` settles it.
- Whether the Qwen 4 and DeepSeek-V4.1 kernels run on V100. No report found either way.
- Whether the agent model and a heavy model can share the GPUs: Flash-Next on Lapilli wants both cards. If they can't, the agent model drops to RAM or unloads while the heavy model runs.
