// Pure rules for the zone gate. Same behaviour as pi/runner/src/zones.rs; both are
// tested against the same cases (pi/tests). No Pi imports here, so `node --test` runs it.

export type Zone = "own" | "delegate";
export interface Zones {
  default: Zone;
  rules: Array<[Zone, string]>;
  solutionOptions: string;
}

export function parseZones(text: string): Zones {
  const out: Zones = { default: "delegate", rules: [], solutionOptions: "off" };
  let section: Zone | null = null;
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trimStart().startsWith("#") ? "" : raw.split(" #")[0].trimEnd();
    if (!line.trim()) continue;
    const indent = line.length - line.trimStart().length;
    const s = line.trim();
    if (indent === 0) {
      const i = s.indexOf(":");
      const key = i < 0 ? s : s.slice(0, i);
      const val = (i < 0 ? "" : s.slice(i + 1)).trim().replace(/^['"]|['"]$/g, "");
      section = null;
      if (key === "default" && (val === "own" || val === "delegate")) out.default = val;
      else if (key === "solution_options") out.solutionOptions = val;
    } else if (s === "own:" || s === "delegate:") {
      section = s.slice(0, -1) as Zone;
    } else if (s.startsWith("- ") && section) {
      out.rules.push([section, s.slice(2).trim().replace(/^['"]|['"]$/g, "")]);
    }
  }
  return out;
}

export function globToRegex(pattern: string): RegExp {
  let rx = "";
  for (let i = 0; i < pattern.length; ) {
    if (pattern.startsWith("**/", i)) { rx += "(?:.*/)?"; i += 3; continue; }
    if (pattern.startsWith("**", i)) { rx += ".*"; i += 2; continue; }
    const c = pattern[i];
    rx += c === "*" ? "[^/]*" : c === "?" ? "[^/]" : c.replace(/[.+^${}()|[\]\\]/g, "\\$&");
    i += 1;
  }
  return new RegExp(`^${rx}$`);
}

export function zoneOf(zones: Zones, relPath: string): Zone {
  let p = relPath.replace(/\\/g, "/");
  while (p.startsWith("./")) p = p.slice(2);
  for (const [zone, pat] of zones.rules) {
    if (globToRegex(pat).test(p) || (pat.endsWith("/**") && p === pat.slice(0, -3))) return zone;
  }
  return zones.default;
}

/** Region label -> full region text, markers included. Unclosed regions run to EOF. */
export function regions(text: string): Map<string, string> {
  const found = new Map<string, string>();
  const lines = text.match(/[^\n]*\n|[^\n]+$/g) ?? [];
  for (let i = 0; i < lines.length; ) {
    if (lines[i].includes("HUMAN-OWNED") && !lines[i].includes("END HUMAN-OWNED")) {
      const label = lines[i].split("HUMAN-OWNED")[1].replace(/^[ :\-*/#\r\n]+|[ :\-*/#\r\n]+$/g, "") || "unlabeled";
      let j = i + 1;
      while (j < lines.length && !lines[j].includes("END HUMAN-OWNED")) j += 1;
      let key = label;
      for (let n = 2; found.has(key); n += 1) key = `${label}#${n}`;
      found.set(key, lines.slice(i, j + 1).join(""));
      i = j + 1;
    } else i += 1;
  }
  return found;
}

/** Labels of regions in `before` that are missing or changed in `after`. */
export function regionsBroken(before: string, after: string): string[] {
  const a = regions(after);
  return [...regions(before)].filter(([k, v]) => a.get(k) !== v).map(([k]) => k);
}

export interface Edit { oldText: string; newText: string }

/** Pi's edit tool accepts edits as an array, one object, or a JSON string. */
export function normalizeEdits(input: any): Edit[] {
  let e = input?.edits;
  if (typeof e === "string") { try { e = JSON.parse(e); } catch { return []; } }
  if (e && !Array.isArray(e)) e = [e];
  if (!e && typeof input?.oldText === "string") e = [{ oldText: input.oldText, newText: input.newText ?? "" }];
  return (e ?? []).filter((x: any) => typeof x?.oldText === "string" && typeof x?.newText === "string");
}

/** Apply edits the way Pi does: each matched once against the original. null if any doesn't match exactly. */
export function applyEdits(original: string, edits: Edit[]): string | null {
  const spans: Array<[number, number, string]> = [];
  for (const { oldText, newText } of edits) {
    const at = original.indexOf(oldText);
    if (at < 0 || oldText === "") return null;
    spans.push([at, at + oldText.length, newText]);
  }
  spans.sort((x, y) => x[0] - y[0]);
  let out = "", last = 0;
  for (const [s, e, t] of spans) {
    if (s < last) return null;
    out += original.slice(last, s) + t;
    last = e;
  }
  return out + original.slice(last);
}

const STAGES = ["01_brief", "02_scaffold", "03_impl", "04_quiz", "05_merge"];

export interface Ctx {
  worktree: string;        // absolute, no trailing slash
  taskDir: string | null;  // absolute, KYBER_TASK_DIR
  stage: string | null;    // KYBER_STAGE
  specApproved: boolean;   // KYBER_SPEC_APPROVED=1
  zones: Zones;
  repo?: string | null;    // KYBER_REPO: the checkout the worktree came from
}

function inside(p: string, dir: string): boolean {
  return p === dir || p.startsWith(dir + "/");
}

/** Reason to block reading `abs`, or null. ICM: global CONTEXT.md + own stage folder only. */
export function readBlock(c: Ctx, abs: string): string | null {
  if (!c.taskDir || !c.stage || !inside(abs, c.taskDir)) {
    return /\/kyber\/tasks\/task-[^/]+(\/|$)/.test(abs) && !(c.taskDir && inside(abs, c.taskDir))
      ? "other tasks' folders are off limits" : null;
  }
  if (abs === c.taskDir || abs === `${c.taskDir}/CONTEXT.md` || inside(abs, `${c.taskDir}/${c.stage}`)) return null;
  return `stage ${c.stage} reads only CONTEXT.md and ${c.stage}/ in the task folder`;
}

/** Reason to block writing `newText` over `oldText` at `abs`, or null. oldText null = new file. */
export function writeBlock(c: Ctx, abs: string, oldText: string | null, newText: string | null): string | null {
  if (c.taskDir && inside(abs, c.taskDir)) {
    if (c.stage && inside(abs, `${c.taskDir}/${c.stage}`) && !abs.endsWith("/CONTEXT.md")) return null;
    return `stage ${c.stage} writes only inside ${c.stage}/ (not its CONTEXT.md)`;
  }
  if (!inside(abs, c.worktree)) return "writes outside the worktree and task folder are off limits";
  const rel = abs.slice(c.worktree.length + 1);
  if (rel === "zones.yaml" || rel.startsWith(".git/") || rel === ".git") return `${rel} is yours to change`;
  if (c.stage && !["02_scaffold", "03_impl"].includes(c.stage) && STAGES.includes(c.stage)) {
    return `stage ${c.stage} doesn't change code`;
  }
  if (zoneOf(c.zones, rel) === "own" && !(c.stage === "02_scaffold" && c.specApproved)) {
    return c.stage === "02_scaffold"
      ? `${rel} is Own-zone and the task has no approved spec`
      : `${rel} is Own-zone: only scaffolding with an approved spec, in 02_scaffold`;
  }
  if (oldText !== null) {
    if (newText === null) {
      return regions(oldText).size
        ? `${rel} has HUMAN-OWNED regions and this edit couldn't be checked; use exact oldText`
        : null;
    }
    const broken = regionsBroken(oldText, newText);
    if (broken.length) return `edit changes HUMAN-OWNED region(s) in ${rel}: ${broken.join(", ")}`;
  }
  return null;
}

/** Reason to block a bash command, or null. The pre-commit hook is the backstop for the rest. */
export function bashBlock(c: Ctx, command: string): string | null {
  const cmd = command.replace(/\s+/g, " ");
  if (c.repo && new RegExp(`${c.repo.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}(?![\\w.-])`).test(cmd)) {
    return `${c.repo} is the main checkout; work in ${c.worktree}`;
  }
  if (/\bgit\b[^;&|]*\bpush\b/.test(cmd)) return "pushes wait for your approval";
  if (/--no-verify\b/.test(cmd) || /\bgit\b[^;&|]*\bcommit\b[^;&|]*\s-[a-zA-Z]*n[a-zA-Z]*\b/.test(cmd)) return "commit hooks can't be skipped";
  if (/core\.hooksPath|\.git\/hooks|HUSKY=0|\bgit\b[^;&|]*\bworktree\b/.test(cmd)) return "git hook and worktree setup is yours";
  if (/zones\.yaml/.test(cmd) && /(>|\bsed\b.*-i|\btee\b|\bmv\b|\brm\b|\bcp\b)/.test(cmd)) return "zones.yaml is yours to change";
  if (c.taskDir && cmd.includes(c.taskDir)) {
    const other = STAGES.filter((s) => s !== c.stage).find((s) => cmd.includes(`${c.taskDir}/${s}`));
    if (other) return `stage ${c.stage} can't touch ${other}/`;
  }
  return null;
}

/** Whether a stage run is finished, so Pi can exit: it wrote out.md, and the stage isn't a conversation. */
export function stageDone(run: { stage: string; aborted: boolean; before: string; now: string }): boolean {
  return ["01_brief", "02_scaffold", "03_impl"].includes(run.stage) && !run.aborted && run.now !== run.before;
}
