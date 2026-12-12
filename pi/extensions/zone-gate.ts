// Kyber zone gate for Pi. Load it per task (the runner does): pi -e pi/extensions/zone-gate.ts
//
// Blocks, before the tool runs:
//   - write/edit of Own-zone files, except scaffolding in 02_scaffold with an approved spec
//   - any change to a HUMAN-OWNED ... END HUMAN-OWNED region (edits are simulated first)
//   - ICM leaks: reading other stage folders, writing outside the current stage folder
//   - code changes in stages that don't change code (01, 04, 05)
//   - git push, skipped commit hooks, hook/worktree setup, edits to zones.yaml
// Shell commands can still write files, so pi/hooks/pre-commit re-checks every commit.
//
// Env (set by pi/runner/kyber_task.py): KYBER_TASK_DIR, KYBER_STAGE, KYBER_SPEC_APPROVED.
// Without KYBER_TASK_DIR only the zone, region and git rules apply.

import { existsSync, readFileSync, realpathSync } from "node:fs";
import { dirname, isAbsolute, join, resolve } from "node:path";
import { type ExtensionAPI, isToolCallEventType } from "@earendil-works/pi-coding-agent";
import { applyEdits, bashBlock, type Ctx, normalizeEdits, parseZones, readBlock, writeBlock } from "./zone-core.ts";

function real(p: string): string {
  // Resolve symlinks for the part that exists, so a link can't hide an Own-zone target.
  let head = p, tail = "";
  while (!existsSync(head) && dirname(head) !== head) {
    tail = join(head.slice(dirname(head).length + 1), tail);
    head = dirname(head);
  }
  try { return tail ? join(realpathSync(head), tail) : realpathSync(head); } catch { return p; }
}

function context(cwd: string): Ctx {
  const worktree = real(cwd);
  const zf = join(worktree, "zones.yaml");
  return {
    worktree,
    taskDir: process.env.KYBER_TASK_DIR ? real(process.env.KYBER_TASK_DIR) : null,
    stage: process.env.KYBER_STAGE ?? null,
    specApproved: process.env.KYBER_SPEC_APPROVED === "1",
    zones: parseZones(existsSync(zf) ? readFileSync(zf, "utf8") : ""),
  };
}

export default function (pi: ExtensionAPI) {
  pi.on("tool_call", async (event, ctx) => {
    const c = context(ctx.cwd);
    const abs = (p: unknown) => real(typeof p === "string" ? (isAbsolute(p) ? p : resolve(ctx.cwd, p.replace(/^@/, ""))) : ctx.cwd);
    const block = (reason: string | null) => (reason ? { block: true, reason: `Kyber zone gate: ${reason}` } : undefined);

    if (isToolCallEventType("write", event)) {
      const p = abs(event.input.path);
      const old = existsSync(p) ? readFileSync(p, "utf8") : null;
      return block(writeBlock(c, p, old, event.input.content));
    }
    if (isToolCallEventType("edit", event)) {
      const p = abs(event.input.path);
      const old = existsSync(p) ? readFileSync(p, "utf8") : "";
      return block(writeBlock(c, p, old, applyEdits(old, normalizeEdits(event.input))));
    }
    if (isToolCallEventType("bash", event)) return block(bashBlock(c, event.input.command));
    if (["read", "grep", "find", "ls"].includes(event.toolName)) {
      return block(readBlock(c, abs((event.input as { path?: string }).path)));
    }
    return undefined;
  });
}
