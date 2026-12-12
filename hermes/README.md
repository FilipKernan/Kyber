# Step 1 — Hermes on the desktop, small local model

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
| Structured tool calls | Without them, tool calls print as JSON text | `--jinja`; checked by `check_endpoint.py` |
| A model with native tool calling | The generic handler works but is less reliable | Your pick (see [open choices](../docs/open-choices.md#4-which-local-model-serves-hermes)) |

## Run it (on your desktop)

```bash
# 0. Install Hermes (official installer; read it first if you like)
curl -fsSL https://hermes-agent.nousresearch.com/install.sh | bash
source ~/.bashrc

# 1. Serve a model (terminal A)
./hermes/serve-local-model.sh ~/models/<model>.gguf

# 2. Preflight (terminal B): model id, context window, 5/5 tool calls
python3 hermes/check_endpoint.py

# 3. Isolated Hermes agent pointed at it (your default ~/.hermes is untouched)
./hermes/setup-profile.sh <model-id-from-step-2>
hermes -p kyber-lab doctor

# 4. Smoke tests: small toolset first, since small models choke on the full tool list
hermes -p kyber-lab chat --oneshot -t file -q "List the files in this folder and tell me which one is largest."
hermes -p kyber-lab chat --oneshot -t file,terminal -q "Run 'uname -a' and summarize it in one line."
```

## Done when

- [ ] `check_endpoint.py` prints `Ready for Hermes.`
- [ ] Both smoke tests call a tool (you see the tool run, not JSON in the answer)
- [ ] `hermes -p kyber-lab` survives a 10-turn chat without the context error
- [ ] Note the model, quant, tok/s and any failures in [`docs/model-log.md`](../docs/model-log.md)

## If it breaks

| Symptom | Fix |
|---|---|
| Hermes refuses to start: context too small | Raise `KYBER_CTX`, keep `-np 1`, or set `model.ollama_num_ctx` to what the server really serves |
| Tool call shows as `{"name": ...}` text | Use `--jinja`; try a model with a native tool-call template |
| Empty stream / errors on first turn | System prompt + tools overflowed: use `-t file` or a bigger `-c` |
| Hermes on WSL2, server on Windows | `localhost` doesn't cross WSL2 NAT; see Hermes' WSL2 networking notes |

Docs used: Hermes [providers](https://hermes-agent.nousresearch.com/docs/integrations/providers), [profiles](https://hermes-agent.nousresearch.com/docs/user-guide/profiles), [CLI reference](https://hermes-agent.nousresearch.com/docs/reference/cli-commands); llama.cpp [server README](https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md).
