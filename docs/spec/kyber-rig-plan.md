# Kyber — Rig Plan

> Copied from the "Kyber Workflow" project (`kyber-rig-plan.md`), Dec 27, 2026 plan. Background for the rig; the bot-layer spec is the build plan.

**Rig:** EPYC, 256 GB RAM, 2× DIY V100 SXM2 32 GB (custom quiet shrouds), striped NVMe. Not bought yet (Dec 27, 2026).

**Main engine:** sFNX, from the first day both cards are in. It serves the daily driver (Qwen4-35B-A3B) and the interactive heavy model (Qwen3.8-Flash-Next). DeepSeek runs overnight on llama.cpp.

**Decided Dec 27, 2026:** stay with V100s (AMD MI50 looked at and rejected, section 8) and use sFNX as early as it is useful.

All speeds here are self-reported by other users unless marked otherwise. Nothing has been run on our rig.

## 1. Timeline

sFNX needs at least two cards, so buy both V100s together. It then goes live on day one, as soon as the card-to-card check passes.

| Phase | When | What runs | Move on when |
|---|---|---|---|
| 0. Prepare | Now, before the rig | Harness on the current desktop with a small model, behind fixed endpoint names | Harness works; files downloaded |
| 1. Hardware check | Rig day 1 | No models | Links and card-to-card copies pass |
| **2. sFNX daily driver** | **Rig day 1, right after phase 1** | **Qwen4-35B on both V100s** | Speed and tool-call gates pass |
| 3. sFNX heavy model | First week | Flash-Next on both V100s, swapped in on demand | Beats Strata on our rig; swap works |
| 4. Overnight | First week | DeepSeek on llama.cpp, sFNX stopped | One clean overnight run |
| 5. Tune | After a stable week | HBM overclock, quant and lane tests | Each change beats the phase 2–3 baseline |

### Phase 0: prepare now
1. Point Hermes and Pi at fixed names: `kyber-daily`, `kyber-heavy`, `kyber-overnight`. Only the router knows which engine is behind each name, so moving to sFNX needs no harness changes.
2. Download the GGUFs: Qwen4-35B-A3B `UD-Q4_K_XL` and `Q8_0`, its MTP head, Flash-Next `UD-Q4_K_XL`, and Flash-Next's draft files (`data/mtp-rt/`).
3. Read the sFNX source and pin a commit. `57b5083` is the one with a published two-card Qwen4 report.
4. Write the two-card Qwen4 config. The stock `serve/sfnx-2card.json` points at Flash-Next.
5. Write the card-to-card copy test for phase 1.
6. Buy both V100s with a return window long enough to finish phase 1. SXM2 32 GB modules list at about $700–750 each before adapters (Dec 27, 2026).

### Phase 1: hardware check
1. **Links:** `sudo lspci -vv` must show `LnkSta: 8GT/s, x16` on both cards. DIY SXM2 adapters can quietly drop to a slower link.
2. **Slots:** give each GPU and each NVMe its own EPYC root port.
3. **IOMMU:** set `iommu=pt`, reboot, and confirm each card's IOMMU group is an identity domain. sFNX refuses to start otherwise.
4. **Peer access:** `nvidia-smi topo -p2p r` must show the pair as OK.
5. **Data check:** copy random buffers card to card in both directions for an hour and compare checksums. **Any mismatch fails.** This matters because Lapilli's author got wrong data from direct copies, while an SXM2 pair in sFNX issue #49 passed.
6. **Heat:** full load for an hour in the quiet shrouds, watching HBM temperature and ECC counts.

**If the card-to-card check fails:** try other slots, then other adapters. Meanwhile run Strata, which has published results for both models on two V100s.

### Phase 2: sFNX daily driver
1. Build: `make -j16 bin/sfnx FNX_NCARD=2 CUDA=/usr/local/cuda-12.9` (CUDA 12.9 and g++-14).
2. Start from the published settings: `--mtp nextn --spec 6 --lookup 15`, 262,144 context, 6 lanes, int8 K/V, 32 GiB conversation cache, both GPUs.
3. Baseline on `UD-Q4_K_XL`, then switch to `Q8_0` if the numbers hold (section 3).
4. Gates:

