# Tiny tasks: a test of Pi with a small local model

Six very small changes to this repo, to find out which parts of the five-stage flow the model on `htpc` can do. The code is not the point. A failure is a result.

The queue is the usual one: `kyber-task new` makes a folder per task in `~/kyber/tasks`, and `kyber-task list` shows it. Kyber has no `zones.yaml`, so every path is `delegate`.

## The queue, easiest first

| Id | Change | File | Success looks like |
|---|---|---|---|
| t1 | Add a "Known limits" note | `mcp/README.md` | The section names both limits |
| t2 | Help text for `new --repo` | `pi/runner/src/main.rs` | `kyber-task new --help` shows the sentence |
| t3 | Test `arxiv_id` | `scripts/tests/test_kyber_steps.py` | 1 new Python test passes |
| t4 | Test `parseZones` quotes and comments | `pi/tests/zone-core.test.ts` | 1 new Node test passes |
| t5 | Test `yes_no` | `router/tests/route.rs` | 1 new Rust test passes |
| t6 | Test `field` and `unticked` | `pi/runner/tests/parse.rs` (new) | 1 new Rust test passes |

Each task's `--test` command fails until the change is there, so the stage 03 gate can't pass on the model's word. The tests cover code that already works, so they pass as soon as they are written right. To see that one really tests something, break the function and rerun it.

## Once

```bash
cd ~/Kyber    # your checkout
git checkout main && git pull
./scripts/kyber-up.sh pi    # builds kyber-task, writes Pi's local-only settings, runs the built-in smoke task
```

Run `./scripts/kyber-up.sh pi` again after each stage until it says the task is done. If the smoke task fails, stop there: these tasks are harder.

Then, in every new terminal, from the checkout:

```bash
export PI_CODING_AGENT_DIR="${XDG_STATE_HOME:-$HOME/.local/state}/kyber/pi-agent"
export PATH="$PWD/pi/runner/target/release:$HOME/.local/bin:$PATH"
export CARGO_TARGET_DIR="$HOME/kyber/cargo-target"    # one build cache for all task worktrees
```

## Create the tasks

Each worktree branches from your local `main`.

```bash
kyber-task new t1 'Known limits note' 'Add a section headed "## Known limits" at the end of mcp/README.md with exactly two bullets. Bullet 1: a citation without a link is matched by title, so it can link two different papers with the same title. Bullet 2: the write lock of the local paper store covers one process, so two papers servers on one folder can lose a change. Change nothing else.' \
  --repo . --test "grep -q '^## Known limits' mcp/README.md && grep -q 'same title' mcp/README.md && grep -q 'one process' mcp/README.md"

kyber-task new t2 'Help text for --repo' 'In pi/runner/src/main.rs, in the New variant of enum Cmd, add one doc comment line directly above the line #[arg(long)] that belongs to the field repo. The line is: /// The git repo the task branches from. Change nothing else.' \
  --repo . --test "cargo run -q --locked --manifest-path pi/runner/Cargo.toml --bin kyber-task -- new --help | grep -q 'git repo the task branches from'"

kyber-task new t3 'Test arxiv_id' 'In scripts/tests/test_kyber_steps.py, add a class ArxivIdTests(unittest.TestCase) with one method test_arxiv_id_reads_abs_and_pdf_links, above the line that starts: if __name__. Read the function arxiv_id in scripts/kyber_steps.py first. Assert that steps.arxiv_id of https://arxiv.org/pdf/1707.02342v2 returns 1707.02342, and that steps.arxiv_id of https://example.com/x raises steps.StepError. Do not change scripts/kyber_steps.py.' \
  --repo . --test "python3 -m unittest discover -s scripts/tests -k test_arxiv_id -v 2>&1 | grep -A3 '^Ran 1 test' | grep -q '^OK'"

kyber-task new t4 'Test parseZones' 'At the end of pi/tests/zone-core.test.ts, add one test named: parseZones strips quotes and trailing comments. Parse this text with parseZones (three lines of it are indented as zones.yaml needs): version: 1 / default: own / zones: / delegate: / - "docs/**" # notes. Assert that default is own and that rules deep-equals [["delegate", "docs/**"]]. Change no other file.' \
  --repo . --test "out=\$(node --test pi/tests/zone-core.test.ts) && printf '%s\n' \"\$out\" | grep -q 'parseZones strips'"

kyber-task new t5 'Test yes_no' 'At the end of router/tests/route.rs, add one #[test] function named yes_no_words. It imports kyber_route::yes_no and asserts: yes_no(Some("Y")) is Some(true), yes_no(Some("no")) is Some(false), yes_no(None) is None. Do not change router/src.' \
  --repo . --test "cargo test --locked --manifest-path router/Cargo.toml yes_no_words | grep -q '1 passed'"

kyber-task new t6 'Test field and unticked' 'Create pi/runner/tests/parse.rs with one #[test] function named field_and_unticked. It uses kyber_task::task::{field, unticked}. Read both functions in pi/runner/src/task.rs first. Assert that field applied to a text with the line **Triage:** trivial and the name Triage returns trivial. Assert that unticked applied to the text with a heading ## Gate, then a line - [x] done, then a line - [ ] open returns a vector with only open. Do not change pi/runner/src.' \
  --repo . --test "cargo test --locked --manifest-path pi/runner/Cargo.toml --test parse field_and_unticked | grep -q '1 passed'"
```

