# Molecule ITSM — Synchronization Engine (Track E)

> **Status: RESEARCH AND DOCUMENTATION ONLY — NOT IMPLEMENTED.**
> No sync engine, correlation store, sync queue, or reconciliation job
> exists in the repo today. This document specifies how synchronization
> *should* work when the future integration phase is approved.
>
> Labelling: **[VERIFIED]** checked against the current repo;
> **[ASSUMPTION]** adopted premise; **[RECOMMENDATION]** proposal;
> **[UNRESOLVED]** needs a decision. All JSON is illustrative.
>
> Companion: `MOLECULE_ITSM_CANONICAL_NORMALIZATION.md` (the 14-step
> inbound pipeline and three layers), `MOLECULE_ITSM_EVENT_CATALOGUE.md`
> (sync events), `MOLECULE_ITSM_ADAPTER_FRAMEWORK.md` (adapters the sync
> engine drives).

## 1. What synchronization is — and is not

Synchronization keeps a Molecule record and an external platform record
representing the *same real-world thing* consistent over time, according
to declared direction and ownership. It is a **state-reconciliation**
concern, not a transport concern (the event pipeline moves facts; sync
decides what consistency means) and not an execution concern (sync never
executes a change on a device or applies AAA intent — those go through
approval → execution → verification).

**Three operations that must never be confused** (they are separate
operations, separate permissions, separate audit entries, separate UI
actions):

| Operation | Meaning | Example |
|---|---|---|
| **Import** | One-way, one-time (or first-time) intake of external records into Molecule. No ongoing consistency promise. | Bulk-import 5,000 ServiceNow incidents to seed Molecule. |
| **Synchronize** | Ongoing, bidirectional-or-directed consistency between a Molecule record and its external counterpart, per declared direction and ownership, with conflict handling. | Keep INC-123 and ServiceNow INC0001234 in sync for priority/status/comments. |
| **Execute** | Performing the work a record describes (run a change, apply a config, fulfil a request) — subject to approval, executed, then verified. | Execute an approved change on a device via the approved execution path. |

Conflating them is how systems end up "syncing" a change into
existence on a device with no approval, or treating a one-off import as
a promise to keep records aligned forever. The UI, the API, and the
audit log must name which of the three is happening.

## 2. Core concepts

### 2.1 Correlation records [RECOMMENDATION]

A correlation record is the durable link between a Molecule record and
its external counterpart(s):

```jsonc
// ILLUSTRATIVE
{
  "correlation_id": "corr_…",
  "molecule": { "type": "incident", "id": "INC-000123" },
  "external": { "instance_id": "snow-prod-01", "platform": "servicenow",
                "external_id": "INC0001234", "external_url": "https://…" },
  "direction": "bidirectional",   // per-record direction (see §3)
  "field_direction": { "priority": "inbound", "status": "bidirectional",
                       "comments": "bidirectional", "worklog": "outbound" },
  "ownership": { "priority": "external", "assignee": "molecule" },
  "sync_state": "in_sync",
  "last_sync_at": "2026-12-01T03:16:22Z",
  "last_external_version": "…",   // source version/etag/updated_at for change detection
  "created_at": "…", "created_by": "…"
}
```

Rules:

- One Molecule record may correlate to **one** external record per
  instance (1:1 per instance); the same Molecule record may correlate
  to different instances (e.g. ServiceNow prod + Jira) only if the
  configuration explicitly allows multi-instance correlation — default
  **[RECOMMENDATION]** is one instance per record, because multi-instance
  fan-out is where loops and conflicts multiply. Multi-instance is an
  **[UNRESOLVED]** scope question.
- Correlation records are created by import (first sighting), by manual
  linking (user links two records, audited, permission-checked), or by
  matching rules (explicit, e.g. "same external ID" — never fuzzy
  matching on titles). Fuzzy/duplicate-suspect matches go to a review
  queue; they are never auto-linked.
- Deleting a Molecule record does not delete the correlation silently:
  the correlation is tombstoned (`sync_state: disabled`, reason
  recorded) so a later re-import of the same external record does not
  resurrect a deleted record as a "new" one without a human noticing.

### 2.2 Direction — per record and per field [RECOMMENDATION]

Direction is declared at two levels; field level wins over record level.

| Direction | Meaning |
|---|---|
| `inbound` | External → Molecule only. Molecule edits to this field do not propagate out. |
| `outbound` | Molecule → external only. External edits do not propagate in. |
| `bidirectional` | Both ways, subject to ownership + conflict policy (§5). |
| `read_only_mirror` | Inbound, and the Molecule copy is read-only in the UI (edits disabled with an explanation — the Phase C honesty pattern: disabled-with-reason, never silently ignored edits). |
| `disabled` | No synchronization for this record/field. The correlation exists (so the link is known) but nothing flows. Used for paused, quarantined, or deliberately one-off records. |

