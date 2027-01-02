# Checked red-green cycle inside Pi (state machine)

> Added 2027-01-02 from a workspace Filip supplied (`icm-tdd-workspace.tar.gz`, not in this repo). It is a design input, not installed code. Nothing here is built yet.

**Idea:** development is a state machine. The model writes code, a shell command's exit code picks the next state, and each state limits what may be written. It takes the folder-as-contract idea from [ICM](https://arxiv.org/abs/2603.16021) and the idea of a deterministic checker from [Verifiable State-Machine Plans for Small Language Model Agents](https://arxiv.org/abs/2612.49260). (In that paper the model writes the state machine. Here a person writes it.)

**Plan:** keep Kyber's five stages, zone gate and runner. Take the checked cycle into `kyber-task` and the zone gate, written test-first. Don't install the extension as it is (see [Problems](#problems-in-the-supplied-code)).

## How it maps onto the five stages

| Workspace stage | Kyber stage | Change to Kyber |
|---|---|---|
| `01-plan` (human gate) | `01_brief` | **Adds** a test-case list: one id, test file and source files per case. It is the definition of done |
| `02-spec` (interfaces only, must compile) | `02_scaffold` | **Adds** a build check. Scaffold review stays |
| `03-red` → `04-green` → `05-refactor`, one case per loop | `03_impl` | **Replaces** "tests pass" with a checked cycle |
| `06-review` (report only) | before `04_quiz` | **Adds** a report: changed files, duplicates, unplanned changes, one test per case |
| `99-handback` | any stage | **Adds** a stop state that reports why the agent is stuck |
| none | `04_quiz`, `05_merge` | Unchanged. The workspace has neither, and no triage or predictions |

## What it adds

- **Checked transitions:** `build`, `red` and `green` results move the task, not the agent's say-so.
- **Write scope per step:** `red` writes tests only; `green` cannot touch tests.
- **Limits:** attempts per state, total step budget, and "same output twice" counts as stalled.
- **Parallel fan-out:** cases that share no file get their own git worktree and subagent, then a join step merges them and runs the full suite.

## Conflicts and how to settle them

| Topic | Workspace | Kyber | Settle as |
|---|---|---|---|
| Who owns what | `.pi/ownership.json`: path prefixes, `owned` and `proposal` tiers | `zones.yaml`: globs, Own/delegate, `HUMAN-OWNED` regions, approved spec | `zones.yaml` only. No `ownership.json` |
| Proposal patches | Agent drafts a diff for gated code | Agent writes no Own-zone core code | Don't add the tier |
| Green step | Agent writes all code | Filip writes `HUMAN-OWNED` regions | In Own zone, the agent writes the failing test and waits for Filip to make it pass |
| Human gates | After the plan only | Zone gate, scaffold review, quiz gate | Keep Kyber's three |
| Task state | `.pi/icm/` inside the code repo, one task per checkout | `~/kyber/tasks/task-<id>/`, one worktree per task | Keep Kyber's |
| Shell writes | Ownership paths only, by text match | Pre-commit hook re-checks | Keep the hook; add the per-step test/source rule to it |

## Build and test commands

The workspace's checks assume one ROS 2 package: `PKG=nav_core` and `colcon` commands in `tools/tdd-check.sh`. Its result parser reads only colcon's `Summary:` line, so swapping the command alone is not enough for other tools.

In Kyber:

- The test command is the task's `--test` value. A build command is needed too (`--build`, new).
- `red` must fail **on the named case**. The supplied script accepts any failing test.
- For work on this repo, the commands are in [`CLAUDE.md`](../../CLAUDE.md) (`cargo test --locked`, and so on).

## Parallel fan-out: later

- It needs the third-party package [`@tintinweb/pi-subagents`](https://github.com/tintinweb/pi-subagents) (MIT, 0.27.0 when read). Read it and pin a version before installing.
- All workers share one model server and one CPU, so on the current desktop it is unlikely to be faster. Revisit on the rig.
- Prove the sequential cycle first.

## Problems in the supplied code

Found by reading it against Pi 1.12.0 and pi-subagents 0.27.0. **Nothing was run**, so confirm each with a test before relying on it.

| Problem | Effect |
|---|---|
| Per-step write scope is not applied to shell commands | In `green`, `sed -i` can still edit a test |
| Proposal patches go to `.pi/proposals/`, which no stage's write scope allows | The `proposal` tier can't be used inside a stage |
| `/sm` commands return their text; Pi's command handlers return nothing | `/sm graph`, `status`, `own` likely print nothing |
| The parallel run's fan-out reads the plan from `.pi/icm/`, but the plan is written to `.pi/icm-parallel/` | It stops, or uses an old plan |
| Spawn requests never send `type` and `prompt` in the shape pi-subagents reads | Workers don't get their instructions |
| `red` passes on any failing test | A broken old test counts as the new red |

## Work, in order

1. Test-case list in the `01_brief` template, and `kyber-task` checks it.
2. `kyber-task` runs `build`, `red` and `green` for the named case.
3. Per-step write scope in the zone gate and pre-commit hook.
4. Loop driver: after each Pi turn, run the check and send the next step, with attempt and step limits.
5. Review report before the quiz.
6. Parallel fan-out, on the rig.
