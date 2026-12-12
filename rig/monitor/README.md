# Rig monitor (not a bot)

Plain Python, no LLM. One pass = collect → check → alert only on **new, escalated or cleared** problems.

```mermaid
flowchart LR
  smi[nvidia-smi] --> C{checks}
  df[disk usage] --> C
  ep["/v1/models"] --> C
  nvcc[nvcc --version] --> C
  C -- "new / cleared only" --> S[stdout]
  C -. "after step 2" .-> H["hermes send --to matrix"]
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
cp rig/monitor/config.example.toml rig/monitor/config.toml   # edit thresholds, pins, mounts
python3 rig/monitor/kyber_monitor.py --once --dry-run        # print only
python3 rig/monitor/kyber_monitor.py --once                  # exit 0 ok / 1 warn / 2 crit
# every minute via cron:
# * * * * * cd ~/kyber && python3 rig/monitor/kyber_monitor.py --once >/dev/null
python3 -m unittest discover -s rig/monitor/tests            # tests (stdlib only)
```

Not done yet: Matrix delivery (step 2), model preload actions, and automatic HBM rollback. The rollback stays a manual step until the overclock tool is audited.
