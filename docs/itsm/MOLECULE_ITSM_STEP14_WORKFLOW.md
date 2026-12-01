# Molecule ITSM — Step 14 Workflow Engine Foundation

**Status: DONE and verified 2026-12-02 (engine + renderer UI).**
Rust engine + renderer UI; no new crate, no listener, no
Python, no simulated success anywhere in production code.
The UI pass (same step, 2026-12-02) adds the `workflow.*`
methods to `src/shared/ipc.ts`, `src/preload/preload.ts` and
`src/renderer/lib/webBridge.ts`, `src/renderer/lib/step14.ts`
(labels / NEVER list / honesty helpers), and the pages
`src/renderer/pages/Workflows.tsx` and
`src/renderer/pages/WorkflowInstances.tsx` (routes
`/app/workflows`, `/app/workflow-instances`, ITSM nav section).
See §13 for the UI contract.

Files: `rust/src/workflow.rs` (engine + unit tests),
`rust/src/migrations.rs` (migration v16),
`rust/src/engine.rs` (permissions + restart-recovery hook),
`rust/src/events.rs` (WORKFLOW allow-list, `workflow` consumer,
ECA `workflow.start`), `rust/src/kafka.rs` (topic),
`rust/src/itsm.rs` (five `*_as` change-operation internals +
`change_execution_facts`), `rust/src/handlers.rs` (15 methods +
`workflow-engine` health entry), `rust/src/main.rs` (`mod workflow`),
`rust/tests/workflow_step14_tests.rs` (stdio integration tests),
`scripts/step14-verify.mjs` (57-check smoke script).

## 1. What Step 14 builds

A synchronous workflow engine that runs versioned, event-triggered
multi-step workflows against the *existing* engine operations —
one code path, permissions enforced once. A workflow step never
calls a back door: `itsm.change.*` steps call the same internal
operations the UI/API call (`request_approval_as`,
`schedule_change_as`, `check_conflicts_as`,
`start_precheck_as`, `complete_precheck_as` in `itsm.rs` —
public wrappers keep the session check, `*_as` internals take a
`&SessionCtx`); `sla.evaluate` calls the existing
`evaluate_sla_internal`; `notification.send` enqueues
`itsm.notification.sent` through the existing emitter.

## 2. Migration v16 (forward-only, checksummed)

- **Tables** (exactly as briefed): `workflow_definitions(id,
  version, name, enabled, trigger_json, steps_json, created_by,
  created_at, PRIMARY KEY (id, version))`;
  `workflow_instances(id, definition_id, definition_version,
  status, trigger_event_id, correlation_id, aggregate_type,
  aggregate_id, state_json, current_step, started_by,
  authorized_by, created_at, updated_at, completed_at, UNIQUE
  (definition_id, trigger_event_id))` — the UNIQUE pair is the
  idempotency key: a replayed/redelivered trigger can never
  create a second instance; `workflow_steps(id, instance_id,
  step_key, status, attempt, max_attempts, next_attempt_at,
  idempotency_key UNIQUE, locked_by, lease_expires_at,
  input_ref, output_ref, error_code)`; `workflow_timers(id,
  instance_id, fire_at, purpose, fired)`; `workflow_signals(id,
  instance_id, name, payload_json, consumed, created_at)`.
- **Event registry:** 20 `molecule.workflow.*` types at v1
  (§6) — registry total 148 → 168.
- **Grants seeded for existing DBs** (`INSERT OR IGNORE INTO
  role_permissions`, same pattern as earlier steps):
  `workflow:read` for Admin/Operator/Read-Only,
  `workflow:manage` for Admin, `workflow:signal` for
  Admin/Operator. (New grants are also in `ALL_PERMISSIONS` and
  the built-in role lists in `engine.rs`.)
- **9 seed definitions** (§7), version 1, enabled, created by
  `migration-v16`.

## 3. Methods and permissions

15 new JSON-RPC methods — **343 → 358 total** (measured in
`handlers.rs`: every name in `is_known_method` has a dispatch
arm; see §10 for the count correction).

