# Model roster

Which model fills which job on the rig. This matches the roster in the rig plan (Dec 15, 2026); log real runs in [`model-log.md`](model-log.md).

**Rig:** EPYC, 256 GB RAM, 2× V100 SXM2 32 GB, striped NVMe, as in the [rig plan](spec/kyber-rig-plan.md). Nothing below has been run yet.

**Rules for every slot:** each slot tracks a model family and takes its newest open release. Q4 floor for all weights; Q8_0 for Engram and n-gram tables. Engines stay within CUDA 12.6 to 12.9, because CUDA 13 dropped Volta.

| Slot | Job | Model | Quant | Engine | Where it runs |
|---|---|---|---|---|---|
| **Daily driver** (always on) | Default model for every Hermes bot and Pi: tool calls, ≥ 64K context, quick replies | **Qwen4-35B-A3B** (re-check when Qwen4-27B is open) | Q4_K_M, Q8_0 n-gram table | llama.cpp with built-in MTP | V100 #2, resident (~23 GB on the card); n-gram table in RAM or NVMe |
| **Interactive heavy** (on demand) | Deep tasks the router flags; preloaded while you give feedback | **Qwen3.8-Flash-Next** (until Qwen4-Flash is open) | UD-Q4_K_XL (115 GB) | Lapilli | V100 #1 plus the pack resident in RAM |
| **Overnight heavy** | Long overnight-queue jobs where speed matters less | **DeepSeek-V4.1-Flash-1214** | UD-Q4_K_XL, Q8_0 Engram table | llama.cpp (Unsloth build, `--ple`) | Engram table (209 GB) and the overflow of the other 298 GB paged from NVMe; replaces GLM-5.3 on Strata |
| **Edit prediction** | Zed's edit predictions | Latest Zeta | ≥ Q4 | llama.cpp | Small; spare capacity |
| **Router** | Laya: picks a bot and predicts heavy-model need | Fine-tune once the routing log is big enough (step 7) | – | – | Small; CPU or spare GPU |
| **Desktop test** (step 1) | Prove the Hermes plumbing before the rig | Any small tool-calling model that fits 8 GB VRAM + 16 GB RAM | ≥ Q4 | llama.cpp | Current desktop; Qwen 4 is too big for it |

## Overnight DeepSeek: Q4 with NVMe paging (your pick, Dec 18)

- **Why it doesn't fit in RAM:** UD-Q4_K_XL is 507 GB: the 209 GB Engram table plus 298 GB of other weights. My estimate: with Flash-Next unloaded, the OS and the daily driver's table, roughly 80 GB of the other weights stay on NVMe, plus most of the Engram table.
- **How it runs:** llama.cpp memory-maps both files, so the page cache keeps the hottest experts in RAM and the rest read from NVMe as tokens need them. Leave `--mlock` off. Unsloth puts the working set at about 128 GB of RAM plus VRAM.
- **What decides its speed:** NVMe read bandwidth, so stripe the drives and give each its own EPYC root port. Decode reads about 9 GB of active weights per token at Q4. Speed is unmeasured; measure tok/s and the page-in rate (`vmstat 1`, `iostat -x 1`) on the first overnight run.
- **When Flash-Next is loaded:** its 115 GB pack competes for the same page cache. Run the overnight queue with the interactive heavy slot unloaded, and let the router preload Flash-Next only during the day.
- **Check the table at load:** the GGUF metadata must show Q8_0 for `per_layer_token_embd.weight`. If you swap the main weights, load the Q8_0 table with `--ple` (llama.cpp b12233 or newer).
- **3-bit was the other option:** UD-IQ3_XXS fits in RAM, but it breaks the Q4 floor. It's not used.

## Why Qwen 4 is the daily driver

