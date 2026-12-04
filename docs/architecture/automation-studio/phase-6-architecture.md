# Phase 6 — Graph Editor, Triggers, and the Two New Actions

> **Revision header**
> **Date:** 2026-12-04 · **Inspection HEAD:** `8542131` ("Automation Studio Gate 1 Revision 5", pushed)
> **Branch:** `main` · **Schema:** v24 · **Status:** DESIGN AND RESEARCH ONLY — not approved, not implemented.
> **Design-only statement:** nothing in this document authorizes implementation. Phase 6 implementation
> requires Phases 2–5 accepted and a separate explicit implementation authorization from the project owner.
> **Verified vs proposed:** claims about current code were verified against `8542131`. Anything labelled
> **NEW / PROPOSED / DESIGN** does not exist in code today. **CODE TODAY** means verified in `rust/src/` or
> `src/` at `8542131`.

## 0. Verified baseline (re-verified 2026-12-04)

| Fact | Evidence at `8542131` |
|---|---|
| No graph editor exists; `@xyflow/react` is not a dependency (plan §18.1 permits it as the only new runtime dependency, renderer-only) | `package.json` (no xyflow); `src/renderer/` |
| Triggers today: event triggers via the outbox consumer `workflow` (`workflow.rs:2783-`, `:2890-`); manual start via `workflow.start`; timers via `workflow_timers` + `workflow.processTimers` (`workflow:manage`, explicit call) | `rust/src/workflow.rs`; `handlers.rs` |
| No schedule table, no webhook table, no webhook endpoint, no webhook token storage | grep `webhook\|schedule` in `rust/src/workflow.rs` — no Studio webhook/schedule implementation |
| `workflow_schedules` is a *proposed* table (plan §14), not built; interval schedules `every_minutes: 1–10080` are specified (plan §7.2), cron is out of v1 | Plan §7.2, §14 |
| Webhook topology is an **approved exclusion from v1**: Option A — defer webhooks from v1 (plan §23.6, BLOCKER-3; brief confirms "webhooks EXCLUDED from v1 (decided, Option A)") | Plan §23.6; task brief |
| Background processing: approved split — Electron main owns local desktop lifecycle coordination, Rust owns all processing authority, serialized RPC, no uncontrolled loop (brief; plan §23.4A/§23.6 BLOCKER-4); the Phase 2 maintenance tick (classify/quarantine only, OD-16) is separate from the execution invoker | Gate 1 OD-11/OD-16; Phase 2 §6 |
| `cmdb.ci.list` and `itsm.incident.create` do not exist as workflow actions; `itsm.cmdb:read` and `itsm.incident:write` permissions exist in the RBAC grants | Catalogue v1 has 13 actions (neither new action among them); `migrations.rs` role grants |
| `human.task` / `automation.render` status: `human.task` implemented as a waiting record in Phase 3; `automation.render` stays unsupported (plan §9.3) | Phase 3 document; plan §9.3 |
| Engine is single-threaded, synchronous, stdio JSON-RPC (`python-sdk/molecule_sdk/client.py` `_call`/`_readline_with_timeout`); Electron main spawns the engine | `rust/src/main.rs`; `python-sdk/molecule_sdk/client.py:200-` |

## 1. Purpose and scope

Complete the authoring surface and the trigger system: a visual graph editor synchronized with the structured
editor over the same canonical definition; interval schedule triggers that survive restart; the lifecycle
invoker that fires timers/schedules and dispatches the outbox without becoming a second engine; and the two
new domain actions (`cmdb.ci.list`, `itsm.incident.create`) with catalogue v3 (CORRECTED — v2 is Phase 2 / Gate 2; see contract matrix §2).

**Webhook scope decision (binding):** webhooks are **excluded from v1** (approved decision, Option A).
Phase 6 therefore delivers schedule triggers + event/manual triggers + the graph editor + the two actions +
the invoker. It does **not** build a webhook endpoint, token storage, or webhook trigger. The webhook design
(material in plan §7.3 + §23.6 BLOCKER-3 mandatory requirements) is preserved as a v1.1 design input in §22
(P6-OD-4) and must not be implemented by stealth inside this phase. If the owner later approves the webhook
topology, it becomes its own separately-authorized phase.

In scope: XYFlow graph editor + derived edges + deterministic auto-layout; graph/tree synchronization;
schedule triggers (`workflow_schedules`); the execution invoker (BLOCKER-4 resolution); catalogue v3 with
the two new actions; run overlay (live instance progress on the graph).

