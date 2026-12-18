# Step 4: a persistent computer per bot

Each bot gets its own long-lived Docker container through Hermes' Docker terminal
backend. Its `/workspace` and `/root` survive restarts; installed packages stay.
[`sandboxes.toml`](sandboxes.toml) says what each bot's container looks like, and
`kyber-sandbox` (a small Rust CLI in this folder) turns it into the `terminal:` block for that bot's `config.yaml`.
It checks the whole file first, so a typo'd table name or a bad mount stops it before anything is written.

## Defaults I picked

| Bot | Image | Network | CPU / RAM | Mounts |
|---|---|---|---|---|
| lab | Hermes sandbox | on | 2 / 4 GB | none |
| scout | Hermes sandbox | on (PDF downloads) | 1 / 2 GB | none |
| dispatcher | Hermes sandbox | **off** | 1 / 1 GB | none |
| archivist | `kyber/reporter-sandbox` (has zstd, ripgrep) | **off** | 2 / 2 GB | tasks read-only, `archive` read-write |
| brief, librarian | Hermes sandbox | **off** | 1 / 2 GB | none |
| bench | `kyber/bench-sandbox:lyrical` (ROS 2 Lyrical, the newest LTS, on Ubuntu 26.04; rosbag2 MCAP, Foxglove bridge, colcon, matplotlib) | **off** | 8 / 16 GB | rosbags and repos read-only, `bench-out` read-write |
| critic | same image as bench | **off** | 8 / 16 GB | rosbags and repos read-only, `critic-out` read-write |
| reporter | `kyber/reporter-sandbox` (Ubuntu 26.04 LTS, Python, matplotlib, `evo` for trajectories) | **off** | 4 / 8 GB | repos **read-only**, `reports` read-write |

Why these:

- **Network off by default.** Tools come through the MCP gateway (step 3), which runs on the host, so a
  bot's shell doesn't need the internet. Only lab and scout have it.
- **Bots read your code, never change it.** The repo folder is mounted `:ro` for Bench, Critic and Reporter.
  When they commit, it's in their own clone inside their output folder, on a branch they start; you
  `git fetch ~/kyber/<bot>-out/git/<repo> <branch>` to look at it.
- **Bench never touches the original bags.** Bags are `:ro`; everything it makes lands in `bench-out`.
- **GPU off.** `gpu = true` for Bench adds `--gpus=all` once the GPU can be shared with the model.
- **Hardening kept.** Hermes runs containers with all capabilities dropped and `no-new-privileges`.
  `kyber-sandbox` adds the checks below on top.
- **Host folders** are in `[paths]`: `~/kyber/data/rosbags`, `~/kyber/bench-out`, `~/kyber/critic-out`, `~/kyber/reports`, `~/kyber/tasks`, `~/kyber/archive`, `~/code`. Change them there.
- **Second instances** (`bench-2`, `critic-2` in step 5) get their own container with the same mounts as
  their bot; each writes under its own agent name inside the output folder.

## Hardening

`kyber-sandbox` refuses to write anything if one bot breaks a rule.

**Escaping the container**

| Rule | Stops |
|---|---|
| `backend` must be `docker`; `docker_mount_cwd_to_workspace` must stay off | commands running on the host, or the folder Hermes starts in showing up inside |
| Only known Hermes keys pass through | a typo'd or new key changing the sandbox unnoticed |
| `docker_extra_args` takes only `--shm-size=...`, as one item | `--privileged`, `--cap-add`, `--security-opt`, `--device`, `-v`, `--net=host`, `--userns=host` and every other flag, including a value split into the next item |
| No raw `docker_volumes`; folders only through `mounts` and `[paths]` | mounting anything that skips the checks below |
| No host folder that is, holds or sits inside `~`, `~/.ssh`, `~/.hermes`, `~/.config`, `~/.pi`, `~/.docker`, cloud credentials, `/etc`, `/run`, `/proc`, `/sys`, `/dev`, `/usr` or the Docker socket; symlinks resolved first | reading keys, or writing another agent's `SOUL.md` and config in `~/.hermes` |
| No mount over `/`, `/root`, `/workspace`, `/etc`, `/usr` and other system folders, and no `..` | replacing the container's own tools or Hermes' persistent folders |
| `container_cpu` and `container_memory` must be set; `--pids-limit` on every container (512, or `pids_limit`) | one bot starving the others or the model server |

