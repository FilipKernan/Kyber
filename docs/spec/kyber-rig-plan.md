# Kyber — Rig Plan: V100 Software & Tuning Add-ons

> Copied from the "Kyber Workflow" project (`kyber-rig-plan.md`) on 2026-12-12. Background for the rig; the bot-layer spec is the build plan.

Rig: EPYC, 256 GB RAM, 2× DIY V100 SXM2 (custom quiet shrouds). Big models stream from SSD through Strata. Specialists run in llama.cpp with DSpine.

## 1. 1Cat-vLLM: vLLM fork for V100 (SM70)
- Repo: https://github.com/1CatAI/1Cat-vLLM (Apache-2.0)
- **What it is:** vLLM with kernels rebuilt for Volta. It has its own FlashAttention backend (`FLASH_ATTN_V100`), an NVFP4 path for SM70 (W4A16, grouped TurboMind MoE kernels), FP8 E4M3/E5M2 KV cache, DFlash2 speculative decoding and MTP4.
- **Reported numbers (author's own, on 4×V100 TP4):** Qwen3.8-27B-NVFP4 + DFlash2 ≈260 tok/s headline; 61.8 tok/s at 128K context without spec decoding.
- **Uses for us:**
  - An alternative to llama.cpp + DSpine for Qwen 27B. The DFlash2 drafter is already released (incoai/Qwen3.8-27B-DFlash2), so it fits the "released drafters only" rule.
  - Reference code for the NVFP4 emulation work: read the SM70 W4A16 / MoE dequant path and compare it with our packed-uint8 approach.
- **Caveats:**
  - Every benchmark is TP4, so expect lower numbers on 2 cards. Check that the model plus KV cache fits in our VRAM.
  - No SSD streaming, so Strata stays for the overnight runs.
- **Stack:** Python 3.12, CUDA 12.8, PyTorch 2.10, `TORCH_CUDA_ARCH_LIST=7.0`.
- **To do:** benchmark against llama.cpp + DSpine on the same model and quant, single stream.

## 2. Lapilli: Basalt port for V100 (Qwen3.8-Flash-Next)
- Repo: https://github.com/chris83-dev/lapilli-v100 (MIT)
- **What it is:** a Volta (sm_70) port of Basalt (https://github.com/jesdga95/basalt), which descends from Strata. It's a frozen snapshot of Basalt commit `6809edfa` (15 Nov 2026) and does not track upstream.
  - `volta_compat.cuh` provides sm_70 stand-ins for `cp.async`, `ldmatrix`, newer `mma` shapes, bf16/tf32 conversions and clusters.
  - Prefill uses llama.cpp's dp4a quantized products plus Strata's int8 tensor-core attention (`mma.m8n8k4`).
  - It rewrites the router, decode experts and GDN recurrence, and adds a tuned two-card expert exchange.
  - Experts are memory-mapped (`--mmap-experts`) or kept resident in RAM (`--resident-experts`). There's an int8 KV cache (`--kv int8`) and exact resume, which reuses the cache on follow-up turns.
  - Serves OpenAI and Anthropic APIs plus a chat UI, so it plugs straight into Hermes and Pi.
- **Model:** Qwen3.8-Flash-Next `UD-Q4_K_XL` pack (115 GB, Hugging Face `jesdga/Qwen3.8-Flash-Next-Basalt`). It's K-quant only and meets the Q4 floor. NVFP4 packs don't run on V100.
- **Test rig (author's):** i9-14900K, 2× V100-SXM2 32 GB on PCIe 3.0 x16 + x4, 96 GB RAM, NVMe, Windows, driver 561.17. This is very close to our GPU setup.
- **Performance (author's numbers, 20 Nov 2026, median of 3 runs, batch size not reported):**

| Test | Lapilli | Strata v0.2.13 (same machine) |
|---|---|---|
| Decode, short answer (256 tokens, temp 0) | 91 tok/s | 58–72 tok/s |
| Decode, long answer with reasoning (1,500 tokens) | 140 tok/s (133–145) | 68–94 tok/s |
| Prefill, 3,000 tokens | 1,295 tok/s | – |
| Prefill, 4,200 tokens | 1,170 tok/s | 250–490 tok/s |
| Prefill, 8,000 tokens | 1,504 tok/s | – |
| Prefill, 16,000 tokens | 1,448 tok/s | – |
| Model load time | 34 s | – |

- **Quality (`basalt-bench --quality 100`, against a BF16 reference):**

| Metric | Lapilli, 2× V100 | Basalt published (RTX 5090) |
|---|---|---|
| Perplexity | 3.3206 | 3.321 |
| Mean KLD | 0.04932 | 0.0496 |
| Same top-1 token | 92.75% | 92.63% |

  - 108 of 122 Basalt GPU parity tests pass on V100. The failures are in Blackwell-only paths (FP8, FP4, TMA), clusters, more than 96 KB shared memory per block, and two bitwise add-order comparisons.
- **Uses for us:**
  - The heavy or interactive model slot: Flash-Next at 90–140 tok/s decode is far faster than SSD-streamed GLM-5.3 and could replace it for many runs. With our 256 GB RAM the whole 115 GB pack can stay resident, unlike the author's 96 GB rig.
  - The 34 s load time works with the "preload the heavy model while giving feedback" routing idea.
  - Basalt's DeepSeek-V4.1-Flash and Qwen3.8-27B code is present but not built or tested on V100. It's worth trying a port for the 27B.
  - Reference for the NVFP4 emulation work: Lapilli has no FP4 path on V100, so our emulation could fill that gap.
- **Caveats:**
  - Tested on Windows only. Linux is untested, though the author calls the code platform-neutral, so expect to port the CMake/CUDA build ourselves.
  - P2P is off by default (`BASALT_PEER_NO_P2P=0` re-enables it) because direct copies returned wrong data on the test cards. Expect the same on our DIY SXM2 adapters, and test before enabling it.
  - Untested: a single card, 16 GB cards, NVLink with P2P, and contexts beyond 16K (the example command sets 262K).
  - Needs CUDA 12.6–12.9, because CUDA 13 dropped Volta.
  - The repo has 6 stars, no releases and no support promise. A full build with tests took 49 minutes on 24 cores.
- **Run (author's command):** `basalt serve models/Qwen3.8-FN-UD-Q4_K_XL.basalt --gpu 0,1 --kv int8 --mmap-experts --resident-experts --peer-exclusive --vram-reserve-mib 700 --ram-reserve-mib 16384 --max-context 262144 --port 8080`
- **To do:**
  - Get a Linux build working with `-DCMAKE_CUDA_ARCHITECTURES=70 -DBASALT_MODELS=qwen4exp`.
  - Reproduce the decode and prefill table on our rig.
  - Measure long-context behaviour (32K–128K).
  - Re-run with the HBM overclock from section 3.

## 3. FBR-RAM-Downloader: live HBM2 memory overclock
- Repo: https://github.com/FBR-ROM/FBR-RAM-Downloader (MIT; also check NOTICE)
- **What it is:** writes the HBM2 PLL multiplier through PCI BAR0 as root. Stock is 877.5 MHz (~900 GB/s). Options are 1053 MHz (~1078 GB/s, +20%) or `--sprint` 1080 MHz (~1106 GB/s, +23%). No VBIOS flash is needed, and a reboot restores stock clocks.
- **Expected gain:**
  - Decode tok/s goes up by close to 20%, a bit less with spec decoding or heavy dequant.
  - Prefill gains little.
  - Strata overnight runs gain nothing, because they are bound by the SSD.
- **Rollout:**
  1. Run `./demo/run.sh` first. It's a simulation and needs no root.
  2. Audit the source: the register writes, how far the sudoers rule reaches, and whether the binaries in `demo/` match the source. Build from source.
  3. Start at 1053 MHz. Soak with memtest or gpu-burn overnight while watching ECC counters (`nvidia-smi -q -d ECC`) and HBM temperature. The quiet shrouds put the HBM under more heat stress than a server chassis would.
  4. Compare `llama-bench` at stock and at the overclock, and check that outputs match a stock baseline.
  5. Consider `--sprint` only after a clean overnight soak. The author saw errors at 1107 MHz.
- **Rig monitoring script:** add ECC error counts and HBM temperature, with an alert that rolls back to stock.

## 4. PCIe sanity checks (no register hack exists for these)
- V100 is limited to Gen3 x16 (~12–13 GB/s real).
- Check each card with `sudo lspci -vv`. It should show `LnkSta: 8GT/s, x16`, because DIY SXM2 adapters can quietly drop to a slower link.
- Give each GPU and each NVMe its own EPYC root port.
- Use pinned memory and async copies in Strata and Lapilli. Lapilli routes cross-GPU traffic through the host, so link width matters more for it.
- Stripe several NVMe drives. That's the real lever for the overnight runs.
