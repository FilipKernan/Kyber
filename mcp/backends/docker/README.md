# Docker MCP Gateway backend

`kyber-mcp --config mcp/tools.toml --out mcp/out --backend docker` writes everything into `mcp/out/docker/`:

- `servers/<name>.yaml`: each upstream server as a `type: remote` entry pointing at its `127.0.0.1` port
- `setup.sh`: one profile per endpoint (`kyber-<bot>`, `kyber-<bot>-ask`), every tool off, then the allowed ones on
- `run.sh`: one `docker mcp gateway run --profile … --transport streaming` per endpoint, each on its own
  port with its own `MCP_GATEWAY_AUTH_TOKEN` from `kyber-mcp keys`

Facts this relies on (from the gateway's docs, read 2026-12-12):

- Works without Docker Desktop: `DOCKER_MCP_IN_CONTAINER=1`, and `docker mcp feature enable profiles`.
- Secrets come from a plain `.env` with `--secrets ./secrets.env` (Desktop's secret store isn't needed).
- HTTP transports check `MCP_GATEWAY_AUTH_TOKEN`.

Found by running plugin v0.44.3 (2027-01-01); the generated scripts handle each:

- `file://` server entries must sit under `~/.docker/mcp/catalogs/`.
- `profile create` needs `--id`, or `kyber-lab` becomes `kyber_lab`.
- With `--profile`, `--secrets` is only accepted as `docker-desktop:<file>`.
- Plain-HTTP remote servers need `DOCKER_MCP_ALLOW_INSECURE_REMOTE_URLS=1`.
- The `dynamic-tools` feature is on by default and adds tools that install servers; `setup.sh` turns it off.

Compared with MetaMCP: each endpoint has its own token, so a bot's key opens only its own
endpoints. There's no web UI and no database; changing tools means re-running `setup.sh`.
