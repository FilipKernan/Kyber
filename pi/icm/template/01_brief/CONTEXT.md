# Stage 01: Brief

**Input:** the request (below) + anything in `ref/` (SurfSense exports, specs, logs).
**Output:** `out.md` using the template there. Keep it under ~1 page.

## Request
{{REQUEST}}

## Contract
1. State the problem and the observable "done" condition.
2. List every path you expect to touch and mark each `own` or `delegate` per `zones.yaml`.
3. Pick triage: `trivial` (≤1 file, no Own-zone), `standard`, or `deep` (multi-file or Own-zone design).
4. If any path is `own`: link the approved spec, or stop with `BLOCKED: needs spec`.
5. Do not propose solutions for Own-zone code. References only (approach mode).

## Gate → 02 (zone gate)
- [ ] Every touched path is classified
- [ ] Own-zone paths have an approved spec linked
