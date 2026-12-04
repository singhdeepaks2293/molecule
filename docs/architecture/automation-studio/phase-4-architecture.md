# Phase 4 — Simulation and Publishing

> **Revision header**
> **Date:** 2026-12-04 · **Inspection HEAD:** `8542131` ("Automation Studio Gate 1 Revision 5", pushed)
> **Branch:** `main` · **Schema:** v24 · **Status:** DESIGN AND RESEARCH ONLY — not approved, not implemented.
> **Design-only statement:** nothing in this document authorizes implementation. Phase 4 implementation
> requires Phases 2–3 accepted and a separate explicit implementation authorization from the project owner.
> **Verified vs proposed:** claims about current code were verified against `8542131`. Anything labelled
> **NEW / PROPOSED / DESIGN** does not exist in code today. **CODE TODAY** means verified in `rust/src/`
> at `8542131`.

## 0. Verified baseline (re-verified 2026-12-04)

| Fact | Evidence at `8542131` |
|---|---|
| No `workflow.simulate` exists; no simulation table, method, or RPC | grep `simulate|simulation` in `rust/src/` — only the catalogue note "Simulation arrives in Phase 4; no action simulates in v1" (`migrations.rs:3474-3475`, `:4112`) |
| No `[REDACTED]` masking exists anywhere; the only `redacted` hit is an allow-listed event-payload *field name* (`events.rs:601`), not a masking operation | Gate 4 §0.3 item 2 |
| The same Rust interpreter executes real workflows (Phase 2 design); simulation must reuse it with a stub runtime — there is no second interpreter to reuse or diverge from | Phase 2 document; plan §11.1 |
| Publishing today: `workflow.definition.enable/disable` (`workflow:manage` via `set_definition_enabled`); there is no `published_version` concept, no publish gate, no simulation binding | `handlers.rs:954-955`; `workflow.rs:2762-2766`; plan §14 proposed `published_version` column |
| `workflow.definition_published` is not an emitted event unless a real publisher exists (plan §23.6 §5) | Plan §23.6 |
| Simulation audit requires `workflow:manage` (plan §23.2 OD-6) | Plan §23.2 OD-6 |
| Definitions are versioned; an update always mints a new version; version rows are never mutated | `workflow.rs:2613` (`update_definition`); `docs/schema/01-json-rpc-methods.md:918` |
| Secret scanning covers definition save/dispatch (3 call sites) and audit via `validate_audit_content`; it does not cover output/snapshot writes today (Phase 2 extends it per Gate 4 §1.3) | Gate 4 §0.3 item 5 |

## 1. Purpose and scope

Let authors prove a workflow is safe *before* it can run for real: run the exact definition version through
the same Rust interpreter with a restricted stub runtime that cannot touch devices, Relay, CMDB, or ITSM;
persist the simulation separately from real instances; and gate publishing on a successful simulation bound
to the exact definition content. Publishing stays Admin-only; enabling requires a published version.

In scope: stub runtime + interpreter sharing; `workflow_simulations` persistence; `workflow.simulate` RPC;
simulated evidence/output; publish validation + `published_version`; enable gating; simulation audit
(`workflow:manage`, OD-6); the simulation disclosure rule (Gate 4 §3.7 — specified in Gate 4, implemented here).

Out of scope: editors (Phases 5–6 — the simulation *trigger* UI lives there; the engine contract is here);
approval simulation beyond labelled simulated approval outcomes; real execution changes (Phase 2 is frozen
by the time Phase 4 lands — simulation shares the interpreter, it does not fork it); retention/deletion
of simulations (out of scope for v1, plan §19).

## 2. Functional requirements

1. **FR-4.1** `workflow.simulate` (NEW RPC): params `{definitionId, version?, inputs?, variables?}`;
   runs the exact pinned definition version through the Phase 2 interpreter with the stub runtime;
   returns a simulation record id + summary. Any definition change (new version) invalidates prior eligibility.
2. **FR-4.2** Stub runtime: for every leaf action, the stub returns a deterministic, labelled stub output
   from the catalogue's `simulation` behaviour field — it never calls `execute_step_action`'s real arms,
   never submits Relay jobs, never touches CMDB/ITSM, never sends notifications, never writes device state.
   The stub boundary is a compile-time separation: the interpreter takes a runtime trait; real and stub are
   two implementations; the stub implementation contains no import of the real adapters. The simulation must
   not imply durable worker dedup (R7): a simulated `relay.job.submit` returns a labelled stub outcome and
   proves nothing about the worker's dedup behaviour — NB-1 decided (option (b), 2026-12-05, R8):
   Relay loop/retry/parallel idempotency is refused in v1, and simulation results never
   represent Relay idempotency as implemented.
