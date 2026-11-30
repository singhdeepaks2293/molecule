# Molecule ITSM — Retention Policy Table (Step 1 Design Note)

**Status: NOT IMPLEMENTED — design note only. No retention policy,
deletion job, or expiry timer in this document exists. Nothing is
automatically deleted by any code today, and this note does not
create any deletion.**

- **Date:** 2026-12-01
- **Step:** Step 1 (design note commissioned as a Step 2 deliverable
  by the user decision record of 2026-12-01)
- **Decides:** D-21 (retention / deletion policy defaults) and S-12
  (retention of original external payloads) — both RESOLVED
  2026-12-01
- **Governing sources:** `MOLECULE_ITSM_OPEN_DECISIONS.md` (D-21,
  S-12, S-05, D-20, S-19, S-20), `MOLECULE_ITSM_ARCHITECTURE.md`
  §§6–8, `MOLECULE_ITSM_EVENT_DRIVEN_ARCHITECTURE.md` §§5.4–5.6,
  `MOLECULE_ITSM_SYNCHRONIZATION_ENGINE.md` §§2, 5,
  `MOLECULE_ITSM_SECURITY_AND_THREAT_MODEL.md` §§8, 11,
  `MOLECULE_ITSM_FIELD_DICTIONARY.md` §§1, 11,
  `MOLECULE_ITSM_CUSTOM_FIELDS_AND_EXTENSIONS.md` §§3.3, 4, 5,
  `MOLECULE_ITSM_CMDB_MODEL.md` §4.2,
  `MOLECULE_ITSM_NATIVE_DOMAIN_MODEL.md` §9 item 9,
  `MOLECULE_ITSM_PERMISSION_MATRIX.md` (companion note)
- **Legend:** **VERIFIED** = checked against the repo or a governing
  doc. **DECIDED** = user decision record 2026-12-01. **PROPOSED** =
  this note's recommendation, not a decision. **OPEN** = unresolved;
  do not implement until decided.

## 0. The decisions (binding)

**DECIDED** (D-21): no automatic deletion by default. Deletion is
explicit, permission-gated, audited; retention policies are
opt-in configuration defined in Step 1. Deletion propagates to
search index + outbox + attachments + Layer 1–3 snapshots (S-12).
Deletion of audit rows must itself be audited and permission-gated.
Numeric per-class durations exist only if/when the user opts into
retention classes.

**DECIDED** (S-12): snapshots inherit the source record's
retention class; never kept longer than the record;
deleted/tombstoned with it across all three layers. Immutable
(re-fetch = new version). Access-controlled like secrets; never in
events or logs. Rejected records keep a snapshot only if policy
allows; auth-failure payloads not retained beyond the audit entry.
No class keeps snapshots after record deletion.

## 1. Rules that apply to every class

1. **Default retention: none automatic.** There is no expiry
   timer, no retention job, and no background purge in the
   default configuration. A record persists until an operator
   explicitly deletes it. This is the default for *every* class
   in §2, without exception.
2. **Deletion is explicit.** The trigger is always a named
   operator action (or an Admin-approved retention-policy run —
   see §4), never a clock. A deletion names the record, the
   actor, and the reason.
3. **Deletion is permission-gated.** **PROPOSED** permission:
   `itsm.record:delete`, Admin-only (see Permission Matrix
   OPEN-4 for the alternative per-aggregate shape). No built-in
   role other than Admin holds it.
4. **Deletion is audited.** Every deletion is an audit entry
   (actor, record, reason, timestamp) in the existing
   hash-chained audit table. Deletion of audit rows must itself
   be audited and permission-gated (D-21).
5. **Deletion propagates.** Deleting a record deletes or
   tombstones every derived copy listed in the class's
   "Propagation" column — search index entries, outbox events,
   attachments, snapshots, custom-field values. A deletion that
   leaves a searchable or synced copy behind is an incomplete
   deletion and a defect.
