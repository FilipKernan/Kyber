# Step 3 — MCP gateway (not started)

One gateway holds every credential; each bot gets an endpoint that exposes only its allowed tools.
First servers: Playwright MCP, SurfSense, task board. Gateway choice is [open choice 3](../docs/open-choices.md#3-mcp-gateway-metamcp-vs-docker-mcp-gateway).
Hermes connects to MCP servers through `mcp_servers:` in each profile's `config.yaml`.
