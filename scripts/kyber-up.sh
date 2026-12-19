#!/usr/bin/env bash
# kyber-up: run the first build steps without thinking about them.
#
#   ./scripts/kyber-up.sh desktop   step 1, on the desktop: local model + Hermes "kyber-lab" agent + smoke tests
#   ./scripts/kyber-up.sh matrix    step 2, on the machine that keeps the gateway (the rig once it exists)
#   ./scripts/kyber-up.sh status    what is running, from either machine
#   ./scripts/kyber-up.sh stop      stop the model server this script started
#
# Safe to re-run: every part checks what's already there and skips it.
# It asks you only twice: before installing Hermes (if missing) and for your Matrix password.
#
# Defaults you can override (env vars):
#   KYBER_MODEL     Hugging Face repo:quant or a local .gguf path   (unsloth/Qwen3.5-4B-GGUF:UD-Q4_K_XL)
#   KYBER_ALIAS     model id Hermes sees                              (qwen3.5-4b)
#   KYBER_PORT      llama-server port                                 (8080)
#   KYBER_CTX       context window; Hermes needs >= 64K               (65536)
#   KYBER_PROFILE   Hermes agent name                                 (kyber-lab)
#   LLAMA_SERVER    llama-server binary                               (llama-server)
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
STATE="${XDG_STATE_HOME:-$HOME/.local/state}/kyber"
mkdir -p "$STATE"

KYBER_MODEL="${KYBER_MODEL:-unsloth/Qwen3.5-4B-GGUF:UD-Q4_K_XL}"
KYBER_ALIAS="${KYBER_ALIAS:-qwen3.5-4b}"
KYBER_PORT="${KYBER_PORT:-8080}"
KYBER_CTX="${KYBER_CTX:-65536}"
KYBER_PROFILE="${KYBER_PROFILE:-kyber-lab}"
LLAMA_SERVER="${LLAMA_SERVER:-llama-server}"
BASE_URL="http://127.0.0.1:${KYBER_PORT}/v1"
PIDFILE="$STATE/llama-server.pid"
LOGFILE="$STATE/llama-server.log"
export KYBER_PROFILE