Out of scope: webhooks (excluded, above); cron expressions (out of v1, plan §19); manual graph layout
persistence (out of v1, plan §19); subflows; any new runtime dependency beyond `@xyflow/react`.

## 2. Functional requirements

1. **FR-6.1** Graph editor (XYFlow): nodes = steps/containers; the graph is a visual representation of the
   canonical tree. Edges are **derived** from ordered siblings, condition branches, loop children, and
   parallel branches — never persisted. Dragging a node modifies the canonical tree through validated
   operations (same `keyRenames`/validation path as Phase 5).
2. **FR-6.2** Deterministic automatic layout in v1 (layered by tree depth, stable node positions for the
   same tree); no manual layout persisted in the canonical definition; no arbitrary free-form nodes or wires.
3. **FR-6.3** Synchronization: both editors share one definition + version (Phase 5 editing-session store
   extended); a change in either editor appears in the other immediately; stale writes are refused by the
   same `expectedVersion` rule (Phase 5 §2 FR-5.13).
4. **FR-6.4** Run overlay: a running instance's current step / branch statuses / progress render on the
   graph (read from `workflow.getInstance`/`describe` + node rows); uncertain nodes are highlighted
   distinctly; the overlay is read-only (no execution control from the graph beyond the existing RPCs).
5. **FR-6.5** Schedule triggers: interval schedules `every_minutes: 1–10080`, stored in `workflow_schedules`,
   survive restart, editable via the editor's trigger configuration; a schedule fires by starting an
   instance of the pinned definition version (idempotent start — duplicate `(definition_id, trigger_event_id)`
   returns the existing instance, as `workflow.start` does today).
6. **FR-6.6** Lifecycle invoker (BLOCKER-4 resolution): a Rust-owned, lifecycle-managed processing design.
   Recommended shape (per the approved split — Electron main owns lifecycle coordination, Rust owns
   processing authority): Electron main invokes Rust via serialized RPC on a bounded interval (same pattern
   as the Phase 2 maintenance tick, but a *separate* invocation with a *separate* method — it advances
   execution, so it must never be confused with the classify-only tick). The invoker: fires due timers,
   fires due schedules, advances runnable instances, dispatches the outbox — in bounded batches, with
   explicit shutdown, crash recovery via the Phase 2 recovery algorithm, and duplicate-delivery guarantees
   from the outbox + idempotent start. It is **not** an uncontrolled background loop and **not** a second
   workflow engine: it only *invokes* the existing interpreter.
7. **FR-6.7** `cmdb.ci.list` (NEW action): read-only CMDB query; permission `itsm.cmdb:read`; params
   (query/filter, limit); output: list of CIs (capped); simulation stub returns an empty list labelled simulated.
8. **FR-6.8** `itsm.incident.create` (NEW action): creates an ITSM incident; permission
   `itsm.incident:write`; params (title, description, severity, assignment); output: incident id; idempotent
   via `logical_operation_id` (Gate 2 — a retry after a crash must not create a duplicate incident; the ITSM
   adapter dedupes by the logical operation id or the action is refused in retryable scopes per G2-OD-3).
   **Incident-creation limits (M6 — consolidated correction pass, 2026-12-04; contract matrix §8.6):**
   per-instance cap 10 incidents (identical for manual, scheduled, and event-triggered executions);
   per-schedule cap 100 incidents per day per schedule; an Admin may configure a *lower* cap (audited),
   never a higher one without a new owner decision; a retry of the same logical operation does not count
   twice; only successful creations consume the cap (a `failed_no_effect` attempt does not; a
   `partial_effect` counts as one); reaching the cap fails the step with `INCIDENT_CAP_EXCEEDED` and the
   cap hit is audited.
9. **FR-6.9** Catalogue v3 (CORRECTED in R7 — was "v2": v2 is the Phase 2 / Gate 2 capability-field version; contract matrix §2): the two new actions + their versions, permissions, simulation behaviours, and
   input/output schemas are seeded in `workflow_catalogue` (migration v28); existing definitions pin
   catalogue v1 or v2 and are unaffected; new definitions may pin v3; upgrades are explicit (no silent substitution).
