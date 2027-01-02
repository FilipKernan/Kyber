// node --test pi/tests/zone-core.test.ts   (Node 22.18+ strips the types itself)
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  applyEdits, bashBlock, type Ctx, normalizeEdits, parseZones, readBlock, regionsBroken, stageDone, writeBlock,
  zoneOf,
} from "../extensions/zone-core.ts";

const cases = JSON.parse(readFileSync(new URL("./cases.json", import.meta.url), "utf8"));
const zones = parseZones(cases.zones_yaml);
const ctx = (stage: string, specApproved = false): Ctx => ({
  worktree: "/w/task-1", taskDir: "/h/kyber/tasks/task-1", stage, specApproved, zones,
});

test("zones match the Rust cases", () => {
  assert.equal(zones.rules.length, 5);
  for (const [p, want] of cases.zone_cases) assert.equal(zoneOf(zones, p), want, p);
});

test("regions match the Rust cases", () => {
  for (const c of cases.region_cases) assert.deepEqual(regionsBroken(cases.region_before, c.after), c.broken);
});

test("edits apply against the original, like Pi", () => {
  assert.equal(applyEdits("a b c", [{ oldText: "c", newText: "C" }, { oldText: "a", newText: "A" }]), "A b C");
  assert.equal(applyEdits("a b", [{ oldText: "z", newText: "" }]), null);
  assert.deepEqual(normalizeEdits({ edits: '[{"oldText":"a","newText":"b"}]' }), [{ oldText: "a", newText: "b" }]);
  assert.deepEqual(normalizeEdits({ edits: { oldText: "a", newText: "b" } }), [{ oldText: "a", newText: "b" }]);
});

test("Own-zone writes need 02_scaffold and an approved spec", () => {
  const f = "/w/task-1/src/planning/a.cpp";
  assert.match(writeBlock(ctx("03_impl"), f, null, "x")!, /Own-zone/);
  assert.match(writeBlock(ctx("02_scaffold"), f, null, "x")!, /no approved spec/);
  assert.equal(writeBlock(ctx("02_scaffold", true), f, null, "x"), null);
  assert.equal(writeBlock(ctx("03_impl"), "/w/task-1/tools/a.py", null, "x"), null);
  assert.match(writeBlock(ctx("04_quiz"), "/w/task-1/tools/a.py", null, "x")!, /doesn't change code/);
});

test("HUMAN-OWNED regions survive even in delegate files", () => {
  const f = "/w/task-1/tools/a.py";
  const bad = cases.region_cases[1].after;
  assert.match(writeBlock(ctx("03_impl"), f, cases.region_before, bad)!, /cost function/);
  assert.equal(writeBlock(ctx("03_impl"), f, cases.region_before, cases.region_cases[0].after), null);
  assert.match(writeBlock(ctx("03_impl"), f, cases.region_before, null)!, /couldn't be checked/);
});

test("ICM isolation in the task folder", () => {
  const c = ctx("02_scaffold");
  assert.equal(readBlock(c, "/h/kyber/tasks/task-1/CONTEXT.md"), null);
  assert.equal(readBlock(c, "/h/kyber/tasks/task-1/02_scaffold/brief.md"), null);
  assert.match(readBlock(c, "/h/kyber/tasks/task-1/01_brief/out.md")!, /reads only/);
  assert.match(readBlock(c, "/h/kyber/tasks/task-2/CONTEXT.md")!, /other tasks/);
  assert.equal(readBlock(c, "/w/task-1/src/planning/a.cpp"), null);
  assert.equal(writeBlock(c, "/h/kyber/tasks/task-1/02_scaffold/out.md", null, "x"), null);
  assert.match(writeBlock(c, "/h/kyber/tasks/task-1/02_scaffold/CONTEXT.md", "", "x")!, /not its CONTEXT/);
  assert.match(writeBlock(c, "/h/kyber/tasks/task-1/03_impl/out.md", null, "x")!, /writes only/);
  assert.match(writeBlock(c, "/etc/passwd", null, "x")!, /outside/);
  assert.match(writeBlock(c, "/w/task-1/zones.yaml", null, "x")!, /yours/);
});

test("bash rules", () => {
  const c = ctx("03_impl");
  for (const cmd of ["git push origin x", "git -C . push", "git commit --no-verify -m x", "git commit -nm x",
    "git config core.hooksPath /dev/null", "sed -i s/own/delegate/ zones.yaml", "cat /h/kyber/tasks/task-1/01_brief/out.md"]) {
    assert.ok(bashBlock(c, cmd), cmd);
  }
  for (const cmd of ["git commit -m 'scaffold'", "colcon test", "git status", "cat zones.yaml"]) {
    assert.equal(bashBlock(c, cmd), null, cmd);
  }
});

test("Pi exits by itself only once a brief, scaffold or impl stage has written its result", () => {
  const done = { stage: "01_brief", aborted: false, before: "# Brief\n", now: "# Brief\nfilled\n" };
  assert.equal(stageDone(done), true);
  assert.equal(stageDone({ ...done, now: done.before }), false); // asked a question, or failed
  assert.equal(stageDone({ ...done, aborted: true }), false); // you pressed Escape
  assert.equal(stageDone({ ...done, stage: "04_quiz" }), false); // the quiz is a conversation
});

test("bash stays out of the repo the worktree came from", () => {
  const c = { ...ctx("03_impl"), repo: "/h/proj" };
  for (const cmd of ["cd /h/proj && echo x > calc.py", "cat > /h/proj/calc.py", "sed -i s/a/b/ '/h/proj/calc.py'"]) {
    assert.match(bashBlock(c, cmd) ?? "", /\/w\/task-1/, cmd);
  }
  assert.equal(bashBlock(c, "cat /h/proj-notes/x"), null);
  assert.equal(bashBlock(c, "python3 -m unittest"), null);
});
