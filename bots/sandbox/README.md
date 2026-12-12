# Step 4: a persistent computer per bot

Each bot gets its own long-lived Docker container through Hermes' Docker terminal
backend. Its `/workspace` and `/root` survive restarts; installed packages stay.
[`sandboxes.toml`](sandboxes.toml) says what each bot's container looks like, and
`render.py` turns it into the `terminal:` block for that bot's `config.yaml`.

## Defaults I picked

| Bot | Image | Network | CPU / RAM | Mounts |
|---|---|---|---|---|
| lab | Hermes sandbox | on | 2 / 4 GB | none |
| scout | Hermes sandbox | on (PDF downloads) | 1 / 2 GB | none |
| dispatcher, archivist | Hermes sandbox | **off** | 1 / 1 GB | none |
| brief, librarian | Hermes sandbox | **off** | 1 / 2 GB | none |
| bench | `kyber/bench-sandbox:jazzy` (ROS 2 Jazzy, rosbag2 MCAP, Foxglove bridge, matplotlib) | **off** | 8 / 16 GB | rosbags read-only, `bench-out` read-write |
| reporter | `kyber/reporter-sandbox` (Python, matplotlib, `evo` for trajectories) | **off** | 4 / 8 GB | repos **read-only**, `reports` read-write |

Why these:

- **Network off by default.** Tools come through the MCP gateway (step 3), which runs on the host, so a
  bot's shell doesn't need the internet. Only lab and scout have it.
- **Reporter reads code, can't change it.** The repo folder is mounted `:ro`, which enforces "read-only on code".
- **Bench never touches the original bags.** Bags are `:ro`; everything it makes lands in `bench-out`.
- **GPU off.** `gpu = true` for Bench adds `--gpus=all` once the GPU can be shared with the model.
- **Hardening kept.** Hermes runs containers with all capabilities dropped and `no-new-privileges`;
  `render.py` refuses `--privileged`, `--cap-add`, `--user`, `--network`, `--pid` and `--ipc=host`.
- **Host folders** are in `[paths]`: `~/kyber/data/rosbags`, `~/kyber/bench-out`, `~/kyber/reports`, `~/code`. Change them there.

## Run it

```bash
bots/sandbox/build-images.sh                 # Bench and Reporter images
python3 bots/sandbox/render.py --mkdirs      # out/<bot>.yaml, and the host folders
# paste out/<bot>.yaml into that bot's config.yaml (step 5 does this for you)
```

## Done when

- [ ] each bot's first terminal call starts a container labelled with its agent name (`docker ps --filter label=hermes-profile`)
- [ ] a file written in scout's `/workspace` is still there after `hermes gateway restart`
- [ ] in reporter's shell, `touch /repos/x` fails; in dispatcher's shell, `curl https://example.com` fails
- [ ] bench can `ros2 bag info /data/rosbags/<bag>` and write a plot to `/workspace/out`

## Verify on first run

The two Dockerfiles weren't built here (no access to the ROS package server from this machine).
`python3 -m unittest discover -s bots/sandbox/tests` passes.

Docs: Hermes configuration, "Docker backend" section (`terminal.*` keys), in the
[Hermes Agent repo](https://github.com/NousResearch/hermes-agent).
