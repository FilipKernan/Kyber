# Step 2 — Matrix + Tailscale gateway

Your phone and desktop reach the bots through a private Matrix homeserver that only your tailnet can see. Chat app [decided 2026-12-12](../docs/open-choices.md#1-chat-matrix-vs-signal-decided-matrix): Matrix.

```mermaid
flowchart LR
  phone(["Element on phone / desktop"]) -- "HTTPS, tailnet only" --> TS["tailscale serve :443"]
  TS --> SY["Synapse<br/>127.0.0.1:8008"]
  SY <--> HG["Hermes gateway<br/>(one process, all agents)"]
  HG --- A1["@lab"] & A2["@scout"] & A3["@dispatcher"] & A4["… one account per bot"]
  MON["rig monitor"] -- "m.notice" --> OPS[("#kyber-ops")]
  SY --- OPS & KY[("#kyber")]
```

## Defaults I picked

| Choice | Default | Why / how to change |
|---|---|---|
| Homeserver | **Synapse** (`matrixdotorg/synapse`), SQLite | Reference server, the one Hermes' docs use. SQLite is fine for ~10 accounts; move to Postgres if it ever feels slow. |
| Reachability | `tailscale serve --bg --https=443 localhost:8008` | HTTPS cert from Tailscale, tailnet only. Not Funnel, so nothing is on the public internet. |
| Federation | Off (`federation_domain_whitelist: []`) | Synapse's documented way to disable federation. |
| Server name | The host's MagicDNS name, e.g. `kyber-rig.tailXXXX.ts.net` | Override with `KYBER_MATRIX_FQDN`. **Can't be changed later** without a new server, so run step 2 on the machine that will host it long-term, or accept a rebuild when the rig arrives. |
| Accounts | One per bot + `@monitor` + `@lab` + you | A multiplexed Hermes gateway refuses two agents with the same bot token. |
| Who can talk to bots | Only `@filip` (`MATRIX_ALLOWED_USERS`) | Plus `MATRIX_ALLOWED_ROOMS` = `#kyber`; DMs are always allowed for allowed users. |
| Rooms | `#kyber` (bots' home room, cron output lands here), `#kyber-ops` (rig alerts), one direct chat per bot | Bots need an @mention in `#kyber`, not in a direct chat. |
| Whose bot | `filip` | An `owner` on a bot in `accounts.toml` gives its direct chat, and the right to talk to it, to another human account. |
| E2EE | Off, also in direct chats | Traffic is already WireGuard + TLS and never leaves your tailnet, and the server holding the messages is the machine holding the bots' keys and logs. Turning it on means a crypto store and a device to verify for every bot (`hermes pm install --extra matrix-e2ee`, `MATRIX_E2EE_MODE=required`), and `kyber-route harvest` couldn't read the direct chats. |
| Approvals | Hermes default: reactions in Matrix, bound to the requester | Dangerous commands and untrusted-MCP writes ask you with a reaction prompt. |
| Tokens | `~/.config/kyber/matrix/*.json`, mode 600 | Never in the repo. Bot passwords are random and not kept; the token is the credential. |

## Run it

```bash
# On Python < 3.11 (e.g. Ubuntu 22.04) a pinned tomli is fetched into ~/.local/state/kyber on first use.

# 1. Homeserver + tailnet HTTPS (needs docker compose and tailscale with HTTPS certs on)
gateway/setup-homeserver.sh

# 2. Accounts (asks for your own password once) and rooms. `rooms` joins every bot to #kyber with the
#    bot's own token (Hermes ignores invites from anyone but you) and makes your direct chat with each
#    bot whose Hermes agent exists. Rerun it after adding agents, or to repair a room.
python3 gateway/kyber_matrix.py accounts
python3 gateway/kyber_matrix.py rooms
python3 gateway/kyber_matrix.py status

# 3. Wire tokens into each Hermes agent that exists (kyber-lab from step 1 now; bots after step 5)
python3 gateway/kyber_matrix.py hermes-env

# 4. Start the one Hermes gateway (it serves every agent under ~/.hermes/profiles)
hermes gateway run            # foreground first; then: hermes gateway install && hermes gateway start
```

Then in Element (phone or desktop): homeserver `https://<your MagicDNS name>`, sign in as `filip`, accept the two room invites, and write `@lab hello` in `#kyber`. Your direct chat with `@lab` is already under People; no mention needed there.

**Use the direct chats `rooms` made.** Element encrypts the ones it makes itself, and the bots (E2EE off) can't read those. If you started one before, leave it in Element, or Element may keep opening it when you message the bot. If you leave a bot's chat by mistake, rerun `rooms` to get a new one.

## Done when

- [ ] `python3 gateway/kyber_matrix.py check` passes
- [ ] `curl https://<MagicDNS name>/_matrix/client/versions` works from your phone's tailnet, not from outside it
- [ ] `@lab hello` in `#kyber` gets an answer from the step 1 local model
- [ ] `hello` in your direct chat with `@lab` gets an answer
- [ ] A message from any account other than `@filip` gets no answer
- [ ] `echo test | python3 gateway/kyber_matrix.py send` shows a notice in `#kyber-ops`, and no bot replies to it
- [ ] Rig monitor: `alerts.command` set in `rig/monitor/config.toml` and one forced alert arrives

## Files

| File | What |
|---|---|
| `compose.yaml` | Synapse, bound to 127.0.0.1 |
| `setup-homeserver.sh` | generate config, disable federation, start, `tailscale serve` |
| `accounts.toml` | account list and which Hermes agent each token goes to |
| `kyber_matrix.py` | `accounts`, `rooms`, `hermes-env`, `send`, `status` (stdlib only) |
| `tests/` | offline tests against a fake Synapse: `python3 -m unittest discover -s gateway/tests` |

Hermes Matrix reference: [docs](https://github.com/NousResearch/hermes-agent/blob/main/apps/docs/content/en/user-guide/messaging/matrix.md) · many agents on one gateway: [docs](https://github.com/NousResearch/hermes-agent/blob/main/apps/docs/content/en/user-guide/multi-profile-gateways.md).

## Another person

Someone else in the house can use the same rig without either of you seeing the other's chats or files.
Only the model server is shared.

```bash
./scripts/kyber-add-user.sh rachel          # they type their own password when asked
./scripts/kyber-add-user.sh rachel verify   # check the separation again, any time
```

Run it as yourself, on the machine with Synapse, after step 2 and with the model server up on `:8080`
(`KYBER_PORT` to change it). It asks for sudo, is safe to re-run, and works the same for a third person.

| They get their own | How |
|---|---|
| Linux user | no sudo or docker group, no login password; both home folders become mode 700 |
| Hermes agent, memory and gateway process | in their `~/.hermes`, running as them |
| Matrix login and bot | `@rachel`, `@rachel-bot`; neither is a server admin |
| Room | `Rachel's Kyber`, just the two of them, no @mention needed |

Their bot obeys only them and yours obey only you. Your accounts, rooms and agents aren't changed.

**What this doesn't cover**

- **Whoever runs the machine sees everything.** With sudo you can read their files, and your `@filip`
  Matrix account is the server admin, which can read their room through Synapse's admin API. Their chats
  aren't encrypted.
- **Step 3 services have no login.** SurfSense (`:4929`), the papers server (`:8940`) and Playwright
  (`:8931`) listen on `127.0.0.1`, so once they run, their agent can reach your papers and your browser
  session. `verify` warns about each one that is up.
- **One model slot.** llama-server runs `-np 1`, so the two of you queue.
- Files you keep outside your home folder keep their own permissions.
- Their bot has no MCP tools, paper store, task board, sandbox or cron jobs.
- Their phone needs to reach this machine on your tailnet (a Tailscale invite or a shared device).
