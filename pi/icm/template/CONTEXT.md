# Task {{TASK_ID}}: {{TITLE}}

<!-- Global contract. Every stage agent reads this file plus ONLY its own stage folder. -->

| Field | Value |
|---|---|
| Repo / worktree | {{REPO}} @ `{{BRANCH}}` |
| Triage | {{TRIAGE}} <!-- trivial / standard / deep --> |
| Zone | {{ZONE}} <!-- own / delegate, from zones.yaml --> |
| Model | {{MODEL}} <!-- endpoint id; deep tasks may want the heavy model --> |
| Current stage | 01_brief |

## Stages and gates

| Stage | Who works | Output | Gate to leave it |
|---|---|---|---|
| 01_brief | Brief bot or you | `out.md`: problem, paths touched, spec link | **Zone gate**: Own-zone paths need an approved spec |
| 02_scaffold | Pi | scaffold diff + `out.md` | **Scaffold review** in Zed: every `// FB:` resolved |
| 03_impl | You (HUMAN-OWNED core) / Pi (delegate code) | diff + predictions + `out.md` | Tests pass; predictions logged before results |
| 04_quiz | Tutor | `out.md`: teach-back + quiz result | **Quiz gate** (`/merge`), scaled by triage |
| 05_merge | You | merge commit + archive notes | Done |

## Rules for every stage
- Read this file and the current stage folder only. Don't open other stage folders.
- Never edit `HUMAN-OWNED` regions or Own-zone files outside an approved spec.
- Write your result to the stage's `out.md`. You may edit any `out.md` before the next stage runs.
- Anything outbound (push, post, send) waits for approval.
