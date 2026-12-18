#!/usr/bin/env bash
# Step 2a: generate and start Synapse, then publish it on the tailnet.
# Run on the machine that hosts the gateway (desktop now, rig later).
# Needs: docker compose, tailscale (logged in, MagicDNS + HTTPS certs enabled).
set -euo pipefail
cd "$(dirname "$0")"

FQDN="${KYBER_MATRIX_FQDN:-$(tailscale status --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["Self"]["DNSName"].rstrip("."))')}"
echo "Matrix server name: $FQDN"

if [[ ! -f data/homeserver.yaml ]]; then
  mkdir -p data
  docker run --rm -v "$PWD/data:/data" \
    -e SYNAPSE_SERVER_NAME="$FQDN" -e SYNAPSE_REPORT_STATS=no \
    matrixdotorg/synapse:latest generate
  # Private server: no federation with any other homeserver.
  printf '\n# kyber: private, tailnet-only server\nfederation_domain_whitelist: []\n' >> data/homeserver.yaml
fi

docker compose up -d
for _ in $(seq 30); do
  curl -fsS http://127.0.0.1:8008/health >/dev/null 2>&1 && break
  sleep 1
done
curl -fsS http://127.0.0.1:8008/health && echo " (synapse healthy)"

# HTTPS on the tailnet only (not Funnel), at https://$FQDN/
tailscale serve --bg --https=443 localhost:8008
tailscale serve status
echo "Next: python3 gateway/kyber_matrix.py accounts"
