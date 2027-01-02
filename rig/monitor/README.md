# Rig monitor (not a bot)

Plain checks in Rust, no LLM. One pass = collect → check → alert only on **new, escalated or cleared** problems.

- A reading that moves (temperature, VRAM, disk) sends again only when its level changes. ECC counts send again when they rise.
- A failed alert command is retried on the next pass.
- If a check can't be read (`nvidia-smi` fails, a GPU drops off the bus), its earlier alerts stay open instead of showing as cleared.

```mermaid
flowchart LR
  smi[nvidia-smi] --> C{checks}
  df[disk usage] --> C
  ep["/v1/models"] --> C
  nvcc[nvcc --version] --> C
  C -- "new / cleared only" --> S[stdout]
  C -. "step 2" .-> H["kyber_matrix.py send → kyber-ops room"]
```

| Check | Default | Why |
|---|---|---|
| GPU core temp | warn 80 °C, crit 85 °C | quiet shrouds |
| HBM temp | warn 85 °C, crit 90 °C | HBM overclock soak (rig plan §3) |
| ECC errors | any uncorrected = crit, corrected = warn | first sign the overclock is unstable: roll back |
| PCIe link | width < x16 warn; gen < 3 only under load | DIY SXM2 adapters can drop links (rig plan §4) |
| VRAM | ≥ 97 % warn | |
| Disk free | ≤ 10 % warn, ≤ 5 % crit | model packs are 100+ GB |
| Driver / CUDA pins | mismatch = crit | CUDA 13 dropped Volta |
| Preloaded models | missing from `/v1/models` = warn | heavy-model prefetch |

## Run

```bash
cargo install --path rig/monitor --locked                  # once: puts kyber-monitor in ~/.cargo/bin
cp rig/monitor/config.example.toml rig/monitor/config.toml   # edit thresholds, pins, mounts
kyber-monitor --once --dry-run                             # print only
kyber-monitor --once                                       # exit 0 ok / 1 warn / 2 crit
# every minute: ./scripts/kyber-up.sh service installs a systemd timer. Or cron (cron's PATH lacks ~/.cargo/bin, hence the full path):
# * * * * * cd ~/kyber && ~/.cargo/bin/kyber-monitor --once >/dev/null
cargo test --manifest-path rig/monitor/Cargo.toml            # tests
```

Without `--config` it reads `rig/monitor/config.toml` in the checkout it was installed from.

Matrix delivery: set `alerts.command` in `config.toml` to the commented line (needs [step 2](../../gateway/README.md)).

Not done yet: model preload actions, and automatic HBM rollback. The rollback stays a manual step until the overclock tool is audited.
