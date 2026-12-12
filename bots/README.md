# Steps 4–5 — Bots (not started)

One Hermes agent (profile) per bot: `SOUL.md` persona, skills, `MEMORY.md`, allowed tools, Docker terminal backend with a persistent volume.
Planned layout: `bots/<name>/SOUL.md`, `bots/<name>/config.overlay.yaml`, `bots/<name>/skills/`.

| Bot | Trigger | Guardrail |
|---|---|---|
| Scout | nightly | adds papers to SurfSense; no summaries in place of reading |
| Dispatcher | on demand | code tasks go to Pi, never run directly |
| Brief | on demand | read-only work connectors; no Own-zone solutions |
| Archivist | task closed | Laya decides what to keep; no permanent deletes without approval |
| Librarian | on demand | references only, after you dictate your approach |
| Bench | on demand, after your prediction | builds instruments, never interprets |
| Reporter | each commit | read-only on code |

Rules from the spec: a cron session can't create cron jobs; anything outbound needs approval.