10. **FR-6.10** Schedule + invoker state survives restart: schedules are rows, not memory; a restart resumes
    firing from the durable `next_fire_at` (missed firings during downtime are handled per §22 P6-OD-3 —
    fire once catch-up, never a burst).

## 3. Non-functional requirements

- **Local-first/offline:** schedules, graph editing, and the invoker all work offline; no Kafka, no external service.
- **Boundedness:** invoker batches are bounded (timer batch limit, advance guard 100/call, schedule batch limit); a single invoker tick never runs unbounded work; overlapping ticks are guarded (in-flight flag, like the heartbeat/tick pattern).
- **Determinism:** auto-layout is a pure function of the tree; schedule firing is a pure function of `next_fire_at` + engine clock.
- **No second engine:** the invoker contains no interpreter logic, no step execution, no validation — it calls the existing `advance`/`processTimers`/schedule-fire paths. A code reviewer must be able to delete the invoker and lose only *automatic* execution, not correctness.
- **Performance:** graph renders up to the 500-step cap (virtualized/panned viewport, collapsed containers by default); invoker tick cost is proportional to due work, not to total instances.

## 4. Architecture and component responsibilities

| Component | Responsibility in Phase 6 |
|---|---|
| Rust engine | Schedule persistence + firing; invoker RPC (`workflow.tick` or equivalent — see §10); the two new actions; catalogue v3 |
| Electron main | Lifecycle coordination of the invoker tick (spawn/interval/shutdown); **not** execution authority |
| React renderer | Graph editor (XYFlow), schedule configuration UI, run overlay |
| Python SDK | Thin wrappers for schedules + new actions (via generic workflow start, not special paths) |
| SQLite | `workflow_schedules` table; catalogue v3 rows; migration v28 (revalidate number) |

## 5. Rust engine responsibilities

- **Graph semantics (none in Rust beyond validation):** Rust owns the tree; the graph is a renderer projection. Rust validates every tree mutation the graph editor sends (same path as Phase 5). Rust never stores graph coordinates, edges, or layout.
- **Schedules:** `create/update/delete/list_schedule` (internal + RPC): validate `every_minutes` 1–10080, definition id + pinned version, enabled flag; compute `next_fire_at`; firing creates an instance via idempotent `workflow.start` with a deterministic `trigger_event_id` (`schedule-<schedule_id>-<fire_time>`) so a double-fire returns the same instance.
- **Invoker RPC (NEW, e.g. `workflow.tick`):** authorized by a dedicated per-launch invoker token (see
  §6 and `phase-2-to-final-contract-matrix.md` §8.3 — M3), **not** by a `workflow:manage` session and
  **never** by reusing the maintenance token (one token, one method, one permission). New narrow permission
  `workflow:invoke`, held only by the `system:invoker` principal (granted to no human role); actor
  `system:invoker`. One call: (1) process due timers (bounded), (2) fire due schedules (bounded),
  (3) advance runnable instances (bounded by the advance guard), (4) dispatch due outbox rows for the
  `workflow` consumer (bounded). Each sub-step is independently bounded and independently audited; a
  failure in one sub-step does not abort the others (errors are recorded, the tick continues, the next
  tick retries).
- **New actions:** `cmdb.ci.list` — read-only query against the existing CMDB tables via the existing ITSM read path (no new CMDB API); `itsm.incident.create` — calls the existing incident-creation path with the workflow's delegation/actor; both enforce their permissions via the existing permission check at dispatch; both carry `logical_operation_id` for dedup (Gate 2).
- **Catalogue v3:** seed the two actions (version 1 each), update `catalogueVersion` to 3, keep v1 and v2 rows for pinned definitions; `workflow.catalog.get` returns the latest catalogue with a `versions` history so the editor can show v1 vs v2 vs v3. (CORRECTED — was "v2": v2 is the Phase 2 / Gate 2 capability-field version; contract matrix §2.)

## 6. Electron main-process responsibilities