3. **FR-4.3** Simulated approvals: `wait_approval` nodes in simulation produce a labelled simulated
   outcome (configurable per simulation run: approve/reject/timeout — chosen by the author for the test,
   never a real decision, never persisted as a real approval, never emitting real approval events).
4. **FR-4.4** Simulated waits/timers/signals: `wait.timer`/`wait.window` advance virtually (no wall-clock
   waiting — the simulation fast-forwards timers); `wait.signal` is satisfied only by a simulated signal
   supplied in the simulation inputs, never by a real signal.
5. **FR-4.5** Simulation output shows: execution waves, per-step status, branch results (keyed map, same
   contract as Gate 3), condition decisions (branch taken + evaluated values), loop iterations (count +
   per-iteration summary, capped display), diff previews (what *would* change, labelled as preview, never
   applied), evidence, validation warnings, failure details. Every output is marked simulated.
6. **FR-4.6** Publish gate: `workflow.definition.publish` (NEW RPC, Admin-only, `workflow:manage` — see
   §10) succeeds only if the exact `(definitionId, version, contentHash, catalogueVersion, actionVersions)`
   has a successful simulation. Any definition change invalidates prior eligibility. Publishing sets
   `published_version`; enabling (`workflow.definition.enable`) requires a published version. Execution
   always resolves to the exact published version through the version-resolution contract
   (`phase-2-to-final-contract-matrix.md` §3 — B2): a draft never executes merely because it is the
   latest version, and a missing/invalid/ambiguous published version fails closed.
7. **FR-4.7** Simulation persistence: `workflow_simulations` table (§9); simulation creates **no**
   `workflow_instances` row, **no** real outbox events, **no** Relay jobs, **no** approval rows.
8. **FR-4.8** Simulation audit: audit rows labelled `simulated: true`; writing them requires
   `workflow:manage` (OD-6); simulation audit rows live in the same hash-chained audit log (they are
   distinguishable by the label, not by a separate chain — no second audit system).
9. **FR-4.9** Simulation disclosure (Gate 4 §3.7): any surface that shows simulation results must label
   them simulated; simulated results must never be presented as real device evidence; a simulation record
   that contains secret-shaped content is refused the same way as a real output (`OUTPUT_REJECTED` path).
10. **FR-4.10** Re-simulation is cheap and repeatable: same definition + same inputs → same stub outputs
    (deterministic stubs); simulation does not consume Relay slots, does not hold leases, does not create timers.

## 3. Non-functional requirements

- **Isolation (the core property):** simulation cannot cause a real side effect even if the definition is adversarial. Proven by construction (stub runtime has no real adapters) *and* by test (simulation of a definition containing `relay.job.submit` + `itsm.incident.create` produces zero Relay jobs, zero ITSM rows, zero outbox events — asserted, not assumed).
- **Determinism:** stub outputs are deterministic functions of (action type, inputs, simulation seed); the simulation seed is recorded so a run can be reproduced.
- **Boundedness:** simulation enforces the same plan §6 limits as real execution (500 steps, depth 12, 1,000 loop iterations, 5,000 executed steps, 8 branches) — a simulation of a pathological definition fails fast with the same limit errors, and counts against no real quota.
- **Performance:** simulations run synchronously in the RPC call with a bounded step budget (advance guard applies); a simulation that would exceed the budget fails with a limit error rather than hanging the caller.
- **Labelling everywhere:** `simulated: true` on the record, on every audit row, on every output payload, and in the renderer. A consumer that ignores the label cannot mistake a simulation for a run, because simulations never appear in `workflow.listInstances` or the real outbox.

## 4. Architecture and component responsibilities

| Component | Responsibility in Phase 4 |
|---|---|
| Rust engine | Interpreter + runtime trait; stub runtime; `workflow.simulate`; publish validation; `workflow_simulations` persistence |
| Electron main | No new responsibility |
| React renderer | Simulation run view + publish controls (Admin-only, engine-decided) + simulated labelling |
| Python SDK | Thin `simulate_workflow` / `publish_workflow` wrappers |
| SQLite | `workflow_simulations` table; `published_version` column; migration v27 (revalidate number) |

## 5. Rust engine responsibilities

