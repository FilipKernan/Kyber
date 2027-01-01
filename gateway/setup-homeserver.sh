#!/usr/bin/env bash
# Step 2a: generate and start Synapse, then publish it on the tailnet.
# Run on the machine that hosts the gateway (desktop now, rig later).
# Needs: docker compose, tailscale (logged in, MagicDNS + HTTPS certs enabled).
set -euo pipefail
cd "$(dirname "$0")"

FQDN="${KYBER_MATRIX_FQDN:-$(tailscale status --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["Self"]["DNSName"].rstrip("."))')}"
echo "Matrix server name: $FQDN"

# Synapse runs as you, so you can edit its config and read its keys. compose.yaml reads .env.
uid="$(id -u)"
gid="$(id -g)"
printf 'KYBER_UID=%s\nKYBER_GID=%s\n' "$uid" "$gid" >.env
mkdir -p data
# Earlier versions of this script left data/ owned by the image's own user (991). Give it back.
if [[ -n "$(find data ! -user "$uid" -print -quit 2>/dev/null)" ]]; then
  docker run --rm -v "$PWD/data:/data" --entrypoint chown matrixdotorg/synapse:latest -R "$uid:$gid" /data
fi

if [[ ! -f data/homeserver.yaml ]]; then
  docker run --rm -v "$PWD/data:/data" -e "UID=$uid" -e "GID=$gid" \
    -e SYNAPSE_SERVER_NAME="$FQDN" -e SYNAPSE_REPORT_STATS=no \
    matrixdotorg/synapse:latest generate
fi

# Checked on every run: a run that died after `generate` leaves the file without it.
if ! grep -q '^federation_domain_whitelist' data/homeserver.yaml; then
  # Private server: no federation with any other homeserver.
  printf '\n# kyber: private, tailnet-only server\nfederation_domain_whitelist: []\n' >>data/homeserver.yaml
fi
if ! grep -q '^rc_invites:' data/homeserver.yaml; then
  # `rooms` invites every bot into #kyber in one call; the default limit is 10.
  cat >>data/homeserver.yaml <<'YAML'

rc_invites:
  per_room:
    per_second: 1
    burst_count: 100
  per_issuer:
    per_second: 1
    burst_count: 100
YAML
fi

if ! grep -q '^public_baseurl:' data/homeserver.yaml; then
  # Without it Synapse answers /.well-known/matrix/client with 404, which phone apps report.
  printf '\npublic_baseurl: "https://%s/"\n' "$FQDN" >>data/homeserver.yaml
fi

# Recreated every time, so Synapse reads the settings even if an earlier run stopped halfway.
docker compose up -d --force-recreate
for _ in $(seq 120); do
  curl -fsS http://127.0.0.1:8008/health >/dev/null 2>&1 && break
  sleep 1
done
curl -fsS http://127.0.0.1:8008/health || {
  echo "Synapse isn't answering on :8008; see: docker logs kyber-synapse" >&2
  exit 1
}
echo " (synapse healthy)"

# HTTPS on the tailnet only (not Funnel), at https://$FQDN/
tailscale serve --bg --https=443 localhost:8008
tailscale serve status
echo "Next: python3 gateway/kyber_matrix.py accounts"