- **Invoker lifecycle (coordination only):** start the invoker tick when the engine is healthy and the app is open (bounded interval — see §22 P6-OD-2; the Phase 2 maintenance tick's 60 s cadence is a reference, not necessarily the invoker's cadence); in-flight guard; stop on before-quit; on engine restart, restart the tick; on tick failure, log + back off (never tight-loop).
- **Separation from the maintenance tick:** the invoker tick and the maintenance tick are two separate timers, two separate RPCs, two separate audit actors. They must never be merged into one "background loop" — merging them would let a classify-only path gain execution authority or an execution path run without its own authorization.
- **Invoker token transport (M3 — consolidated correction pass, 2026-12-04; COMPLETED in R7, 2026-12-04; full contract: `phase-2-to-final-contract-matrix.md` §8.3/§8.3a).** Dedicated per-launch 32-byte CSPRNG token on a **separate** pipe from the maintenance token: POSIX fd 4 (stdin 0, stdout 1, stderr 2, maintenance token fd 3, invoker token fd 4); Windows separate anonymous pipe with an explicit inherit list (`STARTUPINFOEX` + `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`) naming exactly `{hStdInput, hStdOutput, hStdError, hReadM, hReadI}` (R8 — stdio listed AND assigned via `STARTUPINFO` with `STARTF_USESTDHANDLES`; the allowlist is the complete inheritance boundary; per-handle table in contract matrix §8.3a). Main mints the token at spawn, writes exactly 32 bytes once, and closes its ends; the engine reads both bootstrap lines and exactly 32 bytes per token, verifies EOF for both, all inside ONE 5-second handshake deadline (monotonic clock; `TOKEN_READ_TIMEOUT`; R8 whole-handshake bound; reader-thread + `WaitForSingleObject` — full contract in Gate 1 §7.1), closes the handle/fd immediately after reading (before any spawn, before serving RPCs), and retains the token in memory only. `CreatePipe` makes both handles initially inheritable, so the parent MUST clear `HANDLE_FLAG_INHERIT` on the write handle with `SetHandleInformation(hWrite, HANDLE_FLAG_INHERIT, 0)` (abort on failure; the read-handle call is optional-but-explicit). Startup framing (ONE deterministic scheme, fixed in R7): Windows bootstrap lines on stdin, line 1 `HANDLE:<value>` (maintenance, OD-W1 approved in R6 — unchanged) and line 2 `INVOKER-HANDLE:<value>` (invoker); both lines required in Phase 6+ builds. Startup rule (ONE rule): Phase 2 — only the maintenance token exists, missing/invalid → abort, no degraded mode; Phase 6 — BOTH tokens required, missing either → abort (the degraded maintenance-only mode is recorded as rejected in contract matrix §8.3a). The token authorizes exactly `workflow.tick` (name provisional, P6-OD-1) under `workflow:invoke`; it is never in the environment, command line, logs, or RPC responses; it is never the maintenance token and never authorizes `workflow.recover`. Engine startup aborts fail-closed if either token is missing, malformed, truncated, or unreadable. Remaining implementation prerequisite (not a design deferral): proof that Electron main's spawn path supports an explicit Windows handle-inherit list (Node `child_process` does not expose `STARTUPINFOEX` — a native addon via node-addon-api, or a small Rust helper binary, is required; the choice is implementation, not architecture). The spelling prerequisite is RESOLVED as a design matter in R7.
- Main never executes workflow logic, never fires schedules itself, never writes SQLite directly.

## 7. React/TypeScript renderer responsibilities

- **Graph editor (NEW):** `@xyflow/react` (`@xyflow/react` — the only new runtime dependency in the programme, plan §18.1; verify licence, bundle impact, version compatibility, security advisories, build compatibility before adding, and record them in the release notes). Node types: step, condition, loop, parallel, wait, approval; edge types derived; deterministic auto-layout (dagre-style layered layout computed in the renderer from the tree — layout *code* lives in the renderer, layout *data* is never persisted); pan/zoom, minimap, collapse/expand containers; drag-a-node = tree mutation via the Phase 5 editing-session store (validated by Rust).
- **Synchronization:** the graph and the structured editor subscribe to the same editing-session store; switching tabs preserves the definition + version + dirty state; a save from either editor updates both.
- **Schedule UI:** trigger tab gains interval-schedule configuration (minutes input 1–10080, enabled toggle, next-fire display, last-fired display, fire history link).
- **Run overlay:** subscribes (polling on a bounded interval, not a live stream in v1) to instance state and paints node statuses; clicking a node shows its output/error (secret-free).
- The renderer must not: execute workflows, persist edges, invent node identities (node ids are step keys / node paths from Rust), or call the invoker RPC (denied by method name for renderer callers, like `workflow.recover`).

## 8. Python SDK responsibilities