| Method | Permission | Notes |
|---|---|---|
| `workflow.definition.create` | `workflow:manage` | Validates trigger (registered event type), steps, NEVER list (§4) |
| `workflow.definition.update` | `workflow:manage` | Always mints a new version; old versions retained |
| `workflow.definition.list` | `workflow:read` | Latest version per id |
| `workflow.definition.get` | `workflow:read` | Optional `version`; includes version history |
| `workflow.definition.enable` / `.disable` | `workflow:manage` | Emits `enabled` / `disabled` |
| `workflow.start` | `workflow:manage` | Via the `WorkflowEngine` trait; `duplicate:true` on re-start |
| `workflow.signal` | `workflow:signal` | Consumes a named signal on a waiting instance |
| `workflow.cancel` | `workflow:manage` | Non-terminal instances only |
| `workflow.describe` | `workflow:read` | Instance + definition + steps + timers + signals |
| `workflow.getInstance` | `workflow:read` | Instance summary only |
| `workflow.listInstances` | `workflow:read` | Filters: `definitionId`, `status` |
| `workflow.advance` | `workflow:manage` | Refuses while a step is in `state-check` |
| `workflow.processTimers` | `workflow:manage` | Fires due `workflow_timers` rows |
| `workflow.checkStep` | `workflow:manage` | `outcome`: `completed` / `failed` / `retry` — the only way past `state-check` |

New permissions: `workflow:read` (Admin/Operator/Read-Only),
`workflow:manage` (Admin), `workflow:signal`
(Admin/Operator). `health.list` gains a `workflow-engine`
entry.

**Rules:** state transition + `molecule.workflow.*` event +
audit row in ONE transaction (domain row + audit row + event
row); side effects via the outbox pattern only; causation_id
chains, max chain depth 5, loop guard (§5); instances pin
their definition version; definitions are immutable once
instances exist (update mints a new version); permission is
checked per step at run time, not definition time;
unsupported constructs return `UNSUPPORTED_CAPABILITY`;
windows reuse the existing calendar/DST machinery (no second
time model). Step params resolve `$input.<path>` from instance
input, `{{entity.id}}`, `{{entity.type}}`,
`{{trigger.event_id}}`, `{{correlation_id}}`,
`{{aggregate.id}}`, `{{instance.id}}` placeholders, and
`policyFrom` / `resultsFrom` indirections (the operator
supplies the real policy/results at launch — a static
`"passed"` precheck result would be faked verification, so
`completePrecheck` takes results from input).

## 4. Service identity `system:workflow` and the NEVER list

Modelled on `system:eca`: not a user/role, no session/password/
TOTP, fixed permission set — `itsm.change:read`,
`itsm.change:write`, `itsm.sla:read` only. It acts only on a
delivered event, an owned timer, or a signal.

**NEVER list** (`NEVER_ACTION_TYPES` in `workflow.rs`,
enforced at definition-save time AND at step-dispatch time —
defense in depth, so a hand-edited definition row cannot
bypass the save-time check; a denied attempt is audited with
the rule named `workflow.never-list`): `itsm.change:approve`,
`itsm.approval:decide`, secrets read/rotate, AAA writes,
verifying a change it executed (R3), executing a change it
approved (R2). R2/R3 are structural as well: no approve or
verify action type exists in the Step 14 action set, and the
relay refuses before any execution (§5). Save-time NEVER-list
refusals return `PERMISSION_DENIED`; supported-but-
unimplemented actions (`automation.render`, `human.task`)
return `UNSUPPORTED_CAPABILITY` at run time — different
errors for different facts.

## 5. Delegated execution (DECIDED W2)

Device execution is NOT granted to `system:workflow` by
default. Execution runs under a delegation recorded on the
instance (`state_json.delegation = {executor, changeId,
expiresAt}`, `authorized_by` column): an eligible human
executor (`itsm.change:execute` + `aaa.apply:request`)
authorizes the execution phase for a specific change; the
workflow acts as their agent for that change only.

`relay.job.submit` validates the delegation at dispatch time
(`validate_delegation`) and FAILS CLOSED — refuses the step,
audits `workflow.delegation.refused` (result `denied`) — if
any check fails: no delegation, delegation change mismatch,
expired delegation, executor missing/revoked/suspended, executor
lacks either permission, executor is an approver of the change
(SoD R2), change not in an executable state. A delegation that
IS supplied at `workflow.start` is also validated at start
time (fail fast); an absent delegation fails closed at the
relay step itself. Precheck steps run under the delegation
context (re-validated at dispatch).

