# Pi code layer (build step 6)

Every code change goes through Pi in its own git worktree, with one ICM task folder per change. The folder is the contract: a stage agent reads the global `CONTEXT.md` plus its own stage folder and nothing else, and writes an `out.md` you can edit before the next stage. The task folders are also the task queue (open choice 2's markdown option), so there is no extra service.

```mermaid
flowchart LR
  B[01_brief] -- "zone gate<br/>Own paths need an approved spec" --> S[02_scaffold]
  S -- "scaffold review<br/>Zed batch view, // FB: resolved" --> I[03_impl]
  I -- "tests pass<br/>predictions logged" --> Q[04_quiz]
  Q -- "quiz gate /merge<br/>scaled by triage" --> M[05_merge]
```

| Triage | Zone gate | Scaffold review | Quiz |
|---|---|---|---|
| trivial | only if Own paths | skim | none (`SKIP: trivial`) |
| standard | yes | yes | 1 answer marked OK + teach-back |
| deep | yes, spec required | yes | 3 answers marked OK + teach-back |

## What's here

| Path | What |
|---|---|
| `runner/` | Rust crate. `kyber-task` is the runner (`new`, `list`, `show`, `check`, `advance`, `pi`, and `pre-commit` for the hook); `src/zones.rs` does `zones.yaml` matching and `HUMAN-OWNED` regions |
| `extensions/zone-gate.ts` | Pi extension that blocks tool calls breaking the rules below |
| `extensions/zone-core.ts` | The gate's rules as plain functions (same as `runner/src/zones.rs`) |
| `hooks/pre-commit` | Backstop: re-checks every agent commit, since shell commands can write files. A shell shim that calls `kyber-task pre-commit` |
| `kyber-tasks-mcp` (in `runner/`) | Read-only MCP server (`list_tasks`, `show_task`) for Dispatcher's morning summary |
| `mcp.example.json` | Points Pi at the step 3 gateway; copy to `~/.pi/agent/mcp.json` |
| `icm/template/` | Stage folders `01_brief` … `05_merge`, each with a `CONTEXT.md` contract and an `out.md` |
| `icm/new-task.sh` | Folder only, no worktree. Kept for quick dry runs; the runner replaces it |
| `zones.example.yaml` | Own vs delegate paths; copy into each code repo as `zones.yaml` |
| `models.example.json` | Points Pi at the [fixed model names](../models/README.md); `scripts/kyber-models.sh` writes this into `~/.pi/agent/models.json` |

## A task, start to finish

```bash
cargo install --path pi/runner --locked     # once: puts kyber-task and kyber-tasks-mcp in ~/.cargo/bin
R=kyber-task
cp pi/zones.example.yaml ~/code/robot/zones.yaml        # once per repo, then edit and commit it
$R new 007 "Tunable planner cost" "Make the planner cost weights configurable" \
   --repo ~/code/robot --test "colcon test --packages-select planner"
$R pi 007          # stage 01: Pi drafts 01_brief/out.md (or write it yourself)
$R show 007        # what keeps the gate shut
$R advance 007     # tick the gate boxes first; the runner checks the rest
$R pi 007          # stage 02: Pi scaffolds in ~/kyber/worktrees/task-007
# … review in Zed, answer // FB: comments, advance, write your HUMAN-OWNED code, and so on
$R list            # the queue
```

For delegate-only work triaged `trivial` or `standard`, the runner ticks the `## Gate` boxes its own checks cover (classification, spec, `FB:`, predictions, and tests when `--test` is set). `trivial` also covers the scaffold review and quiz boxes. Own-zone and `deep` tasks are ticked by you.

Pi closes by itself once stage 01, 02 or 03 has written its `out.md`. The quiz stays open until you `/quit`.

What `advance` checks, on top of the other `## Gate` boxes:

| Leaving | Runner checks |
|---|---|
| 01_brief | Triage set; every path listed; your zone column matches `zones.yaml`; Own paths have **Spec:**; Own-zone work isn't `trivial` |
| 02_scaffold | No `FB:` comment left in any changed file |
| 03_impl | No empty `HUMAN-OWNED` region in Own-zone files; every result has a prediction and confidence; `--test` command passes |
| 04_quiz | Enough rows marked OK for the triage, plus **In my words:** |
| 05_merge | **Merged:** filled and the branch is in the base branch. Then the worktree is removed |

`advance` copies the earlier `out.md` files into the next stage (`brief.md`, `scaffold.md`, `impl.md`, `quiz.md`) and writes `diff.patch` for the quiz, so no stage needs to open another stage's folder. Leaving 01 with an Own path marks the spec approved, because you ticked that box.

## Hands-off: `kyber-task auto <id>`

For delegate work triaged `trivial` or `standard`. It runs stages 01 to 03, with a second, fresh Pi instance checking each one, fills in a missing triage, then commits, pushes and opens the pull request. The description holds every stage's `out.md` and the checker's verdicts. The scaffold review happens there instead of in Zed. It stops, and says why, on a shut gate, a `FAIL` verdict or Own-zone and `deep` work. Without an `origin` remote it only writes `pr.md` in the task folder. Rerun it to retry the stage it stopped on.

## The zone gate

`kyber-task pi` starts Pi in the worktree with `-e extensions/zone-gate.ts` and `KYBER_TASK_DIR`, `KYBER_STAGE`, `KYBER_SPEC_APPROVED`, `KYBER_AGENT=1`. Before a tool runs, the extension blocks:

- writing or editing Own-zone files, except scaffolding in 02 with an approved spec
- any change to a `HUMAN-OWNED` … `END HUMAN-OWNED` region, in any file (edits are simulated first)
- reading other stage folders or other tasks; writing outside the current stage folder or into its `CONTEXT.md`
- code changes in 01, 04 and 05
- shell commands that name the repo the worktree came from
- `git push`, `--no-verify` / `commit -n`, changing `core.hooksPath` or worktrees, editing `zones.yaml`

Shell commands can still write files, so the runner sets the worktree's `core.hooksPath` to `pi/hooks/`. The pre-commit hook re-checks every commit made with `KYBER_AGENT=1` (Own-zone files, regions against HEAD, `zones.yaml`). Your own commits pass straight through. Commit your `HUMAN-OWNED` code yourself before asking Pi for more delegate work, so the hook compares against your version. The repo's own hooks don't run in task worktrees; add them to `pi/hooks/` if you need them.

## Tools (MCP)

Pi has built-in MCP. Copy `mcp.example.json` to `~/.pi/agent/mcp.json` and put the gateway key in `KYBER_MCP_KEY`. Keep it user-level: project `.pi/mcp.json` only loads after you trust the project. To connect it, add a `[bots.pi]` entry to `mcp/tools.toml` (papers read tools, `list_tasks`, `show_task`) and set `servers.tasks` to `ready` with `url = "http://127.0.0.1:8941/mcp"`, then re-render. Start the task server with `kyber-tasks-mcp --http 8941`.

## Tests

```bash
cargo test --manifest-path pi/runner/Cargo.toml   # runner, zones, hook, MCP: a task through all five stages
node --test pi/tests/*.test.ts                   # gate rules (Node 22.18+), same cases as the Rust
```

## Defaults I picked (change freely)

| Choice | Default |
|---|---|
| Folders | `~/kyber/tasks/task-<id>`, worktrees in `~/kyber/worktrees/task-<id>`, branch `kyber/task-<id>` |
| Worktree created | at `new`, so the brief can be checked against the repo's `zones.yaml` |
| Container | none yet: Pi runs on the host in the worktree. The step 4 sandbox image can wrap it later |
| Quiz "OK" words | OK, yes, pass, ✓, x (any case) in the third column |
| Region keys | the text after `HUMAN-OWNED`; repeated or empty labels count up (`unlabeled#2`) |

## Verify on first run
- `pi -e <path>` loads the extension and `@file` arguments attach the stage files (per Pi's CLI docs; Pi isn't installed here).
- The tool names `read`, `grep`, `find`, `ls` carry `path` in their input.
- Whether the local model keeps to one stage folder (the spec's open ICM question). Log it in [`docs/model-log.md`](../docs/model-log.md).

Docs used: Pi [extensions](https://github.com/earendil-works/pi/blob/main/packages/coding-agent/docs/extensions.md), [MCP](https://github.com/earendil-works/pi/blob/main/packages/coding-agent/docs/mcp.md), [CLI](https://github.com/earendil-works/pi/blob/main/packages/coding-agent/docs/cli.md), [edit tool](https://github.com/earendil-works/pi/blob/main/packages/coding-agent/src/core/tools/edit.ts).
