# Molecule ITSM — Canonical Normalization (Track E)

> **Status: RESEARCH AND DOCUMENTATION ONLY — NOT IMPLEMENTED.**
> No normalization code, mapping table, or import pipeline exists in the
> repo today. This document specifies how external ITSM records *should*
> be normalized when the future integration phase is approved.
>
> Labelling: **[VERIFIED]** checked against the current repo;
> **[ASSUMPTION]** adopted premise; **[RECOMMENDATION]** proposal;
> **[UNRESOLVED]** needs a decision. All JSON is illustrative.
>
> Companion: `MOLECULE_ITSM_EVENT_CATALOGUE.md` (event names),
> `MOLECULE_ITSM_SYNCHRONIZATION_ENGINE.md` (what happens after
> normalization), `MOLECULE_ITSM_ADAPTER_FRAMEWORK.md` (where mappings live).

## 1. Why normalization exists

Every external ITSM platform (ServiceNow, BMC Helix, Jira Service
Management, ManageEngine, Ivanti, Freshservice, OpenText SMAX,
SolarWinds, generic REST/OpenAPI — see Adapter Framework doc) names the
same ideas differently, orders the same values differently, and means
different things by the same words. Normalization is the single,
auditable translation point between "what the platform said" and "what
Molecule believes". Without it, every consumer (workflows, SLA, search,
sync) re-implements translation differently and they disagree.

**Governing rule [RECOMMENDATION]:** Molecule never reasons over raw
external values. Workflows, SLA evaluation, and sync conflict decisions
read canonical fields only. Raw values are preserved (Layer 3) for
audit, reverse transformation, and human review — never for logic.

## 2. The three layers [RECOMMENDATION]

Every imported record is stored as three layers. Losing any layer is a
defect: Layer 1 without Layer 3 cannot be reversed or explained; Layer 3
without Layer 1 cannot be reasoned over.

### Layer 1 — Canonical fields

The Molecule-native record: fixed, typed, validated fields with
Molecule semantics. This is the only layer workflows, SLA, and the UI
read. Examples (proposed canonical fields per aggregate; full field
lists are a plan-approval deliverable, not this document):

| Aggregate | Canonical fields (proposed) |
|---|---|
| Incident | `id, title, description, priority (critical/high/medium/low), urgency, impact, category, lifecycle_state, assignee{type,id}, reporter{type,id}, ci_ids[], created_at, updated_at, resolved_at, closed_at` |
| Change | `id, title, description, type (standard/normal/emergency), risk (high/medium/low), lifecycle_state, approval_state, execution_state, verification_state, ci_ids[], planned_start, planned_end` |
| Problem | `id, title, description, category, lifecycle_state, root_cause, workaround, linked_incident_ids[]` |
| Request | `id, catalog_item_id, title, requested_by, requested_for, priority, lifecycle_state, approval_state` |
| CI | `id, ci_type, name, attributes{typed map}, owner, status, relationships[]` |
| User/group | `id, display_name, email, type (user/group), source_instance` |

- Canonical enums are closed sets. A value that does not map to a
  canonical enum value is **not** silently coerced — it is flagged
  (see §5 outcomes) or mapped by an explicit rule the user approved.
- Canonical timestamps are UTC RFC 3339; source timezone handling is a
  mapping concern (§4), not a storage concern.
- Canonical IDs are Molecule IDs. The external platform's ID lives in
  the correlation record (Layer 1 carries `external_ref` only as a
  pointer to that record, not as the identity).

### Layer 2 — Platform extensions

Namespaced, platform-specific fields that have no canonical equivalent
but must be preserved for fidelity and reverse transformation. Stored
under a per-platform namespace, never merged into Layer 1.

```jsonc
// ILLUSTRATIVE
{
  "canonical": { "priority": "high", "category": "network" },
  "extensions": {
    "servicenow.change_model": "standard",
    "servicenow.approval": "approved",
    "servicenow.assignment_group": "Network Ops"
  }
}
```

Rules:

- Extension keys are namespaced `<platform>.<field>`; un-namespaced
  extension keys are rejected at mapping-validation time.
- Extensions are data, never logic inputs: no workflow condition, SLA
  rule, or conflict policy may read an extension field. If a platform
  concept starts mattering to logic, it must be promoted to a canonical
  field by an approved mapping change — not read ad hoc from extensions.
- Extensions are preserved verbatim (type + value) so reverse
  transformation (§6) can reconstruct the external record faithfully.

### Layer 3 — Source snapshot

The original external record, byte-faithful (as received, after only
transport decoding), stored with its provenance:

```jsonc
// ILLUSTRATIVE
{
  "source_snapshot": {
    "instance_id": "snow-prod-01",
    "platform": "servicenow",
    "external_id": "INC0001234",
    "fetched_at": "2026-12-01T03:16:22Z",
    "fetch_method": "webhook",        // webhook | poll | manual | reconciliation
    "payload": { /* original record, verbatim */ }
  }
}
```