- Thin wrappers: `list_schedules`, `create_schedule`, `delete_schedule`, `get_catalogue` (already exists via `workflow.catalog.get` — no change). The new actions need no SDK methods of their own (they execute inside workflows, not from the SDK).
- The SDK never fires schedules and never invokes the invoker tick.

## 9. SQLite schema and persistence requirements

Migration **v28** (revalidate number at implementation start):

| Table / change | Purpose |
|---|---|
| `workflow_schedules` (NEW, plan §14) | `id` (PK, `wf-sch-<uuid>`), `definition_id`, `definition_version` (pinned), `every_minutes` (1–10080), `enabled`, `next_fire_at`, `last_fired_at`, `created_by`, `created_at`, `updated_at`; index `(enabled, next_fire_at)` |
| `workflow_catalogue` | Seed v3 rows: `cmdb.ci.list` v1, `itsm.incident.create` v1, with permissions, schemas, simulation behaviours; `catalogueVersion` 3; v1 and v2 rows retained |
| `workflow_definitions` | No change (schedules pin a version; the definition's own versioning is unchanged) |
| No webhook tables | **Deliberately absent** — webhooks are excluded from v1 (§1) |

## 10. JSON-RPC API requirements

| Method (NEW unless noted) | Permission (PROPOSED) | Notes |
|---|---|---|
| `workflow.schedule.list/create/update/delete` | `workflow:manage` (create/update/delete), `workflow:read` (list) | Schedules are authoring objects like definitions |
| `workflow.tick` (NEW — name to confirm, see §22 P6-OD-1) | Invoker principal (dedicated token or Admin — P6-OD-1) | Bounded: timers + schedules + advances + outbox dispatch; never callable by the renderer (denied by method name) |
| `workflow.catalog.get` | `workflow:read` | Returns catalogue v3 (+ v1/v2 history) |
| `workflow.start` | `workflow:manage` (existing) | Schedule firing calls it internally with deterministic trigger ids |
| No `workflow.webhook.*` methods | — | Excluded from v1 |

Error codes: `SCHEDULE_INVALID_INTERVAL`, `SCHEDULE_DEFINITION_NOT_PUBLISHED` (schedules may only pin published versions — a schedule must not auto-run an unpublished draft), `TICK_IN_FLIGHT` (informational, not an error — the caller retries next interval).

## 11. Event and outbox requirements

- New versioned events: `molecule.workflow.schedule.created/.updated/.deleted/.fired`, `molecule.workflow.tick.completed` (summary only: counts per sub-step, no per-step detail — detail lives in the instance events). All in-tx with their state changes; payloads secret-scanned.
- The invoker dispatches the outbox for the `workflow` consumer in bounded batches; Kafka mirroring stays outbound-only. Duplicate delivery is prevented by the outbox's existing status/attempts discipline + idempotent `workflow.start` (schedule double-fire returns the existing instance).
- Schedule firing uses deterministic `trigger_event_id`s so a crash between "instance created" and "schedule row updated" cannot double-fire: on retry, `workflow.start` returns the existing instance (`duplicate: true`) and the schedule row is updated to the already-fired state.

## 12. Authorization, permissions and SoD requirements

- Schedules require `workflow:manage` to create/update/delete; only **published** definition versions may be scheduled (an unpublished draft must never auto-run — this is the schedule analogue of the Phase 4 enable gate).
- The invoker principal: see §22 P6-OD-1. Whichever shape is chosen, the invoker must hold *no* human authority: it cannot approve, cannot publish, cannot decide reconciliation verdicts. Its authority is exactly "invoke the existing execution paths", audited as `system:invoker` (a distinct actor from `system:maintenance` and `system:workflow`).
- The two new actions enforce their own permissions at dispatch (`itsm.cmdb:read`, `itsm.incident:write`); a workflow whose starter lacks the permission fails that step — the schedule/invoker never elevates the starter's permissions. Delegation rules from Phase 2 apply unchanged.
- SoD: a schedule created by user A runs as the workflow's starter identity (recorded at schedule creation), not as the invoker; approval steps inside a scheduled run still require a human approver who is not the starter (Phase 3 SoD).

## 13. Audit requirements

- Schedule create/update/delete/fire, invoker tick summaries (counts + errors, per sub-step), and new-action executions are audited (hash-chained, in-tx where a state change occurs); tick-path rows use actor `system:invoker`.
- Audit payloads pass the fail-closed `Engine::audit` boundary; a failed audit rolls the tick sub-step back (the work is retried next tick — never committed-but-unaudited).

## 14. Failure handling and recovery

- Invoker crash mid-tick: each sub-step is its own transaction; a crash leaves some sub-steps done and some not — the next tick re-runs only the due ones (timers/schedules are due-based, advances are state-based, outbox dispatch is status-based). No tick state is kept in memory.
- Missed schedule firings during downtime: fire once on the next tick (catch-up single firing, `next_fire_at` recomputed from the fire time — never a burst of backdated instances). See §22 P6-OD-3.
- Schedule pointing at a definition version that was superseded: the schedule pins a version; if that version is disabled, firing is skipped and audited (`SCHEDULE_DEFINITION_DISABLED`); the schedule is not auto-repointed.
- Graph editor crash: unsaved tree edits are lost like Phase 5 (no autosave in v1); saved versions are durable.
- XYFlow failure (library bug, render error): the structured editor remains fully functional — the graph is a *view*, and its failure must never block authoring. The editor shell must catch graph render errors and fall back to the structured tree with a visible warning.

## 15. Security boundaries and threat model

- **Invoker as a confused deputy:** the invoker runs workflows without a human present. Mitigations: it invokes only already-published, already-simulated definitions (via schedules) and already-started instances; it cannot create definitions, cannot publish, cannot approve, cannot reconcile; its token/principal is scoped to exactly one method; every invocation is audited as `system:invoker`.
- **Schedule as a persistence mechanism for a malicious definition:** a schedule keeps a bad workflow running. Mitigation: schedules pin *published* versions only, and publishing requires simulation; disabling the definition stops future firings (firing checks `enabled` at fire time).
- **Graph editor as an authority:** the graph must not become a second definition store — edges/coordinates are derived, never persisted; a tampered renderer state cannot change execution because Rust re-validates the tree on save.
- **New-action abuse:** `itsm.incident.create` in a loop could spam incidents — bounded by the loop/step caps (Phase 2) **and** by the action's own caps (M6: 10 per instance, 100 per day per schedule; cap reached → `INCIDENT_CAP_EXCEEDED`, audited; see §22 P6-OD-5 and contract matrix §8.6). Loop/step caps alone were not sufficient: a 1,000-iteration loop could otherwise create 1,000 incidents. `cmdb.ci.list` is read-only and cannot mutate.
- **Webhook exclusion:** no endpoint means no webhook attack surface in v1 — the absence is itself a security decision; it must be recorded in the release notes, not silently omitted.

## 16. Concurrency and performance considerations

- Invoker tick: bounded batches, in-flight guard, separate from the maintenance tick; a slow tick must not pile up (if a tick is still running when the next interval elapses, the next tick is skipped and counted, not queued).
- Schedule firing is idempotent (deterministic trigger ids) so overlapping invoker/main restarts cannot double-fire.
- Graph rendering: collapsed containers by default; node count capped by the 500-step definition cap; layout is O(n) layered — no force-directed simulation in v1.
- `itsm.incident.create` dedup: the ITSM adapter dedupes by `logical_operation_id` (Gate 2); if the adapter cannot dedupe, the action is refused in retryable scopes (G2-OD-3) — the Phase 6 implementation must prove which of the two holds for this action before it ships.

## 17. Backward compatibility and migration strategy

- Migration v28 additive only (`workflow_schedules` + catalogue v3 rows).
- Catalogue versions (CORRECTED in R7 — was "v2 is opt-in per definition"): v1 definitions retain v1; definitions created after v2 becomes current use v2; v2 definitions retain v2; definitions created after v3 becomes current use v3; pinned versions are retained; upgrade is explicit only (through the editor, validated by Rust — it validates all steps, never silently rewrites parameters, and the upgraded definition must be re-simulated and re-published); unknown versions fail closed (contract matrix §2).
- Event/manual triggers unchanged; `workflow.processTimers` remains available (explicit, `workflow:manage`) — the invoker *calls* it, it does not replace it.
- No existing RPC changes; `workflow.tick` and `workflow.schedule.*` are additive.
- Rollback of v28: schedules are inert without the invoker; catalogue v3 rows are ignored by older code (it reads v1/v2). Documented, not automatic.

## 18. Testing and verification strategy

- Graph/tree sync tests: every tree mutation via the graph produces the identical canonical JSON as the same mutation via the structured editor (property test over random operation sequences); edges are derived (assert no edge/coordinates columns exist in the definition JSON); layout is deterministic (same tree → same coordinates, twice).
- Graph failure fallback: force an XYFlow render error; assert the structured editor still works.
- Schedule tests: create/fire/disable/delete; restart survival (schedule fires after a restart); missed-firing catch-up (exactly one instance, never a burst); double-fire idempotency (kill mid-fire → one instance); schedule on an unpublished/disabled definition refused/skipped.
- Invoker tests: tick advances a runnable instance; tick fires due timers and schedules; tick dispatches outbox rows; tick failure in one sub-step does not abort the others; overlapping ticks do not double-execute (in-flight guard); tick never approves/publishes/reconciles (negative tests); engine restart re-establishes the invoker cleanly.
- **New-action tests:** `cmdb.ci.list` returns only permitted CIs (permission enforced); `itsm.incident.create` creates exactly one incident across a crash + retry (dedup proven); both actions' simulation stubs return labelled outputs with zero side effects.
- **Incident-cap tests (M6):** an 11th `itsm.incident.create` in one instance fails with `INCIDENT_CAP_EXCEEDED` and the instance follows the failure path; a retry of the same logical operation does not count twice; a `failed_no_effect` attempt does not consume the cap; a schedule creating 10/instance across the day stops at 100/day; a lower Admin-configured cap is enforced; raising a cap above the defaults is refused; the cap hit is audited.
- Dependency audit for `@xyflow/react`: licence, bundle size delta, advisories, build compatibility — recorded in the release notes (Phase 7).
- Regression: full suite vs baseline; clippy/fmt/typecheck clean; renderer build passes.

## 19. Dependencies on earlier phases

| Dependency | Status |
|---|---|
| Phase 2 interpreter + Gate 2 idempotency + recovery + maintenance tick (the invoker is distinct from the tick — OD-16) | Designed; must be implemented + accepted |
| Phase 3 approvals (scheduled runs still need human approvers) | Designed |
| Phase 4 simulation + publish gate (schedules pin published versions only) | Designed |
| Phase 5 structured editor + editing-session store + `expectedVersion` | Designed; the graph editor extends the same store |
| Gate 1 OD-16 (Phase 2 vs Phase 6 maintenance ownership) | Open — this phase settles it by building the invoker as specified |
| BLOCKER-4 (background processing lifecycle) | Open — this phase implements the approved split |

## 20. Acceptance criteria

1. Both editors manipulate the same definition (sync tests pass; no drift between graph and tree).
2. Graph edges are derived (no persisted edges/layout in the canonical definition).
3. No arbitrary graph execution (the graph cannot run anything the tree cannot).
4. Schedules and webhooks: schedules survive restart and fire idempotently; webhooks remain absent (asserted: no webhook route, table, or RPC exists in v1).
5. Webhook security tests: not applicable in v1 (no surface) — recorded as such, not skipped silently.
6. New actions obey permissions and dedupe (incident exactly-once-per-logical-operation proven).
7. Invoker advances execution without becoming a second engine (deletion test: remove the invoker, manual execution still works).
8. Full regression green; docs refreshed (graph editor guide, trigger reference — plan §20 items 9/5).
9. Incident-creation limits (M6): per-instance cap 10, per-schedule cap 100/day, dedup-aware counting, `INCIDENT_CAP_EXCEEDED` behavior, and audit are proven by test.

## 21. Explicit exclusions and limitations

- **Webhooks excluded from v1** (approved decision, Option A) — no endpoint, no token storage, no webhook trigger, no webhook tests. A v1.1 webhook phase needs the topology approved first (§22 P6-OD-4).
- No cron expressions (interval only, 1–10080 minutes).
- No persistent manual graph layout (auto-layout only).
- No collaborative graph editing (same `expectedVersion` rule as Phase 5).
- No new dependency besides `@xyflow/react`.
- The invoker does not replace manual `workflow.advance` / `workflow.processTimers` — those remain available.

## 22. Open decisions requiring project-owner approval

| ID | Question | Recommendation | Notes |
|---|---|---|---|
| P6-OD-1 | Invoker authorization: dedicated per-launch invoker token (like the maintenance token, OD-18/OD-21 pattern, separate method + actor `system:invoker`), or an Admin session, or reuse of the maintenance token? | Dedicated per-launch invoker token, separate from the maintenance token (separation: the maintenance token authorizes exactly one classify-only method; reusing it for execution would widen its authority) | Reusing the maintenance token is explicitly rejected — one token, one method, one permission. The invoker method name (`workflow.tick`, provisional) and its permission (`workflow:invoke`) are specified here as a recommendation; the decision remains open (the register lists P6-OD-1 as Open — CORRECTED in R7, was "confirmed here"). |
| P6-OD-2 | Invoker tick interval: same 60 s as the maintenance tick, or a distinct cadence (e.g. 30 s, matching the existing heartbeat)? | Distinct 30 s interval (execution latency matters more than classification latency), separately configurable, with the in-flight guard | The interval is a deployment tuning knob, not a semantic guarantee; missed work is due-based, so a slower tick only delays, never loses. |
| P6-OD-3 | Missed schedule firings during downtime: fire once on recovery (recommended), skip, or backfill all missed? | Fire once on recovery; never a burst | Backfilling could create a burst of duplicate automations; skipping silently loses work. One catch-up firing is the safe middle. |
| P6-OD-4 | Webhook v1.1: if the owner later wants webhooks, is the Phase 6 design input the plan §7.3 + §23.6 BLOCKER-3 mandatory requirements (auth, token rotation, replay, size/rate limits, audit, reachability, Electron vs web), with a fresh topology approval? | Yes — webhooks need their own topology approval; nothing in Phase 6 pre-builds them | This decision records the *process* for a future webhook phase, not a webhook design. |
| P6-OD-5 | `itsm.incident.create` rate discipline: per-workflow cap on incidents created (e.g. max 10 per instance), or rely on loop/step caps alone? | **Per-instance cap 10 + per-schedule cap 100/day (CORRECTED — was "rely on loop/step caps")**; Admin may configure a lower cap, never a higher one without a new owner decision | A loop of 1,000 iterations each creating an incident is bounded by the 5,000-step cap but could still create 1,000 incidents — that is incident spam, not a workflow. The cap is the safety policy (contract matrix §8.6); the owner still confirms it. |

## 23. Revision record

| Revision | Date | HEAD | Note |
|---|---|---|---|
| Phase 6 architecture (initial) | 2026-12-04 | `8542131` | First design: graph editor, schedule triggers, invoker, two new actions. Webhooks explicitly excluded from v1 (approved Option A). Incorporates plan §7/§10.2/§18.1/§23.4/§23.6, Gate 1 OD-16, Gate 2 dedup. Design only; not approved; not implemented. |
| Phase 6 architecture (consolidated correction) | 2026-12-04 | `e580460` | B1: catalogue v3 (not v2) for the two new actions — v2 is Phase 2 / Gate 2 (§1/§2/§5/§9/§10/§17 — R7 adds §2 FR-6.9). M3: invoker-token transport specified — dedicated per-launch token, separate pipe (POSIX fd 4), Windows explicit inherit list, permission `workflow:invoke`, actor `system:invoker`, never the maintenance token (§5/§6; full contract in the contract matrix §8.3; two implementation prerequisites recorded). M6: incident-creation caps — 10/instance, 100/day/schedule, dedup-aware counting, `INCIDENT_CAP_EXCEEDED` (FR-6.8, §15/§18/§20 item 9); P6-OD-5 recommendation corrected (still open). Design only; not approved. |
| Phase 6 architecture (R7 correction) | 2026-12-04 | `3a504c0` | FR-6.9 corrected to catalogue v3 (realizing the correction the consolidated row anticipated); §17 rewritten to the full v1→v2→v3 sequence. M3 COMPLETED: `SetHandleInformation` write-handle correction, 5 s bounded read, two-line startup framing (`HANDLE:` + `INVOKER-HANDLE:`), one strict startup rule, rejected degraded mode (contract matrix §8.3a); remaining prerequisite is the Electron spawn proof only. §22 P6-OD-1 "confirmed here" corrected to a recommendation (still Open). Design only; not approved; committed as `54239a9` and pushed 2026-12-04 (R8 correction). |
| Phase 6 architecture (R8 correction) | 2026-12-05 | `54239a9` | §6 invoker transport: allowlist completed to `{hStdInput, hStdOutput, hStdError, hReadM, hReadI}`; whole-handshake 5 s deadline (both lines, both reads, both EOFs); reader-thread mechanism. Design only; not approved; committed as `240a3bd`. |