## Push one task through Pi

Start with `t1`. Change `ID` for the others.

```bash
ID=t1; T=~/kyber/tasks/task-$ID; W=~/kyber/worktrees/task-$ID

kyber-task pi $ID                 # stage 01 (brief). Pi closes by itself when out.md is written.
cat $T/01_brief/out.md            # read it; fix it by hand if wrong, and note that you did
kyber-task advance $ID

kyber-task pi $ID                 # stage 02 (scaffold). A trivial task may be finished here.
git -C $W status --short && git -C $W diff
kyber-task advance $ID

kyber-task pi $ID                 # stage 03 (implement). Skip if the diff is already right.
kyber-task advance $ID            # runs --test
```

`advance` refuses and says why if a gate is shut. It ticks the boxes it can check itself. If a task is triaged `standard`, tick "Reviewed in Zed" in `$T/02_scaffold/CONTEXT.md` yourself. `deep` means every box is yours. Once stage 03 has passed, open the PR yourself. The zone gate blocks Pi from pushing.

```bash
git -C $W status --short          # check that only the task's files changed
git -C $W add -A && git -C $W commit -m "Tiny task $ID (written by the local model)"
git -C $W push -u origin kyber/task-$ID
(cd $W && gh pr create --fill)    # without gh: open the link that git push printed
```

Stages 04 (quiz) and 05 (merge) can be left: merge the PR on GitHub if you want the change.

## If it stalls, paste back

```bash
kyber-task show $ID
cat $T/*/out.md
git -C $W status --short; git -C $W diff
tail -c 3000 "$(find $PI_CODING_AGENT_DIR/sessions -name '*.jsonl' -printf '%T@ %p\n' | sort -n | tail -1 | cut -d' ' -f2-)"
```

Also say what was on screen: still generating, waiting for you, or looping. If Pi stays open, it hasn't written `out.md`: answer it or `/quit`. To redo a stage, run `kyber-task pi $ID` again. To start a task over:

```bash
git worktree remove --force $W; git branch -D kyber/task-$ID; rm -rf $T    # then rerun its `new` command
```

## What a failure probably means

These are predictions. No task here has been run with a local model.

| Symptom | Likely cause |
|---|---|
| Tool calls show up as text, nothing changes | Server or chat template, not task size. Check `--jinja` and the llama.cpp build |
| Answers in chat, `out.md` stays empty | Can't follow the stage contract. The most likely first failure |
| Gate: `set **Triage:**` or a zone mismatch | Didn't fill the brief template exactly |
| "Kyber zone gate:" blocks repeating | Doesn't adjust after a refusal (wrong stage folder, code in stage 01) |
| Edit fails again and again | Can't quote the old text exactly. Likely in `main.rs` and long test files |
| Changes extra files or does stage 03 work in 01 | Doesn't stay inside its stage (the spec's open ICM question) |
| t3 to t6 fail on the test, t1 and t2 pass | Flow works; writing code from a description is the limit |
| Context or compaction errors | Too much read at once. Pi also loads this repo's `CLAUDE.md` every run |

Log each run in [`model-log.md`](model-log.md): model, task, the last stage passed, and what you fixed by hand.
