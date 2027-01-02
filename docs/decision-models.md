# Decision models for Kyber

A plan for small learned models that make Kyber's yes/no and pick-one calls: which bot, whether to load the heavy model, whether a patch will pass, when to stop. Read 2026-12-29; nothing here has been run.

**Check against the [rig plan](spec/kyber-rig-plan.md):** its daily driver uses both V100s, so where this file gives a model "V100 #1 when Flash-Next is unloaded", plan on spare VRAM or the EPYC CPU instead.

**Verdict on SWE-Decision:** use its recipe and its coding checkpoint, not its routing data. Its routing split answers "which of N LLMs gets this multiple-choice question right", while Laya answers "which bot does Filip mean". It does fit the heavy-model call and pass/fail triage for Pi.

## Where Kyber makes decisions

```mermaid
flowchart LR
  F["Filip's message"] --> L{"1. Laya: which bot?"}
  L --> H{"2. Heavy model?<br/>preload / escalate"}
  H --> B["Bot works"]
  B -- code task --> P["Pi run"]
  P --> S{"3. Stop, retry<br/>or keep going?"}
  S --> T{"4. Will it pass?<br/>(before tests)"}
  T --> G["Zone gate, scaffold review,<br/>quiz gate (unchanged)"]
  B --> Q{"5. Overnight slot<br/>and order"}
  G --> A{"6. Archivist:<br/>keep / summarize / archive"}
  L & H & S & T & Q & A -.-> D[("decisions log")]
```

Every diamond is a candidate decision model. The dashed lines are idea #1: log each one with its outcome so it becomes training data.

## SWE-Decision, checked

