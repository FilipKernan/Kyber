# Step 1 — Hermes on the desktop, small local model

> Shortcut: `./scripts/kyber-up.sh desktop` runs everything below with defaults ([Ornith 1.0 9B](https://huggingface.co/unsloth/Ornith-1.0-9B-GGUF) `UD-IQ3_XXS`, a 4.2 GB file) and logs a row in `docs/model-log.md`. llama.cpp puts as many layers on the GPU as fit. The script downloads the file with `hf download` (`pipx install huggingface_hub`) into `~/models`.
>
> `KYBER_MODEL=inkling ./scripts/kyber-up.sh desktop` uses [Inkling 2 Mini](https://huggingface.co/unsloth/Inkling-2-Mini-GGUF) `UD-Q3_K_XL` instead (thinking off; llama.cpp b12774 or newer, about 14 GB of RAM + VRAM). `KYBER_DSPARK=1` adds its 0.5 GB DSpark drafter and marks the log row `+dspark`. Run `./scripts/kyber-up.sh stop` before switching models or the drafter.
>
> It then holds a 10-turn chat (`KYBER_CHAT_TURNS=0` skips it), turns off Hermes' tool search so the small model sees its tools directly, and `./scripts/kyber-up.sh trace` lists every model call of the saved tests, flagging repeats.
>
> `KYBER_MODEL=marlin ./scripts/kyber-up.sh desktop` uses [Marlin-4B](https://huggingface.co/SimeronAI/Marlin-4B) `Q4_K_M` (2.7 GB, a Qwen3.5-4B fine-tune; llama.cpp b13368 or newer). **It often fails to call tools** ([details](../docs/model-roster.md#marlin-4b-an-option-to-try-on-htpc)), so don't use it for Hermes; the preflight passes anyway.
>
> If a smoke test fails, the script says why (timed out, no tool call, empty reply, wrong answer) and saves that Hermes session under `~/.local/state/kyber/`.

Goal: prove the plumbing (Hermes ↔ local OpenAI-compatible endpoint ↔ tool calls) before the rig arrives. No bots, no gateway, no Docker yet.

```mermaid
flowchart LR
  you([You, terminal]) --> H["Hermes agent<br/>profile: kyber-lab"]
  H -- "/v1/chat/completions<br/>tools + tool_calls" --> L["llama-server<br/>127.0.0.1:8080<br/>ctx ≥ 64K, -np 1"]
  L --> M[(small GGUF model)]
```

## Hard requirements (from Hermes' provider docs)

| Requirement | Why | Where it's set |
|---|---|---|
| Context ≥ 64,000 tokens | Hermes refuses smaller windows at startup | `-c 65536` in `serve-local-model.sh` |
| One slot (`-np 1`) | llama-server splits `-c` across slots | `serve-local-model.sh` |
| Structured tool calls | Without them, tool calls print as JSON text | `--jinja`; checked by `kyber-check-endpoint` |
| A model with native tool calling | The generic handler works but is less reliable | Your pick (see [open choices](../docs/open-choices.md#4-which-local-model-serves-hermes)) |

## Run it (on your desktop)

```bash
# 0. Install Hermes (official installer; read it first if you like)
curl -fsSL https://hermes-agent.nousresearch.com/install.sh | bash
source ~/.bashrc

# 1. Serve a model (terminal A)
./hermes/serve-local-model.sh ~/models/<model>.gguf

# 2. Preflight (terminal B): model id, context window, 5/5 tool calls
cargo install --path hermes/check-endpoint --locked   # once: puts kyber-check-endpoint in ~/.cargo/bin
kyber-check-endpoint

# 3. Isolated Hermes agent pointed at it (your default ~/.hermes is untouched)
./hermes/setup-profile.sh <model-id-from-step-2>
hermes -p kyber-lab doctor

# 4. Smoke tests: small toolset first, since small models choke on the full tool list
hermes -p kyber-lab chat --oneshot -t file -q "List the files in this folder and tell me which one is largest."
hermes -p kyber-lab chat --oneshot -t file,terminal -q "Run 'uname -a' and summarize it in one line."
```

## Done when

- [ ] `kyber-check-endpoint` prints `Ready for Hermes.`
- [ ] Both smoke tests call a tool (you see the tool run, not JSON in the answer)
- [ ] `hermes -p kyber-lab` survives a 10-turn chat without the context error
- [ ] Note the model, quant, tok/s and any failures in [`docs/model-log.md`](../docs/model-log.md)

## Fixed model names

After step 1 works, run `./scripts/kyber-models.sh`, and `./scripts/kyber-up.sh service` so it all starts at boot. Hermes and Pi then ask for `kyber-daily`, so changing the model or engine needs no change in them. See [`models/`](../models/README.md).

## Optional: forge proxy for small models

[forge](https://github.com/antoinezambelli/forge) sits between Hermes and llama-server and repairs or retries bad tool calls. Run the step 1 checks once without it and once with it, and log both in `model-log.md`, so you see what it adds for your model.

```bash
# Python 3.12+, its own venv
python3 -m venv ~/kyber/venvs/forge && ~/kyber/venvs/forge/bin/pip install "forge-guardrails==0.11.1"

# terminal C, with llama-server already on 8080
~/kyber/venvs/forge/bin/python -m forge.proxy --backend-url http://127.0.0.1:8080 --backend llamaserver --host 127.0.0.1 --port 8081

# same checks, now through forge
kyber-check-endpoint --base-url http://127.0.0.1:8081/v1
./hermes/setup-profile.sh <model-id> http://127.0.0.1:8081/v1
```

Pi uses the same switch: set `baseUrl` in `~/.pi/agent/models.json` to `http://127.0.0.1:8081/v1`. Set the sampling values from the model card yourself (forge's [model registry](https://github.com/antoinezambelli/forge/blob/main/docs/MODEL_REGISTRY.md) lists them), since the proxy doesn't apply its own defaults.

Verify on first run: Hermes streams, and forge sends the reply only once it's complete, so check that Hermes still shows the answer and doesn't time out on long tool chains. The [routing log](../router/) can use it too, through `KYBER_LLM_URL`.

## If it breaks

| Symptom | Fix |
|---|---|
| Hermes refuses to start: context too small | Raise `KYBER_CTX`, keep `-np 1`, or set `model.ollama_num_ctx` to what the server really serves |
| Tool call shows as `{"name": ...}` text | Use `--jinja`; try a model with a native tool-call template |
| Empty stream / errors on first turn | System prompt + tools overflowed: use `-t file` or a bigger `-c` |
| Hermes on WSL2, server on Windows | `localhost` doesn't cross WSL2 NAT; see Hermes' WSL2 networking notes |

Docs used: Hermes [providers](https://hermes-agent.nousresearch.com/docs/integrations/providers), [profiles](https://hermes-agent.nousresearch.com/docs/user-guide/profiles), [CLI reference](https://hermes-agent.nousresearch.com/docs/reference/cli-commands); llama.cpp [server README](https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md).
