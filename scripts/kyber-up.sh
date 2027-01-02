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
#   KYBER_MODEL     ornith, inkling, marlin, hf://owner/repo/file.gguf, (ornith)
#                   a local .gguf path, or repo:quant (needs llama.cpp with HTTPS)
#   KYBER_MODELS    folder that `hf download` saves models to         (~/models)
#   KYBER_ALIAS     model id Hermes sees                (ornith-1.0-9b, inkling-2-mini or marlin-4b)
#   KYBER_PORT      llama-server port                                 (8080)
#   KYBER_CTX       context window; Hermes needs >= 64K               (65536)
#   KYBER_PROFILE   Hermes agent name                                 (kyber-lab)
#   LLAMA_SERVER    llama-server binary                               (llama-server)
#   KYBER_DSPARK    1 = speculative decoding with Inkling 2 Mini's    (off)
#                   DSpark drafter (0.5 GB more); only for that model
#
# ornith  = unsloth/Ornith-1.0-9B-GGUF, Ornith-1.0-9B-UD-IQ3_XXS.gguf, a 4.2 GB file.
#           llama.cpp puts as many layers on the GPU as fit, the rest in system RAM.
# inkling = KYBER_MODEL=inkling: Inkling-2-Mini-UD-Q3_K_XL.gguf, a 13.6 GB file,
#           about 14 GB of RAM + VRAM, llama.cpp b12774 (v1.1.0) or newer.
# marlin  = KYBER_MODEL=marlin: Marlin-4B-Q4_K_M.gguf, a 2.7 GB file, a Qwen3.5-4B
#           fine-tune. Needs llama.cpp b13368 (v1.2.0) or newer. It often fails to call
#           tools, so Hermes can't rely on it.
# All are fetched with `hf download`, so llama.cpp doesn't need HTTPS support.
# A model with "Inkling" or "Marlin" in its name gets that model's server settings; any
# other gets Ornith's.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
STATE="${XDG_STATE_HOME:-$HOME/.local/state}/kyber"
mkdir -p "$STATE"

KYBER_MODEL="${KYBER_MODEL:-ornith}"
case "$KYBER_MODEL" in
  ornith) KYBER_MODEL="hf://unsloth/Ornith-1.0-9B-GGUF/Ornith-1.0-9B-UD-IQ3_XXS.gguf" ;;
  inkling) KYBER_MODEL="hf://unsloth/Inkling-2-Mini-GGUF/Inkling-2-Mini-UD-Q3_K_XL.gguf" ;;
  marlin) KYBER_MODEL="hf://SimeronAI/Marlin-4B/Marlin-4B-Q4_K_M.gguf" ;;
esac
KYBER_MODELS="${KYBER_MODELS:-$HOME/models}"
# Server settings per model. -c >= 64K, -np 1 and --jinja (tool calls) are shared, below.
MIN_BUILD=0   # oldest llama.cpp build that loads the model; 0 = not checked
if [[ "${KYBER_MODEL,,}" == *inkling* ]]; then
  FAMILY=inkling DEFAULT_ALIAS=inkling-2-mini SIZE="13.6 GB" SETTINGS="thinking off"
  # Thinking off and Unsloth's sampling. For a small card: --cpu-moe keeps the experts in
  # system RAM, and --no-op-offload stops llama.cpp from putting a ~7 GB buffer on the
  # card for them (llama.cpp #32910).
  MODEL_FLAGS=(--chat-template-kwargs '{"reasoning_effort": "none"}'
    -ngl 99 --cpu-moe --no-op-offload
    --temp 1.0 --top-p 1.0 --top-k 0 --min-p 0)
elif [[ "${KYBER_MODEL,,}" == *marlin* ]]; then
  FAMILY=marlin DEFAULT_ALIAS=marlin-4b SIZE="2.7 GB" SETTINGS="q8_0 K/V cache, thinking <= 512"
  MIN_BUILD=13368
  # The model card's llama.cpp settings: greedy sampling, and thinking capped at 512
  # tokens and returned apart from the answer.
  MODEL_FLAGS=(-ctk q8_0 -ctv q8_0 --temp 0
    --reasoning-format deepseek --reasoning-budget 512)
else
  FAMILY=ornith DEFAULT_ALIAS=ornith-1.0-9b SIZE="4.2 GB" SETTINGS="q8_0 K/V cache"
  # No -ngl: llama.cpp fits the layers to the card. The 8-bit K/V cache leaves room for
  # more of them at 64K. Sampling is the model card's; thinking stays at its default (on).
  MODEL_FLAGS=(-ctk q8_0 -ctv q8_0 --temp 0.6 --top-p 0.95 --top-k 20)
