# Gate 2 — Side-effect Idempotency and Reconciliation

> **Gate 2 — Side-effect Idempotency and Reconciliation (issue #26)**
> **Date:** 2026-12-04 · **Inspection HEAD:** `8542131` ("Automation Studio Gate 1 Revision 5")
> **Branch:** `main` · **Schema:** v24 · **Status:** DESIGN AND RESEARCH ONLY — not approved, not implemented.
> **Verified vs proposed:** every claim about current code in this document was verified against
> `8542131` before writing (see §0.3). Anything labelled **NEW** / **PROPOSED** / **DESIGN** does
> not exist in code today. Nothing in this document authorizes implementation; Phase 2
> implementation needs its own explicit authorization after Gates 1–4 are approved.

## 0. How to read this document

### 0.1 What Gate 2 is

Gate 2 is the Phase 2 design gate for **side-effect idempotency and reconciliation**. It answers one
question: when the engine asks an external system to do something (a Relay job, a change action, a
notification), and the answer is lost to a crash, a partition, or a timeout, how do we know whether
the effect happened — and how do we avoid doing it twice?

Gate 1 defined *where* uncertainty is recorded (`state-check`, `uncertainSteps`, per-node
idempotency keys) and *that* uncertain nodes are never blindly retried. Gate 2 defines *how*:
a stable logical operation identity, an adapter dedup contract, and a reconciliation algorithm
(automatic where the external system can answer, operator-attested where it cannot).

### 0.2 Evidence classes

| Class | Meaning | Examples in this document |
|---|---|---|
| **CODE TODAY** | Verified in `rust/src/` or `relay/` at `8542131` | `workflow_steps` table, 300 s step lease, `restart_recovery`, `checkStep`, Relay envelope fields |
| **GATE 1 DESIGN** | Specified in the five Gate 1 documents, not yet built | `workflow_exec_nodes`, fencing/ownership, compensation node rows, `workflow.recover`, failed-first compensation |
| **GATE 2 DESIGN** | Specified here, not yet built | `logical_operation_id`, `uncertain` node status, `workflow.reconcile`, adapter capability contract |

Gate 2 is written against the **Gate 1 designed model** (the Phase 2 target state), not against
code today. Where the two differ, the difference is named explicitly. Nothing here claims code
already does what is designed.

### 0.3 Corrections to the brief

The brief this document implements contained four statements that do not match verified code.
Each is corrected here rather than repeated:

1. **There is no `workflow_exec_nodes` table in code.** The execution-row table today is
   `workflow_steps` (migration v16, `rust/src/migrations.rs:2221-2236`), with columns
   `id, instance_id, step_key, status, attempt, max_attempts, next_attempt_at, idempotency_key,
   locked_by, lease_expires_at, input_ref, output_ref, error_code`. There is **no**
   `UNIQUE (instance_id, step_key)` constraint and no foreign key; one-row-per-step-key is
   enforced only by `advance_instance` code. `workflow_exec_nodes` — with
   `UNIQUE (instance_id, node_path)` — is a **Gate 1 design** (OD-4, recommendation A: new
   table; `workflow_steps` stays untouched history). Gate 2's `logical_operation_id` is therefore
   specified as a column of the **Gate 1-designed** `workflow_exec_nodes` table (§6), not of any
   existing table.
2. **The "local exactly-once" guarantee is a Gate 1 design target, not code today.** Step
   execution today is three separate transactions — lock (own tx) → execute action (its own tx)
   → record outcome (own tx) (`rust/src/workflow.rs:2296-2303`, doc comment; lock at `:2401-2418`,
   execution at `:2427`, outcome at `:2429-2445`). A crash between lock and outcome leaves the
   step `running` with a stale lease. The exactly-once *state transition* guarantee holds only
   once Gate 1's one-transaction-per-transition model (node row + parent position + counters +
   snapshot + outbox event) is implemented. Gate 2's external-effect guarantees are layered on
   top of that Gate 1 model and do not repair it.
3. **No `uncertain` or `reconciled` node status exists in code.** The only uncertainty handling
   today is the `state-check` quarantine (`workflow_steps.status = 'state-check'`, set by
   `restart_recovery`, `workflow.rs:2680`) plus the `uncertainSteps` string array inside
   `workflow_instances.state_json` (`workflow.rs:2664-2674`). Gate 2 introduces `uncertain` as a
   **new durable node status** (§3) and reinterprets the brief's `reconciled` as a **verdict
   record, not a status** (§3.4) — see the mapping table in §3.1.
4. **The brief's status names collide with Gate 1's node-state vocabulary.** The brief's table
   (§3) uses `not_started / in_progress / succeeded / failed / uncertain / reconciled`. Gate 1's
   node states are `pending / running / waiting / completed / failed / state-check / skipped /
   cancelled`. This document uses Gate 1's names throughout and maps the brief's labels onto
   them (§3.1). No new synonym statuses are introduced.

### 0.4 Scope

In scope: logical operation identity, adapter idempotency/reconciliation capability contract,
uncertain-state handling, automatic and manual reconciliation, crash-point classification,
schema additions for the Gate 1-designed tables, acceptance tests.