Rules:

- The snapshot is immutable: re-fetching creates a new snapshot version;
  it never overwrites the old one in place (history of what the source
  said, when, is itself audit evidence).
- Snapshots may contain secrets/credentials the source embedded (API
  responses sometimes do). Snapshots are therefore access-controlled
  like secrets (read requires an appropriate permission — the existing
  `secret:reference:read` pattern is the model, exact permission
  **[UNRESOLVED]**), never emitted in events, never logged, and subject
  to the same retention/redaction policy as the record.
- Snapshot size is bounded (recommendation: same 256 KiB discipline as
  events; oversize payloads stored by reference — **[UNRESOLVED]**).

## 3. Mapping rules [RECOMMENDATION]

### 3.1 The cardinal rule: never assume equivalence

> **Never assume priority `1` or `"High"` mean the same across platforms.**

Concretely:

- ServiceNow `priority 1` (computed from urgency × impact), Jira
  `Highest`, Freshservice `Urgent`, and Molecule `critical` are four
  different claims until a mapping says otherwise. Each platform's
  priority/urgency/impact semantics must be mapped **explicitly, per
  platform, per field, in a versioned mapping definition** — with the
  source value, the canonical value, the rule author, and the approval
  recorded. A mapping that was never written is not "obvious"; it is
  missing, and the record is `Needs review` (§5).
- The same applies to status/state (every platform's "Closed" means
  something slightly different — some allow reopen, some do not; some
  "Resolved" states are terminal, some are not), category taxonomies,
  risk levels, and closure codes.
- Mappings are versioned and effective-dated: changing a mapping does
  not rewrite history. Records normalized under mapping v1 keep v1
  (recorded on the record); re-normalization under v2 is an explicit,
  audited operation.

### 3.2 Mapping definition shape [RECOMMENDATION]

A mapping definition (per platform, per aggregate type) declares:

1. **Field mappings**: source path → canonical field, with a transform
   (direct copy, enum map, computed expression over source fields,
   constant, or "ignore with reason").
2. **Enum maps**: one table per canonical enum (priority, lifecycle,
   risk, …), source value → canonical value, with an explicit
   `unmapped` behaviour (flag, not guess).
3. **Required-field policy**: which canonical fields must be present
   for `Fully normalized`; which may be defaulted (with the default
   recorded, never silent) and which block.
4. **State-axis mapping**: which source field(s) drive each of the five
   state axes (§4) — a single source `state` field almost never maps to
   one axis cleanly; the mapping must say how it splits.
5. **Ownership defaults**: which fields the external platform owns vs.
   Molecule owns for this mapping (feeds the sync conflict policy;
   see Synchronization doc §5).
6. **Validation rules**: types, ranges, formats (e.g. timestamps,
   emails) applied after mapping; failures are per-field, not fatal to
   the whole record unless a required field fails.

Mappings are configuration, reviewed and approved like policy — they
are not code, not embedded scripts, and not editable by the adapter at
runtime without re-approval. **[UNRESOLVED]** The approval workflow for
mapping changes (recommendation: same approval model as AAA policies,
reason required).

### 3.3 Preserve originals

- Every mapped field keeps its source value in Layer 3 and, for
  enum-mapped fields, the source token in Layer 2 (e.g.
  `servicenow.priority_raw: "1"`). A human reviewing a record can
  always answer "what did the source actually say?".
- Lossy transforms (truncation, rounding, timezone conversion) are
  declared in the mapping and visible in the import report; silent
  lossy transforms are not permitted.

## 4. State normalization — five separate axes [RECOMMENDATION]

This is the most consequential part of normalization, and the easiest
to get wrong. A source record has (at most) one or two status fields;
Molecule has five independent state axes. Collapsing them into one
"status" loses the distinctions the whole architecture depends on
(approval ≠ execution ≠ verification).

| Axis | Meaning | Example values (proposed) |
|---|---|---|
| **Lifecycle** | Where the record is in its own life | `new, in_progress, on_hold, resolved, closed, cancelled, reopened` |
| **Approval** | Has it been approved, and by whom | `not_required, pending, approved, rejected, expired, unknown` |
| **Execution** | Has the work been done | `not_started, in_progress, completed, failed, rolled_back, not_applicable` |
| **Verification** | Has completion been independently checked | `not_required, pending, verified, failed, unknown` |
| **Sync** | Relationship to the external copy | `in_sync, pending_outbound, pending_inbound, conflict, quarantined, disabled, unknown` |

Rules:

- **Every axis is always populated** — `unknown` is a legitimate,
  explicit value, not a null. `unknown` approval **never** maps to
  `approved` (and `unknown` verification never maps to `verified`).
  Any consumer that treats `unknown` as a pass is a security defect.
- The mapping must state, per platform, how source state populates
  each axis. Common patterns: a source `state=Closed` may imply
  lifecycle `closed` + execution `completed` + verification `unknown`
  (not `verified` — closing is not verifying); a source
  `approval=approved` populates approval `approved` and nothing else.
  Where the source cannot distinguish two axes, the unknowable axis is
  `unknown`, honestly, not inferred.
- State transitions in Molecule are state-machine moves (illegal
  transitions rejected with a typed error). Normalization may only
  propose a target state; the state machine still enforces legality,
  and an illegal proposed transition is a `Needs review` / `Blocked`
  outcome, not a forced write.
- Sync state is owned by the sync engine, not by the mapping: the
  mapping never writes `in_sync` directly; sync sets it after a
  successful round-trip (Synchronization doc §2).

## 5. The 14-step inbound pipeline [RECOMMENDATION]

Every inbound record (webhook, poll, manual import, reconciliation)
passes through the same pipeline, in order. Steps are individually
logged (record id, step, outcome, duration) so a failed import can be
diagnosed to the step, not just to the record.

| # | Step | What happens | On failure |
|---|---|---|---|
| 1 | **Receive** | Accept the payload from the adapter (webhook/poll/manual). Record provenance (instance, method, received_at). | Reject unauthenticated/unsigned webhook → `Rejected`, audit event. |
| 2 | **Authenticate / verify** | Verify webhook signature / poll credentials via the secret store; never log the credential. | Verification failure → `Rejected`. |
| 3 | **Validate envelope** | Schema/shape check: is this a record of a known type, parseable, within size limits? | Unparseable → `Blocked` (needs a human / adapter fix). |
| 4 | **Deduplicate** | `event_id` / idempotency key / external-id + fetched-version check: have we seen this exact version? | Duplicate → acknowledged, no re-processing (idempotent). |
| 5 | **Correlate** | Look up the correlation record (external id + instance → Molecule id). New record vs. update to an existing one. | No correlation and no create policy → `Needs review`. |
| 6 | **Snapshot** | Persist Layer 3 verbatim with provenance (§2). | Snapshot store failure → `Blocked` (do not proceed without the original). |
| 7 | **Map fields** | Apply the versioned mapping definition (§3.2) → Layer 1 + Layer 2. | Unmapped enum / missing required field → flag per field; continue to step 8 for a verdict. |
| 8 | **Normalize state** | Populate the five axes (§4) from source state per the mapping. | Illegal transition or unmappable state → `Needs review` / `Blocked`. |
| 9 | **Validate canonical** | Type/range/format validation on Layer 1; required-field policy (§3.2.3). | Required-field failure → `Blocked` or `Needs review` per policy. |
| 10 | **Enrich** | Resolve references (CI ids, assignee users/groups) against local data. Unresolvable references are recorded, not invented. | Unresolvable reference → `Partially normalized` (record kept, reference flagged). |
| 11 | **Classify outcome** | Assign one of the five outcomes (§5 verdicts) from the accumulated flags. | — |
| 12 | **Persist (transactional)** | Write canonical + extensions + snapshot pointer + correlation update + outbox event (`itsm.*.created/updated`, `itsm.sync.record_synchronized`) in ONE SQLite transaction. | Transaction failure → nothing persisted, event not emitted (atomicity). |
| 13 | **Emit** | Outbox row becomes visible to the dispatcher (Architecture doc §5). | Dispatcher failure → outbox retry; record is already safely persisted. |
| 14 | **Report** | Append the record's outcome to the import/sync report (§7); audit-log the import decision. | Reporting failure must not roll back the import (log it, alert on it). |

**Notes.**

- Steps 1–2 are adapter responsibilities (webhook validation, auth);
  steps 3–14 are engine/sync responsibilities. The boundary matters:
  an adapter must never write canonical records directly.
- The pipeline is the same for a single webhook and a 10,000-record
  bulk import; bulk is a loop over the pipeline with a shared report,
  not a shortcut around it. Bulk imports are chunked and resumable
  (checkpoint = last fully processed record; re-running resumes, never
  restarts from zero — idempotency from step 4 makes this safe).
- **[UNRESOLVED]** Whether enrichment (step 10) auto-creates missing
  users/groups/CIs or only flags them. Recommendation: flag only;
  auto-creation of identity records from an external source is a
  provisioning decision with security consequences and needs separate
  approval.

## 6. Reverse transformation (Molecule → external) [RECOMMENDATION]

Outbound records are built from the three layers in reverse:

1. Start from Layer 1 (canonical) + Layer 2 (extensions) + Layer 3
   (last known external state, for fields Molecule does not own).
