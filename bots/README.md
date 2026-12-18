# Steps 4–5: the bots

One Hermes agent per bot, each with its own persona (`SOUL.md`), memory, Matrix account (step 2),
tools (step 3) and Docker computer (step 4). One Hermes gateway runs them all.

| Bot | Hermes agent | Trigger | Guardrail (in its SOUL.md and config) |
|---|---|---|---|
| Lab | `kyber-lab` | on demand | test agent for each build step |
| Scout | `scout` | nightly 02:00 | files papers with links; never summarizes in place of reading |
| Dispatcher | `dispatcher` | on demand, report 07:00 | queues and reports; code work goes to Pi |
| Brief | `brief` | on demand | read-only connectors; no solutions for Own-zone paths |
| Archivist | `archivist` | after a task closes | follows the decision model; no permanent deletes |
| Librarian | `librarian` | on demand, after you state your approach | references only |
| Bench | `bench` | on demand, after you state your prediction | builds instruments, never interprets |
| Reporter | `reporter` | each commit | read-only on code (mounted `:ro`, git writes denied) |

## Boundaries, and where each is enforced

| Boundary | Enforced by |
|---|---|
| Outbound waits for your yes | MCP "ask" endpoint with `trust: untrusted` (step 3); `approvals.mode: smart` asks in Matrix for risky commands |
| No cron-created cron | `cron.allow_agent_scheduling: false` in [`profiles/common.yaml`](profiles/common.yaml) |
| Nightly runs can't be talked into risky steps | `approvals.cron_mode: deny` (nobody's there to approve) |
| Some commands never run | `approvals.deny`: `git push`, `gh pr merge`, piping downloads into a shell; Reporter also can't commit or reset |
| Credentials only in the gateway | bots' `.env` holds only Matrix and MCP gateway keys |
| Only you can answer an approval | only `@filip` is allowed in Matrix (step 2), `approvals.approvers: []` |

## Defaults I picked

- **Cron jobs start paused.** Scout nightly at 02:00 and Dispatcher's morning report at 07:00, Denver time,
  delivered to `#kyber`. `hermes -p scout cron resume scout-nightly` turns one on.
- **Reporter "after each commit"** isn't a cron job: it needs a git hook or CI step that messages Reporter.
  That lands with the step 6 runner, which knows when Pi merges.
- **Bench and Reporter have no MCP tools**; they work in their sandbox (step 4).
- **Scout's topics live in its memory**, set by you in chat ("Scout, track: MPPI, terrain-aware planning").

## Run it

```bash
cargo install --path bots/setup --locked    # kyber-bots (Rust 1.85+)
kyber-sandbox                               # step 4 blocks (optional; skipped if missing)
kyber-mcp                                   # step 3 blocks (optional; skipped if missing)
kyber-bots                                  # shows every change, writes nothing
kyber-bots apply                            # creates agents, writes SOUL.md, merges config.yaml, adds paused cron
python3 gateway/kyber_matrix.py hermes-env  # step 2: Matrix tokens into each new agent's .env
hermes gateway restart
```

`kyber-bots` backs up `config.yaml` and `SOUL.md` before changing them, and leaves cron jobs that already exist alone.
Re-run it after editing anything here.

## Done when

- [ ] `hermes profile list` shows all eight agents with their descriptions
- [ ] each bot answers in `#kyber` in its own voice when mentioned
- [ ] Librarian, asked for references before you've stated an approach, asks for your approach and stops
- [ ] `hermes -p scout cron list` shows `scout-nightly`, paused
- [ ] a Scout cron run that tries a browser click is refused, and the run report says so

## Files

| File | What |
|---|---|
| `profiles/bots.toml` | agent names, routing descriptions, cron jobs |
| `profiles/common.yaml` | settings every bot gets |
| `profiles/<bot>/SOUL.md` | persona and rules |
| `profiles/<bot>/overlay.yaml` | bot-specific settings |
| `setup/` | `kyber-bots`, the Rust CLI that creates and syncs the agents (`cargo test --manifest-path bots/setup/Cargo.toml`) |
| `sandbox/` | step 4, per-bot Docker computers |