- **Runtime trait (NEW):** `trait WorkflowRuntime` with methods for leaf-action execution, timer/signal handling, and approval delivery. `RealRuntime` (existing `execute_step_action` arms + Relay/ITSM adapters) and `StubRuntime` (deterministic canned outputs per catalogue `simulation` field). The interpreter is generic over the runtime; the *same* interpreter code walks containers, evaluates conditions, and enforces limits in both modes. There is exactly one interpreter — no fork.
- **Stub outputs:** per action type, from the catalogue: e.g. `relay.job.submit` → `{simulated: true, jobId: "sim-<uuid>", status: "submitted"}` (a fake id clearly namespaced `sim-`, never a real job id shape); `notification.send` → `{simulated: true, delivered: false, reason: "simulated"}`; `itsm.incident.create` → `{simulated: true, incidentId: "sim-INC-..."}`; `cmdb.ci.list` (Phase 6 action) → empty list with `simulated: true` until the action exists, then its stub. Stub outputs are secret-scanned before persistence like real outputs.
- **Simulation runner:** `simulate_definition`: validates the definition (same validation as dispatch, including NEVER list, limits, secret scan), creates a simulation record (`status: running`), drives the interpreter to a terminal state (fast-forwarding timers, resolving waits per FR-4.4), records per-step results + waves + branch maps + condition decisions, and finalizes the record (`succeeded`/`failed`) with a content hash binding (§9). All in bounded steps; no outbox writes; no instance rows.
- **Publish validation:** `publish_definition`: recomputes the content hash of the pinned version; looks up the latest successful simulation bound to `(definitionId, version, contentHash, catalogueVersion, actionVersions)`; refuses (`PUBLISH_REQUIRES_SIMULATION`) if none exists; sets `published_version` + emits `molecule.workflow.definition.published` (this is the real publisher whose existence plan §23.6 §5 requires — the event is emitted here for the first time) + audit row, all in one tx.
- **Enable gating:** `set_definition_enabled` gains the rule: enabling requires `published_version IS NOT NULL`; enabling an unpublished definition is refused (`DEFINITION_NOT_PUBLISHED`). Disabling stays ungated (an Admin can always stop a workflow).
- **Determinism:** the simulation seed is derived from `(definitionId, version, contentHash)` by default, overridable by an explicit `seed` param for reproducibility testing; the seed is stored on the record.

## 6. Electron main-process responsibilities

- None new in Phase 4. Main never runs simulations (they are engine RPCs), never publishes, never bypasses the gate.

## 7. React/TypeScript renderer responsibilities

- **Simulation view (NEW):** run a simulation from a definition (inputs form), show waves/step statuses/branch maps/condition decisions/loop summaries/diff previews/evidence/warnings/failures — every panel labelled "Simulated". Show the binding (definition version + content hash + catalogue version) and whether the current version is publish-eligible.
- **Publish controls (NEW, Admin-only display):** publish button enabled only when a successful simulation exists for the exact current version (the renderer *displays* eligibility from `workflow.simulate` results / a `workflow.definition.get` field; the engine enforces it — a forged publish RPC without a simulation is refused).
- **Run-view separation:** simulations never appear in the real runs list; the simulation history is its own list, visually distinct (badge, muted styling, "Simulated" prefix on every row).
- The renderer must never present a simulation as real evidence, and must never call the real `workflow.start` path from the simulation view.

## 8. Python SDK responsibilities

- Thin wrappers: `simulate_workflow(session_id, definition_id, version?, inputs?, seed?)`, `list_simulations`, `get_simulation`, `publish_workflow(session_id, definition_id, version)`. Same session + `_call` pattern. The SDK never runs a local simulation and never fakes publish eligibility.

## 9. SQLite schema and persistence requirements

Migration **v27** (revalidate number at implementation start):

| Table / change | Purpose |
|---|---|
| `workflow_simulations` (NEW) | `id` (PK, `wf-sim-<uuid>`), `definition_id`, `definition_version`, `content_hash` (SHA-256 of canonical definition JSON), `catalogue_version`, `action_versions_json`, `inputs_json` (secret-scanned), `seed`, `status` (`running`/`succeeded`/`failed`), `result_json` (waves, steps, branches, decisions, diff previews, warnings — secret-scanned, capped), `error_code`, `created_by`, `created_at`, `completed_at`, `simulated` (= 1 always, belt-and-braces); index `(definition_id, definition_version, status)` |
| `workflow_definitions` additions | `published_version` (INTEGER, nullable) — the version currently published, if any |
| `workflow_instances` / `workflow_exec_nodes` | No change; simulations create no rows here |
| `workflow_approvals` | No change; simulated approvals create no rows here |