Source: [swedecision.com](https://swedecision.com/) and the Hugging Face model cards, read 2026-12-29.

| | What it is | Fit for Kyber |
|---|---|---|
| Authors | Giulio Frey, Kawin Ethayarajh (UChicago); companion to *Mecha-nudges for Machines* ([arXiv 2603.23433](https://arxiv.org/abs/2603.23433), NeurIPS 2026) | – |
| Routing split | 3.5M examples from [RouterEval](https://github.com/MilkThink-Lab/RouterEval) (MIT). Each row: a multiple-choice question, 2/4/8 candidate LLMs, each candidate's record on ≥ 4 other questions. Target: which candidate is best | **Weak for Laya** (bots aren't models, Filip's messages aren't MCQ). **Fair for the heavy call**: the candidates' history sits in the prompt, so a new roster model needs no retraining, which matches the roster rule "each slot takes the newest release" |
| Programming split | 13.75M examples from ProgramBench: predict whether an LLM-written program passes a behavioral test | **Fair for Pi triage** (idea #4), but ProgramBench rebuilds whole programs from a binary; Pi edits a C++/ROS2/Rust repo. Expect a domain gap |
| Labels | `target`: a probability distribution (median of an ensemble's distributions); `gold_label`: the real outcome | **The useful part.** Soft cross-entropy cut calibration error from 26.4% to 0.6% (routing) and 12.6% to 0.4% (programming), their numbers |
| Model | Frozen Qwen3-8B encoder + 18.9M-parameter projection head, 4 checkpoints (`uchicagobooth/SWE-Decision-{Routing,Programming}-{Soft-CE,Implied-Hard-CE}`), Apache-2.0 | 8B encoder at FP16 is ~16 GB: fits a V100 only when Flash-Next is unloaded, or runs on the EPYC CPU. Doesn't fit the 8 GB desktop. A community 0.8B adapter exists (`kashif/Jeva-Qwen3-0.6B-SWE-Decision-Routing`, Apache-2.0) at 63% agreement on its balanced sample |
| Availability | Dataset: site says "currently private; public access is forthcoming" (the HF dataset page wouldn't load from here). Checkpoints: cards read as public | Plan around the checkpoints; the data is a bonus |
| License | Release is Apache-2.0 with a NOTICE that keeps third-party terms. RouterEval is MIT. programbench.com shows a Meta copyright and no license | Fine for personal use on the rig. Check ProgramBench's terms before publishing anything trained on the programming split |

**What to take from it:**
1. **Recipe:** frozen encoder, small head, soft targets, report calibration (ECE and Brier) next to accuracy. Cheap to train: the head is ~19M parameters on cached embeddings.
2. **Format:** "state + options, each option with its track record". Use it for the heavy call, with each roster model's record from [`model-log.md`](model-log.md) as the history.
3. **Coding checkpoint:** try it zero-shot as a pre-test pass/fail score on Pi output. Eval only until it beats a base rate on Kyber's own runs.

**Where Kyber's soft targets come from** (Filip labels one bot per message, so labels are hard by default):
- Put the weight on Filip's label (`gold_label`). The baseline router's votes (sample it k times, say k = 8, at temperature 1) measure how sure the baseline is, not whether it's right: a head trained to match them learns its mistakes too. Use them only to spread a little weight on messages where Filip says the runner-up would also do.
- Let Filip mark "either bot is fine" when labelling, which spreads the target over those bots.
- For the heavy call: overnight, run a few logged tasks on both slots and score them; the score gap becomes the target.

## Ranked ideas

Effort: S = a day or less, M = a few days, L = a week or more. Payoff is my estimate.

| # | Idea | Decision it makes | Effort | Payoff | Needs first |
|---|---|---|---|---|---|
| 1 | **One decisions log** | Records every decision below with its inputs, the choice, the confidence and the real outcome | S | High: every other idea trains on it | Extend `router/` `decisions.jsonl` schema (add `kind`, `p`, `outcome`) |
| 2 | **Heavy-model escalation** | Preload or escalate to Flash-Next / DeepSeek when p(heavy needed) > τ | M | High: the two heavy slots fight over the same page cache, so a wrong preload costs minutes | #1, ~100 tasks with outcomes |
| 3 | **Laya with a confidence gate** | Picks the bot; when max p < τ it asks Filip "which bot?" and logs his answer | M | High: fewer misroutes, and each question is a new label | `kyber-route stats` says ready |
| 4 | **Pre-test pass/fail triage** | Scores a Pi patch before tests and sim runs; orders runs, flags likely fails | M | Medium, transfer unproven | #1; SWE-Decision programming checkpoint |
| 5 | **"Tests pass, stop" rule for Pi** | Run the stage 03 tests (the gate into the quiz stage) after each edit; stop when they pass | S | Medium: a rule, not a model | Pi runner hook |
| 6 | **Overnight packing** | Predicts runtime and success per slot to fill the night | M | Medium | #1 plus a few weeks of runs |
| 7 | **Archivist keep / summarize / archive** | The spec's own "decision model" | S once #3 exists | Low–medium | Filip's approvals as labels |
| 8 | **Learned stop/restart monitor** | Kills a Pi run predicted to fail | L | Low: evidence is mixed (below) | Many Pi runs |

### Notes per idea

- **#2, escalation:** this is a cascade (FrugalGPT, RouteLLM). Variables:
  - p: the head's probability that the daily driver will fail the task, from the message embedding plus the roster models' records.
  - τ: the threshold; set it so a target share of daytime tasks (say 20%) preload Flash-Next, the way RouteLLM calibrates its threshold to a strong-model call share. Higher τ means fewer preloads and more misses.
  - Outcome label: did the daily driver's answer pass (tests, Filip's thumbs, or a judge run overnight).
- **#3, Laya:** keep the baseline prompt as the system message, as the router README already does, so the fine-tune stays a drop-in. A head on frozen embeddings is cheaper than a full fine-tune and retrains in minutes when bot descriptions change. [Arch-Router-1.5B](https://huggingface.co/katanemo/Arch-Router-1.5B) routes by plain-language route descriptions with no training and has GGUFs; its license is fine for personal use, needs a DigitalOcean license for commercial use, and requires "DigitalOcean" at the start of any distributed fine-tune's name.
- **#4, triage:** never skips a gate. It only changes the order of runs and adds a "likely to fail" flag. The [continue-or-restart study](https://arxiv.org/html/2610.35971v1) recommends this kind of zero-token pre-execution filter before spending tokens on a trajectory monitor.
- **#5, stop rule:** coding agents often have a correct patch long before they stop. In [Termination Lag](https://arxiv.org/html/2611.14960), the first edit already passes in 38–82% of solved runs, and 35–60% of steps come after the first correct patch. Later edits break a correct patch in 1–8% of runs. A test-after-edit rule captures most of this with no model.
- **#8, monitor:** [FailFast](https://arxiv.org/pdf/2608.03222) (a Qwen3-0.6B LoRA monitor) saved 14.6–20.4% of tokens at a 5% false-positive rate on SWE-bench Verified. But the [continue-or-restart study](https://arxiv.org/html/2610.35971v1) found early prefixes barely tell attempts on the same task apart (AUC ≈ 0.50), and plain continuation won in 216 of 224 settings. Park it until #5 and #4 have data.

## Possible improvements (not in the plan yet)

These are options to try once the basics exist. Neither is committed; keep each only if it beats the simpler version in `kyber-route eval`.

### A. Laya in SWE-Decision's format

Reframe bot routing to fit SWE-Decision's "state + options, each with a track record" input.

| Field | SWE-Decision | Kyber version |
|---|---|---|
| State | The question | Filip's new message |
| Option | A candidate LLM | A bot: its description from `bots.toml` |
| Option's record | Its right/wrong answers on other questions | A few past messages Filip sent that bot (from `decisions.jsonl`) |
| Target | Which candidate is best | Which bot Filip meant (soft target, as above) |

- **Start from:** `SWE-Decision-Routing-Soft-CE`, then fine-tune its head on Kyber's labels.
- **Gain:** a bot's record is part of the input, so adding a bot or editing its description needs no retraining. The pretrained head may need fewer labels than one trained from zero.
- **Catch:** "record" means correctness in their data but "messages that went here" in ours, so expect little zero-shot transfer. The frozen Qwen3-8B encoder needs a V100 or the EPYC.
- **Test:** compare three routers in `kyber-route eval`: the prompt baseline, a head trained from zero, and this one.
- **Effort:** M (a converter from the routing log to their format, cached embeddings, the comparison).

### B. Warm-start the heavy-model choice on curated rows

Use the 3.5M routing rows only for the heavy call (#2), where their label is the right kind ("which model does better"). They can't train bot routing: no row says which job a request belongs to, and pruning only removes rows, so it can't add that label.

1. **Curate** (once the dataset is public): keep 2-candidate rows where one candidate is clearly stronger, and the hardest benchmarks.
2. **Pretrain** the heavy-call head on those rows. It learns to compare records and give calibrated odds; model names don't matter because each record is in the row.
3. **Fine-tune** on Kyber's own outcomes: the task, each roster slot's record from the decisions log, and whether the daily driver passed.
4. **Keep it** only if it beats the same head trained on Kyber's outcomes alone.

- **Catch:** right/wrong on one multiple-choice question is a weaker signal than a multi-step coding task with tool calls, and the candidates are leaderboard models, not the roster.
- **Effort:** M, after #1 and #2 exist and the dataset is public.

## Runs where

| Piece | Rig | Desktop (8 GB GPU) |
|---|---|---|
| Train a head on cached embeddings | Minutes on a V100 or the EPYC | Yes, CPU |
| Qwen3-8B encoder (SWE-Decision heads) | V100 #1 when Flash-Next is unloaded, or CPU | No |
| Small encoder or 0.8B adapter | CPU or spare GPU, as the roster's router slot says | Yes |

## Next steps

1. Add `kind`, `p` and `outcome` fields to the routing log, and Brier/ECE to `kyber-route eval` (#1).
2. Download `SWE-Decision-Programming-Soft-CE` and score the first 20 Pi runs against their real test results (#4, eval only).
3. Add the test-after-edit stop rule to the Pi runner (#5).
4. Once `stats` says ready: train the Laya head with soft targets and a "which bot?" fallback (#3).
5. Check whether the SWE-Decision dataset has gone public; if so, pull only the routing split's format for #2.

## Sources

- [SWE-Decision](https://swedecision.com/), [NOTICE](https://swedecision.com/NOTICE.txt), [Routing Soft-CE checkpoint](https://huggingface.co/uchicagobooth/SWE-Decision-Routing-Soft-CE), [Jeva 0.8B adapter](https://huggingface.co/kashif/Jeva-Qwen3-0.6B-SWE-Decision-Routing)
- [Mecha-nudges for Machines](https://arxiv.org/abs/2603.23433)
- [RouterEval](https://github.com/MilkThink-Lab/RouterEval), [ProgramBench](https://programbench.com/)
- [RouteLLM](https://github.com/lm-sys/RouteLLM), [FrugalGPT](https://arxiv.org/abs/2305.05176), [Arch-Router-1.5B](https://huggingface.co/katanemo/Arch-Router-1.5B)
- [FailFast / RestartSmart](https://arxiv.org/pdf/2608.03222), [Continue or Restart?](https://arxiv.org/html/2610.35971v1), [Termination Lag](https://arxiv.org/html/2611.14960)