| Gate | Pass |
|---|---|
| Code, one user | 200+ tok/s |
| Prefill, 10K tokens | 4,000+ tok/s |
| 4 lanes at once | 220+ tok/s total |
| Hermes tool-call suite through forge | No worse than llama.cpp on the same file |
| Exactness | `tools/lab.sh exact` runs; compare the default fp16 sums with `FNX_RING_F32=1` |

5. When all pass, point `kyber-daily` at sFNX.

### Phase 3: sFNX heavy model
1. Build Flash-Next in a separate folder (`FNX_MODEL=fnx`, `FNX_NCARD=2`). Each build loads only its own model.
2. Compare it with Strata on the same file: code, prose, and a 30K-token prefill.
3. Settle the n-gram table question (section 3).
4. Add the swap to the router (section 4) and point `kyber-heavy` at it.

### Phase 4: overnight
1. Stop sFNX and give DeepSeek both cards.
2. Run `--parallel 4` on research prompts. Watch RAM, swap and Engram page-cache hits.
3. Restart the daily driver in the morning, before you need it.

### Phase 5: tune
One change at a time, each against the phase 2–3 baseline: HBM overclock (section 6), 4 vs 6 lanes, Q8_0 vs Q6 vs Q4, then the third V100 question.

## 2. sFNX
- Repo: https://github.com/johnfink8/sfnx (MIT)
- **What it is:** a CUDA engine for V100 (sm_70) that splits every layer across the cards, so both work on each token. It uses direct card-to-card writes over PCIe and needs no NVLink.
- **Serves:** OpenAI and Anthropic APIs with tools, so it plugs into Hermes and Pi.
- **Designed for three cards.** Two are supported.

### Qwen4-35B-A3B on two V100s
All experts stay in VRAM at every quant. PCIe cards, issue #31:

| | UD-Q4_K_XL | UD-Q6_K_XL | Q8_0 |
|---|---:|---:|---:|
| Code, 512 tokens | 258 tok/s | 243 | 240 |
| Prose, sampled | 189 | 181 | not run |
| Prefill, 10K prompt | 4,965 | 4,612 | 4,606 |
| Prefill, 41K prompt | 5,265 | 4,874 | 4,874 |
| VRAM free per card | 13.7 GB | 11.4 GB | 8.0 GB |
| 4 lanes, total | 258 | 249 | 259 |
| 6 lanes, total | 272 | 261 | 249 |