6. **Soft-delete first.** The default deletion operation is
   soft-delete (`deletedAt`/`deletedBy`, Field Dictionary §1);
   soft-deleted records are excluded from lists and search.
   Hard-delete (purge) is a separate operation — see §3.
7. **Snapshots never outlive the record.** (S-12, §0.) No class
   keeps snapshots after record deletion, for any reason,
   including dispute evidence. If evidence preservation is ever
   needed, it is a separate, explicitly approved export *before*
   deletion — not a silent snapshot extension.
8. **Attachments follow the record.** Copied attachments inherit
   the record's retention class and deletion propagation (S-05);
   referenced attachments are dereferenced (the reference is
   removed; the remote file is never deleted by Molecule, which
   does not own it).
9. **No secret values in any retention artifact.** Snapshots are
   access-controlled like secrets and never emitted in events or
   logs (S-12); audit entries contain no secrets, tokens, or
   full record bodies beyond a field-level summary (Security
   doc §8).

## 2. Per-class retention table

"Default retention" is **none automatic** for every class (rule 1
above); the column states it explicitly per class so no class is
left ambiguous. "Deletion trigger" is the event that may cause a
deletion; in the default configuration the only trigger that
fires is explicit operator action.

| Record class | Default retention | Deletion trigger | Propagation list (on deletion) | Audit requirement | Notes |
|---|---|---|---|---|---|
| Incidents | None automatic — persists until explicitly deleted | Explicit Admin deletion (soft-delete); or an opted-in retention-class run (§4) | FTS5 + ES index entries; outbox events for the record; local attachment copies (references dereferenced); Layer 1–3 snapshots (tombstoned); custom-field values (soft-deleted with the record); linked comments/work notes | Deletion audited (actor, record, reason); field-level old/new for non-sensitive fields | Closed incidents are *not* auto-archived; archival (if ever wanted) is export-to-file, not silent deletion (Architecture §6) |
| Changes | None automatic | Explicit Admin deletion; or opted-in retention run | As incidents, plus: approval instances for the change; execution/verification evidence; calendar entries; linked rollback records | Deletion audited; approval-instance deletion audited separately | An executed change's evidence is part of the record; deleting the change deletes its evidence trail — the deletion reason must state this |
| Problems | None automatic | Explicit Admin deletion; or opted-in retention run | As incidents, plus: known-error records linked to the problem | Deletion audited | Linked incidents are *not* deleted with the problem; each incident is deleted (or not) on its own |
| Service requests | None automatic | Explicit Admin deletion; or opted-in retention run | As incidents, plus: fulfilment tasks | Deletion audited | A request awaiting a change is not deletable while the change is open — **PROPOSED** guard; confirm (OPEN-3) |
| Catalog items | None automatic | Explicit Admin deletion | Index entries; custom-field definitions scoped to the item (definitions with values are refused deletion — see Data Model Note §3.3) | Deletion audited | Deleting a catalog item does not delete requests submitted against it |
| Knowledge articles | None automatic | Explicit Admin deletion | Index entries (knowledge is the highest-value indexed class, S-19); feedback/votes if ever added | Deletion audited | Retiring (unpublishing) is not deletion; retired articles are retained and searchable by Admin |
| CIs (CMDB) | None automatic | Explicit Admin deletion | Index entries; relationships (marked with the CI's deleted state, excluded from topology — CMDB Model §4.2, not deleted); custom-field values; linked ITSM record references are *not* removed (the CI link on an incident becomes "CI deleted" with the reason) | Deletion audited | Decommissioning is *not* deletion: a decommissioned CI is retained as history (§4 of the CMDB Scope Note). Deletion refused while a `depends-on` relationship with dependents exists unless the operator confirms the impact (dependents named) |
| CI relationships | None automatic | Explicit Admin deletion; or deleted with the CI (marked, §2 above) | Index entries if indexed; topology queries exclude them | Deletion audited | Relationships are first-class records; deleting a CI never silently deletes its relationships |
| SLA policies / calendars | None automatic | Explicit Admin deletion | Breach records referencing the policy are retained (they are history of what was promised) | Deletion audited | Deleting a policy does not recompute past breaches |
| SLA breach records | None automatic | Explicit Admin deletion; or opted-in retention run | Index entries | Deletion audited | Breach history is evidence; treat deletion as evidence destruction and require a reason |
| Approval instances / policies | None automatic | Explicit Admin deletion (instances); policy deletion only when no live instance references it | The record's `approvalState` mirror is *not* rewritten on instance deletion — **PROPOSED**: deleting an approval instance is refused while the record is in a gated state (OPEN-4) | Deletion audited; decisions are immutable once recorded (Domain Model §7.1) and are never edited, only superseded by a fresh instance | Approval *decisions* are proof; an instance is the proof, the field is the summary — deleting the proof while the summary stands would falsify the record |
| Audit rows | None automatic | **No deletion operation in v1** (see §3). If ever added: explicit, permission-gated, itself audited | Audit rows have no index/outbox copies; the hash chain must be re-verified after any deletion (tamper-evidence) | Deletion of an audit row must itself be audited (D-21) — which requires writing a new audit row about the deletion | The audit chain is tamper-*evident*, not immutable (Security doc §8): verification detects modification after the fact. Never claim SQLite is physically immutable |
| Outbox events | None automatic (default) | Explicit Admin purge; or an opted-in retention run | Dispatched events may be purged after delivery; undelivered events are *never* purged by a retention run (they are undelivered work) | Purge audited (retention-policy run, Security doc §8) | See §5 on the Event doc's proposed 30-day figure — it is **not** adopted here |
| Dead-letter queue (DLQ) events | None automatic (default) | Explicit Admin purge after review; or an opted-in retention run | As outbox | Purge audited | DLQ entries are failed work, not garbage; purging without review destroys the evidence of a failure |
| Search index entries (FTS5) | Derived — no independent retention | Deleted with the record (propagation); rebuilt from authoritative tables on demand | — | Index rebuilds and deletion propagation are audited (Security doc §8) | FTS5 is a *derived* index: if FTS5 and the authoritative tables disagree, the tables win (Architecture §6). An index entry must never survive its record |
| Search index entries (Elasticsearch, if configured) | Derived — no independent retention | Deleted with the record (propagation) | — | As FTS5 | ES outage degrades to FTS5 visibly (D-10); a record deleted while ES is down must be deleted from ES on reconnect — **PROPOSED** reconciliation duty (OPEN-5) |
| Attachments (local copies) | Inherits the record's retention class (S-05) | Deleted with the record | The file bytes are deleted; the attachment metadata row is tombstoned | Deletion audited (as part of the record deletion) | A copied attachment is a copy of the record's data, including any secret pasted into it — hence S-12 treatment |
| Attachments (remote references) | Reference only | Dereferenced with the record | The reference is removed; the remote file is untouched (Molecule does not own it) | Dereference audited as part of the record deletion | Never bulk-downloaded into events or the outbox (S-05) |
| Custom-field definitions | None automatic | Refused while values exist (Data Model Note §3.3); deletable with no values, with audit | Values: none (refusal protects them). Definition version history is retained | Deletion audited with the definition attached | Deactivate, don't delete, when values exist |
| Custom-field values | Follows the record | Soft-deleted with the record; restored with it | Index entries for custom text values | Deletion audited as part of the record deletion | Values are never deleted by a definition change (Data Model Note §5) |
| Layer 1–3 snapshots (source payloads) | Inherits the source record's retention class (S-12); never longer than the record | Deleted/tombstoned with the record; rejected records keep a snapshot only if policy allows; auth-failure payloads not retained beyond the audit entry | All three layers together — tombstoning applies to all three layers (S-12) | Deletion/tombstoning audited | Immutable (re-fetch = new version, never overwrite). Access-controlled like secrets; never in events or logs. **No class keeps snapshots after record deletion.** |
| Sync correlation records | None automatic | Explicit Admin deletion; or deleted with the record | The external system's record is untouched (Molecule never deletes externally as a side effect of local deletion — **PROPOSED**; confirm, OPEN-6) | Deletion audited | Mirror delete/tombstone semantics when the *owner* deletes are a deferred deliverable (S-01) |
| ML datasets / model artifacts | None automatic | Explicit Admin deletion (dataset curation step, S-20) | Model cards referencing the dataset are updated; trained models are *not* silently invalidated — **PROPOSED** (OPEN-7) | Deletion audited; a dataset containing a secret is a data incident (quarantine, delete affected copies, audit it — S-20) | Training data is redacted, approved, labelled Molecule data only (S-20). Below the per-use-case minimum the outcome is "insufficient data", not a trained model |
| Engine logs (`<userData>/logs/engine.log`) | Rotate at 10 MiB, keep 5 files (D-20 — starting numbers, not measured; revisit at Step 13) | Rotation (not deletion of records) | — | Rotation never touches the audit chain — audit lives in SQLite, not the log (D-20) | Log rotation is not record retention and must never be quoted as such |

## 3. Soft-delete vs hard-delete (purge)

**VERIFIED** (Field Dictionary §1): the default deletion
operation is soft-delete (`deletedAt`/`deletedBy`); soft-deleted
records are excluded from lists and search. Hard-delete policy
for ITSM records is unresolved (Domain Model §9 item 9) —
**OPEN-1**.

**PROPOSED** shape (needs a decision before any purge code):

- **Soft-delete** (default, Admin-only via `itsm.record:delete`):
  the record is excluded from lists/search/sync, its derived
  copies are removed or tombstoned per §2, and it is restorable
  (restoring restores its custom-field values and relationships'
  visibility). Soft-delete is the only deletion in v1.
- **Hard-delete / purge** (deferred, Admin-only, separately
  audited, with its own confirmation): physically removes the
  row and its tombstones. **PROPOSED** rules if it is ever
  added: (a) a record must be soft-deleted first and only
  purged after a cooling-off period (length undecided — it is a
  retention-class duration, §4); (b) audit rows are never
  purged by the same operation that purges the record they
  describe — the purge itself is audited first, then the rows
  go; (c) snapshots are purged with the record, never kept;
  (d) a purge is refused while any undelivered outbox event
  references the record.
- **Audit rows: no deletion in v1.** D-21 requires audit-row
  deletion to be audited and permission-gated, but names no
  permission and no operation. This note proposes *no*
  audit-deletion operation in v1 at all. If the user wants one,
  it is a Step 13 hardening decision with its own permission —
  it is not invented here.

## 4. Where numeric per-class durations would live (opt-in only)

**DECIDED** (D-21): numeric per-class durations exist only
if/when the user opts into retention classes. **No numbers in
this note are defaults, and no numbers are proposed as defaults.**
The mechanism below describes *where* durations would live, so
the opt-in can be implemented without redesigning the policy.

**PROPOSED** mechanism:

- A **retention-classes configuration**, Admin-managed
  (`integration:admin` is the wrong permission — **PROPOSED**:
  a retention policy is administered under `itsm.record:delete`
  holders, i.e. Admin; confirm, OPEN-2), stored in the engine
  (SQLite, versioned, audited on change), with one entry per
  record class (or per class + lifecycle state, e.g. "closed
  incidents" vs "open incidents").
- Each entry names: the class, the retention duration (a number
  with a unit — days — plus the reference point it is measured
  from, e.g. "days after `closedAt`" or "days after
  `createdAt`"), the action at expiry (soft-delete, archive by
  export, or purge — default soft-delete), and whether the class
  is opted in at all (opt-in is per class, not global).
- The configuration starts **empty**: no class is opted in, so
  no duration applies to anything, which is exactly the
  no-automatic-deletion default.
- A retention-policy run is an explicit, audited, Admin-approved
  operation (Security doc §8 lists "retention-policy run" as an
  audited class): it lists what *would* be deleted (dry-run
  report), requires confirmation, then deletes, and each
  deletion propagates per §2. There is no silent scheduled
  purge; if scheduling is ever added, the schedule itself is an
  Admin-approved configuration with the same dry-run discipline.
- Snapshot durations are not separate entries: a snapshot
  inherits its record's class entry (S-12). There is no
  snapshot-duration field to set, by design.

## 5. Numbers this note deliberately does NOT adopt

The Event-Driven Architecture doc §5.6 ("Defaults table
(proposed — [UNRESOLVED] numbers)") proposes: outbox retention
(dispatched) 30 days, DLQ retention 90 days, max delivery
attempts 10, backoff exp + jitter with 60 s cap, max event
payload 256 KiB, dispatcher batch 100 events/poll, consumer lag
warn/critical 5 min/30 min, replay batch 100 events. Those
numbers are explicitly marked **[UNRESOLVED]** in that document
and are *outbox/DLQ delivery* numbers, not record-retention
numbers. S-12's decision states the 30-day outbox / 90-day DLQ
figures "are not snapshot retention and are never quoted as
such". This note follows that: the 30/90-day figures are **not**
adopted as retention policy here, and they must not be quoted as
retention durations in any user-facing copy. If the user opts
into retention classes (§4), the outbox/DLQ durations are set
there, as their own entries, with their own decision — they do
not inherit the §5.6 proposal.

Similarly, D-20's log numbers (rotate at 10 MiB, keep 5 files)
are log rotation, not record retention, and are recorded in §2
only so the two are not confused.

## 6. Open questions

- **OPEN-1 — Hard-delete policy.** Domain Model §9 item 9 lists
  it as unresolved. Is there a purge operation at all, and if
  so, for which classes, with what cooling-off period, and under
  which permission? Recommendation: soft-delete only in v1;
  purge decided at Step 13.
- **OPEN-2 — Who administers retention classes?** Proposed:
  Admin via `itsm.record:delete` holders. Alternative: a
  dedicated `itsm.retention:manage`. Needs a decision; the
  permission must exist before any opt-in UI is built.
- **OPEN-3 — Request awaiting a change.** Proposed guard: a
  request in `In Fulfilment` (pending reason `awaiting-change`)
  cannot be deleted while its change is open. Confirm, or allow
  deletion with the change link severed and audited.
- **OPEN-4 — Approval-instance deletion.** Proposed: refused
  while the record is in a gated state, because the instance is
  the proof and the field is the summary. Confirm, or define
  what the record's `approvalState` becomes when its instance
  is deleted.
- **OPEN-5 — ES reconciliation on reconnect.** Proposed: a record
  deleted while Elasticsearch is down must be deleted from ES
  on reconnect (a reconciliation duty). Confirm, or accept a
  window in which ES returns deleted records (which would
  contradict S-19's permission-aware search).
- **OPEN-6 — Local deletion vs external systems.** Proposed:
  deleting a local record never deletes the external record.
  Confirm — and decide the deferred S-01 deliverable (mirror
  delete/tombstone semantics when the *owner* deletes) as a
  separate item.
- **OPEN-7 — Dataset deletion vs trained models.** If a training
  dataset is deleted, what happens to models trained on it?
  Proposed: models are not silently invalidated; the model card
  records the dataset's deletion. Needs a decision at Step 9.

## 7. What this note does not decide

- Any numeric retention duration (opt-in only, §4).
- Whether a retention-policy run is ever scheduled (proposed:
  explicit runs only; scheduling is a separate decision).
- The hard-delete/purge operation (OPEN-1).
- Audit-row deletion (no operation in v1, §3).