- **Fast and small to keep loaded:** about 3B parameters active per token, and its weights fit on one V100 at Q4. That leaves the other card and nearly all the RAM for the heavy slots.
- **Built for agents:** native tool calls through its chat template, 1M context, and its authors ran it with the Pi coding agent. Apache-2.0.
- **Cheap long context:** it mixes Gated DeltaNet layers with sparse attention, so the KV cache stays small. My estimate, not measured: 64K of context should fit beside the weights on one card, more with a quantized cache.
- **Not a heavy slot:** a 35B model with 3B active won't match Flash-Next or DeepSeek on deep reasoning, which is what those slots are for.

## Setup notes

- **Serve:** `llama-server -hf ggml-org/Qwen4-35B-A3B-GGUF:Q4_K_M --jinja -ngl 99 -ot "per_layer_token_embd.weight=CPU" --load-mode mmap -c 65536`, pinned to one card with `CUDA_VISIBLE_DEVICES=0`. Check it with `kyber-check-endpoint` first.
- **Sampling (thinking on):** temp 1.0, top_p 0.95, top_k 20, min_p 0.
- **8-bit n-gram table:** the ggml-org file embeds its table below 8-bit (check the GGUF metadata). Unsloth ships the table as a separate file; use a Q8_0 table, requantizing it ourselves (~22 GB) if none is published, and load it with `--ple`.
- **8-bit weights:** Q8_0 (~40 GB of weights) needs both V100s, so use it only while the interactive heavy slot is idle.
- **Build:** llama.cpp with CUDA 12 (it builds for V100 by default). Mainline names the architecture `qwen4exp`.

## Open points

- Whether Qwen 4's tool calls parse cleanly in llama-server. `kyber-check-endpoint` settles it.
- Whether the Qwen 4 and DeepSeek-V4.1 kernels run on V100. No report found either way.
- Whether the daily driver and Flash-Next can each keep one V100: Lapilli's published runs use both cards. If it needs both, the daily driver drops to RAM or unloads while Flash-Next runs.
- How fast DeepSeek decodes with part of its weights paged from NVMe.
- Whether Hermes, Pi and forge handle DeepSeek-1214's parallel tool calls (several calls in one turn).

## Marlin-4B: an option to try on `htpc`

[Marlin-4B](https://huggingface.co/SimeronAI/Marlin-4B) is a step 1 option for the GTX 1060 (6 GB): `KYBER_MODEL=marlin ./scripts/kyber-up.sh desktop`. Ornith stays the default, and Marlin has no slot on the rig.

- **What it is:** a Qwen3.5-4B fine-tune by Simeron Technologies. Apache-2.0, 256K context (262,144 tokens).
- **File:** `Marlin-4B-Q4_K_M.gguf`, 2.7 GB. Needs llama.cpp b13368 (v1.2.0) or newer, which the script checks.
- **Benchmarks, self-reported (BF16 on an H100):** with standard decoding, which is what llama.cpp does, the six-exam mean is 64.8: GPQA 53.0, MATH-500 70.8, HumanEval 84.2, MBPP 76.3, IFEval 79.7, LiveCodeBench v6 24.6. The card's headline mean of 66.0 uses the authors' own k=8 decoding.
- **4-bit costs accuracy:** on the card's 30-problem slices, GPQA drops from 54.0 (BF16, k=8) to 43.3 (`Q4_K_M`). HumanEval (93.3) and MATH-500 (70.0) hold up. The card gives no other 4-bit scores.
- **Tool calls: not usable with Hermes** (tested 2027-01-02, llama.cpp b13368, CPU, Hermes 0.19.0 file tools). The card doesn't mention tools. Marlin writes `search_files` and its arguments as plain text, or invents file contents, instead of emitting `<tool_call>`. On three requests with three system prompts:

| Model | Made a tool call |
|---|---|
| Marlin-4B `Q4_K_M` | 3 of 9 |
| Marlin-4B F16 (converted from the BF16 weights) | 1 of 8 (ninth timed out) |
| Qwen3.5-4B `Q4_K_M` (Unsloth), its base model | 9 of 9 |

  Turning thinking off and repeating the format in the system prompt didn't help. `kyber-check-endpoint` still passes 5/5, because its one short weather question is easier than a real agent turn.
