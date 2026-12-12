#!/usr/bin/env bash
# Build step 1: serve a small local model on an OpenAI-compatible endpoint for Hermes.
#
# Usage:  ./serve-local-model.sh /path/to/model.gguf [port]
#
# Flags that matter for Hermes (from Hermes' provider docs):
#   --jinja      needed for tool calls (default-on in current builds; explicit for older ones)
#   -c 65536     Hermes refuses windows under 64,000 tokens (system prompt + tool schemas use 4-8k alone)
#   -np 1        context is split across slots (default is auto); -np 4 would leave 16k per session
#   --host       127.0.0.1 keeps it local; switch to the Tailscale IP in step 2, never 0.0.0.0 on a LAN
set -euo pipefail

MODEL="${1:?path to a .gguf model}"
PORT="${2:-8080}"
CTX="${KYBER_CTX:-65536}"
LLAMA_SERVER="${LLAMA_SERVER:-llama-server}"

exec "$LLAMA_SERVER" \
  -m "$MODEL" \
  --jinja \
  -fa auto \
  -c "$CTX" \
  -np 1 \
  -ngl 99 \
  --host 127.0.0.1 \
  --port "$PORT"