fi
KYBER_ALIAS="${KYBER_ALIAS:-$DEFAULT_ALIAS}"
KYBER_PORT="${KYBER_PORT:-8080}"
KYBER_CTX="${KYBER_CTX:-65536}"
KYBER_PROFILE="${KYBER_PROFILE:-kyber-lab}"
LLAMA_SERVER="${LLAMA_SERVER:-llama-server}"
KYBER_DSPARK="${KYBER_DSPARK:-0}"
DRAFTER="dspark-Inkling-2-Mini-Q8_0.gguf"
DRAFTER_URL="https://huggingface.co/unsloth/Inkling-2-Mini-GGUF/resolve/main/$DRAFTER"
BASE_URL="http://127.0.0.1:${KYBER_PORT}/v1"
PIDFILE="$STATE/llama-server.pid"
LOGFILE="$STATE/llama-server.log"
MODELFILE="$STATE/llama-server.model"
export KYBER_PROFILE

say()  { printf '\n\033[1m== %s\033[0m\n' "$*"; }
ok()   { printf '   \033[32mok\033[0m   %s\n' "$*"; }
warn() { printf '   \033[33mwarn\033[0m %s\n' "$*"; }
die()  { printf '   \033[31mstop\033[0m %s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }
server_up() { curl -fsS "$BASE_URL/models" >/dev/null 2>&1; }
server_id() { curl -fsS "$BASE_URL/models" | python3 -c 'import json,sys; print(json.load(sys.stdin)["data"][0]["id"])'; }
# True when the pid file names a llama-server that is still running. After a crash or reboot
# the number may belong to an unrelated process, so the command line is checked too.
ours() {
  local pid args
  [[ -f "$PIDFILE" ]] || return 1
  pid="$(cat "$PIDFILE")"
  kill -0 "$pid" 2>/dev/null || return 1
  args="$(ps -ww -o args= -p "$pid" 2>/dev/null)"
  [[ "$args" == *"--alias "*"--port "* ]]
}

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

wait_up() {
  for _ in $(seq 900); do
    server_up && return 0
    kill -0 "$(cat "$PIDFILE")" 2>/dev/null || { tail -20 "$LOGFILE"; die "llama-server exited; see $LOGFILE"; }
    sleep 2
  done
  die "server not up after 30 min; see $LOGFILE"
}

# Saved under a .part name until complete, so an interrupted download is retried.
fetch_drafter() {
  [[ -f "$STATE/$DRAFTER" ]] && return 0
  echo "   downloading the DSpark drafter (0.5 GB)"
  curl -fL --retry 3 -o "$STATE/$DRAFTER.part" "$DRAFTER_URL" || die "couldn't download the drafter from $DRAFTER_URL"
  mv "$STATE/$DRAFTER.part" "$STATE/$DRAFTER"
}

# Sets MODEL_PATH for an hf://owner/repo/file.gguf model, downloading it if it isn't there.
# hf does the download, since llama.cpp built without OpenSSL can't.
fetch_model() {
  local rest="${KYBER_MODEL#hf://}" owner name file
  IFS=/ read -r owner name file <<<"$rest"
  MODEL_PATH="$KYBER_MODELS/$file"
  [[ -f "$MODEL_PATH" ]] && return 0
  have hf || die "hf not found, and it's needed to download the model. Install it with:
         pipx install huggingface_hub      (or: pip install -U huggingface_hub)
         then re-run. pipx itself: sudo apt install pipx && pipx ensurepath"
  echo "   downloading $file ($SIZE) to $KYBER_MODELS"
  hf download "$owner/$name" "$file" --local-dir "$KYBER_MODELS" || die "couldn't download $file from $owner/$name"
}

# Stops before the download when llama.cpp is older than the model needs. --version prints
# "build 13368, commit ..." (v1.2.0 on) or "version: 6000 (...)" (before).
check_build() {
  [[ "$MIN_BUILD" != 0 ]] || return 0
  local out build
  out="$("$LLAMA_SERVER" --version 2>&1 || true)"
  build="$(sed -n -e 's/.*(build \([0-9][0-9]*\).*/\1/p' -e 's/^version: \([0-9][0-9]*\) (.*/\1/p' <<<"$out" | head -1)"
  # The number counts git commits, so a shallow clone or a source copy calls itself 0, 1 or
  # the like. Real builds have been past 1000 since 2023.
  if [[ -z "$build" ]] || (( build < 1000 )); then
    warn "couldn't read llama.cpp's build number; $FAMILY needs b$MIN_BUILD or newer"
    return 0
  fi
  (( build >= MIN_BUILD )) || die "$FAMILY needs llama.cpp b$MIN_BUILD (v1.2.0) or newer; $LLAMA_SERVER is b$build.
         Install a newer build (https://github.com/ggml-org/llama.cpp/releases) or point
         LLAMA_SERVER at one, then re-run. Other models still work with this one."
}

# The server on the port has to be the one this run is about, or the checks and the log
# row would describe a different model.
check_served_model() {
  local id; id="$(server_id)"
  [[ "$id" == "$KYBER_ALIAS" ]] || die "the server on :$KYBER_PORT serves '$id', not '$KYBER_ALIAS'.
         Stop it, pick another KYBER_PORT, or set KYBER_ALIAS=$id if that's the model you mean."
}

start_model() {
  say "Model server on :$KYBER_PORT"
  [[ "$FAMILY" != marlin ]] ||
    warn "Marlin-4B often fails to call tools (docs/model-roster.md); expect the smoke tests to fail"
  [[ "$KYBER_DSPARK" != 1 || "$FAMILY" == inkling ]] ||
    die "KYBER_DSPARK=1 works with Inkling 2 Mini only; add KYBER_MODEL=inkling or drop it"
  # What this run asks for; the drafter is part of it, so switching it needs a restart.
  local want="$KYBER_MODEL"
  [[ "$KYBER_DSPARK" == 1 ]] && want+=" +dspark"
  if ours; then
    local args running
    args="$(ps -ww -o args= -p "$(cat "$PIDFILE")")"
    running="$(cat "$MODELFILE" 2>/dev/null || true)"
    [[ "$args " == *"--port $KYBER_PORT "* ]] || die "kyber-up already has a server on another port; run '$0 stop' first"
    [[ "$running" == "$want" ]] || die "kyber-up is already running '$running', not '$want'; run '$0 stop' first"
    server_up || { echo "   still starting from an earlier run; waiting (log: $LOGFILE)"; wait_up; }
    check_served_model
    RUN_MODEL="$want"
    ok "already running"
    return
  fi
  if server_up; then
    check_served_model
    RUN_MODEL="$KYBER_ALIAS (server not started by kyber-up)"
    ok "already running ($KYBER_ALIAS)"
    return
  fi
  check_build
  local src=(-hf "$KYBER_MODEL" --no-mmproj)
  if [[ "$KYBER_MODEL" == hf://* ]]; then
    fetch_model
    src=(-m "$MODEL_PATH" --no-mmproj)
  elif [[ "$KYBER_MODEL" == *.gguf ]]; then
    src=(-m "$KYBER_MODEL")
  fi
  if [[ "$KYBER_DSPARK" == 1 ]]; then
    fetch_drafter
    src+=(-md "$STATE/$DRAFTER" --spec-type draft-dspark --spec-draft-n-max 3 -ngld 99)
  fi
  nohup "$LLAMA_SERVER" "${src[@]}" \
    --alias "$KYBER_ALIAS" \
    --jinja -fa auto -c "$KYBER_CTX" -np 1 "${MODEL_FLAGS[@]}" \
    --host 127.0.0.1 --port "$KYBER_PORT" >"$LOGFILE" 2>&1 &
  echo $! >"$PIDFILE"
  echo "$want" >"$MODELFILE"
  echo "   starting (log: $LOGFILE)"
  wait_up
  check_served_model
  RUN_MODEL="$want"
  ok "up as '$KYBER_ALIAS'"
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

# One smoke prompt, run in folder $1 with toolsets $2. Sets OUT, RC (124 = timed out) and TOOK.
ask() {
  local start=$SECONDS
  RC=0
  OUT="$(cd "$1" && timeout 300 hermes -p "$KYBER_PROFILE" chat -Q -t "$2" -q "$3" 2>&1)" || RC=$?
  TOOK=$((SECONDS - start))
}

# After a failed smoke test: show the output, keep the session, and say what went wrong.
explain() {
  local id file="$STATE/smoke-$1.jsonl"
  tail -8 <<<"$OUT" | sed 's/^/        /'
  rm -f "$file"
  id="$(sed -n 's/^session_id: *\([^ ]*\).*/\1/p' <<<"$OUT" | tail -1)"
  if [[ -n "$id" ]]; then
    timeout 60 hermes -p "$KYBER_PROFILE" sessions export "$file" --session-id "$id" >/dev/null 2>&1 || true
  fi
  python3 -I "$ROOT/scripts/smoke_diagnose.py" "$RC" "$TOOK" "$file" | sed 's/^/        /'
  if [[ -s "$file" ]]; then echo "        full session (has your system prompt): $file"
  else echo "        no session saved; find it with: hermes -p $KYBER_PROFILE sessions list --all"; fi
}

smoke() {
  say "Smoke tests"
  local dir; dir="$(mktemp -d)"
  head -c 2000 /dev/zero >"$dir/notes.txt"
  head -c 200000 /dev/zero >"$dir/big-one.log"
  head -c 50000 /dev/zero >"$dir/data.csv"
  ask "$dir" file "List the files in this folder and tell me which one is largest. Reply with only that file's name."
  local a="$OUT"
  if grep -qF "big-one.log" <<<"$a" && ! grep -qE 'notes\.txt|data\.csv' <<<"$a"; then SMOKE1=pass; ok "file tool: found the largest file"
  else SMOKE1=fail; warn "file tool: the answer didn't name big-one.log alone"; explain file; fi
  ask "$dir" file,terminal "Run 'uname -a' and tell me the kernel version."
  local b="$OUT"
  if grep -qF "$(uname -r | cut -d- -f1)" <<<"$b"; then SMOKE2=pass; ok "terminal tool: reported the kernel"
  else SMOKE2=fail; warn "terminal tool: kernel version not in the answer"; explain terminal; fi
  rm -rf "$dir"
}

log_row() {
  local log="$ROOT/docs/model-log.md" today; today="$(date +%F)"
  local row="| $today | $RUN_MODEL | llama-server --jinja, $SETTINGS, -np 1 | $KYBER_CTX | $TOOL_HITS | $TOKS | file: $SMOKE1, terminal: $SMOKE2 | | kyber-up.sh |"
  # Replace the row this script wrote today for this model; leave hand-edited rows alone.
  python3 -I - "$log" "| $today | $RUN_MODEL |" "$row" <<'PY'
import sys
path, prefix, row = sys.argv[1:]
lines = open(path, encoding="utf-8").read().splitlines()
mine = [i for i, l in enumerate(lines) if l.startswith(prefix) and l.endswith("| kyber-up.sh |")]
if mine:
    lines[mine[-1]] = row
else:
    lines.append(row)
open(path, "w", encoding="utf-8").write("\n".join(lines) + "\n")
PY
  ok "wrote today's row in docs/model-log.md (commit it when you like)"
}

cmd_desktop() {
  need_desktop_tools
  start_model
  preflight
  speed
  hermes_agent
  smoke
  log_row
  [[ "$SMOKE1" == pass && "$SMOKE2" == pass ]] ||
    die "Step 1 not done: smoke tests were file: $SMOKE1, terminal: $SMOKE2. Fix that and re-run."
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
  say "Public URLs"
  "${mx[@]}" check || die "Step 2 not done: a URL your phone needs failed (above). See: tailscale serve status"
  say "Step 2 done"
  echo "   1. In Element (phone or desktop), sign in to the server above as 'filip' and accept the room invites."
  echo "      Then write '@lab hello' in #kyber. The direct chat with @lab under People works too."
  echo "      Use that one: a direct chat you start yourself is encrypted, and the bots can't read it."
  echo "   2. Start the gateway:  hermes gateway run"
  echo "   Bots that show 'skipped' get wired after step 5 (kyber-bots apply), then re-run: $0 matrix"
}

# ----------------------------------------------------------------------------- misc

cmd_status() {
  say "Model server"
  if server_up; then ok "$BASE_URL up"; else warn "not running on :$KYBER_PORT"; fi
  if ours; then ok "started by kyber-up (pid $(cat "$PIDFILE"))"; fi
  say "Hermes"
  if have hermes; then hermes profile list 2>/dev/null | sed 's/^/   /'; else warn "not installed"; fi
  say "Matrix"
  if curl -fsS http://127.0.0.1:8008/health >/dev/null 2>&1; then
    ok "synapse healthy on this machine"; python3 "$ROOT/gateway/kyber_matrix.py" status
  else warn "no homeserver on this machine"; fi
}

cmd_stop() {
  if ours; then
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
  *) sed -n '2,/^set -euo/{/^set -euo/d;p;}' "$0" | sed 's/^# \{0,1\}//'; exit 1 ;;
esac