- An SXM2 pair did better at Q4 (issue #49): 298–319 on new code, 566–567 on code edits, 207–212 on prose.
- The same PCIe box ran Strata at 147.5 tok/s and vLLM at 49.7.

### Flash-Next on two V100s (UD-Q4_K_XL)

| | Author | SXM2 pair (issue #49) |
|---|---:|---:|
| Code edit | 209–211 tok/s | 148–157 |
| New code | 137–163 | see issue |
| Prose | 109–119 | see issue |
| 114K-token cold prompt | 42 s | about 9% slower |

- About a third of the experts sit in RAM. A third V100 would remove that.

### Limits
- CUDA 13 dropped Volta, so stay on 12.9.
- Default fp16 sums are slightly over the author's own exactness bar. `FNX_RING_F32=1` fixes that but costs about 30% of decode.
- VRAM is nearly full with Flash-Next loaded, so nothing else fits beside it.
- `serve/run.sh` calls `sudo`. For the service, use a systemd unit with `LimitMEMLOCK=infinity`.
- `--batch` accepts 1–8.
- Young, small project. Keep a pinned commit and a working fallback.

## 3. Model roster — always the newest release

| Slot | Family tracked | Current pick | Quant | Engine | Fallback |
|---|---|---|---|---|---|
| Daily driver: Hermes + Pi | Qwen4 mid-size | Qwen4-35B-A3B (re-check when Qwen4-27B opens) | Baseline UD-Q4_K_XL, target Q8_0 | **sFNX, both V100s** | Strata, then llama.cpp + MTP |
| Interactive heavy, on demand | Qwen Flash-Next / Qwen4-Flash | Qwen3.8-Flash-Next (until Qwen4-Flash opens) | UD-Q4_K_XL | **sFNX, both V100s** | Strata or Lapilli |
| Overnight heavy | DeepSeek V4.x Flash | DeepSeek-V4.1-Flash-1214 | UD-Q2_K_XL + Q8_0 Engram table via `--ple` | llama.cpp (Unsloth build) | Strata |
| Edit prediction | Zed Zeta | Latest Zeta | ≥Q4 | llama.cpp | — |

- **Why Q8_0 for the daily driver:** it fits on two cards and costs about 7% of code speed against Q4.
- **When to use Flash-Next:** it leads Qwen4-35B on Terminal-Bench and FrontierCode, but trails on DeepSWE and AutomationBench. Qwen4 is the default; Flash-Next is for hard terminal-style work.
- **Zeta:** try it in the spare VRAM beside Qwen4. It has no room during Flash-Next or DeepSeek, so it pauses or runs on the desktop's 3070 Ti.

### Decided: Flash-Next's n-gram table
**2027-01-02: it may go below Q8 if sFNX needs it.** The sFNX README lists the table at 28.8 GB for the Q4 build (below Q8) and 54.4 GB for Q8_0. In phase 3, use the Q8_0 table with Q4 weights if sFNX accepts it; if not, use the Q4 build's table.

Qwen4 looks fine: its table is 22.3 GB in all three quants, which matches Q8 size. Confirm it in the GGUF metadata.

### Policy
- **Track families, not versions.** Use the newest open-weight release in each family.
- **Engine support comes first for sFNX slots.** Each model needs its own sFNX support, so a new release starts on Strata or llama.cpp and moves over once sFNX supports it.
- **Point update, same architecture:** swap after the Hermes tool-call suite (through forge) and a few prompts against the previous version.
- **New architecture or family:** run the Volta checks first and keep the previous model as fallback until it passes.
- **Quant floor:** Q4 for all weights, **except DeepSeek V4.x Flash**, where Unsloth Dynamic Q1/Q2 are allowed (Dec 20, 2026). Non-Unsloth Q1/Q2 still break the floor.
- **Tables:** Q8_0 Engram/n-gram tables, whatever the main-weight quant. **Except Flash-Next's n-gram table on sFNX**, which may go below Q8 if needed (2027-01-02).
- **Pin it:** `roster.yaml` records the repo, revision, quant file and engine commit per slot.
- **Release watch:** the monitoring script polls Hugging Face (Qwen, DeepSeek, Zeta, Unsloth) and the sFNX repo, and sends a Matrix alert.

### Model details

| | Qwen4-35B-A3B | DeepSeek-V4.1-Flash-1214 |
|---|---|---|
| Released | 4 Dec 2026, Apache-2.0 | 14 Dec 2026, MIT |
| Params | 35B (3B active) + 20B n-gram table + 2B MTP | 552B backbone + 196B Engram table (16B active at decode, 8B at prefill) |
| File | UD-Q4_K_XL ~36 GB; Q8_0 60 GB | UD-Q2_K_XL 334.8 GB: 199.6 GB main weights + Q5_K table (swap for the 208.9 GB Q8_0 table) |
| KV cache | ~20 KB/token | Heavily compressed (CSA2) |

| Benchmark (vendor numbers) | Qwen4-35B-A3B | Qwen3.8-Flash-Next | Qwen3.8-27B | DS-V4.1-Flash-1214 |
|---|---|---|---|---|
| DeepSWE v1.1 | 61.8 | 58.7 | 42.2 | – |
| Terminal-Bench 4.1 | 21.2 | 24.2 | 5.6 | 61.1 |
| AutomationBench-AA | 57.9 | 55.9 | 48.2 | – |

### DeepSeek overnight notes
- **Why UD-Q2_K_XL:** 94.52% top-1 agreement, code KLD 0.0276 and tool-call KLD 0.0167 against BF16 on 1214. On 1017 the six-benchmark average was 87.49 vs 87.68 for Q8.
- **Fit:** the 199.6 GB of main weights fit in VRAM + RAM with no SSD spill. Q4 (298 GB) would spill.
- **Speed:** about 5.8 GB read per token, vs 8.6 GB at Q4.
- **Fallback quant:** UD-IQ1_M (139.8 GB; 91.03% top-1), only when RAM is needed. It ships an IQ4_NL table, so swap that too.
- **Reasoning budget:** raise it for Q1/Q2, which hit the token cap more often (1017: 4.15% for IQ1_S vs 1.48% for Q8).
- **Engram table must be Q8_0.** Only UD-Q3_K_XL, UD-Q4_K_XL and Q8_0 ship it. UD-Q8_K_XL ships MXFP8, which mainline llama.cpp can't load. Relative RMSE vs BF16: Q8_0 0.0055, Q5_K 0.0356, IQ4_NL 0.0762.
- **Loading it:** `--ple` needs llama.cpp b12233+ / PR #31185. Check the table's quant in the GGUF metadata before trusting a run.
- **V100 warning:** the one two-V100 report found (Strata PR #5587, 1017-era) got 3.5–4.8 tok/s decode with stalls, but it ran from a single SAS hard drive. Overnight is the least proven slot, so test it early.
- A/B UD-Q2_K_XL against UD-Q4_K_XL on a few overnight prompts and the tool-call suite before deleting Q4.

## 4. Running it: modes and agents

sFNX uses both cards for one model at a time, so **the daily driver and Flash-Next can't be loaded together**. The router switches between three modes:

| Mode | Both V100s | RAM (256 GB) | Agents |
|---|---|---|---|
| **Daily** (default) | Qwen4-35B on sFNX, 6 lanes | OS ~16 + table 22 + conversation cache 32 GB; the rest caches model files | You (1 reserved lane) + 5 |
| **Heavy** (on demand) | Flash-Next on sFNX | OS ~16 + n-gram table 29–54 GB + about a third of the experts | You first; other jobs queue |
| **Overnight** | DeepSeek on llama.cpp, `--parallel 4` | OS ~16 + ~145 GB of weights (estimate); the rest caches the Engram table | 4 research prompts |

### Swap cost
- To Flash-Next: about 70–80 s.
- Back to Qwen4: about 2 min 20 s, even with files cached in RAM.
- **Round trip: about 3.5 minutes**, so swap only for work that earns it.

### Router rules
1. Default everything to `kyber-daily`.
2. Predict heavy-model need and swap while you're giving feedback, before the heavy plan or implementation cycle starts.
3. Let running lanes finish first, and queue bot jobs during the swap.
4. Stay in Heavy mode until the heavy queue is empty, then swap back.
5. Run queued boilerplate in Daily mode in the evening, before DeepSeek takes both cards.

### What parallel agents get
Measured on two V100s, Qwen4 at Q4:

| Lanes in use | Each | Total |
|---|---:|---:|
| 1 | 249 tok/s | 249 |
| 2 | 139–157 | 216 |
| 4 | 71–82 | 258 |
| 6 | 50–57 | 272 |

- Total speed barely grows with more agents. They share about 260 tok/s, so extra lanes help with waiting on tools, not raw throughput.
- sFNX reads one prompt at a time, and other lanes keep decoding between chunks. Measure your own latency while a 30K-token prompt loads.

### Admission control
- Set lane caps in the forge proxy, reserve one lane for you, and queue boilerplate.
- Give each Pi agent its own git worktree.
- Keep agents working on the same repo on the same conversation prefix where possible.
- Check that Hermes, Pi and forge handle several tool calls in one turn.
- Log tok/s per lane, queue wait and swap count.

### Third V100
Decide from the logs. It would put all of Flash-Next in VRAM, which is the setup sFNX was designed for. Buy it if swaps to Flash-Next are frequent and its speed is the bottleneck. Check first that Qwen4 runs well on three cards.

## 5. PCIe
- V100 is limited to Gen3 x16, about 12–13 GB/s in practice. sFNX's card-to-card traffic uses this link, so a slow adapter hurts every token.
- Stripe several NVMe drives. That is the main lever for DeepSeek's Engram table.

## 6. HBM2 overclock (phase 5)
- **FBR-RAM-Downloader:** https://github.com/FBR-ROM/FBR-RAM-Downloader (MIT; also check NOTICE). It writes the HBM2 PLL multiplier through PCI BAR0 as root. A reboot restores stock.
- **Options:** stock 877.5 MHz (~900 GB/s), 1053 MHz (~1078 GB/s, +20%), `--sprint` 1080 MHz (~1106 GB/s, +23%).
- **Expected gain:** decode up to about 20%, less with speculative decoding and with sFNX's PCIe limits. Prefill gains little.
- **Rollout:**
  1. Run `./demo/run.sh`, a simulation that needs no root.
  2. Audit the source: register writes, how far the sudoers rule reaches, and whether the `demo/` binaries match. Build from source.
  3. Soak at 1053 MHz overnight, watching ECC (`nvidia-smi -q -d ECC`) and HBM temperature. The quiet shrouds add heat stress.
  4. Re-run the phase 1 data check and the phase 2 gates, and compare outputs with the stock baseline.
  5. Consider `--sprint` only after a clean soak. The author saw errors at 1107 MHz.
- **Monitoring script:** alert on ECC errors or HBM temperature and roll back to stock.
- **nvdriver (not adopted, Dec 16, 2026):** its gains come mostly from the same overclock, and it caps the core at 1290 MHz, which hurts prefill. Revisit when the core reaches stock boost and an independent SXM2 test beats stock + overclock.

## 7. Fallbacks and references

| Project | Role now | Keep in mind |
|---|---|---|
| [Strata](https://github.com/Niko1221/Strata) | First fallback for both sFNX slots | One two-V100 report: median 152 tok/s on Qwen4 Q4_K_XL. Also runs DeepSeek V4.1 on V100 |
| [Lapilli](https://github.com/chris83-dev/lapilli-v100) | Second fallback for Flash-Next if card-to-card copies fail | 91–140 decode and 1,170–1,504 prefill on two V100s. Works without P2P. Tested on Windows only; frozen at Basalt `6809edfa` |
| [1Cat-vLLM](https://github.com/1CatAI/1Cat-vLLM) | Reference for NVFP4 on V100; possible agent pool | All benchmarks use four cards. Supports DFlash2, and a DFlash 2 drafter exists for Qwen4-35B-A3B. No longer the top to-do |
| [Sneo](https://github.com/oscarsantanaarias/Sneo) | Reading only: `src/volta.h` prefill kernel, hot-expert profiles | Windows-only; its fastest paths need RTX 30 or newer |
| llama.cpp + built-in MTP | Baseline for tool-call and quality checks | Build with CUDA 12.x and check for CPU fallbacks on new ops |

**Models between the daily driver and DeepSeek** (run the sm_70 op check first):
- **Nemotron 3.5 Bolt 74B-A9B:** ~40 GB at Q4, fits in 64 GB of VRAM. NVIDIA's own 24 GB release is IQ2 and breaks the floor.
- **Ling-3.0-flash:** 124B, 5.1B active, ~68 GB at Q4, built-in drafter. Its KDA attention has no known sm_70 path.
- **Not in the gap:** GLM-5.3-Flash and Ling-3.2-flash, which are no faster than DeepSeek in practice.

## 8. Why V100 and not MI50 (Dec 27, 2026)
- **Price:** about equal. MI50 32 GB lists at $740–850; V100 SXM2 at $700–750 plus adapter.
- **Speed on two cards:** sFNX is well ahead of the published two-MI50 results on both Qwen models. DeepSeek is the exception: a two-MI50 rig reports 20–30 tok/s.
- **Hardware:** single-card decode is about even. The V100's tensor cores give a prefill lead that software can't fully close.
- **Software:** official ROCm support for the MI50 has ended.

## 9. Open items
1. Do direct card-to-card copies work on our SXM2 adapters? (Phase 1, blocks sFNX)
2. Can sFNX use a Q8_0 n-gram table with Flash-Next Q4 weights? If not, its smaller table is allowed. (Phase 3)
3. How fast is DeepSeek UD-Q2_K_XL on two V100s with NVMe? (Phase 4)
4. Does Zeta fit beside Qwen4 without slowing it?
5. Third V100: decide from the logs.