- Direction is configuration, set per integration instance with
  per-record/field overrides, and changeable only by an authorized user
  (permission **[UNRESOLVED]**; recommendation: `service:admin` or a new
  `integration:admin` — same open question as the Architecture doc).
  Changing direction is audited and takes effect for changes after the
  change, not retroactively.
- A field with no declared direction is `disabled` by default (closed
  by default — consistent with the switch/AAA "everything disabled
  until enabled" posture in this user's other projects). There is no
  "sync everything both ways" default.

### 2.3 Sync state (the fifth axis) [RECOMMENDATION]

`sync_state` (see Normalization doc §4) values: `in_sync`,
`pending_outbound`, `pending_inbound`, `conflict`, `quarantined`,
`disabled`, `unknown`. It is owned by the sync engine: adapters and
mappings never set it. A record whose sync state is `conflict` or
`quarantined` is excluded from automatic sync until resolved — the
engine does not keep retrying a conflicted record into a worse state.

## 3. Inbound synchronization [RECOMMENDATION]

Inbound = external platform → Molecule. Sources, in order of
preference (fastest/most reliable first):

1. **Webhooks** — the adapter receives a platform webhook, validates
   it (signature, timestamp window, replay protection — see Adapter
   Framework doc), and hands the payload to the 14-step inbound
   pipeline (Normalization doc §5). Webhook receipt emits
   `itsm.webhook.received` (or `.rejected`); the pipeline then emits
   the domain/sync events.
2. **Polling with cursors** — incremental poll: "give me records
   changed since cursor X". Cursor = platform `updated_at` watermark,
   change-feed token, or `sys_updated_on` equivalent — per adapter,
   declared in its capability profile. Poll interval is configurable
   per instance (recommendation default 5 min; **[UNRESOLVED]**), with
   jitter so many instances do not poll in lockstep. Polling must use
   the platform's incremental API where one exists; full re-listing on
   every poll is a fallback, not a design.
3. **Manual sync** — a user triggers "sync now" for one record or a
   filtered set. Manual sync runs the same pipeline (no shortcut), is
   permission-checked, audited, and shows a dry-run preview option
   (what would change, per field) before applying.
4. **Reconciliation** — a scheduled (or manual) full comparison: list
   both sides, compare by correlation + version, and report drift
   (records changed on one side only, records missing on one side,
   records whose versions disagree). Reconciliation *detects*; it does
   not auto-fix except for the narrow, declared cases in §5 (safe
   merge of disjoint fields). Its output is a reconciliation report
   (counts + per-record drift list), and discrepancies become sync
   events / review items. Recommendation: daily reconciliation per
   instance by default; **[UNRESOLVED]** exact schedule.

Inbound processing rules:

- Every inbound change passes through normalization (§5 of the
  Normalization doc) — there is no "fast path" that writes external
  values straight into canonical fields.
- Inbound changes to a field whose direction is `outbound` or
  `disabled` are ignored *and logged* (ignored-silently is a bug: the
  operator must be able to see that the external side changed a field
  Molecule does not accept).
- Inbound changes arriving while a record is `conflict`/`quarantined`
  are held (not applied, not lost — queued against the correlation
  record) until the conflict resolves.

## 4. Outbound synchronization [RECOMMENDATION]

Outbound = Molecule → external platform. Flow:

1. A domain change in Molecule emits an event (Architecture doc).
2. The sync engine (a local consumer) matches the event to correlation
   records for that aggregate, checks direction/ownership, and — if the
   change is outbound-eligible — builds the outbound payload via
   reverse transformation (Normalization doc §6) and enqueues it in a
   **durable outbound queue** (SQLite table, same transactional-outbox
   discipline: the enqueue and the domain commit are one transaction
   where the change originates in Molecule; for workflow-triggered
   outbound work the enqueue is its own transaction with its own
   idempotency key).
3. A sender drains the queue: per-instance bounded concurrency,
   per-instance rate limits, idempotency keys on every request
   (so a retried send does not create a duplicate external record),
   exponential backoff + jitter, `Retry-After` honoured, bounded
   retries, then dead-letter (same §5.3/§5.4 discipline as events).
4. On success the sender records the external version/etag and sets
   `sync_state: in_sync` (or `pending_inbound` if an echo is expected);
   on terminal failure the record goes to the DLQ / review queue with
   the error, not to a silent `in_sync`.

Additional rules:

- **Batches:** outbound sends may be batched where the platform
  supports it (bulk API), but a batch failure must be decomposed to
  per-record outcomes — a batch that "mostly worked" reports per-record
  success/failure, never a single aggregate verdict.
- **Manual sync (outbound):** same as inbound manual — preview the
  exact outbound payload (diffed against the last known external state)
  before sending; require confirmation for destructive operations
  (delete/close externally) — confirmation is a separate step with a
  reason, audited.
- **Approval revalidation:** if an outbound change requires approval
  (e.g. executing a change, or an outbound write the instance policy
  marks approval-gated), the sync engine must revalidate the approval
  *at send time*, not just at queue time: an approval that was revoked
  or expired between queueing and sending blocks the send (and the
  queued item is held with reason `approval_invalid`, not sent, not
  dropped). Approval ≠ execution, at every hop.
- Outbound deletes/closes are never automatic: they require explicit
  per-instance permission (`allow_outbound_delete`, default off) and a
  manual confirmation or an approved workflow — **[UNRESOLVED]** exact
  permission model.

## 5. Conflict handling — never global last-write-wins [RECOMMENDATION]

A conflict exists when both sides changed the same field (or an
overlapping set of fields) since the last successful sync, and the
changes disagree. **Global last-write-wins is forbidden as a policy.**
It silently discards work, it cannot distinguish "external owns this
field" from "someone edited it last by accident", and it is
un-auditable. Instead, resolution is per-field, per-ownership:

| Policy | Meaning | When it applies |
|---|---|---|
| **External-wins** | For fields the external platform owns, the external value wins; Molecule's value is overwritten (and the overwrite is audited with old/new). | Declared ownership: `ownership[field] = external`. |
| **Molecule-wins** | For fields Molecule owns, Molecule's value wins; the external value is not applied (and the non-application is logged). | Declared ownership: `ownership[field] = molecule`. |
| **Safe merge** | Both sides changed *disjoint* fields: apply both (each side's change to the fields it changed). No field is contested, so no choice is needed. | Automatic, when the changed-field sets are disjoint. This is the common case and should be the default path — most "conflicts" are not conflicts. |
| **Manual review** | The same field changed on both sides with no ownership rule, or ownership is ambiguous: a human decides per field (keep local / take incoming / edit a merged value). | Default for genuinely contested fields. The record stays `conflict` until resolved. |
| **Reject / quarantine** | The incoming change is refused (and quarantined): it violates a rule (e.g. would reopen a closed record, would downgrade a verified change, fails validation). | Policy violations, illegal transitions, suspicious values. The external record is not lost — it is held in quarantine with the reason, reviewable. |

Conflict UI/API contract (what a reviewer must see — all five, always):

1. **Old value** (last synced value — the common ancestor).
2. **Incoming value** (what the external side / inbound change proposes).
3. **Current value** (what Molecule holds now).
4. **Ownership** (who owns this field, per the mapping/instance config).
5. **Proposed resolution** (what the policy would do, and why — so the
   reviewer is confirming a recommendation, not guessing).

Resolution is itself an event (`itsm.sync.conflict_resolved`, with
`resolution` and `resolved_by`) and an audit entry. Resolving a
conflict does not re-trigger the same conflict: the resolution writes a
new common ancestor (new `last_external_version` + new synced value),
so the next comparison starts from the resolved state.

**[UNRESOLVED]** Whether field ownership can be overridden per record
(recommendation: yes, by an authorized user, audited, with the override
recorded on the correlation record — because real integrations have
exceptions, and forbidding overrides just drives people to edit the
external system directly, which is worse).

## 6. Loop prevention [RECOMMENDATION]

Sync loops (Molecule → external → Molecule → external …) are the
classic integration failure. Prevention is layered; no single layer is
trusted alone:

1. **Event / correlation / causation IDs.** Every outbound send carries
   the `event_id` (or a derived idempotency key) of the Molecule event
   that caused it, and the correlation record. When the external
   platform echoes the change back (webhook/poll), the inbound pipeline
   recognizes its own `event_id`/causation chain (or the
   `last_external_version` it just wrote) and treats it as an echo, not
   a new change: acknowledged, not re-applied, not re-emitted.
2. **Origin markers.** Every write is tagged with its origin
   (`origin: molecule | <platform> | workflow | manual | reconciliation`).
   A sync consumer never propagates a change back to its origin: a
   change that arrived from ServiceNow is never sent back to ServiceNow
   as an "outbound" change (unless a Molecule user subsequently edits
   it — a new origin, a new fact).
3. **Idempotency keys.** Every outbound request carries a stable
   idempotency key (derived from aggregate + `aggregate_sequence` or
   from the queued item id — never random per attempt). Retries reuse
   the key; the platform (or the adapter's local record of sent keys)
   dedupes.
4. **Field diff.** Before sending outbound, diff the proposed payload
   against the last known external state (Layer 3). If nothing changed,
   send nothing. This alone kills most echo loops, because an echo
   produces an empty diff.
5. **Direction enforcement.** A field whose direction is `inbound`
   never generates outbound traffic, however it changes (§2.2).
6. **Integration markers.** Outbound writes carry a marker the inbound
   side recognizes (a dedicated service account, a tag/field the
   adapter sets, or a header the webhook receiver checks) — so even if
   IDs are lost, the marker identifies Molecule-originated changes.
   Which marker per platform is an adapter capability (Adapter
   Framework doc).
7. **Circuit breaker (recommended):** if the same aggregate cycles
   more than N times in window W (recommendation: 3 cycles in 5 min —
   **[UNRESOLVED]** numbers), the sync engine quarantines that
   aggregate's sync (`sync_state: quarantined`, reason `loop_suspected`),
   alerts (health + security/audit event), and stops automatic sync for
   it until a human clears it. A loop must be *stopped*, not merely
   logged.

## 7. Reliability [RECOMMENDATION]

- **Durable queues.** Inbound and outbound queues are SQLite tables
  (same store as the outbox — one store, one backup story). An
  in-memory-only queue is not acceptable: a restart must not lose
  queued sync work.
- **Exponential backoff + jitter** (§5.3 of the Architecture doc),
  bounded retries, then DLQ. Retry budgets are per-instance and
  per-record: a poison record must not consume the retry budget of
  healthy records (per-record attempt counters, not a global counter).
- **Rate limits honoured.** `429` / `Retry-After` / platform
  concurrency guidance are obeyed; the sender backs off the *instance*,
  not just the record. Repeated rate-limit violations disable the
  instance's automatic sync (health `degraded`, manual re-enable) —
  getting an integration banned by hammering it is worse than pausing it.
- **Reconciliation** (§3.4) is the backstop for everything queues and
  webhooks miss: drift it finds becomes review items, not silent fixes
  (except safe-merge of disjoint fields, §5).
- **Idempotent replay.** Replaying a sync run (or a DLQ batch) reuses
  the same idempotency keys and event IDs, so replay cannot duplicate
  external records or double-apply changes.
- **Approval revalidation** (§4) — restated here because it is a
  reliability property too: a stale approval must fail closed (block),
  never fail open (send anyway).
- **Adapter / backlog health.** Per-instance health surfaced in the
  existing `health.list` pattern: `sync-<instance>` entries with
  `pending_inbound`, `pending_outbound`, `dlq_count`, `oldest_age`,
  `last_success_at`, `last_error`. Health states reuse `ServiceState`;
  a sync instance that has never succeeded is `not-configured`, not
  `unavailable` — the distinction matters for operators triaging at
  3 a.m.

## 8. Sync runs, reporting, and audit [RECOMMENDATION]

- A **sync run** (one poll cycle, one manual sync, one reconciliation)
  has an id, scope, direction, start/end, and per-record outcomes.
  It emits `itsm.sync.started` / `.completed` / `.failed` and produces
  a report (counts + per-record outcome + conflicts + DLQ additions),
  stored and viewable through authorized bridge methods.
- Every sync decision that discards, overwrites, or quarantines data is
  an audit entry (actor = user or `sync-engine` service identity, with
  the reason). "The sync did it" is never a sufficient audit trail —
  the audit entry names the policy, the values, and the decider.
- Sync reports and the normalization import report (Normalization doc
  §7) share outcome vocabulary (`Fully / Partially / Needs review /
  Blocked / Rejected`) where they overlap, so one review queue can
  serve both.

## 9. Unresolved decisions (consolidated)

1. Multi-instance correlation per record: allowed or one-instance default.
2. New `integration:admin` permission vs. reusing `service:admin` (also
   for DLQ replay, direction changes, outbound deletes).
3. Poll interval default; reconciliation schedule default.
4. Loop circuit-breaker thresholds (3 cycles / 5 min proposed).
5. Per-record ownership overrides: allowed or not.
6. Outbound delete/close permission model (default off — confirm).
7. Auto-creation of referenced users/groups/CIs during enrichment
   (shared with Normalization doc; recommendation: flag only).
8. Whether reconciliation auto-applies safe merges or only proposes them
   (recommendation: applies disjoint-field merges, reports them).

## 10. Sources

- **[VERIFIED]** `README.md`, `docs/phase-c-contract.md`,
  `src/shared/ipc.ts`, `rust/` layout — read 2026-12-01.
- Master spec §§8–10 as summarized in the commissioning task (full spec
  text not in repo).