Out of scope: the ack-protocol defect (issue #23 — the real Relay worker never emits
`acknowledged`; see §7.4), the multi-target nonce-replay defect (issue #24), the `$secretRef`
dispatch-time refusal (OD-6, a pre-Phase-2 code fix — Gate 4 §1.3), compensation ordering
(OD-12, Gate 1), parallel execution semantics (Gate 3), expression evaluation (Gate 4),
simulation (Phase 4).

## 1. Architecture and responsibility boundaries

Gate 2 defines the contract for executing actions that cause external side effects — actions
whose effect lives outside the engine's SQLite database: `relay.job.submit`, `itsm.change.*`
(where the change system is external), `notification.send`, and any future adapter action.

### 1.1 Two exactly-once domains, one boundary

| Domain | Guarantee | Mechanism |
|---|---|---|
| **Local (engine state)** | Exactly-once state transitions for workflow nodes | Gate 1 model: one transaction per transition (node row + parent position + counters + snapshot + outbox event), `UNIQUE (instance_id, node_path)` on the Gate 1-designed `workflow_exec_nodes` table, fenced conditional writes (`STALE_FENCE_REJECTED`) |
| **External (side effects)** | **At-least-once delivery, idempotent effect** — never exactly-once | Stable `logical_operation_id` propagated to the adapter; adapter dedupes by it (§2.3); uncertain outcomes go to reconciliation (§4), never to blind re-execution |

The engine **cannot** guarantee exactly-once external execution: a network partition or a crash
between "the external system applied the effect" and "the engine recorded the outcome" is
unobservable from inside the engine. Any design claiming otherwise is wrong. What the engine
guarantees instead is:

1. Every external-effect dispatch carries a stable logical operation identity (§2.1).
2. A re-delivery of the same logical operation never applies the effect twice (§2.3).
3. An outcome the engine cannot establish is recorded as `uncertain` and blocks progress until
   reconciled (§3, §4) — it is never silently retried and never silently assumed.

### 1.2 Responsibility boundary

| Party | Responsibilities |
|---|---|
| **Rust engine** | Mint `logical_operation_id` exactly once per logical node execution (§2.1); persist it in the node row before dispatch; propagate it in the dispatch envelope (`logicalOperationId`); refuse to dispatch a non-idempotent adapter in a retryable context (§2.4); classify interrupted nodes as `uncertain` (§3); run or accept reconciliation verdicts (§4); never blind-retry an uncertain node |
| **External adapter (Relay worker, future adapters)** | Read `logicalOperationId` from the envelope; dedupe by it per §2.3 (return the stored outcome for a succeeded operation, re-execute after a recorded `failed_no_effect`, report in-progress while running); answer reconciliation queries by logical operation id where `reconciliationSupport` is declared (§4.1); never invent its own operation identity |
| **Operator (human)** | Resolve `uncertain` nodes that cannot be auto-reconciled, via `workflow.checkStep` (§4.2), with identity and note audited |

The boundary is deliberately asymmetric: the engine owns identity, the adapter owns dedup. An
adapter that does not dedupe cannot be made safe by any engine-side retry policy — hence the
refusal rule in §2.4.

### 1.3 What "uncertain" means, precisely

A node is `uncertain` when **all three** hold:

1. The node dispatched (or may have dispatched) an external effect — i.e. the engine sent, or
   cannot prove it did not send, the external request; **and**
2. The engine holds no durable record of the external outcome; **and**
3. The node's lease has expired (or the owning process is gone), so no in-flight execution can
   still deliver the outcome.

If (1) is false — the engine can prove from durable state that no request was sent (e.g. the
crash happened before the lock transaction committed, or the step failed validation before
dispatch) — the node is not uncertain: it is `pending` and may be re-selected normally. The
hard part is that (1) is usually **unprovable** from durable state alone: the lock transaction
records "running", and a crash after that point is indistinguishable between "request never
sent", "request sent, effect applied", and "request sent, effect failed" (§5). Gate 2 therefore
treats every stale-leased `running` node with an external-effect action as `uncertain` on
recovery, and lets reconciliation — not assumption — resolve it.

## 2. Operation identity contract

### 2.1 Stable logical operation ID

A new column **`logical_operation_id` (TEXT, UUID v4)** is added to the Gate 1-designed
`workflow_exec_nodes` table (§6). It is the identity of one *logical* operation — one node's
one execution — as distinct from every per-attempt identifier that exists today:

| Identifier (code today) | Scope | Stable across retries? |
|---|---|---|
| `workflow_steps.idempotency_key` (`wf-step:{instance}:{step}:{attempt}`, `workflow.rs:2400`) | One step **attempt** | **No** — a retry mints a new key, so it cannot dedupe re-execution |
| Relay `jobId` / `idempotencyKey` (`relay_jobs.idempotency_key UNIQUE`) | One Relay **submit** | No — the workflow path auto-generates `chg:{change_id}:execute:{n+1}` where `n = COUNT(relay_jobs WHERE change_id)` (`relay.rs:4340-4352`), so a workflow retry mints a *new* key and is **not** deduped against the earlier job |
| Relay `nonce` (16 random bytes, per job, `relay.rs:4417-4420`) | One Relay **job** | No — and a re-dispatch carries the *same* nonce, so the worker's nonce seen-set rejects it as replay (issue #24) |
| Relay `dispatchId` (fresh UUID v4 per target dispatch, issue #16) | One **dispatch attempt** | No — deliberately per-attempt; it is the correlation key, not the effect key |
| **`logical_operation_id` (Gate 2, NEW)** | One **logical node execution** | **Yes** — stable across retries, restarts, lease expirations, and re-dispatches for that node execution |

**Generation rule.** Minted exactly once, when a node transitions from `pending` to `running`
for a specific logical scope — in the same transaction as the lock (Gate 1 one-tx model), so a
node can never be `running` without a `logical_operation_id`, and a `logical_operation_id` can
never exist for a node that was never locked. Minted by the engine (UUID v4, CSPRNG), never by
the adapter, never by the renderer.

**Stability rule.** The id remains stable across all retries, restarts, and lease expirations
for that specific node execution. In particular:

- A step retry (`attempt` increments, same node row) keeps the same id.
- A `checkStep` outcome of `retry` (step reset to `pending`, `attempt = 0`) keeps the same id:
  the operator is attesting the effect did not land (or is safe to re-attempt). The same id is
  preserved for logical-operation identity and audit continuity. Duplicate-effect protection
  from the stable id applies ONLY where the adapter declares and implements
  logical-operation-ID deduplication (§2.3) — it is not a property of the id alone. In
  particular, a Relay adapter declaring `idempotencySupport: "none"` does not dedupe by
  `logicalOperationId`, so a manual retry of a Relay step depends on the operator's explicit
  attestation that the external effect did not occur or is safe to repeat (NB-1, R8).
- A new instance (new workflow run) mints new ids; a new node execution mints a new id.

**Scope identity.** One id per node execution scope:

| Scope | Identity rule |
|---|---|
| Top-level step | One UUID v4 per node row |
| Loop iteration *n* | One UUID v4 per (instance_id, loop_path, iteration_index) — each iteration is a distinct node execution with its own row (Gate 1 node-path scheme) |
| Parallel branch | One UUID v4 per (instance_id, parent_path, branch_name) — each branch's steps are distinct node executions with their own rows (Gate 3) |
| Compensation step | One UUID v4 per (instance_id, compensation_path, step_key) — compensation node rows (Gate 1) carry ids under the same rules; an uncertain compensation step blocks phase completion exactly as an uncertain forward step blocks advance (§4) |

**Propagation.** Included in the dispatch envelope sent to the adapter as `logicalOperationId`
(top-level envelope field, alongside `jobId`, `dispatchId`, `nonce`, `sig`). The Relay worker
(and every future adapter) receives it on every dispatch, including re-dispatches. The field is
part of the signed envelope: tampering with it invalidates the HMAC, exactly as for `dispatchId`
today.

### 2.2 Adapter capability contract

Adapters declare idempotency and reconciliation support in the catalogue. The catalogue is
Rust-owned versioned data (Phase 1, `workflow_catalogue`, version 1); Gate 2 adds two optional
fields per action entry, seeded in **catalogue v2** (deterministic seeding, same mechanism as
v1; definitions pin `catalogueVersion`):

```json
{
  "type": "relay.job.submit",
  "idempotencySupport": "logical-operation-id",
  "reconciliationSupport": "query-by-logical-operation-id"
}
```

| Field | Values | Meaning |
|---|---|---|
| `idempotencySupport` | `"logical-operation-id"` \| `"none"` (absent = `"none"`) | Whether the adapter dedupes by `logical_operation_id` per §2.3 |
| `reconciliationSupport` | `"query-by-logical-operation-id"` \| `"none"` (absent = `"none"`) | Whether the adapter answers "what happened to logical operation X?" queries (§4.1) |

**Catalogue v2 seed values (design):** `relay.job.submit` declares both
(`"logical-operation-id"` / `"query-by-logical-operation-id"`) — the Relay worker gains both
behaviours in Phase 2 — subject to the NB-1 decision below: the owner decided option (b) (2026-12-05, R8), so the v2 seed declares `"none"` / `"none"` for `relay.job.submit` (see NB-1). `notification.send` declares neither: there is no external system to
query and no effect to dedupe against (fire-and-forget; §4.2). Local-only actions
(`sla.evaluate`, `itsm.change.*` where the change system is the engine's own database) declare
neither: their effects are local transactions, so uncertainty is resolved by inspecting local
state, not by querying an external system. `automation.render` and `human.task` remain
`supported: false` and are never dispatched.

**NB-1 (DECIDED — owner decision, 2026-12-05: option (b); R8).** The Relay worker today does not dedupe by `logicalOperationId` (its only dedup is the in-memory per-process nonce seen-set, and the nonce is per-job — §2.3). The seed declaration above is therefore a design requirement on the worker, not a statement of implemented capability. The owner has decided NB-1 option (b) (refuse loop/retry/parallel-scoped Relay jobs in v1), following the independent reviews' recommendation (ChatGPT recommended option (b) for v1; Qwen called it "simpler, semantically equivalent" to option A and deferred to the owner). Reason recorded: the smaller/safer contract while the Relay worker lacks durable deduplication; it aligns directly with the §2.4 refusal rule, which refuses `idempotencySupport: "none"` adapters in re-execution scopes. Under the decision, the v2 seed declares `relay.job.submit` with `idempotencySupport: "none"` and `reconciliationSupport: "none"` — the schema stays two-value (`"logical-operation-id"` | `"none"`); there is no `"per-attempt"` schema value. `logicalOperationId` is still minted and propagated on every Relay dispatch, but the worker does not use it to dedupe; a re-dispatched job with a fresh nonce/idempotency key is a fresh job. The engine applies the §2.4 refusal rule: definition validation refuses `relay.job.submit` with `settings.maxAttempts > 1` (`ADAPTER_NOT_RETRYABLE`), `relay.job.submit` inside `control.loop` at any depth (`ADAPTER_NOT_RETRYABLE_IN_LOOP`), and `relay.job.submit` inside `control.parallel` at any depth (`ADAPTER_NOT_RETRYABLE_IN_PARALLEL`); dispatch defence-in-depth refuses attempt > 1 (`ADAPTER_NOT_RETRYABLE`) and any node path containing `iterations[` (`ADAPTER_NOT_RETRYABLE_IN_LOOP`). A first dispatch of a Relay step inside a parallel branch can only come from a validated definition, which cannot contain it, so validation is the enforcement point for parallel; the dispatch attempt > 1 refusal is the backstop for any re-execution of a Relay step. Allowed in v1 under option (b): `maxAttempts` 1 (the default) at top level or inside `control.condition` only; manual retry via `checkStep` outcome `retry` (resets attempt to 0) keeps the SAME `logicalOperationId` (§2.1, §4.2 — R8 decision, retain-same-id): the same id is preserved for logical-operation identity and audit continuity; duplicate-effect protection applies only where the adapter declares and implements logical-operation-ID dedup (§2.3) — for Relay (`"none"`) a manual retry depends on the operator's attestation that the effect did not occur or is safe to repeat. Relay nuance: the Relay worker does not dedupe by `logicalOperationId`, so a manual retry is a fresh Relay job via a fresh per-attempt key/nonce under the same `logicalOperationId`. A Relay job that becomes `state-check` is resolved by the operator via `checkStep` only — no auto-retry. The editor and simulator must not present Relay loop/retry/parallel idempotency as available. Option (a) (the Relay worker gains durable dedup) is deferred to v1.1; it would need its own design gate and separate authorization and is not part of v1.

### 2.3 Adapter dedup semantics (the part the brief left implicit)

Declaring `idempotencySupport: "logical-operation-id"` obliges the adapter to keep a durable
**logical-operation record** keyed by `logical_operation_id`, with the outcome taxonomy defined in
`phase-2-to-final-contract-matrix.md` §5 — `received | in_progress | succeeded | failed_no_effect |
partial_effect | uncertain | reconciliation_required` — plus a hash of the request it was first given.
(CORRECTED — consolidated correction pass, 2026-12-04: the previous four-state record
`received | in_progress | succeeded | failed` could not distinguish a proven no-effect failure, which
may be retried, from a partial effect or an unknown outcome, which must never be blindly retried.
`failed` is therefore split into `failed_no_effect` / `partial_effect`, and `uncertain` /
`reconciliation_required` are added. Only `failed_no_effect` may be automatically re-executed.)
On receiving a dispatch, the adapter applies the request-processing sequence defined in
`phase-2-to-final-contract-matrix.md` §4, in this exact order — **authentication and authorization
precede any deduplication-result disclosure** (CORRECTED — consolidated correction pass, 2026-12-04:
the previous revision placed logical-operation dedup *before* all other checks, so an unauthenticated
or unauthorized caller could obtain a prior operation's stored result by presenting its id. That
ordering is withdrawn.):

1. Parse the request using strict size and format limits.
2. Authenticate and validate the request envelope.
3. Verify signature/HMAC or the applicable authenticity mechanism.
4. Validate expiry and freshness.
5. Validate the caller/group identity.
6. Validate capability authorization.
7. Validate the signed plan or approved operation context.
8. Validate the logical operation identity and request hash (canonical hash of the request body).
9. Consult the durable operation record (keyed by `logical_operation_id`).
10. Apply the duplicate-operation and nonce-replay rules (table below).
11. Execute only if this is a genuinely new, authorized operation.
12. Persist and return a result only according to the durable outcome contract
    (`phase-2-to-final-contract-matrix.md` §5).

**Duplicate-operation and nonce-replay rules (step 10).** Only a caller that has passed steps 1–8
for *that* operation may retrieve its stored outcome, and only through the same authenticated channel,
returned verbatim with a `duplicate: true` marker. A refusal at steps 1–8 must not reveal whether the
operation exists (generic refusal, no existence oracle).

- Same logical operation, same canonical request hash:
  - `in_progress` → do not start a second execution; return the in-progress status (the
    engine treats it as "still running" and waits — §4.1).
  - `succeeded` → return the stored outcome **without re-executing the effect**. The
    stored outcome (output reference, evidence references) is returned verbatim.
  - `failed_no_effect` → **re-execute.** A recorded proven-no-effect failure does not block
    a retry with the same key: the adapter runs the effect again and overwrites the record
    with the new outcome. (If a failed outcome blocked re-execution, a transient device
    failure would be permanent — the opposite of idempotency.)
  - `partial_effect` / `uncertain` / `reconciliation_required` → **never re-execute**; return
    the recorded status/evidence. Only a reconciliation verdict (§4) may resolve these.
- Same logical operation, different request hash → refuse with a mismatch error
  (`OPERATION_REQUEST_MISMATCH`) and do not execute; do not return the earlier result. An id
  must never be reused for a different request.
- New logical operation → execute (step 11), recording `in_progress` **before** starting the
  effect and the terminal outcome **after** it, in the adapter's own durable store.
- Replayed nonce for a **known** operation → the dedup path answers from the stored record;
  the nonce check must never fire for a known operation id. Replayed nonce for an **unknown**
  operation → refuse with `NONCE_REPLAY`; no execution.
- Invalid/expired envelope or unauthorized caller → refused at steps 2–7, before any dedup
  lookup; no stored result is disclosed.

**Ordering matters (verified finding).** Today the worker's only dedup is the in-memory
per-process nonce seen-set (`relay/molecule_relay/envelope.py:95-101,128-154`), and the nonce
is per-job — so a legitimate engine re-dispatch of an accepted job (same nonce, fresh
`dispatchId`) is rejected as `nonce-replay`. The dedup path above exists precisely to fix that
failure mode at the effect level: a re-dispatch bearing a known `logical_operation_id`, from an
authenticated and authorized caller, is recognised as a duplicate delivery *after* the envelope
checks pass and is answered from the stored record instead of being nonce-rejected. The nonce
check keeps its role (replay protection for deliveries carrying *unknown* operation ids). The
threat-oriented test matrix for this ordering (unauthenticated/unauthorized duplicates, modified
payloads, expired envelopes, nonce replay, legitimate retries) is
`phase-2-to-final-contract-matrix.md` §4, tests T-1–T-9.
This is a design requirement on the worker, not a claim about today's code (see §7.4 and
issue #24).

**Durability of the adapter record.** The record must survive worker restarts — the in-memory
nonce seen-set evaporates on restart today, which is why a restart currently defeats dedup.
The record lives in the worker's durable store (same store as job rows; exact table is a
Phase 2 implementation detail, but the design requires it to be persistent, not in-memory).
If the adapter cannot persist the record, it must declare `idempotencySupport: "none"`.

### 2.4 Refusal rule for non-idempotent adapters

If an adapter does not support idempotency (`idempotencySupport: "none"`), the engine applies
this rule:

- **In a re-execution scope — a loop iteration or a parallel branch — dispatch is refused.**
  Refusal happens at **definition validation** (`VALIDATION_FAILED`, naming the step key and
  the missing capability), because a loop/parallel body is re-executed by construction and a
  non-idempotent effect inside it cannot be made safe. The definition is not saved.
- **At top level, dispatch is allowed only with `maxAttempts` forced to 1** (validation
  coerces it, and records the coercion in the validation result so the author sees it). Any
  interruption of such a step classifies the node `uncertain` (§3) and only manual resolution
  (§4.2) can clear it — there is no auto-reconciliation path for an adapter that cannot answer
  queries.
- **After a failure, a non-idempotent step is never auto-retried.** The step-level retry loop
  (maxAttempts + backoff) applies only to steps whose action declares idempotency support or
  whose failure is known to have happened before dispatch (validation, capability refusal).

Rationale: the refusal is placed where it can be enforced without breaking existing
definitions — `notification.send` (fire-and-forget, top-level, single attempt) keeps working,
while the dangerous combination (non-idempotent effect × re-execution scope) is refused before
it can be saved. (Open decision G2-OD-3 records the alternative — refuse at dispatch only —
and why it was not chosen.)

## 3. Uncertain outcomes and state machine

### 3.1 Status mapping (brief correction)

The brief's §3 table is a *reconciliation-oriented* vocabulary. The durable node statuses are
Gate 1's. Mapping:

| Brief label | Durable node status (Gate 1 vocabulary) | Meaning |
|---|---|---|
| `not_started` | `pending` | Never locked; may be selected normally |
| `in_progress` | `running` | Locked, lease live; outcome may still arrive |
| `succeeded` | `completed` | Outcome persisted; terminal |
| `failed` | `failed` | Terminal failure; triggers parent failure / compensation |
| `uncertain` | **`uncertain` (Gate 2, NEW)** | Was `running`, lease expired, outcome unknown; blocks advance until resolved |
| `reconciled` | **Not a status — a verdict record** (§3.4) | Resolution evidence; the node then transitions to `completed` or `failed` |

No other status names are introduced. In particular, `waiting` (forward nodes only, Gate 1 /
OD-20) and `skipped` (untaken branches, Gate 1) keep their Gate 1 meanings, and `cancelled`
(node-level, Gate 1 NEW) is unaffected. **Note (corrected):** the brief's `failed` label covers two
different adapter outcomes — `failed_no_effect` (provably nothing happened; retry permitted) and
`partial_effect` (part applied; never auto-retried). Both map to node status `failed` only once a
verdict establishes them; before that the node is `uncertain`. The adapter outcome taxonomy is
`phase-2-to-final-contract-matrix.md` §5.

### 3.2 The `uncertain` status (NEW)

**Definition.** A node row in status `uncertain` means: the node dispatched (or may have
dispatched) an external effect, the engine holds no durable record of the outcome, and the
lease has expired. It is set only by recovery classification (§5) or by the reconciliation
path itself (e.g. a reconciliation query that times out — the node stays `uncertain`, with the
failed query recorded in the verdict history).

**Relationship to `state-check` (Gate 1).** `state-check` is the restart-recovery quarantine
for steps whose outcome cannot be established *and* cannot be queried: pure/local steps, or
steps whose adapter declares no reconciliation support. `uncertain` is the quarantine for
steps whose outcome *can* be queried (adapter declares `reconciliationSupport`) or is being
queried. The classification rule at recovery (§5, step 8):

- Stale-leased `running` node, action has an external effect **and** adapter declares
  `reconciliationSupport` → `uncertain`.
- Stale-leased `running` node, otherwise → `state-check` (Gate 1 behaviour, unchanged).

Both statuses block `advance_instance` (Gate 1: `state-check` hard-refuses advance;
`uncertain` likewise — §3.5). Both are resolved by `checkStep` (§4.2); only `uncertain` is
additionally resolvable by auto-reconciliation (§4.1).

**What `uncertain` is not.** It is not a retry state (no automatic re-execution from it), not
a failure (the effect may have succeeded — failing the node would lie about the world), and
not a waiting state (no timer or signal will resolve it; only a query or an operator can).

### 3.3 `uncertain` transitions

| From | To | Trigger | Principal | Preconditions |
|---|---|---|---|---|
| `running` | `uncertain` | Recovery classification (lease expired, external effect, reconcilable) | Recovery (`workflow.recover` path; tick actor `system:maintenance`, on-demand Admin) | Lease expired; node has `logical_operation_id`; adapter declares `reconciliationSupport` |
| `running` | `state-check` | Recovery classification (lease expired, not reconcilable) | Recovery | Lease expired; Gate 1 rule, unchanged |
| `uncertain` | `completed` | Reconciliation verdict `external_succeeded` applied (§4.1) | `workflow.reconcile` (`workflow:manage`) or `advance_instance` applying a recorded verdict | Verdict recorded; output ref attached (external output ref, §4.1) |
| `uncertain` | `failed` | Reconciliation verdict `external_failed` applied, or `checkStep` outcome `failed` | `workflow.reconcile` / `advance_instance` / `checkStep` (`workflow:manage`) | External error code recorded; triggers parent failure / compensation via `fail_instance` |
| `uncertain` | `pending` | `checkStep` outcome `retry` | `checkStep` (`workflow:manage`) | Operator attests the effect did not land; `attempt` reset to 0; **same** `logical_operation_id` kept (§2.1). **Refused on a terminal instance** — on a `failed` instance (phase `needs_intervention`) or a `cancelled` instance, `retry` is refused; only `completed`/`failed` verdicts are permitted (Gate 1 §8 rule 2b; contract matrix §6). |
| `uncertain` | `uncertain` | Reconciliation query timeout / adapter unreachable | Recovery / reconciler | Verdict history appended; `next_reconcile_at` advanced (§4.1); no status change |

Repeated application of an already-applied verdict is an idempotent no-op (the verdict carries
a stable `verdict_id`; applying it twice writes nothing the second time). A verdict is never
re-evaluated: once recorded, it is the node's resolution evidence.

### 3.4 Reconciliation verdicts (the brief's `reconciled`, corrected)

There is **no durable `reconciled` node status**. Instead, each `uncertain` node carries a
**reconciliation record** (fields on the Gate 1-designed node row, §6):

| Verdict | Meaning | Resulting transition |
|---|---|---|
| `external_succeeded` | Adapter confirms the effect applied and returns the outcome reference | Node → `completed`, output ref attached |
| `external_failed` | Adapter confirms the effect did not apply / failed, with an error code | Node → `failed` (error code recorded) |
| `external_in_progress` | Adapter reports the effect is still running | Lease extended (§4.1); node stays `uncertain`; `next_reconcile_at` set |
| `operator_completed` | Operator attests via `checkStep` that the effect landed safely | Node → `completed` |
| `operator_failed` | Operator attests via `checkStep` that the effect did not land or was harmful | Node → `failed` |
| `operator_retry` | Operator attests via `checkStep` that the effect did not land and the step may run again | Node → `pending`, attempt reset, same `logical_operation_id` |

Each verdict records `verdict_id` (UUID v4), `verdict` (enum above), `source`
(`auto-reconciler` | `workflow.reconcile` | `workflow.checkStep` + actor id), `recorded_at`,
`evidence_source` (`adapter` | `operator` — NEW in this correction pass: an operator attestation is
a note, not evidence, so a later reviewer must be able to tell adapter-confirmed verdicts from
operator-attested ones; this is NB-2's `source` field, specified here and left for owner confirmation
as a schema addition), and the evidence that supports it (external output ref, error code, or
operator note). The verdict is written in the same transaction as the node status transition it
causes (Gate 1 one-tx model; audit row in the same tx per OD-19).

### 3.5 Blocking rule

**An `uncertain` node blocks `advance_instance` until resolved.** `advance_instance` treats
`uncertain` exactly as it treats `state-check` today (Gate 1: hard refusal, "never a blind
re-execute", `workflow.rs:2339-2345`): it returns an error naming the node path and the
resolution path (`workflow.reconcile` or `workflow.checkStep`), and advances nothing. An
ambiguous external outcome must never trigger blind repeated execution — not once, not after a
restart, not from a timer, not from a signal.

The blocking is per-instance, not per-node: one `uncertain` node anywhere in the instance
blocks the whole instance's advance (the interpreter is sequential; there is no way to skip
past an unresolved effect without violating the definition's order).

**Interaction with fencing.** A `STALE_FENCE_REJECTED` outcome write (Gate 1: conditional write
matched 0 rows because the instance generation moved) means the effect's outcome is unknown
to *this* executor — the node is classified `uncertain`, never failed, never retried by the
stale executor. Fencing prevents double-WRITE, not double-EFFECT (Gate 1 §12); Gate 2's
stable logical operation id is what decides whether the external effect may be treated as
already applied.

## 4. Reconciliation algorithm

### 4.1 Automatic reconciliation (safe)

Automatic reconciliation applies only to nodes whose adapter declares
`reconciliationSupport: "query-by-logical-operation-id"` and only to nodes in status
`uncertain`. It has two halves, deliberately separated (see G2-OD-2):

**Half 1 — query and record the verdict (read-only external query + diagnostic write).**
Performed by recovery (`recover_instances`, including the 60 s maintenance tick) or by
`workflow.reconcile`. The reconciler asks the adapter: "what happened to logical operation
X?" using the node's `logical_operation_id`. The query is read-only against the external
system — it must never itself cause an effect. The answer is recorded as a verdict (§3.4)
with `next_reconcile_at` advanced on failure:

| Adapter answer | Verdict recorded | Next step |
|---|---|---|
| Succeeded + outcome reference | `external_succeeded` | Half 2 applies it (§4.1, below) |
| Failed + error code | `external_failed` | Half 2 applies it |
| Still in progress | `external_in_progress` | Lease extended (see below); node stays `uncertain`; `next_reconcile_at` = now + backoff |
| Unknown id / no record | No verdict; `unknown_operation` noted in verdict history | Node stays `uncertain`; operator resolution (§4.2) — the adapter has no record, so only a human can judge |
| Query timeout / adapter unreachable | No verdict; failure recorded | Node stays `uncertain`; `next_reconcile_at` advanced with exponential backoff (60 s, then 5 min, capped at 1 h); no status change |

Backoff exists because the maintenance tick runs every 60 s: without it, every tick would
re-query every `uncertain` node against a possibly-down external system. `next_reconcile_at`
is a node-row field; a query is attempted only when it has elapsed.

**Lease extension on `external_in_progress`.** If the adapter reports the effect still
running, the engine extends the local lease — under Gate 1 fencing rules: renewal is
owner-only, live-lease-only, never bumps the generation. If the lease has already expired (the
normal case for an `uncertain` node), the reconciler first re-claims ownership via the claim
path (which bumps `owner_generation`), then extends. The extension is recorded with the
verdict; it does not restart the step and does not re-dispatch anything.

**Half 2 — apply the verdict (status transition).** Performed by the proposed RPC
`workflow.reconcile` (`workflow:manage`) or by `advance_instance` when it encounters an
`uncertain` node with a recorded terminal verdict (`external_succeeded` /
`external_failed`). The transition (node status + output ref / error code + verdict + audit
row + outbox event) happens in **one transaction** (Gate 1 model; OD-19 audit-in-tx). After a
`completed` transition, `advance_instance` continues to the next node normally.

**Why the split.** Gate 1 (D §8) forbids recovery from performing status transitions (except
limbo completion) and from advancing instances. If recovery applied verdicts directly, it
would violate that rule and turn a classify/quarantine pass into an execution pass. The split
preserves it: recovery *learns* the outcome, an authorized operation *applies* it. The
alternative — recovery transitions directly — is recorded as rejected in G2-OD-2.

### 4.2 Manual operator resolution (`workflow.checkStep`)

For fire-and-forget actions (e.g. `notification.send` — no external system to query, no
delivery confirmation exists) or when auto-reconciliation fails (adapter unreachable, unknown
operation id, verdict history exhausted), the operator resolves the node:

1. **Inspect.** `workflow.describe` returns the node: `stepKey`, action type, status
   `uncertain`, `logical_operation_id`, `attempt`, `lockedBy`, `leaseExpiresAt`, `outputRef`,
   `errorCode`, verdict history, and the definition step's `params` (code today:
   `workflow.rs:3699-3760` returns instance + definition + steps + timers + signals; Gate 2
   adds the `logical_operation_id` and verdict history to the step JSON). The operator uses
   the `logical_operation_id` to check the external system directly (device CLI, change
   record, vendor console) — the id is the operator's handle on the effect, exactly as it is
   the adapter's.
2. **Decide.** The operator calls `workflow.checkStep` with `instanceId`, `stepKey`, and
   `outcome` ∈ `completed | failed | retry`, plus a `note` (≤500 chars, code today).
   - `completed` — the operator asserts the effect landed safely. Node → `completed`,
     verdict `operator_completed`, output ref = `"checkStep: operator confirmed completed
     (…)"`. `advance_instance` resumes.
   - `failed` — the operator asserts the effect did not land, or landed harmfully. Node →
     `failed` with `error_code = 'STATE_CHECK_FAILED'`, verdict `operator_failed`,
     `fail_instance` runs (compensation, then instance `failed`).
   - `retry` — the operator asserts the effect did not land and the step may run again.
     Node → `pending`, `attempt` reset to 0, verdict `operator_retry`, **same**
     `logical_operation_id` kept (§2.1). `advance_instance` re-selects the step.
3. **Audit.** Every outcome is audited as `workflow.step.check` with the operator's identity
   and note (code today: `workflow.rs:3826-3941`; Gate 1: audit row in the same tx as the
   transition, OD-19). The note is operator attestation, not a free-text dump: it is
   secret-scanned by `validate_audit_content` and rejected (never redacted) if it contains
   secret-shaped material (Gate 4 §1).

**Extension over code today.** `checkStep` today accepts only `state-check` steps
(`workflow.rs:3856-3861`). Gate 2 extends it to accept `uncertain` steps with the identical
outcome set and identical audit behaviour. `state-check` handling is unchanged.

### 4.3 What reconciliation never does

- Never re-executes an effect to "find out" whether it happened. A query is not an execution.
- Never assumes success from silence. No answer = no verdict = node stays `uncertain`.
- Never assumes failure from silence either. No answer is not evidence the effect did not land.
- Never deletes or rewrites a verdict. Verdict history is append-only; a wrong verdict is
  corrected by a new verdict, with the old one retained for audit.
- Never resolves an `uncertain` node from a timer firing, a signal, or an outbox delivery.
  Only `workflow.reconcile`, `advance_instance` applying a recorded verdict, or `checkStep`
  may transition it.

## 5. Crash-point matrix

The brief's matrix is corrected in one respect: **whether the engine process is still alive
changes the classification.** A crash collapses the middle rows — from durable state alone,
the engine cannot distinguish "request never sent" from "request sent, effect applied" from
"request sent, effect failed" once the lock transaction has committed. The matrix therefore
has two halves: *process alive* (the in-memory outcome is still deliverable) and *after
restart* (only durable state survives).

### 5.1 Process alive (no crash)

| Crash window | Durable state | Classification | Next step |
|---|---|---|---|
| Before lock tx commits | `pending` | `pending` | Re-select and lock normally |
| After lock, before external request | `running`, live lease | `running` | Execution proceeds; outcome tx will record it |
| During external request | `running`, live lease | `running` | Request may complete; outcome tx will record it |
| After external success, before outcome tx | `running`, live lease | `running` | Outcome tx records `completed`; advance continues |
| After outcome tx commits | `completed` | `completed` | Advance to next node |

### 5.2 After restart (only durable state survives)

| Crash window | Durable state at restart | Recovery classification | Next step |
|---|---|---|---|
| Before lock tx commits | `pending` (no row, or row `pending`) | `pending` | Re-select and lock normally |
| After lock, before external request | `running`, stale lease | **`uncertain`** if the action has an external effect and the adapter declares `reconciliationSupport`; else **`state-check`** | Reconcile (§4.1) or `checkStep` (§4.2). **Not** blind retry: the engine cannot prove the request was never sent |
| During external request | `running`, stale lease | **`uncertain` / `state-check`** (same rule) | Reconcile or `checkStep` |
| After external success, before outcome tx | `running`, stale lease | **`uncertain` / `state-check`** (same rule) | Reconcile or `checkStep` — this is the case reconciliation exists for: the adapter can confirm the success |
| After outcome tx commits | `completed` | `completed` | Advance to next node |

**Why rows 2–4 collapse.** The lock transaction records only "running + lease + id". It does
not (and cannot) record whether the request left the process. Any design that retries row 2
("before external request") while reconciling rows 3–4 is assuming a distinction the durable
state does not contain. The brief's original matrix listed row 2 as "wait for execution to
proceed" — that is correct only while the process is alive (§5.1); after a restart the same
row is `uncertain` (§5.2). This correction is the single most important row in this document.

**Relay-job rows.** A crash also leaves the `relay_jobs` row non-terminal (`dispatched` /
`acknowledged` / `running`) — and today nothing on startup expires or reconciles in-flight
Relay jobs (verified: no startup sweep for Relay jobs; `Engine::open` runs only workflow
`restart_recovery` plus an evidence-orphan sweep). The orphaned job still counts against the
5-jobs-per-group concurrency limit and still holds its credential lease (revoked only in
`finish_job` / `terminate_without_result`). Gate 2 requires: on recovery, an in-flight Relay
job whose workflow node is classified `uncertain` is itself marked `uncertain` (new job
status) and becomes subject to the same reconciliation query (by `logical_operation_id` —
the job row carries it, §6); its credential lease is revoked only when the node resolves to
`failed` or the job is confirmed terminal, never while the effect is unresolved. The
concurrency slot is **held** while the job is `uncertain` (CORRECTED — consolidated correction pass,
2026-12-04; see §8 G2-OD-4 and `phase-2-to-final-contract-matrix.md` §8.4). An `uncertain` job's
external operation may still be running, so releasing its slot would let another job start on the same
group and exceed the designed 5-jobs-per-group bound against an effect whose outcome is unknown. The
slot is released only when the node resolves (in the same transaction as the verdict) or by an explicit,
authorized, audited operator release (`workflow.releaseRelaySlot`, `workflow:manage` — the node stays
`uncertain` and still requires reconciliation). If a job stays `uncertain` without a successful
reconciliation query for the backoff cap (1 h), its record becomes `reconciliation_required` and the
blocked group is surfaced to the operator. Slots are recomputed from durable `relay_jobs` rows at
startup, so a crash cannot lose a held slot. (Open decision G2-OD-4 records the previous
recommendation — release on `uncertain` — as withdrawn, and why.)

## 6. Schema changes

All schema changes ride the **Phase 2 migration** (number rechecked at implementation start;
migration v23 stays reserved for issue #9 — Gate 1 §9 / E OD-8). No existing migration file is
modified. The tables below are the **Gate 1-designed** tables (OD-4); `workflow_steps` stays
untouched history.

### 6.1 `workflow_exec_nodes` additions

| Column | Type | Notes |
|---|---|---|
| `logical_operation_id` | TEXT NOT NULL | UUID v4, minted at lock (§2.1). UNIQUE per node execution scope; indexed (`idx_exec_nodes_logical_op`) for reconciliation lookups |
| `reconciliation_verdict` | TEXT (JSON, nullable) | Latest verdict record (§3.4): `verdict_id`, `verdict`, `source`, `recorded_at`, evidence ref / error code / note |
| `verdict_history` | TEXT (JSON array, default `[]`) | Append-only verdict history; never rewritten |
| `next_reconcile_at` | TEXT (ISO 8601, nullable) | Backoff gate for auto-reconciliation queries (§4.1) |

Existing Gate 1-designed columns relied on: `instance_id`, `node_path` (UNIQUE together),
`status`, `locked_by`, `fence_generation`, `lease_expires_at`, `attempt`, `output_ref`,
`error_code`.

### 6.2 `relay_jobs` additions

| Column | Type | Notes |
|---|---|---|
| `logical_operation_id` | TEXT (nullable for pre-Phase-2 rows) | Copied from the node row at dispatch; the reconciliation query key |
| `reconciliation_status` | TEXT (default `'none'`) | `none \| uncertain \| reconciled_succeeded \| reconciled_failed` — mirrors the node verdict for the job row |

A Relay job row in status `uncertain` **holds** its concurrency slot (§5.2, corrected) and keeps its
credential lease until resolution.

### 6.3 Catalogue v2 additions

Per-action fields `idempotencySupport` and `reconciliationSupport` (§2.2), seeded
deterministically in catalogue v2. Definitions pin `catalogueVersion`; a definition validated
against catalogue v1 (no such fields) is treated as declaring `"none"` for both — i.e. legacy
definitions are never assumed idempotent. The catalogue version bump (1 → 2) follows the
Phase 1 mechanism; the catalogue version is a data version, not a migration number (Gate 1
six-version scheme).

### 6.4 New RPC: `workflow.reconcile` (PROPOSED)

| Item | Value |
|---|---|
| Method | `workflow.reconcile` |
| Permission | `workflow:manage` |
| Parameters | `instanceId`, `stepKey` (node path), optional `force_query: boolean` (default false; when true, queries even if `next_reconcile_at` has not elapsed) |
| Behaviour | For an `uncertain` node: query the adapter (§4.1 half 1), then apply any terminal verdict in the same tx (§4.1 half 2); returns the node state + verdict. Refuses non-`uncertain` nodes (`VALIDATION_FAILED`). Refuses adapters without `reconciliationSupport` (directs the caller to `checkStep`) |
| Audit | Actor + node path + verdict + `verdict_id`, in the same tx as the transition (OD-19) |

## 7. Acceptance criteria

Each criterion names the test, the setup, and the expected durable result. Tests are
design-acceptance tests for Phase 2 / Gate 5 execution; none has been run (no implementation
exists).

### 7.1 A1 — Loop iterations get distinct stable ids

**Setup:** a definition with a loop of 10 iterations, each iteration submitting a
`relay.job.submit` step. **Expected:** 10 distinct `logical_operation_id` values, one per
(iteration) node row; after a forced retry of iteration 4 (step failure, `maxAttempts` 3),
iteration 4's id is unchanged and the adapter's dedup record shows a single effect for it.

### 7.2 A2 — Crash after external success, before outcome tx

**Setup:** a `relay.job.submit` step; crash the engine after the Relay job succeeds but before
the outcome transaction commits. **Expected on restart:** the node is classified `uncertain`
(not `pending`, not `failed`, not retried); the Relay job row is `uncertain` and **holds**
its concurrency slot until the node resolves (corrected — the previous revision asserted release here);
auto-reconciliation queries by `logical_operation_id`, receives
`succeeded`, and the node transitions to `completed` with the external output ref attached; the slot is released in the same transaction as
the verdict; the workflow advances. At no point is the job re-dispatched.

### 7.3 A3 — `checkStep` resolves an uncertain node

**Setup:** an `uncertain` node whose adapter declares no `reconciliationSupport`
(`notification.send`). **Expected:** `workflow.reconcile` refuses (directs to `checkStep`);
the operator calls `workflow.checkStep` with outcome `completed` and a note; the node becomes
`completed` with verdict `operator_completed`; the audit row carries the operator's identity
and note; the workflow advances.

### 7.4 A4 — Worker dedupes a re-dispatched job by logical operation id

**Setup:** a Relay job that takes >20 s (past the engine's `ACK_TIMEOUT_SECS = 20`). Today the
engine re-dispatches after 20 s even though the worker is healthy — the real worker never
emits `acknowledged` (only the test fake does), so the re-dispatch is currently rejected as
`nonce-replay` while the first result is discarded as stale. **Expected under Gate 2:**
the re-dispatch carries the same `logical_operation_id`; the worker's logical-operation dedup
(§2.3, dedup lookup step 9 of the 12-step order — after authentication/authorization steps 1–8, before the nonce-replay rule at step 10) runs *before* the nonce check, recognises the duplicate delivery, and returns
the in-progress / stored outcome instead of nonce-rejecting; the effect is applied exactly
once. **Note:** this criterion tests Gate 2's dedup contract, not the ack protocol itself —
the missing `acknowledged` line is issue #23 and the nonce-replay defect is issue #24; Gate 2
makes their consequences safe (no double effect) but does not fix either protocol defect.

### 7.5 A5 — Non-idempotent action refused in a loop

**Setup:** a definition with `notification.send` inside a loop body. **Expected:**
validation refuses with `VALIDATION_FAILED` naming the step key and the missing idempotency
support; the definition is not saved.

### 7.6 A6 — `failed_no_effect` adapter outcome permits retry with the same id (CORRECTED in R7 — was "Failed adapter outcome permits retry with the same id")

**Setup:** a `relay.job.submit` step whose first attempt fails at the adapter with a proven no effect (device
unreachable before any external call, error recorded). **Expected:** the step retries with the **same**
`logical_operation_id`; the adapter's dedup record is in state `failed_no_effect`, so it re-executes
(§2.3, dedup lookup step 9 of the 12-step order, after auth steps 1–8) and overwrites the record with the new outcome; the retry is not blocked by
the earlier failure. A `partial_effect` / `uncertain` / `reconciliation_required` record must NOT satisfy this criterion.

### 7.7 A7 — Stale fence becomes uncertain, never retried

**Setup:** two executors; executor B reclaims a lapsed lease (generation bump); executor A
then attempts its outcome write. **Expected:** A's write is refused with
`STALE_FENCE_REJECTED`, audited, never retried, never forced; the node is classified
`uncertain` and resolved only via §4.

### 7.8 A8 — Unknown operation id stays uncertain

**Setup:** an `uncertain` node whose adapter answers "unknown operation id" to the
reconciliation query. **Expected:** no verdict is recorded; the node stays `uncertain`;
`workflow.reconcile` reports the unknown-id result; only `checkStep` can resolve it.

## 8. Open decisions

### G2-OD-1 — `uncertain` vs `state-check`: two quarantines or one? — RECOMMENDATION A (two, as specified in §3.2)

- **A (recommended):** two statuses — `uncertain` for reconcilable external-effect nodes,
  `state-check` for everything else recovery cannot classify. Rationale: it preserves Gate 1's
  recovery contract exactly (state-check behaviour unchanged) while giving reconciliation a
  distinct, queryable state; `checkStep` accepts both.
- **B:** one status — collapse `uncertain` into `state-check` and carry reconcilability as a
  flag. Rejected: it would force `checkStep` to branch on a flag for every resolution, and
  would blur the audit distinction between "human attested" and "externally confirmed".
- **Blocks Phase 2** if undecided: the node-status enum is written into the Phase 2 migration.

### G2-OD-2 — Who applies a reconciliation verdict: recovery, or a separate operation? — RECOMMENDATION A (separate operation, as specified in §4.1)

- **A (recommended):** recovery/tick query and record verdicts; `workflow.reconcile` (or
  `advance_instance` applying a recorded verdict) transitions the node. Rationale: preserves
  Gate 1 D §8 (recovery never advances, never transitions except limbo completion).
- **B:** recovery applies terminal verdicts directly in the recovery transaction. Rejected:
  contradicts Gate 1 D §8 and turns a classify/quarantine pass into an execution pass.
- **Blocks Phase 2** if undecided: determines the `workflow.reconcile` RPC and the recovery
  algorithm's write set.

### G2-OD-3 — Non-idempotent dispatch refusal: validation or dispatch? — RECOMMENDATION A (validation for re-execution scopes, coercion at top level, as specified in §2.4)

- **A (recommended):** refuse at validation inside loops/parallel; force `maxAttempts` to 1
  at top level. Rationale: fails fast where the danger is structural, preserves existing
  top-level fire-and-forget definitions.
- **B:** refuse at dispatch only. Rejected: a definition that can be saved but never dispatched
  in its own loop body is a trap; the author should learn at save time.
- **Blocks Phase 2** if undecided: determines `validate_step` rules.

### G2-OD-4 — Orphaned Relay job concurrency slot: release on `uncertain`, or hold until resolution? — RECOMMENDATION B (hold until resolution; CORRECTED — consolidated correction pass, 2026-12-04)

- **A:** release the slot when the job is marked `uncertain`; keep the credential lease until
  resolution. **Withdrawn as the recommendation.** Rationale for withdrawal: an `uncertain` job's
  external operation may still be running, so releasing its slot lets another job start on the same
  group and exceed the designed 5-jobs-per-group bound against an effect whose outcome is unknown.
  The previous rationale ("the job is no longer executing") assumed what the `uncertain` state by
  definition does not establish.
- **B (recommended):** hold the slot until the node resolves (verdict applied) or an explicit,
  authorized, audited operator release (`workflow.releaseRelaySlot`, `workflow:manage` — node stays
  `uncertain`). Rationale: holding is the conservative rule; the capacity cost (a group can wedge at
  5 `uncertain` jobs) is bounded, surfaced (escalation to `reconciliation_required` after the 1 h
  backoff cap, operator-visible alert), and recoverable by operator release; over-subscription is not
  recoverable. Full consequences: `phase-2-to-final-contract-matrix.md` §8.4.
- **Blocks Phase 2** if undecided: determines `submit_job_inner` concurrency accounting, and Phase 2
  is not implementation-ready until the owner decides — unresolved slot semantics can permit unsafe
  parallel execution or unbounded resource retention (see contract matrix §9, §6.4).

### G2-OD-5 — `workflow.reconcile` permission: `workflow:manage`, or a narrower permission? — RECOMMENDATION A (`workflow:manage`)

- **A (recommended):** `workflow:manage` (same as `checkStep` today). Rationale: applying a
  verdict is an operator intervention of the same severity as `checkStep`; no new permission,
  no new role mapping (decision record §6: no new permissions without explicit mapping).
- **B:** new narrow `workflow:reconcile` permission. Rejected for v1: adds a permission and a
  role-mapping decision for a single RPC; can be split later without changing the RPC.
- **Blocks Phase 2** (CORRECTED — consolidated correction pass, 2026-12-04: the "does not block" note
  in this section contradicted the consolidated registers, which count G2-OD-5 among the Phase-2-blocking
  decisions. The permission must be fixed before the RPC ships, because the role grants land in the
  Phase 2 migration; either choice is implementable in the same shape, but the choice itself cannot be
  deferred past the migration).

## 9. Dependencies and consistency with Gate 1

| Gate 1 item | Gate 2 use |
|---|---|
| `workflow_exec_nodes` (OD-4, NEW table) | Carries `logical_operation_id` + verdict fields (§6.1) |
| One-tx-per-transition; `UNIQUE (instance_id, node_path)` | The local exactly-once foundation §1.1 rests on |
| Fencing / `STALE_FENCE_REJECTED` (OD-14) | Stale-fence outcome writes classify `uncertain` (§3.5, A7) |
| `state-check` quarantine + `checkStep` | Preserved; `uncertain` is the reconcilable sibling (§3.2); `checkStep` extended, not replaced |
| Recovery: classify/quarantine only, never advance (D §8) | Preserved by the verdict split (§4.1, G2-OD-2) |
| Maintenance tick 60 s, classify/quarantine only (OD-16) | Tick may query + record verdicts; may not transition nodes |
| OD-20 (waiting compensation prohibited) | Untouched: reconciliation never resumes forward execution on a terminal instance; compensation steps carry ids (§2.1) but never wait |
| OD-19 (audit in-tx, fail-closed) | Verdict + transition + audit row in one tx (§3.4, §4.1); `checkStep` audit unchanged |
| Caps (definition 256 KiB, steps 500, lease 300 s, advance guard 100/call) | Unchanged; reconciliation queries are bounded by `next_reconcile_at` backoff (§4.1) |
| Versioning (six versions) | Catalogue v2 (§6.3) is a data version; node-row shape change is inside execution-state schema v1 (no new `execStateVersion` — the `logical_operation_id` column is added by the Phase 2 migration with NULL allowed for pre-existing rows, backfilled at lock time... see note) |

**Note on backfill.** Pre-Phase-2 node rows have no `logical_operation_id`. A legacy row that
is still `running` when the Phase 2 engine first touches it is classified by recovery exactly
as today (`state-check` — it cannot be reconciled without an id), and its `logical_operation_id`
is minted if and when it is re-locked (e.g. via `checkStep` outcome `retry`). Legacy rows are
never bulk-backfilled (Gate 1 §9: no bulk rewrite of historical instances, ever).

## 10. Revision record

| Revision | Date | Inspection HEAD | Change |
|---|---|---|---|
| Gate 2 (initial) | 2026-12-04 | `8542131` | First design: logical operation identity, adapter dedup contract, `uncertain` status, reconciliation algorithm, crash-point matrix, acceptance tests A1–A8, open decisions G2-OD-1–G2-OD-5. Brief corrections recorded in §0.3 (no `workflow_exec_nodes` in code; local exactly-once is a Gate 1 design target; no `uncertain`/`reconciled` status in code; brief status names mapped to Gate 1 vocabulary). |
| Gate 2 (consolidated correction) | 2026-12-04 | `e580460` | B3: request-processing order corrected — authentication/authorization precede dedup-result disclosure (§2.3, 12-step sequence + threat matrix in the contract matrix §4). B4: adapter record taxonomy extended to seven outcomes (`failed` split into `failed_no_effect`/`partial_effect`; `uncertain`/`reconciliation_required` added); only `failed_no_effect` auto-retries; verdicts gain `evidence_source` (NB-2). M4: concurrency slot HELD while `uncertain` (G2-OD-4 recommendation reversed A→B, now BLOCKING). G2-OD-5 corrected to blocking. A2 corrected (slot held). Design only; not approved. |
| Gate 2 (R7 correction) | 2026-12-04 | `3a504c0` | §1.2 + A6 rewritten to the explicit taxonomy (`failed_no_effect`, not generic "failed"); stale "§2.3 rule 1" citations replaced with the 12-step order; A4 citation fixed the same way. §2.2: NB-1 conditional on the v2 seed declaration for `relay.job.submit` (design requirement, not implemented capability; Option B seed values + two-layer refusal rule). Design only; not approved; committed as `54239a9` and pushed 2026-12-04 (R8 correction). |
| Gate 2 (R8 correction) | 2026-12-05 | `54239a9` | §2.2: NB-1 DECIDED (owner decision, option (b)) — v2 seed declares `relay.job.submit` `idempotencySupport: "none"` / `reconciliationSupport: "none"`; schema stays two-value, no `"per-attempt"`; refusal extended to `control.parallel` (`ADAPTER_NOT_RETRYABLE_IN_PARALLEL`); manual `checkStep` retry keeps the same `logicalOperationId` (retain-same-id decision; Relay nuance: fresh per-attempt key/nonce under the same id). Design only; not approved; committed as `240a3bd`. |

**Status: GATE 2 READY FOR ARCHITECTURE REVIEW** (pending the parent verification and the
project owner's review; ready for review ≠ approved). Corrected in the consolidated correction pass
(2026-12-04, HEAD `e580460`); the corrections above are part of the review, not a new approval.
