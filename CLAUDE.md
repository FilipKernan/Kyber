# Kyber: notes for coding agents

What Kyber is and how it is laid out: [`README.md`](README.md). The spec: [`docs/spec/`](docs/spec/).

## Red-green-refactor, always

Every change to behavior goes through three steps, in this order:

1. **Red.** Write one small test for the behavior you're about to add or fix. Run it and watch it
   fail. Read the failure: it must fail for the reason you expect (the assertion, or the missing
   function), not a typo, a missing import or a broken fixture. A test you never saw fail proves
   nothing.
2. **Green.** Write the least code that makes that test pass. Run it again, then run the whole
   suite for that part of the repo (commands below). Everything must pass.
3. **Refactor.** Clean up the code and the test with the suite green. Rerun after each change. No
   new behavior in this step; new behavior starts a new red.

Repeat in small loops. Rules that go with it:

- **No implementation code without a failing test first.** That includes new functions, new
  branches, new config keys and new CLI flags.
- **A bug fix starts with a test that reproduces the bug** and fails on the current code. Then fix.
- **Never weaken a test to get green.** Don't delete, skip (`#[ignore]`, `unittest.skip`,
  `test.skip`), loosen an assertion or change an expected value just so it passes. If a test is
  wrong, say why in your reply and fix it as its own step, before touching the code it covers.
- **Show the red and the green.** In your reply or PR description, name the test and say that
  you saw it fail, then pass. Paste the failing line if it is short.
- **Keep the test and its code together:** same commit, or the test in the commit just before.

What needs no new test: docs, comments, formatting, log and error message text, renames that the
compiler or the existing suite already covers, and pure refactors with the suite green. Say which
one it was.

## Test commands

Run these from the repo root. CI (`.github/workflows/ci.yml`, when present) runs the same ones.

| Part | Where the tests live | Run |
|---|---|---|
| **Rust.** Every folder with a `Cargo.toml` is its own crate (no workspace): `router/`, `mcp/`, `bots/sandbox/`, `bots/setup/`, `pi/runner/`, and any new one | `tests/*.rs` for the public API; `#[cfg(test)] mod tests` in `src/` for private helpers | `cd <crate> && cargo test --locked` (one test: `cargo test --locked <name>`). Before you call it done: `cargo fmt --check` and `cargo clippy --all-targets --locked -- -D warnings` |
| **Python** (stdlib `unittest`, no pytest): `gateway/`, `.claude/hooks/`, and `rig/monitor/` until its Rust port lands | `<tool>/tests/test_*.py` | `python3 -m unittest discover -s <tool>/tests -v` (all of them: loop over `git ls-files '*/tests/test_*.py'`) |
| **TypeScript** (Pi extension, `node:test`, no build step; Node 22.18+) | `pi/tests/*.test.ts` | `node --test pi/tests/*.test.ts` |
| **Shell** | No test runner. Keep logic out of scripts; put it in a Rust or Python tool that has tests, and call that | `shellcheck -S warning <script>` |

Tests run offline. Fake the network, GPUs and Docker (see the fake Synapse in
`gateway/tests/test_kyber_matrix.py`) rather than reaching real services.

Shared cases: `pi/tests/cases.json` is read by both the Rust zone tests (`pi/runner/tests/`) and the
TS tests. A change to zone or region behavior adds a case there first, so both sides go red.

## The TDD reminder hook

`.claude/settings.json` runs `.claude/hooks/tdd-nudge.sh` after each edit. If you edit `.rs`, `.py`
or `.ts` code and no test has changed yet in the working tree, it tells you so. It doesn't block
anything. If the edit is a refactor or needs no test (list above), say so and go on. For a long
refactor, the user can start Claude Code with `KYBER_TDD_NUDGE=0`. Its own tests are in
`.claude/hooks/tests/`.

## Not covered here

Pi's task stages (`pi/icm/template/`, zone gate, quiz gate) are Kyber's own harness and have
their own rules. This file is for agents working on the Kyber repo itself.