**`relay.job.submit` + SIMULATED RELAY — test double only.**
There is no real Relay in Step 14. In production code paths
the step validates envelope/delegation and then REFUSES with
error code `RELAY_NOT_IMPLEMENTED` (job status
`"simulator-refused"`) and NEVER writes execution evidence
into any change record (never calls `recordExecution` /
`verify`). The simulated Relay that lets the engine advance in
tests lives ONLY under `#[cfg(test)]`
(`simulated_relay::simulated_job_outcome`, labelled SIMULATED
in every event/result it produces) and is never reachable from
a production JSON-RPC method. No simulated success anywhere in
production.

**Loop guard vs redelivery (defect found and fixed during
Step 14 verification, 2026-12-02).** `guard_chain` used to
refuse when the definition already had an instance whose
`trigger_event_id` was anywhere in the triggering event's
causation chain — including the trigger event itself. A
redelivered trigger was therefore swallowed as a loop-guard
skip and `trigger_skipped_duplicate` was never emitted. The
guard now looks only at the chain's ANCESTORS (chain[1..]): a
redelivery of the exact same trigger event passes the guard
and the idempotent duplicate path in `start_from_event`
returns the existing instance and emits
`trigger_skipped_duplicate`. A descendant event (one the
definition's own instance caused) still refuses with
`loop-guard`. Unit test `loop_guard_refuses_same_definition_in_chain`
was rewritten to assert both cases.

## 6. Events — 20 `molecule.workflow.*` types (all v1)

`definition_created`, `definition_updated`, `enabled`,
`disabled`, `trigger_matched`, `trigger_skipped_duplicate`,
`started`, `step_started`, `step_completed`, `step_failed`,
`step_retried`, `waiting`, `signal_received`, `timer_fired`,
`compensation_started`, `compensation_completed`, `completed`,
`failed`, `cancelled`, `resumed_after_restart`.

- Registered in `event_schemas` (additive v1); Kafka topic
  `molecule.workflow.events.v1` (keyed by instance id) in
  `kafka.rs::topic_for`. Kafka mirrors workflow events outward
  and is NEVER on a workflow's critical path.
- Payloads: ids, states, codes, counts only — no configs,
  command text, device output, credentials or free text. The
  free-text `reason` is deliberately NOT in the `failed` event
  payload (the message lives in the audit row). Every mutating
  method emits its event in the same transaction; rollback
  removes the event; secret-shaped payloads refused (existing
  secret scan, 256 KiB cap).
- Outbox consumer `"workflow"`: added to `consumers_for`
  (always registered) + `process_delivery` arm +
  `outbox_dispatch` `only_consumer` validation. `apply_event`
  matches enabled latest-version definitions by trigger
  `eventType`, evaluates the condition via the shared
  `events::eval_condition`, enforces chain depth + loop guard,
  starts idempotently, advances synchronously. Per-aggregate
  ordering holds; a gap pauses delivery (existing consumer
  contract).
- ECA action `workflow.start`: added to `validate_actions`
  (needs `definitionId`) and `execute_action` in `events.rs`
  → `workflow::start_from_eca`. Unknown/disabled definition =
  refused with a clear error (`workflow.start refused:
  workflow definition '…' does not exist`), recorded in
  `eca_rule_runs`, never silently skipped.

## 7. Seed workflows (9, version 1, enabled)

| Id | Trigger | Steps (honest refusals noted) |
|---|---|---|
| `wf-standard-change-execution` | `itsm.change.approved` | checkConflicts → startPrecheck → completePrecheck (results from input) → relay.job.submit (refuses `RELAY_NOT_IMPLEMENTED`) |
| `wf-emergency-change` | `itsm.change.created` + `changeType==emergency` | notify requester → requestApproval (policy from input) → wait.signal `ecab-decision` → relay |
| `wf-approval-escalation` | `itsm.change.approval_requested` | wait.timer 3600s → notify approvers |
| `wf-scheduled-config-backup` | `itsm.change.scheduled` | notify owner |
| `wf-discovery-run-per-relay-group` | `itsm.cmdb.reconciliation_completed` | automation.render (`UNSUPPORTED_CAPABILITY` until Step 17) → notify |
| `wf-relay-enrollment-approval` | `molecule.network.server_group_changed` | notify members → wait.signal `enrollment-approved` |
| `wf-failed-verification-recovery` | `itsm.change.verification_failed` | notify executor; compensation: notify + human.task (`UNSUPPORTED_CAPABILITY`) |
| `wf-sla-breach-followup` | `itsm.sla.breached` | sla.evaluate → notify group+manager |
| `wf-drift-remediation-proposal` | `itsm.change.ci_conflict_detected` | notify owner; NEVER auto-applies |

Steps referencing not-yet-built capabilities (render, relay
execution, discovery) are present but refuse honestly at run
time — never silently skipped. Note: `wf-sla-breach-followup`
fires on the same `itsm.sla.breached` event as ECA seed rule 2
(`itsm.sla.breach-notify`), so a breach now produces two
legitimate notifications — one from `system:eca`
(`subjectRef: "sla-breach"`) and one from `system:workflow`
(`subjectRef` = trigger event id). The Step 5 test
`eca_seed_rule_1_evaluates_sla_and_rule_2_notifies_breach`
was scoped to the ECA actor for that reason (test-only
change; rule 2's behaviour is unchanged).

## 8. Restart recovery and compensation

`restart_recovery(conn, instance_id)` runs in `Engine::open`
after migrations + instance-id creation; a failure aborts
startup. It scans non-terminal instances, expires stale step
leases (step `running` with an expired or missing lease),
marks those steps `state-check`, records uncertain steps in
`state_json.uncertainSteps`, emits `resumed_after_restart` in
the same transaction. Idempotent (a second run emits nothing).
`workflow.checkStep` (outcome `completed` / `failed` /
`retry`, audited) is the only way past `state-check`;
`workflow.advance` refuses while a step is in `state-check` —
never a blind re-execute.

Compensation: definition `steps_json` shape is `{"steps":
[…], "compensation": […]}` (a bare array is also accepted).
On instance failure, compensation steps run via the same
executor; the outcome (`completed` / `partial`) is recorded
in the `compensation_completed` event.

Timers: `wait.timer` / `wait.window` create owned
`workflow_timers` rows in the SAME transaction as the waiting
transition; `workflow.processTimers` fires due timers (marks
the step completed, emits `timer_fired`, advances the
instance). `wait.window` reuses the existing `valid_timezone`
+ UTC instants (`notBefore` / `notAfter`); full tz-aware
window evaluation is OPEN-14-3.

## 9. Verification (2026-12-02, this sandbox)

- `cargo test --release`: **259 tests, 0 failed** — 106 unit
  (incl. 9 workflow unit tests) + 153 integration (incl. 8 new
  `workflow_step14_tests.rs` stdio tests over the real binary).
- `cargo clippy --release --all-targets`: **0 warnings**.
  `cargo fmt --check`: clean.
- `node scripts/step14-verify.mjs`: **57 checks, 0 failed**,
  exit 0 — fresh temp data dirs, setupFirstAdmin/login,
  create + start + signal + cancel, idempotent re-start,
  timers, NEVER-list denials, relay honest refusal with a
  valid delegation on an approved+scheduled change (no
  execution evidence), delegation failure via suspended
  executor (audited), restart-recovery path with a tampered
  lease (state-check → checkStep retry → signal → completed;
  second restart emits nothing), audit chain valid.
- `cargo build --release`: clean. No new crate
  (`Cargo.toml` / `Cargo.lock` untouched). No listener, no
  Python.
- Not verified here: live host run (Docker unavailable in the
  sandbox — same standing note as Steps 2–13); no real Relay
  (Step 15+); no live-tenant behaviour anywhere. The UI pass
  (2026-12-02) adds: `npm run typecheck` clean, `npm run build`
  clean (renderer bundle 1,075.73 kB, 263.73 kB gzip; baseline
  1,031.35 kB / 253.13 kB gzip at `4d5dac8`), `node
  scripts/step14-verify.mjs` 57/57 re-run after the UI change,
  `bash scripts/docker-check.sh` 2 passed / 0 failed, and a
  14-check web-bridge smoke over the real `/api/rpc` path
  (list/get/create/start/timer/duplicate/describe/processTimers/
  health — all passed, incl. the honest failure of a manual start
  of the payload-dependent `wf-scheduled-config-backup` seed,
  OPEN-14-1). No logged-in click-through of the new pages in
  Electron yet (see §13).

## 10. Method-count correction (2026-12-02)

The README and MEMORY recorded "201 JSON-RPC methods
(measured truth)" for the Steps 2–13 engine. That count was
wrong: it was the lowercase-only subset produced by a
case-sensitive counting pattern, which dropped every camelCase
method name (`itsm.change.requestApproval`,
`workflow.getInstance`, …). Re-counted at baseline commit
`8800c6d`: `is_known_method` lists **343** names, all routed
in `dispatch`. Step 14 adds 15 → **358 total**. The README's
per-step tallies (251, 287, …) were already known-wrong for
the same reason and remain so; only the 343 → 358 figures in
this doc are measured.

## 11. Defects found and fixed during Step 14

1. **Loop guard swallowed redeliveries** (§5) — guard now
   checks ancestors only; duplicate path emits
   `trigger_skipped_duplicate`; unit test rewritten for both
   cases. Found by the replay-safety integration test.
2. **Refactor collateral in `itsm.rs`** — a range-based
   `&ctx` → `ctx` edit leaked into `decide_approval` /
   `revoke_approval` (owned `ctx`), breaking the build with 4
   type errors; the 4 lines were reverted and the diff
   re-checked (only the 5 intended `*_as` changes remain).
3. **Step 5 ECA test went order-dependent** — the new
   `wf-sla-breach-followup` seed emits a second notification
   for the same breach; the test now scopes rule 2's
   notification to actor `system:eca` (§7).
4. **Test-expectation mismatches (test-only, engine
   correct):** NEVER-list save-time refusals are
   `PERMISSION_DENIED` (not `UNSUPPORTED_CAPABILITY`, which
   is for supported-but-unimplemented actions); the validation
   error code is `VALIDATION_FAILED`; definition steps use
   `"type"` (not `"action"`), `wait.signal` params use
   `signalName`, notification params use `to`; trigger event
   types must be registered (`"manual"` is not — manual
   definitions use a registered type; RPC start ignores the
   trigger); `health.list` entries carry `service`/`state`;
   a relay step without a delegation starts the instance and
   fails the step at dispatch (a *supplied* delegation is
   validated at start too); `audit.verifyChain` is the method
   name (not `audit.verify`).

## 12. Open items

- **OPEN-14-1** — notification recipients resolve from the
  triggering event payload only; no record-based recipient
  resolution yet (ECA OPEN-10/OPEN-11 apply equally — group
  fan-out, in-app inbox/delivery channel undecided).
- **OPEN-14-2** — no dedicated delegate/rotate-delegation
  method or `delegation_granted` event in Step 14 — delegation
  is supplied at `workflow.start` time only (Step 15/UI may
  add one).
- **OPEN-14-3** — full tz-aware `wait.window` evaluation
  awaits the chrono-tz decision (conditionally approved
  2026-12-01 but crate not added; this brief forbids new
  crates).
- **OPEN-14-4** — `itsm.change.rollback` as a compensation
  action is NOT in the Step 14 action set (needs a
  delegation-gated rollback internal); compensation in seeds
  uses notify + human.task. Emergency-retrospective relay path
  is implemented in state validation; live end-to-end relay
  execution awaits a real Relay (Step 15+).
- Standing gates unchanged: Laya production wiring needs a
  second approval; ES Model B cannot ship until licence
  sign-off + OpenSearch evaluation; no adapter tested against
  a live tenant; electron-builder adoption (dependency +
  bridge `resourcesPath` change + Fedora host trial) still
  needs the user before any release.

## 13. Renderer UI (Step 14 UI pass, 2026-12-02)

Files: `src/shared/ipc.ts` (15 `workflow.*` names in
`MoleculeMethod`, `WorkflowDefinition` / `WorkflowInstance` /
`WorkflowInstanceDetail` / `WorkflowStepRow` / `WorkflowTimer` /
`WorkflowSignal` / `WorkflowDelegation` types, 15 `MoleculeApi`
methods), `src/preload/preload.ts` (15 pass-throughs),
`src/renderer/lib/webBridge.ts` (15 `METHOD_MAP` entries —
typecheck fails if a `MoleculeApi` method is missing here),
`src/renderer/lib/api.ts` (`RendererApi` + `buildApi`, session
injected from memory as everywhere else),
`src/renderer/lib/step14.ts` (permission constants, the
supported-action list and NEVER list copied from
`SUPPORTED_ACTION_TYPES` / `NEVER_ACTION_TYPES` in
`rust/src/workflow.rs`, status/action/event labels, delegation
helpers, `checkStep` outcomes), `src/renderer/pages/Workflows.tsx`,
`src/renderer/pages/WorkflowInstances.tsx`,
`src/renderer/pages/Shell.tsx` (ITSM section nav entries with
`workflow:read`), `src/renderer/App.tsx` (routes). All calls go
through `getApi()` — the pages never touch the engine directly.
No new dependencies.

### Routes and pages

- `/app/workflows` — **Workflows** (`Workflows.tsx`).
  Definitions list (id, name, version, enabled, trigger event
  type, step count, created by/at) from
  `workflow.definition.list`; the 9 seed workflows come from the
  engine (migration v16) and are never hardcoded. Detail view
  (`workflow.definition.get`, with version history) shows steps,
  compensation steps, versions, and instances of that definition
  (`workflow.listInstances` filtered by definition). Actions
  (`workflow:manage`): enable/disable, create-definition dialog
  (id, name, trigger event type from the registered-event list via
  `events.schema.list` with a free-text fallback, condition JSON,
  steps editor: key/type/params/maxAttempts), edit (always mints a
  new version — existing instances keep the version they started
  with), start-instance dialog (optional trigger event id, input
  JSON, delegation trio executor/changeId/expiresAt; starting is
  idempotent — a re-start returns the existing instance with
  `duplicate: true`).
- `/app/workflow-instances` — **Workflow Instances**
  (`WorkflowInstances.tsx`). Instances list
  (`workflow.listInstances`, status filter + search, optional
  `?definitionId=` filter from the Workflows page): id,
  definition, status, current step, trigger event, started by,
  authorized by, created/updated/completed at. Detail view
  (`workflow.describe`): instance + pinned definition + steps +
  timers + signals, delegation card, and a timeline built from
  `molecule.workflow.*` events for that instance (`events.list`
  filtered by aggregate id, ascending by occurred time; a failed
  event fetch renders an honest "timeline unavailable" note, never
  an invented timeline). Deep links: `?instanceId=` opens the
  detail. Instance actions: signal (name + payload JSON;
  `workflow:signal`), cancel (reason + type-the-full-instance-id
  to confirm; `workflow:manage`), processTimers (fires due timers,
  then reloads; `workflow:manage`), advance (`workflow:manage` —
  disabled with the reason while a step is in `state-check`),
  checkStep (`workflow:manage` — outcome `completed` / `failed` /
  `retry` + note, with the "never a blind re-execute" explanation
  beside every `state-check` step).

### Permission behaviour

- `workflow:read` (Admin/Operator/Read-Only): both pages' lists,
  detail and timeline. Read-Only sees no admin actions.
- `workflow:manage` (Admin only): create/update/enable/disable,
  start, cancel, advance, processTimers, checkStep. The buttons
  are hidden for roles that lack it.
- `workflow:signal` (Admin/Operator): signal. Operator sees the
  signal button but no manage actions.
- Approver holds none of the three: both pages render the honest
  "no permission" state naming `workflow:read`, not an empty list.
  The engine still enforces every permission; an engine
  `PERMISSION_DENIED` answer surfaces via the existing error toast.

### Honest states (UI)

- `relay.job.submit` steps render "Relay not implemented — no
  real Relay yet (Step 15+)" and never render execution evidence;
  an instance that failed on a relay step shows the
  `RELAY_NOT_IMPLEMENTED` reason, not a success.
- `automation.render` steps render "not supported until Step 17";
  `human.task` steps render "deferred — no human-task queue yet".
- The NEVER list is enforced in the create/edit dialog: only the
  engine's supported action types are offered, and a NEVER-list
  type is refused with the rule named (`workflow.never-list`); the
  engine re-enforces it at save time and dispatch time.
- Delegation is shown wherever a relay step exists (executor,
  change, expiry, authorized-by) with the fail-closed meaning:
  absent, mismatched, expired, or suspended/revoked executor
  refuses the step (audited `workflow.delegation.refused`). A
  delegation past its expiry is badged "Expired".
- `workflow.checkStep` offers only the engine's three outcomes
  (`completed` / `failed` / `retry`). **The commissioning brief
  said "retry/skip" — there is no "skip" outcome in the engine**
  (`check_step` in `rust/src/workflow.rs` accepts only
  `completed` / `failed` / `retry`); the UI offers no skip rather
  than inventing one. Recorded as an open item below.
- Empty states when there are no instances/definitions beyond the
  seeds; the definitions empty state notes the seeds normally come
  from migration v16.

### Verification (UI pass, 2026-12-02, this sandbox)

- `npm run typecheck`: clean. `npm run build`: clean — renderer
  bundle 1,075.73 kB (263.73 kB gzip); baseline at `4d5dac8`
  1,031.35 kB (253.13 kB gzip), so the UI adds +44.38 kB
  (+10.60 kB gzip). (Note: the README's older "358.53 kB" bundle
  figure does not match a current build — pre-existing doc drift,
  not a Step 14 change.)
- `node scripts/step14-verify.mjs`: **57/57** re-run after the UI
  change (no Rust touched).
- `bash scripts/docker-check.sh`: **2 passed, 0 failed** (engine
  smoke + headless Electron start under Xvfb with the new bundle).
- Web-bridge smoke (throwaway script, not committed): 14 checks
  over the real `/api/rpc` path — setupFirstAdmin, login,
  `workflow.definition.list` (9 seeds), `.get` (steps + versions),
  `.create`, `.start` (waiting), `processTimers` (1 fired),
  idempotent re-start (`duplicate: true`), `listInstances`,
  `describe`, `health.list` workflow-engine entry — all passed.
  It also confirmed the honest failure of a manual start of the
  payload-dependent `wf-scheduled-config-backup` seed (notify step
  fails `VALIDATION_FAILED`, OPEN-14-1 — the UI shows that failure
  as a failure).
- Not verified: a logged-in click-through of the new pages in
  Electron (no browser-driving tool in this sandbox); live host
  run; live-tenant behaviour.

### Open items from the UI pass

- **OPEN-14-5** — brief/UI mismatch: the commissioning brief
  described checkStep outcomes as "retry/skip", but the engine
  accepts only `completed` / `failed` / `retry` (no skip exists).
  The UI offers the engine's three outcomes and no skip. If a
  "skip this step" outcome is wanted, it needs an engine change
  (new outcome + semantics: does the instance continue past the
  step, and is the skip audited?) — a user decision.
- **OPEN-14-6** — no logged-in Electron click-through of the new
  pages yet (typecheck + build + docker-check headless start +
  web-bridge smoke only). Worth one host run: log in as Admin,
  Operator, Read-Only and Approver and confirm the lists, detail,
  timeline, permission states and the NEVER-list refusal render as
  documented.

- **OPEN-14-1** — notification recipients resolve from the
  triggering event payload only; no record-based recipient
  resolution yet (ECA OPEN-10/OPEN-11 apply equally — group
  fan-out, in-app inbox/delivery channel undecided).
- **OPEN-14-2** — no dedicated delegate/rotate-delegation
  method or `delegation_granted` event in Step 14 — delegation
  is supplied at `workflow.start` time only (Step 15/UI may
  add one).
- **OPEN-14-3** — full tz-aware `wait.window` evaluation
  awaits the chrono-tz decision (conditionally approved
  2026-12-01 but crate not added; this brief forbids new
  crates).
- **OPEN-14-4** — `itsm.change.rollback` as a compensation
  action is NOT in the Step 14 action set (needs a
  delegation-gated rollback internal); compensation in seeds
  uses notify + human.task. Emergency-retrospective relay path
  is implemented in state validation; live end-to-end relay
  execution awaits a real Relay (Step 15+).
- Standing gates unchanged: Laya production wiring needs a
  second approval; ES Model B cannot ship until licence
  sign-off + OpenSearch evaluation; no adapter tested against
  a live tenant; electron-builder adoption (dependency +
  bridge `resourcesPath` change + Fedora host trial) still
  needs the user before any release.