Content hash: SHA-256 over the canonical definition JSON exactly as stored (same bytes the dispatch path validates), so a hash match proves the simulated bytes are the publishable bytes.

## 10. JSON-RPC API requirements

| Method (NEW unless noted) | Permission | Notes |
|---|---|---|
| `workflow.simulate` | `workflow:manage` (simulation is an authoring operation — OD-6) | `{definitionId, version?, inputs?, variables?, seed?, simulatedApprovals?}` → simulation record summary |
| `workflow.simulation.get` | `workflow:read` | Full record incl. result |
| `workflow.simulation.list` | `workflow:read` | By `definitionId`, paginated |
| `workflow.definition.publish` | `workflow:manage` (Admin-only via role — publishing is Admin-only per plan §3 D-4; the permission is `workflow:manage` which only Admin holds today) | `{definitionId, version}` → updated definition; refuses without a bound successful simulation |
| `workflow.definition.enable` / `.disable` | `workflow:manage` (existing) | Enable gains the published-version rule (§5); disable unchanged |
| `workflow.definition.get` | `workflow:read` (existing) | Gains `publishedVersion` + `publishEligible` (derived from the latest bound simulation) in the response |

Error codes: `PUBLISH_REQUIRES_SIMULATION`, `DEFINITION_NOT_PUBLISHED`, `SIMULATION_FAILED`, `SIMULATION_LIMIT_EXCEEDED`.

## 11. Event and outbox requirements

- Simulations emit **no** real outbox events. Simulation progress is visible only via the simulation record + RPC polling (no streaming in v1).
- Publishing emits `molecule.workflow.definition.published` (NEW, versioned) in the same tx as setting `published_version`, with `definitionId`, `version`, `contentHash`, `simulationId`. This is the first real emission of this event type (plan §23.6 §5 satisfied here).
- Simulation audit rows (`simulated: true`) go to the hash-chained audit log, not the outbox.

## 12. Authorization, permissions and SoD requirements

- Simulation requires `workflow:manage` (OD-6): it is an authoring operation, not a read. A `workflow:read` holder can *view* simulation results but cannot run one.
- Publishing is Admin-only (`workflow:manage`, held only by Admin today). The publisher need not be the simulation author — but the simulation must be bound to the exact version being published, so a publisher cannot publish untested bytes by reusing someone else's simulation of different bytes.
- SoD: the author of a definition may simulate it; the publisher may be the same Admin (publishing is an Admin act, not an approval) — but a definition's *approval* (Phase 3) and its *publishing* remain separate operations by separate mechanisms. No workflow may publish itself.
- The stub runtime has no permissions beyond reading the definition and the catalogue; it holds no Relay/ITSM/device authority.

## 13. Audit requirements

- Simulation runs, publish decisions, and enable/disable changes are audited (hash-chained, in-tx where a state change occurs), each labelled `simulated: true` where applicable, naming the human actor.
- A failed publish attempt (no bound simulation) is audited as a refused operation (actor + definition + version + reason), so gate-bypass attempts are visible.
- Audit payloads pass the fail-closed `Engine::audit` boundary.

## 14. Failure handling and recovery

- Simulation crash mid-run: the simulation record stays `running` with a `started_at`; recovery marks stale `running` simulations `failed` with `SIMULATION_INTERRUPTED` on the next simulation list/get (lazy repair, no background job) — simulations are cheap to re-run, so no resume machinery is built for them.
- Publish race: two Admins publishing the same version concurrently — one wins, the other gets the already-published state (idempotent: publishing an already-published identical version succeeds as a no-op and returns the definition).
- Definition updated after simulation: the new version has no bound simulation; publish is refused until it is simulated. There is no "carry over" of eligibility.
- Stub failure (an action with no stub behaviour in the catalogue): simulation fails that step with `SIMULATION_UNSUPPORTED` and the run is marked failed — the author must fix the catalogue entry (Phase 6) or remove the step; the failure never falls back to real execution.

## 15. Security boundaries and threat model

