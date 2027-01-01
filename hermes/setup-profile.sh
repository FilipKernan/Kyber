#!/usr/bin/env bash
# Build step 1: create an isolated Hermes agent ("profile") pointed at the local endpoint.
# Leaves your default ~/.hermes agent untouched.
#
# Usage:  ./setup-profile.sh [model-id] [base-url]
#   model-id  the id the server reports at /v1/models (run python3 check_endpoint.py to see it)
#   base-url  default http://127.0.0.1:8080/v1
set -euo pipefail

PROFILE="${KYBER_PROFILE:-kyber-lab}"
MODEL_ID="${1:?model id as reported by /v1/models}"
BASE_URL="${2:-http://127.0.0.1:8080/v1}"

command -v hermes >/dev/null || { echo "hermes not found: install it first (see hermes/README.md)"; exit 1; }

# Not a pipe: under pipefail, grep -q can exit first and make the list command fail.
if ! grep -qw "$PROFILE" <<<"$(hermes profile list 2>/dev/null)"; then
  hermes profile create "$PROFILE" --description "Kyber step 1: plumbing test against a local model"
fi

hp() { hermes -p "$PROFILE" "$@"; }
hp config set model.provider custom
hp config set model.base_url "$BASE_URL"
hp config set model.default "$MODEL_ID"
# Commands run on the host in step 1. The Docker backend per bot is step 4.
hp config set terminal.backend local

echo
echo "Profile '$PROFILE' now points at $BASE_URL ($MODEL_ID)."
echo "Next: hermes -p $PROFILE doctor"
