#!/usr/bin/env bash
# Install MetaMCP for Kyber: clone, fill .env with fresh secrets, add Kyber's override, start.
#   mcp/backends/metamcp/setup.sh [install-dir]     (default ~/kyber-metamcp)
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
DIR="${1:-$HOME/kyber-metamcp}"

docker network inspect kyber-mcp >/dev/null 2>&1 || {
  echo "Start the upstream servers first: docker compose -f mcp/compose.yaml up -d --build" >&2; exit 1; }

[ -d "$DIR/.git" ] || git clone --depth 1 https://github.com/metatool-ai/metamcp.git "$DIR"
cd "$DIR"
if [ ! -f .env ]; then
  cp example.env .env
  pw="$(python3 -c 'import secrets;print(secrets.token_urlsafe(24))')"
  auth="$(python3 -c 'import secrets;print(secrets.token_urlsafe(48))')"
  sed -i "s|^POSTGRES_PASSWORD=.*|POSTGRES_PASSWORD=$pw|; s|^BETTER_AUTH_SECRET=.*|BETTER_AUTH_SECRET=$auth|" .env
  chmod 600 .env
fi
cp "$HERE/compose.override.yaml" compose.override.yaml
docker compose -f docker-compose.yml -f compose.override.yaml up -d
echo "MetaMCP: http://127.0.0.1:12008  (make your account, then follow mcp/out/metamcp/SETUP.md)"
