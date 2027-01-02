#!/usr/bin/env bash
# kyber-up: run the first build steps without thinking about them.
#
#   ./scripts/kyber-up.sh desktop   step 1: local model + Hermes "kyber-lab" agent + smoke tests + 10-turn chat
#   ./scripts/kyber-up.sh matrix    step 2, on the machine that keeps the gateway (the rig once it exists)
#   ./scripts/kyber-up.sh mcp       step 3: browser + paper store + Docker MCP Gateway; lab opens an arXiv page
#   ./scripts/kyber-up.sh scout [arxiv-link]   create Scout, join it to Matrix, file one paper
#   ./scripts/kyber-up.sh pi [again]           one tiny task through Pi; re-run after each stage
#   ./scripts/kyber-up.sh trace [session.jsonl]  every model call of the saved tests, to spot a loop
#   ./scripts/kyber-up.sh service   make all of it start at boot and restart after a crash
#                                   (also: service status, service uninstall)
#   ./scripts/kyber-up.sh status    what is running, from either machine
#   ./scripts/kyber-up.sh stop      stop the model server and MCP gateway (services come back at boot)
#
# Safe to re-run: every part checks what's already there and skips it.
# It asks before installing anything (Hermes, the docker mcp plugin, Pi), and for your Matrix password.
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
#   KYBER_CHAT_TURNS  turns in step 1's chat test, 0 skips it      (10)
#   KYBER_MAX_TURNS   tool-calling limit per smoke test            (30)
#   KYBER_PAPER       arXiv link step 3 opens and Scout files      (arxiv.org/abs/1707.02342)
#   KYBER_PAPER_TIMEOUT  seconds for each of those model runs      (900)
#   KYBER_DSPARK    1 = speculative decoding with Inkling 2 Mini's    (off)
#                   DSpark drafter (0.5 GB more); only for that model
#
# ornith  = unsloth/Ornith-1.0-9B-GGUF, Ornith-1.0-9B-UD-IQ3_XXS.gguf, a 4.2 GB file.
#           llama.cpp puts as many layers on the GPU as fit, the rest in system RAM.
# inkling = KYBER_MODEL=inkling: Inkling-2-Mini-UD-Q3_K_XL.gguf, a 13.6 GB file,
#           about 14 GB of RAM + VRAM, llama.cpp b12774 (v1.1.0) or newer.
# marlin  = KYBER_MODEL=marlin: Marlin-4B-Q4_K_M.gguf, a 2.7 GB file, a Qwen3.5-4B
#           fine-tune. Needs llama.cpp b13368 (v1.2.0) or newer. It often fails to call
#           tools, so don't use it for Hermes, the bots or Pi; `service` won't keep it.
# All are fetched with `hf download`, so llama.cpp doesn't need HTTPS support.
# A model with "Inkling" or "Marlin" in its name gets that model's server settings; any
# other gets Ornith's.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# Handed over before any setting below is expanded, so the services keep them as you wrote them.
if [[ "${1:-}" == service ]]; then shift; exec python3 "$ROOT/scripts/kyber_services.py" "$@"; fi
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
KYBER_CHAT_TURNS="${KYBER_CHAT_TURNS:-10}"
KYBER_MAX_TURNS="${KYBER_MAX_TURNS:-30}"
KYBER_PAPER="${KYBER_PAPER:-https://arxiv.org/abs/1707.02342}"
PROXY_URL="http://127.0.0.1:8090/v1"   # fixed endpoint names (kyber-daily etc.), if you use them
GATEWAY_PID="$STATE/mcp-gateway.pid"
GATEWAY_LOG="$STATE/mcp-gateway.log"
GATEWAY_RUN="$ROOT/mcp/out/docker/run.sh"
# The Docker MCP Gateway plugin release this was tested with.
PLUGIN_VERSION=v0.44.3
PLUGIN_SHA256=e4df4c2dcc013011519da70a546589d8db0c1461a0050070239339675cfca98c
PLUGIN_URL="https://github.com/docker/mcp-gateway/releases/download/$PLUGIN_VERSION/docker-mcp-linux-amd64.tar.gz"

