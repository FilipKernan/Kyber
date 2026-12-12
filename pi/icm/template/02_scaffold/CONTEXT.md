# Stage 02: Scaffold

**Input:** `../01_brief/out.md` (copied here by the runner as `brief.md`), the worktree.
**Output:** a scaffold diff in the worktree + `out.md`.

## Contract
1. Build structure only: files, interfaces, types, test stubs, wiring, build config.
2. In Own-zone files, leave the core as a marked region:
   `// HUMAN-OWNED: <what goes here>` … `// END HUMAN-OWNED`
3. Delegate-zone code may be fully implemented if triage is `trivial` or `standard`.
4. In `out.md`, list each file changed with one line on why.

## Gate → 03 (scaffold review)
- [ ] Reviewed in Zed's batch view
- [ ] Every `// FB:` comment addressed (`/fb` loop) or answered