- **The isolation boundary is the whole point of this phase.** Attack: an adversarial definition that tries to escape the stub (e.g. an action type whose real arm is reachable from the stub path, a template that smuggles a real dispatch, a `wait_approval` that forges a real approval). Defences: (1) compile-time separation — the stub runtime cannot name the real adapters; (2) the interpreter never branches on a "real vs simulated" flag inside leaf execution — the runtime is injected once at the top; (3) tests assert zero side effects for adversarial definitions; (4) code review gate: any new leaf action must add a stub behaviour or explicitly fail simulation.
- **Simulation as a confusion attack:** simulated outputs shown as real evidence. Defence: labelling at every layer (record, audit, RPC response, UI) + simulations excluded from real lists/outbox.
- **Publish-gate bypass:** forged `workflow.definition.publish` without a simulation; tampered `content_hash`; simulation of version N used to publish version N+1. Defences: hash recomputed at publish time from stored bytes; binding includes version + catalogue + action versions; the check and the set are one tx.
- **Secret leakage through diff previews:** a diff preview showing what *would* change must not include secret values — previews are secret-scanned like outputs; a violation fails the simulation with `OUTPUT_REJECTED`.

## 16. Concurrency and performance considerations

- Simulations are synchronous RPCs with a bounded step budget; concurrent simulations are serialized by the engine's single-threaded execution model (same as real advances) — no new threads.
- Simulation does not hold the instance lease machinery, does not consume Relay slots, does not write timers.
- The `workflow_simulations` table is append-only; list queries are indexed and paginated; no retention deletion in v1 (plan §19).

## 17. Backward compatibility and migration strategy

- Migration v27 additive only (`workflow_simulations` + nullable `published_version`).
- **Grandfathering of pre-publication enabled definitions (B2 — CORRECTED, consolidated correction
  pass, 2026-12-04).** The previous revision left existing enabled definitions at
  `published_version = NULL` with no rule for how their executable version was identified, validated,
  or established — an enabled definition with no published version has no deterministic execution
  behavior under the §3 resolution contract. The deterministic upgrade procedure is
  `phase-2-to-final-contract-matrix.md` §3 (migration v27, explicit audited step, not lazy): for each
  definition with `enabled = 1` and `published_version IS NULL`, record a grandfather record (legacy
  version number, content hash of the stored bytes, pinned catalogue version); validate the legacy
  bytes with current validation (secret scan, NEVER list, limits, known catalogue version); if valid,
  set `published_version` to the legacy version without minting a new version or changing a byte, mark
  `grandfathered = 1`, and audit `workflow.definition.grandfathered`; if invalid, disable the definition
  and surface it to an operator; if the original content cannot be reconstructed, do **not** invent a
  version — disable and require author action. After grandfathering, a new version requires simulation +
  publication, and disabling then re-enabling requires a published version. Previously-enabled
  definitions keep running (enablement is not retroactively revoked). This procedure implements the
  recommended "keep running" policy; P4-OD-2 (keep running vs force re-publish) remains an open owner
  decision on the policy, and if the owner chooses "force re-publish", step (3) is replaced by disabling
  until published. Documented in the Phase 7 migration guide; the upgrade path must be tested (existing
  enabled definitions continue to execute; only re-enable is gated).
- No existing RPC signature changes; `workflow.definition.get` gains two additive response fields.
- Catalogue `simulation` behaviour fields already exist in v1 (Phase 1 seeded them); Phase 4 implements the runtime that honours them.

## 18. Testing and verification strategy

- **Isolation tests (mandatory):** for each of the 13 actions, simulate a definition using it and assert zero real side effects (zero Relay jobs, zero ITSM rows, zero notifications sent, zero outbox events, zero instances, zero approvals). Adversarial definitions: nested containers calling side-effect actions; `relay.job.submit` inside a loop inside a parallel branch; a definition that would approve itself.
- **Sharing tests:** the same definition produces identical container/branch/condition behaviour in simulation and real execution for the pure parts (condition decisions, loop counts, branch maps) — modulo stub outputs. A divergence is a bug in the shared interpreter.
- **Gate tests:** publish without simulation refused; publish after simulation of a *different* version refused; publish after definition edit refused; enable of unpublished refused; disable still works; re-publish of the same version is an idempotent no-op.
- **Disclosure tests (Gate 4 §3.7):** simulation results carry `simulated: true` at every layer; simulated outputs never appear in `listInstances` or the outbox; a secret-shaped stub output is refused (`OUTPUT_REJECTED`).
- **Boundedness tests:** simulation of the Gate 5 pathological definition fails fast with limit errors and creates no real state.
- **Regression:** full suite vs baseline; clippy/fmt/typecheck clean.

## 19. Dependencies on earlier phases