say()  { printf '\n\033[1m== %s\033[0m\n' "$*"; }
ok()   { printf '   \033[32mok\033[0m   %s\n' "$*"; }
warn() { printf '   \033[33mwarn\033[0m %s\n' "$*"; }
die()  { printf '   \033[31mstop\033[0m %s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }
# True while systemd is running user service $1 (installed by `kyber-up.sh service`).
service_active() { have systemctl && systemctl --user is-active --quiet "$1" 2>/dev/null; }
steps() { python3 "$ROOT/scripts/kyber_steps.py" "$@"; }
confirm() { local ans; read -r -p "   $1 [y/N] " ans || ans=""; [[ "$ans" =~ ^[Yy]$ ]]; }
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

check_dspark() {
  [[ "$KYBER_DSPARK" != 1 || "$FAMILY" == inkling ]] ||
    die "KYBER_DSPARK=1 works with Inkling 2 Mini only; add KYBER_MODEL=inkling or drop it"
}

# Sets SERVER_COMMAND to the llama-server command for these settings, downloading what it needs.
server_command() {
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
  SERVER_COMMAND=("$LLAMA_SERVER" "${src[@]}"
    --alias "$KYBER_ALIAS"
    --jinja -fa auto -c "$KYBER_CTX" -np 1 "${MODEL_FLAGS[@]}"
    --host 127.0.0.1 --port "$KYBER_PORT")
}

# What kyber-llama.service runs: the model server in the foreground, for systemd to watch.
cmd_serve() {
  check_dspark
  have "$LLAMA_SERVER" || die "$LLAMA_SERVER not found; re-run: $0 service"
  server_command
  exec "${SERVER_COMMAND[@]}"
}

start_model() {
  say "Model server on :$KYBER_PORT"
  [[ "$FAMILY" != marlin ]] ||
    warn "Marlin-4B often fails to call tools (docs/model-roster.md); expect the smoke tests to fail"
  check_dspark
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
  if service_active kyber-llama.service; then
    echo "   kyber-llama.service is still loading it; waiting (log: journalctl --user -u kyber-llama -f)"
    until server_up; do
      service_active kyber-llama.service || die "kyber-llama.service stopped; see journalctl --user -u kyber-llama"
      sleep 2
    done
    check_served_model
    RUN_MODEL="$want"
    ok "up as '$KYBER_ALIAS'"
    return
  fi
  server_command
  nohup "${SERVER_COMMAND[@]}" >"$LOGFILE" 2>&1 &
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

on_proxy() { [[ "$(hermes -p "$1" config get model.base_url 2>/dev/null)" == "$PROXY_URL" ]]; }

# What a new agent or Pi should talk to: the fixed names if kyber-lab already uses them
# (scripts/kyber-models.sh), else the model server itself. Sets USE_URL and USE_MODEL.
model_target() {
  USE_URL="$BASE_URL" USE_MODEL="$KYBER_ALIAS"
  if have hermes && on_proxy "$KYBER_PROFILE"; then USE_URL="$PROXY_URL" USE_MODEL=kyber-daily; fi
}

# Small models do better with every tool listed up front than with Hermes' tool search,
# which adds a look-up call or two before each real one.
all_tools_upfront() { hermes -p "$1" config set tools.tool_search.enabled off >/dev/null; }

hermes_agent() {
  say "Hermes agent '$KYBER_PROFILE'"
  if on_proxy "$KYBER_PROFILE"; then
    ok "model settings left alone: it points at the endpoint proxy ($PROXY_URL)"
    warn "the tests below go through that proxy, so it has to be running"
  else
    "$ROOT/hermes/setup-profile.sh" "$KYBER_ALIAS" "$BASE_URL" | sed 's/^/   /'
  fi
  all_tools_upfront "$KYBER_PROFILE"
  hermes -p "$KYBER_PROFILE" doctor 2>&1 | sed 's/^/   /' || warn "doctor reported problems (above)"
}

# One prompt to agent $1 with toolsets $2, in folder $3, at most $4 seconds.
# Sets OUT, RC (124 = timed out) and TOOK.
ask() {
  local start=$SECONDS
  RC=0
  OUT="$(cd "$3" && timeout "$4" hermes -p "$1" chat -Q --max-turns "$KYBER_MAX_TURNS" -t "$2" -q "$5" 2>&1)" || RC=$?
  TOOK=$((SECONDS - start))
}

# Saves the session of the last `ask` by agent $1 to $2, if hermes named one.
export_session() {
  local id
  rm -f "$2"
  id="$(sed -n 's/^session_id: *\([^ ]*\).*/\1/p' <<<"$OUT" | tail -1)"
  [[ -n "$id" ]] || return 0
  timeout 60 hermes -p "$1" sessions export "$2" --session-id "$id" >/dev/null 2>&1 || true
}

# "3 model calls, 2 tool calls" and any loop warning, from a saved session.
calls_summary() {
  [[ -s "$1" ]] || return 0
  python3 -I "$ROOT/scripts/smoke_diagnose.py" --trace "$1" | grep -E '^([0-9]+ model calls|loop:|long:)' || true
}

# After a failed test: show the output and say what went wrong. $1 agent, $2 saved session.
explain() {
  tail -8 <<<"$OUT" | sed 's/^/        /'
  python3 -I "$ROOT/scripts/smoke_diagnose.py" "$RC" "$TOOK" "$2" | sed 's/^/        /'
  if [[ -s "$2" ]]; then
    echo "        every model call:  $0 trace $2"
    echo "        full session (has your system prompt): $2"
  else echo "        no session saved; find it with: hermes -p $1 sessions list --all"; fi
}

# Records one smoke test: $1 name, $2 label, $3 verdict (pass/fail), $4 what was seen.
verdict() {
  local file="$STATE/smoke-$1.jsonl" line
  export_session "$KYBER_PROFILE" "$file"
  if [[ "$3" == pass ]]; then ok "$4"; else warn "$4"; explain "$KYBER_PROFILE" "$file"; fi
  while IFS= read -r line; do [[ -z "$line" ]] || echo "        $2 tool: $line"; done <<<"$(calls_summary "$file")"
}

smoke() {
  say "Smoke tests"
  local dir; dir="$(mktemp -d)"
  head -c 2000 /dev/zero >"$dir/notes.txt"
  head -c 200000 /dev/zero >"$dir/big-one.log"
  head -c 50000 /dev/zero >"$dir/data.csv"
  ask "$KYBER_PROFILE" file "$dir" 300 "List the files in this folder and tell me which one is largest. Reply with only that file's name."
  if grep -qF "big-one.log" <<<"$OUT" && ! grep -qE 'notes\.txt|data\.csv' <<<"$OUT"; then SMOKE1=pass
    verdict file file pass "file tool: found the largest file"
  else SMOKE1=fail; verdict file file fail "file tool: the answer didn't name big-one.log alone"; fi
  ask "$KYBER_PROFILE" file,terminal "$dir" 300 "Run 'uname -a' and tell me the kernel version."
  if grep -qF "$(uname -r | cut -d- -f1)" <<<"$OUT"; then SMOKE2=pass
    verdict terminal terminal pass "terminal tool: reported the kernel"
  else SMOKE2=fail; verdict terminal terminal fail "terminal tool: kernel version not in the answer"; fi
  rm -rf "$dir"
}

chat_test() {
  CHAT=skipped
  [[ "$KYBER_CHAT_TURNS" != 0 ]] || return 0
  say "$KYBER_CHAT_TURNS-turn chat"
  local out rc=0
  # Not a pipe into sed: each turn can take a minute, and you should see it arrive.
  steps chat "$KYBER_PROFILE" "$KYBER_CHAT_TURNS" || rc=$?
  if [[ $rc == 0 ]]; then CHAT=pass; else CHAT=fail; fi
}

log_row() {
  local log="$ROOT/docs/model-log.md" today; today="$(date +%F)"
  local row="| $today | $RUN_MODEL | llama-server --jinja, $SETTINGS, -np 1 | $KYBER_CTX | $TOOL_HITS | $TOKS | file: $SMOKE1, terminal: $SMOKE2, $KYBER_CHAT_TURNS-turn: $CHAT | | kyber-up.sh |"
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
  chat_test
  log_row
  [[ "$SMOKE1" == pass && "$SMOKE2" == pass && "$CHAT" != fail ]] ||
    die "Step 1 not done: smoke tests were file: $SMOKE1, terminal: $SMOKE2, chat: $CHAT. Fix that and re-run."
  say "Step 1 done"
  echo "   Talk to it:  hermes -p $KYBER_PROFILE chat"
  echo "   Server keeps running in the background; stop it with: $0 stop"
  echo "   Next: $0 matrix (if not done), then $0 mcp"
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
  local gateway="Start the gateway:  hermes gateway run"
  if service_active hermes-gateway.service; then
    reload_hermes
    gateway="The Hermes gateway service is running."
  fi
  say "Step 2 done"
  echo "   1. In Element (phone or desktop), sign in to the server above as 'filip' and accept the room invites."
  echo "      Then write '@lab hello' in #kyber. The direct chat with @lab under People works too."
  echo "      Use that one: a direct chat you start yourself is encrypted, and the bots can't read it."
  echo "   2. $gateway"
  echo "   Bots that show 'skipped' get wired after step 5 (kyber-bots apply), then re-run: $0 matrix"
}

# ----------------------------------------------------------------------------- step 3

need_server() {
  server_up || die "the model server isn't answering on :$KYBER_PORT. Run: $0 desktop"
}

hermes_home() { echo "${HERMES_HOME:-$HOME/.hermes}"; }

need_mcp_tools() {
  say "Checking tools"
  have python3 || die "python3 not found"
  have curl || die "curl not found"
  have cargo || die "cargo not found: install Rust from https://rustup.rs, then re-run"
  have hermes || die "hermes not found. Run: $0 desktop"
  [[ -d "$(hermes_home)/profiles/$KYBER_PROFILE" ]] || die "no Hermes agent '$KYBER_PROFILE' yet. Run: $0 desktop"
  need_server
  have docker || die "docker not found"
  docker info >/dev/null 2>&1 || die "docker isn't usable. Is the daemon running, and are you in the docker group?
         (sudo usermod -aG docker \$USER, then log in again)"
  docker compose version >/dev/null 2>&1 || die "docker compose not found"
  if ! docker mcp version >/dev/null 2>&1; then
    warn "The 'docker mcp' plugin (Docker MCP Gateway $PLUGIN_VERSION) isn't installed."
    [[ "$(uname -m)" == x86_64 ]] || die "only the x86_64 plugin is pinned here; see https://github.com/docker/mcp-gateway"
    confirm "Download it into ~/.docker/cli-plugins?" || die "Install the plugin, then re-run."
    steps install-plugin "$PLUGIN_URL" "$PLUGIN_SHA256" "$HOME/.docker/cli-plugins" || die "couldn't install the plugin (above)"
    docker mcp version >/dev/null 2>&1 || die "the plugin is installed but 'docker mcp version' fails"
  fi
  ok "hermes, docker, docker mcp"
}

# Sets KYBER_MCP and KYBER_BOTS to built binaries, unless you point them somewhere.
build_kyber_tools() {
  say "Building Kyber's tools (a few minutes the first time)"
  if [[ -z "${KYBER_MCP:-}" ]]; then
    cargo build -q --release --locked --manifest-path "$ROOT/mcp/Cargo.toml" --bin kyber-mcp || die "kyber-mcp didn't build (above)"
    KYBER_MCP="$ROOT/mcp/target/release/kyber-mcp"
  fi
  if [[ -z "${KYBER_BOTS:-}" ]]; then
    cargo build -q --release --locked --manifest-path "$ROOT/bots/setup/Cargo.toml" || die "kyber-bots didn't build (above)"
    KYBER_BOTS="$ROOT/bots/setup/target/release/kyber-bots"
  fi
  export KYBER_MCP KYBER_BOTS
  ok "kyber-mcp, kyber-bots"
}

# True while the gateway this script started is running (its whole process group).
gateway_ours() {
  local pid
  [[ -f "$GATEWAY_PID" ]] || return 1
  pid="$(cat "$GATEWAY_PID")"
  ps -ww -eo pgid=,args= 2>/dev/null | awk -v g="$pid" '$1 == g && /gateway|run\.sh/ { found = 1 } END { exit !found }'
}

gateway_stop() {
  gateway_ours || return 1
  local pid; pid="$(cat "$GATEWAY_PID")"
  kill -- "-$pid" 2>/dev/null || true
  for _ in $(seq 50); do gateway_ours || break; sleep 0.2; done
  rm -f "$GATEWAY_PID"
}

gateway_start() {
  say "MCP gateway"
  # Restarted every time, so it serves the current tools and keys.
  local service=""
  if service_active kyber-mcp-gateway.service; then
    service=1
    systemctl --user restart kyber-mcp-gateway.service || die "couldn't restart kyber-mcp-gateway.service"
  else
    gateway_stop || true
    setsid nohup "$GATEWAY_RUN" >"$GATEWAY_LOG" 2>&1 </dev/null &
    echo $! >"$GATEWAY_PID"
  fi
  local port ports
  ports="$(sed -n 's/.*--port \([0-9]*\).*/\1/p' "$GATEWAY_RUN" | sort -u)"
  [[ -n "$ports" ]] || die "no endpoints in $GATEWAY_RUN"
  for port in $ports; do
    for _ in $(seq 120); do
      curl -s --noproxy 127.0.0.1 -o /dev/null "http://127.0.0.1:$port/mcp" && continue 2
      [[ -n "$service" ]] || gateway_ours || kill -0 "$(cat "$GATEWAY_PID")" 2>/dev/null || { tail -5 "$GATEWAY_LOG"; die "the gateway exited; see $GATEWAY_LOG and $ROOT/mcp/out/docker/logs/"; }
      sleep 1
    done
    die "nothing answers on :$port after 2 min. Likely cause: the port is taken, or see $ROOT/mcp/out/docker/logs/"
  done
  ok "serving on ports $(echo $ports) (logs: mcp/out/docker/logs/)"
}

# A running Hermes gateway (the Matrix one, or the background one `hermes chat` starts) keeps
# the config it started with, so new tools never show up in it until it's restarted.
reload_hermes() {
  if service_active hermes-gateway.service; then
    systemctl --user restart hermes-gateway.service || die "couldn't restart hermes-gateway.service"
    ok "restarted hermes-gateway.service so it reloads"
    return
  fi
  if grep -q "Stopped" <<<"$(hermes gateway stop 2>&1 || true)"; then
    warn "stopped the running Hermes gateway so it reloads; start Matrix again with: hermes gateway run"
  fi
}

# Hermes has to be able to reach agent $1's endpoint itself.
hermes_mcp_check() {
  local out
  out="$(timeout 120 hermes -p "$1" mcp test kyber 2>&1 || true)"
  if grep -q "Connected" <<<"$out"; then ok "Hermes '$1' reaches its MCP tools"; return; fi
  sed 's/^/        /' <<<"$out" | tail -6
  grep -q "'mcp' Python SDK" <<<"$out" && die "Hermes is missing its MCP package. Run: hermes pm install --extra mcp
         then stop any running 'hermes gateway', and re-run."
  die "Hermes '$1' can't reach its MCP endpoint (above). If a 'hermes gateway' was already running, restart it and re-run."
}

PAPER_TIMEOUT="${KYBER_PAPER_TIMEOUT:-900}"

cmd_mcp() {
  need_mcp_tools
  say "Browser and paper store (the first run downloads and builds for a while)"
  docker compose -f "$ROOT/mcp/compose.yaml" up -d --build playwright papers ||
    die "the containers didn't start (above). Likely causes: no disk space (df -h /), or ports 8931/8940 in use."
  ok "playwright, papers"
  build_kyber_tools

  say "Gateway setup (Docker MCP Gateway)"
  { "$KYBER_MCP" --backend docker && "$KYBER_MCP" --backend docker keys; } | sed 's/^/   /' || die "kyber-mcp failed (above)"
  "$ROOT/mcp/out/docker/setup.sh" >"$STATE/mcp-setup.log" 2>&1 ||
    { tail -5 "$STATE/mcp-setup.log"; die "the gateway profiles weren't created; see $STATE/mcp-setup.log"; }
  ok "one profile and token per bot endpoint"
  gateway_start

  say "Giving '$KYBER_PROFILE' its tools"
  "$KYBER_BOTS" apply lab >"$STATE/kyber-bots.log" 2>&1 || { tail -15 "$STATE/kyber-bots.log"; die "kyber-bots failed (above)"; }
  "$KYBER_MCP" --backend docker hermes-env | sed 's/^/   /' || die "couldn't write the gateway keys into Hermes"
  all_tools_upfront "$KYBER_PROFILE"
  ok "config.yaml and .env written (old config kept as config.yaml.bak-<time>)"
  reload_hermes

  say "Check 1: the gateway opens the page (no model involved)"
  local title
  title="$(steps arxiv kyber-lab "$KYBER_PAPER")" || die "the gateway couldn't open $KYBER_PAPER (above)"
  ok "page title: $title"

  say "Check 2: lab opens it itself"
  hermes_mcp_check "$KYBER_PROFILE"
  local dir file="$STATE/mcp-lab.jsonl"
  dir="$(mktemp -d)"
  ask "$KYBER_PROFILE" kyber "$dir" "$PAPER_TIMEOUT" "Call browser_navigate with the URL $KYBER_PAPER, then reply with only the page title."
  rm -rf "$dir"
  export_session "$KYBER_PROFILE" "$file"
  if grep -qiF -- "$title" <<<"$OUT" && grep -q browser_navigate "$file" 2>/dev/null; then
    ok "lab opened the page"; calls_summary "$file" | sed 's/^/        /'
  else
    warn "lab didn't come back with the page title"; explain "$KYBER_PROFILE" "$file"
    die "Step 3 not done: the gateway works (check 1), the model didn't use it (above)."
  fi
  say "Step 3 done"
  echo "   Next: $0 scout"
}

# ----------------------------------------------------------------------------- Scout

connect_matrix() {
  say "Matrix"
  MATRIX=skipped
  local secrets="${KYBER_MATRIX_SECRETS:-$HOME/.config/kyber/matrix}"
  if [[ ! -f "$secrets/filip.json" ]]; then
    warn "no Matrix accounts on this machine yet; run '$0 matrix', then '$0 scout' again"
    return
  fi
  local mx=(python3 "$ROOT/gateway/kyber_matrix.py") verb
  for verb in accounts rooms "hermes-env scout"; do
    # shellcheck disable=SC2086  # "hermes-env scout" is two arguments
    "${mx[@]}" $verb || die "matrix '$verb' failed (above). Is Synapse up? curl http://127.0.0.1:8008/health"
  done
  MATRIX="done"
}

cmd_scout() {
  [[ $# -eq 0 ]] || KYBER_PAPER="$1"
  say "Checking"
  have hermes || die "hermes not found. Run: $0 desktop"
  need_server
  local title rc=0
  title="$(steps paper kyber-scout "$KYBER_PAPER")" || rc=$?
  [[ $rc -le 1 ]] || die "Scout's paper tools aren't reachable (above). Run: $0 mcp"
  ok "model server, paper store"
  build_kyber_tools

  say "Scout"
  "$KYBER_BOTS" apply scout >"$STATE/kyber-bots.log" 2>&1 || { tail -15 "$STATE/kyber-bots.log"; die "kyber-bots failed (above)"; }
  "$KYBER_MCP" --backend docker hermes-env | sed 's/^/   /' || die "couldn't write the gateway keys into Hermes"
  if on_proxy scout; then ok "model settings left alone (endpoint proxy)"
  else
    model_target
    hermes -p scout config set model.provider custom >/dev/null
    hermes -p scout config set model.base_url "$USE_URL" >/dev/null
    hermes -p scout config set model.default "$USE_MODEL" >/dev/null
  fi
  all_tools_upfront scout
  # Scout reads web pages, and until step 4 gives it a sandbox its shell would be this machine.
  local where
  for where in cli matrix cron; do
    hermes -p scout tools disable --platform "$where" terminal code_execution file >/dev/null ||
      die "couldn't turn off Scout's shell and file tools"
  done
  ok "Scout is set up: paper and browser tools, no shell or file access, cron paused"
  connect_matrix
  reload_hermes

  say "Filing one paper: $KYBER_PAPER"
  if [[ $rc == 0 ]]; then
    ok "already filed: $title"
  else
    hermes_mcp_check scout
    local dir file="$STATE/scout.jsonl"
    dir="$(mktemp -d)"
    echo "   this can take several minutes"
    ask scout kyber "$dir" "$PAPER_TIMEOUT" "File this one paper: $KYBER_PAPER
Open it with browser_navigate, then call add_paper once with its title, url, authors, year, the abstract exactly as published, and one to three tags. Skip citations. Reply with one line: title, link, tags."
    rm -rf "$dir"
    export_session scout "$file"
    title="$(steps paper kyber-scout "$KYBER_PAPER")" || { explain scout "$file"; die "the paper isn't in the store after Scout's run (above)"; }
    ok "filed: $title"
    calls_summary "$file" | sed 's/^/        /'
  fi
  [[ "$MATRIX" == "done" ]] || die "Not done: the paper is filed, but Scout isn't in Matrix yet (see Matrix above)."
  say "Scout done"
  service_active hermes-gateway.service || echo "   Start the Matrix gateway: hermes gateway run"
  echo "   Then write '@scout hello' in #kyber."
}

# ----------------------------------------------------------------------------- one task through Pi

PI_VERSION=1.12.0
PI_TASK=smoke1

need_pi() {
  say "Checking tools"
  have git || die "git not found"
  have python3 || die "python3 not found"
  have cargo || die "cargo not found: install Rust from https://rustup.rs, then re-run"
  need_server
  local pi="${KYBER_PI_BIN:-pi}" node
  node="$(node --version 2>/dev/null || echo v0)"
  # Pi needs Node 22.19 or newer; Ubuntu's own package is far older.
  printf '22.19.0\n%s\n' "${node#v}" | sort -V -C ||
    die "Pi needs Node 22.19 or newer (found $node). Install it from https://nodejs.org (or with nvm), then re-run."
  if ! have "$pi"; then
    warn "Pi isn't installed."
    confirm "Install it with npm into ~/.local (npm install -g --prefix ~/.local @earendil-works/pi-coding-agent@$PI_VERSION)?" ||
      die "Install Pi, then re-run."
    npm install -g --prefix "$HOME/.local" "@earendil-works/pi-coding-agent@$PI_VERSION" || die "npm install failed (above)"
    export PATH="$HOME/.local/bin:$PATH"
    have "$pi" || die "installed, but 'pi' isn't on PATH. Add ~/.local/bin to PATH and re-run."
  fi
  ok "git, node $node, pi"
  if [[ -z "${KYBER_TASK:-}" ]]; then
    say "Building the task runner (a few minutes the first time)"
    cargo build -q --release --locked --manifest-path "$ROOT/pi/runner/Cargo.toml" || die "kyber-task didn't build (above)"
    KYBER_TASK="$ROOT/pi/runner/target/release/kyber-task"
    ok "kyber-task"
  fi
}

# A throwaway repo with one function, no Own zones, so the task needs no code from you.
make_smoke_repo() {
  [[ -d "$1/.git" ]] && return 0
  mkdir -p "$1"
  printf 'def add(a, b):\n    return a + b\n' >"$1/calc.py"
  printf 'import unittest\n\nimport calc\n\n\nclass CalcTests(unittest.TestCase):\n    def test_add(self):\n        self.assertEqual(calc.add(2, 3), 5)\n' >"$1/test_calc.py"
  printf 'version: 1\ndefault: delegate\nzones:\n  own: []\n  delegate: ["**"]\n' >"$1/zones.yaml"
  printf '__pycache__/\n' >"$1/.gitignore"
  git -C "$1" init -q -b main &&
    git -C "$1" add -A &&
    git -C "$1" -c user.name=kyber -c user.email=kyber@localhost commit -q -m "Smoke repo for Pi" ||
    die "couldn't create the smoke repo in $1"
}

task_stage() { python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["stage"])' "$1"; }

cmd_pi() {
  need_pi
  local repo="${KYBER_PI_SMOKE_REPO:-$HOME/kyber/pi-smoke-repo}" tasks="${KYBER_TASKS_DIR:-$HOME/kyber/tasks}"
  local state="$tasks/task-$PI_TASK/state.json" stage marker
  # Pi gets its own settings folder that only knows the local model, so nothing of yours is
  # changed and no task can end up on a cloud model.
  export PI_CODING_AGENT_DIR="$STATE/pi-agent"
  model_target
  steps pi-config "$PI_CODING_AGENT_DIR" "$USE_URL" "$USE_MODEL" "$KYBER_CTX"

  if [[ ! -f "$state" ]]; then
    say "New task"
    make_smoke_repo "$repo"
    "$KYBER_TASK" new "$PI_TASK" "Add double" "Add a function double(n) to calc.py, with a unittest in test_calc.py." \
      --repo "$repo" --test "python3 -m unittest -q" | sed 's/^/   /' || die "couldn't create the task (above)"
  fi

  stage="$(task_stage "$state")"
  if [[ "${1:-}" != again && "$stage" != "done" ]] && "$KYBER_TASK" check "$PI_TASK" >/dev/null 2>&1; then
    "$KYBER_TASK" advance "$PI_TASK" | sed 's/^/   /' || die "couldn't move to the next stage (above)"
    stage="$(task_stage "$state")"
  fi
  if [[ "$stage" == "done" ]]; then
    say "Task done: all five stages passed"
    echo "   Log what went wrong in docs/model-log.md (ICM stage test column)."
    return
  fi

  say "Stage $stage"
  marker="$STATE/pi-$PI_TASK-$stage"
  if [[ "${1:-}" == again || ! -f "$marker" ]]; then
    rm -f "$marker"
    echo "   Pi opens now. When it has finished writing, type /quit to come back here."
    "$KYBER_TASK" pi "$PI_TASK" || die "Pi ended with an error (above). Check the model server: $0 status"
    touch "$marker"
  fi
  if "$KYBER_TASK" check "$PI_TASK" | sed 's/^/   /'; then
    ok "the gate is open. Run '$0 pi' to move on."
  else
    echo "   Your turn: read and edit $tasks/task-$PI_TASK/$stage/out.md,"
    echo "   and tick the gate boxes in $tasks/task-$PI_TASK/$stage/CONTEXT.md."
    echo "   Then run '$0 pi' again. If Pi's output was no good: '$0 pi again'."
  fi
}

# ----------------------------------------------------------------------------- misc

cmd_status() {
  say "Model server"
  if server_up; then ok "$BASE_URL up"; else warn "not running on :$KYBER_PORT"; fi
  if ours; then ok "started by kyber-up (pid $(cat "$PIDFILE"))"; fi
  say "MCP gateway"
  if service_active kyber-mcp-gateway.service; then ok "running as kyber-mcp-gateway.service"
  elif gateway_ours; then ok "started by kyber-up (pid $(cat "$GATEWAY_PID"))"
  else warn "not running"; fi
  say "Hermes"
  if have hermes; then hermes profile list 2>/dev/null | sed 's/^/   /'; else warn "not installed"; fi
  say "Matrix"
  if curl -fsS http://127.0.0.1:8008/health >/dev/null 2>&1; then
    ok "synapse healthy on this machine"; python3 "$ROOT/gateway/kyber_matrix.py" status
  else warn "no homeserver on this machine"; fi
}

cmd_trace() {
  local files=("$@") f
  [[ $# -gt 0 ]] || files=("$STATE"/*.jsonl)
  for f in "${files[@]}"; do
    [[ -s "$f" ]] || die "no saved session at $f; run a step first ($0 desktop)"
    say "$f"
    python3 -I "$ROOT/scripts/smoke_diagnose.py" --trace "$f" | sed 's/^/   /'
  done
}

# What this script started itself, not the services.
stop_manual() {
  if gateway_stop; then ok "stopped the MCP gateway"; fi
  if ours; then kill "$(cat "$PIDFILE")" && rm -f "$PIDFILE" && ok "stopped llama-server"; fi
}

cmd_stop() {
  local unit stopped=""
  for unit in kyber-mcp-gateway.service kyber-llama.service; do
    service_active "$unit" || continue
    systemctl --user stop "$unit" && ok "stopped $unit (it starts again at the next boot)"
    stopped+="$unit "
  done
  local had_ours=""
  if ours; then had_ours=1; fi
  stop_manual
  [[ -n "$had_ours" || "$stopped" == *kyber-llama* ]] || warn "no llama-server started by this script is running"
}

case "${1:-}" in
  desktop) cmd_desktop ;;
  matrix)  cmd_matrix ;;
  status)  cmd_status ;;
  stop)    cmd_stop ;;
  stop-manual) stop_manual ;;
  serve)   cmd_serve ;;
  trace)   shift; cmd_trace "$@" ;;
  mcp)     cmd_mcp ;;
  scout)   shift; cmd_scout "$@" ;;
  pi)      shift; cmd_pi "$@" ;;
  *) sed -n '2,/^set -euo/{/^set -euo/d;p;}' "$0" | sed 's/^# \{0,1\}//'; exit 1 ;;
esac