2. Apply the *reverse* mapping (canonical → source fields), which is
   part of the same versioned mapping definition — not a second,
   independently maintained mapping. A field with no reverse mapping is
   omitted outbound (and the omission is declared in the mapping, so a
   round-trip that drops a field is a known behaviour, not a surprise).
3. Fields the external platform owns are sent from Layer 3 (last known
   external value), not re-derived from Layer 1 — this is what makes
   "external-wins for external-owned fields" (Synchronization doc §5)
   actually work instead of clobbering the source with Molecule's stale
   copy.
4. The outbound payload is validated against the platform's schema
   (where the adapter knows it) *before* sending, and a dry-run preview
   (show the exact outbound payload, diffed against Layer 3) is
   available for manual syncs. No "send and see what happens".
5. The sent payload is snapshotted as a new Layer 3 version (provenance:
   `fetch_method: outbound`), so the next inbound comparison has a
   correct baseline and loop prevention can recognize Molecule's own
   echo (Synchronization doc §6).

## 7. Import report [RECOMMENDATION]

Every import/sync run produces a report (stored, auditable, viewable in
the UI via authorized bridge methods — renderer never reads the store
directly). Per-record outcome is exactly one of:

| Outcome | Meaning | Record persisted? | Next step |
|---|---|---|---|
| **Fully normalized** | All required fields mapped + validated; all five axes populated from source (no `unknown` except where the mapping explicitly allows it); all references resolved. | Yes, canonical complete. | None; normal sync proceeds. |
| **Partially normalized** | Canonical record is usable but something is missing/flagged: an unresolvable reference, a defaulted optional field, a lossy transform, or an axis honestly `unknown`. | Yes, with flags listed per field. | Flags visible on the record; resolvable later by re-normalization or manual fix. |
| **Needs review** | A human must decide: unmapped enum value, ambiguous state, conflicting ownership, or a mapping gap. No guess was made. | Yes — quarantined as a draft / held record (see below), not as a live canonical record. | Review queue; reviewer picks a mapping / value / discard; decision is audited. |
| **Blocked** | Cannot proceed now: unparseable payload, snapshot failure, required-field failure, illegal state transition, or a dependency (e.g. mapping definition) missing. | No canonical record (snapshot + error kept). | Fix the cause, then re-run; the record is retryable, not lost. |
| **Rejected** | Must not be imported: failed authentication/signature, disallowed content, policy violation, or a record the configuration says to refuse. | No (snapshot kept only if policy allows; auth failures are audit-logged, payloads not retained beyond the audit entry). | No retry without a configuration/policy change. |

Report contents (per run): run id, instance, mapping version, counts
per outcome, per-record outcome + field-level flags + step reached
(§5), duration, and the list of `Needs review` items with their
blocking question. A run with zero `Fully normalized` records is a
signal about the mapping, not about the data — the report must make
that visible (e.g. "87% Needs review: unmapped value X" points at the
mapping, not at 87 broken records).

**Held/draft records:** `Needs review` records are persisted in a held
state that is invisible to workflows, SLA, and search (they are not
canonical yet), but visible in the review queue. Promoting a held record
after review is a new normalization pass (steps 7–14), not an edit to a
live record.

## 8. Data-quality rules that apply throughout [RECOMMENDATION]

- No silent defaults for semantically loaded fields (priority, risk,
  approval). A defaulted field is flagged and reported.
- No truncation without declaration; no rounding of money/time without
  declaration; no timezone assumption (source timezone must be declared
  in the mapping or the timestamp is flagged).
- Personal data in snapshots follows the record's retention policy;
  snapshots are not exempt from deletion (tombstoning applies to all
  three layers — Architecture doc §8, unresolved item 10).
- Mapping coverage is measured: "% of inbound records Fully normalized"
  per instance per mapping version, surfaced in integration health.
  A new platform version that drops coverage is a detectable regression,
  not a silent drift.

## 9. Unresolved decisions (consolidated)

1. Full canonical field lists per aggregate (this doc gives proposed
   cores; the plan phase must freeze them).
2. Mapping-change approval workflow (recommendation: AAA-policy model).
3. Enrichment auto-creation of users/groups/CIs (recommendation: flag only).
4. Snapshot size bound and oversize handling.
5. Permission for reading Layer 3 snapshots (modelled on
   `secret:reference:read`; exact permission TBD).
6. Held-record storage shape and promotion mechanics.
7. Event-payload redaction/tombstoning on record deletion (shared with
   Architecture doc).

## 10. Sources

- **[VERIFIED]** `README.md`, `docs/phase-c-contract.md`,
  `src/shared/ipc.ts` (permissions, audit, approvals), `rust/` layout —
  read 2026-12-01.
- Master spec §§8–9 as summarized in the commissioning task (full spec
  text not in repo).
