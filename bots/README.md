# Steps 4–5: the bots

One Hermes agent per bot, each with its own persona (`SOUL.md`), memory, Matrix account (step 2),
tools (step 3) and Docker computer (step 4). One Hermes gateway runs them all.

| Bot | Hermes agents | Trigger | Guardrail (in its SOUL.md and config) |
|---|---|---|---|
| Lab | `kyber-lab` | on demand | test agent: checks each setup step before the real bots use it |
| Scout | `scout` | nightly 02:00 | files papers with links, citations, code and visuals; never summarizes in place of reading |
| Dispatcher | `dispatcher` | on demand, report 07:00 | queues and reports; code work goes to Pi |
| Brief | `brief` | on demand | read-only connectors; no solutions for Own-zone paths |
| Archivist | `archivist` | after a task closes | compressed, greppable archive with a data DAG; no deletes |
| Librarian | `librarian` | on demand, after you state your approach | references only; visual examples and contradictions first |
| Critic | `critic`, `critic-2` | on demand, after you name what to attack | a failure counts only with a test and a visual; never fixes |
| Bench | `bench`, `bench-2` | on demand, after you state your prediction | builds instruments, never interprets; may add low-overhead recording |
| Reporter | `reporter` | on demand, nightly 03:00 | visual reports on anything, as scripts or HTML/SVG pages; commits only to its own branch |

## Boundaries, and where each is enforced

| Boundary | Enforced by |
|---|---|
| Outbound waits for your yes | MCP "ask" endpoint with `trust: untrusted` (step 3); `approvals.mode: smart` asks in Matrix for risky commands |
| No cron-created cron | `cron.allow_agent_scheduling: false` in [`profiles/common.yaml`](profiles/common.yaml) |
| Nightly runs can't be talked into risky steps | `approvals.cron_mode: deny` (nobody's there to approve) |
| Some commands never run | `approvals.deny`: `git push`, `gh pr merge`, piping downloads into a shell; Reporter and Critic also can't reset or rebase |
| Bots never touch your working trees | `/repos` is mounted read-only (step 4); bots commit in their own clone, on a branch they start per run, nightly runs included ([`profiles/RULES.md`](profiles/RULES.md)); you fetch the branch |
| Credentials only in the gateway | bots' `.env` holds only Matrix and MCP gateway keys |
| Only you can answer an approval | only `@filip` is allowed in Matrix (step 2), `approvals.approvers: []` |

## Defaults I picked

- **Cron jobs start paused.** Scout nightly at 02:00 and Dispatcher's morning report at 07:00, Denver time,
  delivered to `#kyber`. `hermes -p scout cron resume scout-nightly` turns one on.
- **Reporter's nightly** at 03:00 builds the reports you queued during the day, on a fresh
  `reporter/nightly-<date>` branch. Ask for one any time in `#kyber` too.
- **Bench, Critic and Reporter have no MCP tools**; they work in their sandbox (step 4).
- **Bench and Critic run as two agents each** (`instances = 2` in `bots.toml`), so a second run can start
  while the first is busy or holds a different context. Change the number, add a Matrix account per new
  agent in `gateway/accounts.toml`, and re-run setup.
- **Scout's topics live in its memory**, set by you in chat ("Scout, track: MPPI, terrain-aware planning").

## Run it

```bash
cargo install --path bots/setup --locked    # kyber-bots (Rust 1.85+)
kyber-sandbox                               # step 4 blocks (optional; skipped if missing)
kyber-mcp                                   # step 3 blocks (optional; skipped if missing)
kyber-bots                                  # shows every change, writes nothing
kyber-bots apply                            # creates agents, writes SOUL.md, merges config.yaml, adds paused cron
python3 gateway/kyber_matrix.py rooms       # step 2: your direct chat with each new agent
python3 gateway/kyber_matrix.py hermes-env  # step 2: Matrix tokens into each new agent's .env
hermes gateway restart
```

`kyber-bots` backs up `config.yaml` and `SOUL.md` before changing them, and leaves cron jobs that already exist alone.
Each agent's `SOUL.md` is its bot's own, then the shared [`profiles/RULES.md`](profiles/RULES.md) (build once at
the end, one branch per run, output under its own name, show results as visuals), then its agent name.
It also notes any agent without a Matrix account in `gateway/accounts.toml`. Re-run it after editing anything here.

## Done when

- [ ] `hermes profile list` shows all eleven agents (nine bots; Bench and Critic twice) with their descriptions
- [ ] each bot answers in `#kyber` in its own voice when mentioned
- [ ] Librarian, asked for references before you've stated an approach, asks for your approach and stops
- [ ] `hermes -p scout cron list` shows `scout-nightly`, paused; `bench-2` and `critic-2` have no cron jobs
- [ ] Critic, asked to attack something, reports each failure with a rerun command and a visual
- [ ] Reporter's nightly commits on a new `reporter/nightly-<date>` branch in its clone, and `git push` is refused
- [ ] a Scout cron run that tries a browser click is refused, and the run report says so

## Files

| File | What |
|---|---|
| `profiles/bots.toml` | agent names, routing descriptions, cron jobs |
| `profiles/common.yaml` | settings every bot gets |
| `profiles/RULES.md` | rules every bot gets, appended to its `SOUL.md` |
| `profiles/<bot>/SOUL.md` | persona and rules |
| `profiles/<bot>/overlay.yaml` | bot-specific settings |
| `setup/` | `kyber-bots`, the Rust CLI that creates and syncs the agents (`cargo test --manifest-path bots/setup/Cargo.toml`) |
| `sandbox/` | step 4, per-bot Docker computers |