| Dependency | Status |
|---|---|
| Phase 2 interpreter (shared interpreter + runtime injection point) | Designed; must be implemented + accepted first — the runtime trait is a Phase 2 design decision carried here, not a redesign |
| Phase 2 limits + Gate 4 secret rules | Designed; reused |
| Phase 3 approvals (simulated approval outcomes are labels, not real decisions) | Designed; simulation must not create real approval rows |
| Gate 4 §3.7 simulation disclosure | Specified in Gate 4; implemented here |
| Catalogue `simulation` behaviour fields | Seeded in Phase 1 |

## 20. Acceptance criteria

1. Simulation never executes real side effects (isolation tests pass for all 13 actions + adversarial definitions).
2. Simulation is distinguishable everywhere (record, audit, RPC, UI, lists, outbox).
3. Failed simulation blocks publishing; definition changes invalidate eligibility.
4. Real execution and simulation remain isolated (no shared rows, no shared events).
5. Publish + enable gating works end-to-end, including the upgrade path for pre-existing enabled definitions (grandfathering procedure, contract matrix §3).
6. Full regression green; docs refreshed.

## 21. Explicit exclusions and limitations

- No streaming/live simulation progress (polling only in v1).
- No simulation retention/deletion policy (out of scope, plan §19).
- No "what-if" against live device state — stubs are canned, not live reads. A simulation cannot prove a device will accept a change; it proves the workflow logic is sound.
- No simulated Relay job *results* beyond canned outputs (no fake device responses).
- No approval-policy simulation beyond labelled approve/reject/timeout outcomes.
- Publishing does not review content for correctness beyond the simulation gate — Admin judgement is still required (human review of publishing is out of scope for v1, plan §19).

## 22. Open decisions requiring project-owner approval

| ID | Question | Recommendation | Notes |
|---|---|---|---|
| P4-OD-1 | Simulation permission: `workflow:manage` (OD-6) — or a narrower `workflow:simulate`? | Keep `workflow:manage` per OD-6 | **APPROVED — already decided in the approved decision record §OD-6 ("Decision: Require `workflow:manage`"; plan §23.2 OD-6). Do not put to the owner again. (Not to be confused with Gate 1 OD-6, the `$secretRef` dispatch-time refusal — a different decision with the same number.)** |
| P4-OD-2 | Pre-existing enabled definitions after upgrade: keep running (recommended) vs force re-publish before next run? | Keep running; gate only re-enable | Forcing re-publish would stop production automations on upgrade. Owner confirms the upgrade behaviour. |
| P4-OD-3 | Simulated approval outcome selection: author picks approve/reject/timeout per run, or a fixed default (approve)? | Author picks per run (default approve) | A fixed default would hide the reject/timeout paths from testing. |
| P4-OD-4 | Simulation record retention: keep forever in v1, or a cap (e.g. latest 50 per definition)? | Keep forever in v1; retention designed separately (plan §19 excludes automatic retention deletion until separately designed) | A cap is a deletion policy and needs its own design. |
| P4-OD-5 | Should `workflow.definition.get`'s `publishEligible` be computed live or cached on publish? | Computed live from the latest bound simulation at read time | Caching risks staleness; the query is indexed and cheap. |

## 23. Revision record

| Revision | Date | HEAD | Note |
|---|---|---|---|
| Phase 4 architecture (initial) | 2026-12-04 | `8542131` | First design: shared-interpreter simulation, stub runtime, publish gate, enable gating. Incorporates plan §11/§23.2 OD-6, Gate 4 §3.7, Phase 2 interpreter. Design only; not approved; not implemented. |
| Phase 4 architecture (consolidated correction) | 2026-12-04 | `e580460` | B2: deterministic grandfathering procedure for pre-publication enabled definitions (§17; authoritative matrix §3); version-resolution contract referenced (FR-4.6). 6.1: P4-OD-1 marked APPROVED, citing the approved decision record §OD-6 (simulation requires `workflow:manage`) — removed from the unresolved count. Design only; not approved. |
| Phase 4 architecture (R7 correction) | 2026-12-04 | `3a504c0` | FR-4.2: simulation must not imply durable worker dedup — a simulated `relay.job.submit` proves nothing about the worker's dedup behaviour (NB-1 stays open). Design only; not approved; committed as `54239a9` and pushed 2026-12-04 (R8 correction). |
| Phase 4 architecture (R8 correction) | 2026-12-05 | `54239a9` | NB-1 DECIDED (option (b)): simulation must not imply Relay loop/retry/parallel idempotency; the refusal rule is the decided v1 contract. Design only; not approved; committed as `240a3bd`. |