**One bot reaching another**

| Rule | Stops |
|---|---|
| Mounts are read-only unless they say `:rw` | write access nobody meant to give |
| A host folder one bot can write can't be mounted by any other bot, even read-only, and nested folders count | one bot planting files or instructions that another bot reads or runs |
| `docker_forward_env` refuses names with KEY, TOKEN, SECRET, PASS, AUTH, COOKIE, SESSION, CREDENTIAL or PRIVATE | API keys and Matrix tokens ending up in a shell that runs model-written commands |
| `gpu` can be an index (`gpu = 1` gives `--gpus=device=1`) | a bench run sharing the card that holds the model |

It also prints notes for images not pinned by digest and for bots with network access.

**On the Docker host (once, by hand).** These are daemon settings, so `kyber-sandbox` can't set them:

- `"icc": false` in `/etc/docker/daemon.json`, so containers on the default bridge (lab, scout) can't reach each other.
- `"userns-remap": "default"` (or rootless Docker), so root in a container isn't root on files it writes to the host.
- Keep host services that bots don't need (Synapse, llama-server, the MCP gateway) bound to `127.0.0.1`. A container on the bridge can reach anything bound to `0.0.0.0`.
- After `docker build`, pin each image by digest in `sandboxes.toml` (`image@sha256:...`).

## Run it

```bash
bots/sandbox/build-images.sh                 # Bench/Critic and Reporter/Archivist images
cargo install --path bots/sandbox --locked   # kyber-sandbox (Rust 1.88+)
kyber-sandbox --config bots/sandbox/sandboxes.toml --out bots/sandbox/out --mkdirs
#   out/<bot>.yaml, and the host folders
#   (or: cargo run --manifest-path bots/sandbox/Cargo.toml -- --mkdirs)
# paste out/<bot>.yaml into that bot's config.yaml (step 5 does this for you)
```

## Done when

- [ ] each bot's first terminal call starts a container labelled with its agent name (`docker ps --filter label=hermes-profile`)
- [ ] a file written in scout's `/workspace` is still there after `hermes gateway restart`
- [ ] in reporter's shell, `touch /repos/x` fails; in dispatcher's shell, `curl https://example.com` fails
- [ ] bench can `ros2 bag info /data/rosbags/<bag>` and write a plot to `/workspace/out`
- [ ] in critic's shell, `git clone /repos/<repo> /workspace/out/git/<repo>` works and `touch /repos/x` fails
- [ ] in archivist's shell, `zstd` and `rg` run, and `touch /tasks/x` fails
- [ ] in any bot's shell, `ls /var/run/docker.sock ~/.hermes` finds nothing, and `cat /proc/1/status | grep CapEff` shows all zeros
- [ ] `docker inspect <container> --format '{{.HostConfig.PidsLimit}}'` shows the limit
- [ ] from scout's shell, lab's container IP doesn't answer (`icc` off)

## Verify on first run

The two Dockerfiles weren't built here (no access to the ROS package server from this machine). Check that Lyrical has `foxglove-bridge` and `rosbag2-storage-mcap` packages; if one is missing, drop it from the bench Dockerfile or build with `--build-arg ROS_DISTRO=jazzy` until it ships.
`cargo test --manifest-path bots/sandbox/Cargo.toml` passes (7 tests, including each refused case above).

Docs: Hermes configuration, "Docker backend" section (`terminal.*` keys), in the
[Hermes Agent repo](https://github.com/NousResearch/hermes-agent).