say()  { printf '\n\033[1m== %s\033[0m\n' "$*"; }
ok()   { printf '   \033[32mok\033[0m   %s\n' "$*"; }
warn() { printf '   \033[33mwarn\033[0m %s\n' "$*"; }
die()  { printf '   \033[31mstop\033[0m %s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }
server_up() { curl -fsS "$BASE_URL/models" >/dev/null 2>&1; }

# ----------------------------------------------------------------------------- step 1

need_desktop_tools() {
  say "Checking tools"
  have python3 || die "python3 not found"
  have curl || die "curl not found"
  have cargo || die "cargo not found: install Rust from https://rustup.rs, then re-run"
  if ! server_up; then
    have "$LLAMA_SERVER" || die "llama-server not found. Install llama.cpp (a release build from
         https://github.com/ggml-org/llama.cpp/releases, or build with -DGGML_CUDA=ON),
         or point LLAMA_SERVER at the binary, then re-run."
  fi
  ok "python3, curl, cargo, llama-server"
  if ! have hermes; then
    warn "Hermes isn't installed. Official installer:"
    echo "        curl -fsSL https://hermes-agent.nousresearch.com/install.sh | bash"
    read -r -p "   Run it now? [y/N] " ans
    [[ "$ans" =~ ^[Yy]$ ]] || die "Install Hermes, then re-run."
    curl -fsSL https://hermes-agent.nousresearch.com/install.sh | bash
    export PATH="$HOME/.local/bin:$PATH"
    hash -r
    have hermes || die "Hermes installed but not on PATH. Open a new shell and re-run."
  fi
  ok "hermes $(hermes --version 2>/dev/null | head -1)"
}

start_model() {
  say "Model server on :$KYBER_PORT"
  if server_up; then
    ok "already running ($(curl -fsS "$BASE_URL/models" | python3 -c 'import json,sys; print(json.load(sys.stdin)["data"][0]["id"])'))"
    return
  fi
  local src=(-hf "$KYBER_MODEL" --no-mmproj)
  [[ "$KYBER_MODEL" == *.gguf ]] && src=(-m "$KYBER_MODEL")
  # Flags: --jinja for tool calls, -c >= 64K and -np 1 for Hermes, thinking off and
  # Qwen's recommended non-thinking sampling (temp .7, top-p .8, top-k 20, presence 1.5).
  nohup "$LLAMA_SERVER" "${src[@]}" \
    --alias "$KYBER_ALIAS" \
    --jinja --chat-template-kwargs '{"enable_thinking": false}' \
    -fa auto -c "$KYBER_CTX" -np 1 -ngl 99 \
    --temp 0.7 --top-p 0.8 --top-k 20 --min-p 0 --presence-penalty 1.5 \
    --host 127.0.0.1 --port "$KYBER_PORT" >"$LOGFILE" 2>&1 &
  echo $! >"$PIDFILE"
  echo "   starting (first run downloads ~3 GB; log: $LOGFILE)"
  for _ in $(seq 900); do
    server_up && { ok "up as '$KYBER_ALIAS'"; return; }
    kill -0 "$(cat "$PIDFILE")" 2>/dev/null || { tail -20 "$LOGFILE"; die "llama-server exited; see $LOGFILE"; }
    sleep 2
  done
  die "server not up after 30 min; see $LOGFILE"
}

preflight() {
  say "Preflight (context window + 5 tool calls)"
  # First run compiles the checker (about a minute).
  PREFLIGHT_OUT="$(cargo run -q --release --locked --manifest-path "$ROOT/hermes/check-endpoint/Cargo.toml" -- \
    --base-url "$BASE_URL" --model "$KYBER_ALIAS" || true)"
  sed 's/^/   /' <<<"$PREFLIGHT_OUT"
  TOOL_HITS="$(echo "$PREFLIGHT_OUT" | sed -n 's/.*structured tool calls \([0-9]*\/[0-9]*\).*/\1/p')"
  grep -q "Ready for Hermes." <<<"$PREFLIGHT_OUT" || die "Endpoint not ready; fix the FAIL lines above."
}

speed() {
  TOKS="$(curl -fsS "$BASE_URL/chat/completions" -H 'Content-Type: application/json' -d "{
      \"model\": \"$KYBER_ALIAS\", \"max_tokens\": 200,
      \"messages\": [{\"role\": \"user\", \"content\": \"Write 150 words about rivers.\"}]}" |
    python3 -c 'import json,sys; t=json.load(sys.stdin).get("timings",{}); print(round(t.get("predicted_per_second",0),1))' \
    2>/dev/null || echo "?")"
  ok "decode ${TOKS} tok/s"
}

hermes_agent() {
  say "Hermes agent '$KYBER_PROFILE'"
  "$ROOT/hermes/setup-profile.sh" "$KYBER_ALIAS" "$BASE_URL" | sed 's/^/   /'
  hermes -p "$KYBER_PROFILE" doctor 2>&1 | sed 's/^/   /' || warn "doctor reported problems (above)"
}

smoke() {
  say "Smoke tests"
  local dir; dir="$(mktemp -d)"
  head -c 2000 /dev/zero >"$dir/notes.txt"
  head -c 200000 /dev/zero >"$dir/big-one.log"
  head -c 50000 /dev/zero >"$dir/data.csv"
  local a b
  a="$(cd "$dir" && timeout 300 hermes -p "$KYBER_PROFILE" chat --oneshot -t file \
       -q "List the files in this folder and tell me which one is largest." 2>&1 || true)"
  if grep -q "big-one.log" <<<"$a"; then SMOKE1=pass; ok "file tool: found the largest file"
  else SMOKE1=fail; warn "file tool: answer didn't name big-one.log"; echo "$a" | tail -8 | sed 's/^/        /'; fi
  b="$(cd "$dir" && timeout 300 hermes -p "$KYBER_PROFILE" chat --oneshot -t file,terminal \
       -q "Run 'uname -a' and tell me the kernel version." 2>&1 || true)"
  if grep -q "$(uname -r | cut -d- -f1)" <<<"$b"; then SMOKE2=pass; ok "terminal tool: reported the kernel"
  else SMOKE2=fail; warn "terminal tool: kernel version not in the answer"; echo "$b" | tail -8 | sed 's/^/        /'; fi
  rm -rf "$dir"
}

log_row() {
  local log="$ROOT/docs/model-log.md" today; today="$(date +%F)"
  local row="| $today | $KYBER_MODEL | llama-server --jinja, thinking off, -np 1 | $KYBER_CTX | $TOOL_HITS | $TOKS | file: $SMOKE1, terminal: $SMOKE2 | | kyber-up.sh |"
  if grep -qF "| $today | $KYBER_MODEL |" "$log"; then
    ok "model log already has today's row for this model"
  else
    echo "$row" >>"$log"; ok "added a row to docs/model-log.md (commit it when you like)"
  fi
}

cmd_desktop() {
  need_desktop_tools
  start_model
  preflight
  speed
  hermes_agent
  smoke
  log_row
  say "Step 1 done"
  echo "   Talk to it:  hermes -p $KYBER_PROFILE chat"
  echo "   Server keeps running in the background; stop it with: $0 stop"
  echo "   Next on the rig (or this box for now): $0 matrix"
}

# ----------------------------------------------------------------------------- step 2

cmd_matrix() {
  say "Checking tools"
  docker compose version >/dev/null 2>&1 || die "docker compose not found"
  have tailscale || die "tailscale not found"
  tailscale status >/dev/null 2>&1 || die "tailscale isn't logged in (run: sudo tailscale up)"
  have python3 || die "python3 not found"
  ok "docker compose, tailscale, python3"
  warn "The Matrix server name is fixed once created. Run this on the machine that keeps the gateway."

  say "Synapse homeserver"
  "$ROOT/gateway/setup-homeserver.sh" | sed 's/^/   /'

  local mx=(python3 "$ROOT/gateway/kyber_matrix.py")
  say "Accounts (asks for your own password once)"
  "${mx[@]}" accounts
  say "Rooms"
  "${mx[@]}" rooms
  say "Hermes wiring"
  "${mx[@]}" hermes-env
  "${mx[@]}" status
  say "Step 2 done"
  echo "   1. In Element (phone or desktop), sign in to the server above as 'filip' and accept the room invites."
  echo "   2. Start the gateway:  hermes gateway run"
  echo "   Bots that show 'skipped' get wired after step 5 (kyber-bots apply), then re-run: $0 matrix"
}

# ----------------------------------------------------------------------------- misc

cmd_status() {
  say "Model server"
  if server_up; then ok "$BASE_URL up"; else warn "not running on :$KYBER_PORT"; fi
  if [[ -f "$PIDFILE" ]] && kill -0 "$(cat "$PIDFILE")" 2>/dev/null; then ok "started by kyber-up (pid $(cat "$PIDFILE"))"; fi
  say "Hermes"
  if have hermes; then hermes profile list 2>/dev/null | sed 's/^/   /'; else warn "not installed"; fi
  say "Matrix"
  if curl -fsS http://127.0.0.1:8008/health >/dev/null 2>&1; then
    ok "synapse healthy on this machine"; python3 "$ROOT/gateway/kyber_matrix.py" status
  else warn "no homeserver on this machine"; fi
}

cmd_stop() {
  if [[ -f "$PIDFILE" ]] && kill -0 "$(cat "$PIDFILE")" 2>/dev/null; then
    kill "$(cat "$PIDFILE")" && rm -f "$PIDFILE" && ok "stopped llama-server"
  else
    warn "no llama-server started by this script is running"
  fi
}

case "${1:-}" in
  desktop) cmd_desktop ;;
  matrix)  cmd_matrix ;;
  status)  cmd_status ;;
  stop)    cmd_stop ;;
  *) sed -n '2,19p' "$0" | sed 's/^# \{0,1\}//'; exit 1 ;;
esac
