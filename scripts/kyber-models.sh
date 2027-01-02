#!/usr/bin/env bash
# kyber-models: Hermes, Pi and the bots use three fixed model names; models/roster.yaml says
# which engine is behind each. Run this on the machine that runs the model server.
#
#   ./scripts/kyber-models.sh            set up: start the proxy, point Hermes and Pi at it, check
#   ./scripts/kyber-models.sh check      do the names answer, and do the profiles use them
#   ./scripts/kyber-models.sh stop       stop the proxy
#   ./scripts/kyber-models.sh setup --profile NAME    also switch that Hermes profile
#
# Safe to re-run. Run it again after editing roster.yaml, and after a reboot unless the proxy
# is a service (kyber-up.sh service). The logic is in models/ (Rust), where it has tests.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# Finds cargo, or installs a pinned one for Kyber only.
found="$(python3 "$ROOT/scripts/kyber_deps.py" ensure cargo)" || exit 1
eval "$found"
[[ $# -gt 0 ]] || set -- setup

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/models/target}"
cargo build -q --release --locked --manifest-path "$ROOT/models/Cargo.toml"
exec "$CARGO_TARGET_DIR/release/kyber-models" "$@"
