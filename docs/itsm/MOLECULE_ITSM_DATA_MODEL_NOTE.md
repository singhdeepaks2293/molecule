# Molecule ITSM — Data Model Note (Step 1 Design Note)

**Status: NOT IMPLEMENTED — design note only. No table, migration,
or field definition in this document exists in the database. The
engine's current schema is unchanged by this note.**

- **Date:** 2026-12-01
- **Step:** Step 1 (design note commissioned as a Step 2 deliverable
  by the user decision record of 2026-12-01)
- **Decides:** D-06 (data model & custom fields) — RESOLVED 2026-12-01
- **Governing sources:** `MOLECULE_ITSM_OPEN_DECISIONS.md` (D-06,
  S-01, S-03, S-12, D-21), `MOLECULE_ITSM_ARCHITECTURE.md` §§6–8,
  `MOLECULE_ITSM_NATIVE_DOMAIN_MODEL.md` §§1–8,
  `MOLECULE_ITSM_FIELD_DICTIONARY.md` §§1, 11–12,
  `MOLECULE_ITSM_CUSTOM_FIELDS_AND_EXTENSIONS.md` §§2–5,
  `MOLECULE_ITSM_CMDB_MODEL.md` §§2.2, 3,
  `MOLECULE_ITSM_EVENT_DRIVEN_ARCHITECTURE.md` §5,
  `MOLECULE_ITSM_SYNCHRONIZATION_ENGINE.md` §§2, 5,
  `MOLECULE_ITSM_SECURITY_AND_THREAT_MODEL.md` §8,
  `MOLECULE_ITSM_PERMISSION_MATRIX.md` (companion note)
- **Legend:** **VERIFIED** = checked against the repo or a governing
  doc. **DECIDED** = user decision record 2026-12-01. **PROPOSED** =
  this note's recommendation, not a decision. **OPEN** = unresolved;
  do not implement until decided.

## 0. The decision (binding)

**DECIDED** (D-06): fixed core schema + typed custom fields
(text/number/date/enum/boolean), definable by Admins only;
definition changes preserve old values — migration is explicit,
never silent.

## 1. Core vs custom-field storage

### 1.1 Fixed core schema

**VERIFIED** (Field Dictionary §§1–10; Architecture §6): every
ITSM record type carries a fixed set of canonical fields defined
in exactly one document each — common fields in Field Dictionary
§1 (`id`, `number`, `version`, `recordType`, `createdAt`,
`createdBy`, `updatedAt`, `updatedBy`, `source`, `externalId`,
`lifecycleState`, `approvalState`, `executionState`,
`verificationState`, `syncState`, `deletedAt`, `deletedBy`,
`title`, `description`), type-specific fields in the Domain Model
and Field Dictionary §§2–9, change fields in Change Management
§4, CMDB fields in CMDB Model §3. The canonical fields are the
schema; a record cannot gain a canonical field without a schema
migration (Architecture §8: migrations run in the engine at
startup, versioned, transactional where SQLite allows, and a
failed migration fails startup loudly).

**VERIFIED** (Architecture §6): ITSM tables live in the same
single SQLite file (`molecule.db`, WAL) as AAA, with the
recommended `itsm_` prefix (`itsm_incident`, `itsm_change`,
`itsm_problem`, `itsm_request`, `itsm_knowledge`,
`itsm_catalog_item`, `itsm_cmdb_ci`, `itsm_cmdb_rel`,
`itsm_approval`, `itsm_sla_*`, `itsm_custom_field_*`,
`itsm_outbox`, `itsm_job`, …). No second database in the default
deployment; no Postgres/Redis/Keycloak/Vault/Temporal/Docker as
mandatory dependencies.

Core-schema rules (**VERIFIED**, Field Dictionary §§11–12):

- Engine-owned fields are never accepted from a caller. A caller
  that supplies `id`, `number`, `version` (except as the
  optimistic-concurrency precondition), `createdAt`, `priority`,
  `responseDueAt`, `approvalState`, `executionState`, breach
  flags, or any other derived field has the supplied value
  ignored — except `approvalState`/`executionState`/
  `verificationState`, which the Field Dictionary recommends
  refusing outright, because silently ignoring them would hide a
  bypass of the five-state separation.
- `version` starts at 1, +1 on every mutation; update calls must
  pass the version read or receive `CONFLICT`.
- Unknown enum values are refused (`VALIDATION_FAILED`), never
  coerced to a default. Strings are trimmed; empty-after-trim
  fails a required string. Integers outside their stated range
  are refused; no clamping. UUIDs that do not reference an
  existing record are refused (no dangling references). `null`
  is allowed only where the field table says `| null`.
- An illegal state-machine transition is refused with
  `VALIDATION_FAILED`, naming the current state and the legal
  next states.
- Every refusal names the field and the rule; error messages
  contain no secret values.
- Provenance is immutable: `createdBy`/`createdAt`/`source`
  never change. A sync/import update changes `updatedBy`/
  `updatedAt` and the per-target sync entry, not creation
  provenance.
- Records are soft-deleted (`deletedAt`/`deletedBy`);
  soft-deleted records are excluded from lists and search
  (Field Dictionary §1). Hard-delete policy is unresolved
  (Domain Model §9 item 9) — see the Retention Policy Table.

### 1.2 Custom-field values: separate store

**VERIFIED** (Custom Fields doc §3.5): custom-field **values**
live in a dedicated store beside the canonical tables — one row
per record + field + version (or an equivalent shape the
implementation chooses), keyed by
`(recordType, recordId, key, definitionVersion)`. The canonical
record carries no custom values inline, so a canonical query
never has to parse extension data, and a custom-field query never
has to parse canonical data. Values are validated on write
against the definition version in force at that moment, and the
stored row records that version.

Each stored value records its provenance (**VERIFIED**, Custom
Fields doc §4): `definitionVersion`, `setBy`, `setAt`, and
`origin` (`input` | `defaulted` | `sync` | `import` |
`computed`). A defaulted value is labelled as defaulted wherever
it is displayed. A value that arrived from an external system
records the source system and the external field name; a later
local edit overwrites it and the sync metadata notes the
overwrite (audit).

**VERIFIED** (Custom Fields doc §3.5): search (FTS5) indexes
custom text values alongside canonical text, subject to the same
permission filtering — and subject to S-19 (allow-list-only
indexing; a new field is unsearchable until its mapping is
reviewed and versioned).

### 1.3 What the core schema deliberately does not carry

- No custom values inline in canonical rows (§1.2).
- No secret *values*: there is no `password` type, no
  `secret-value` type, no `any`/`json` type, and no
  `script`/`formula-that-executes-arbitrary-code` type
  (**VERIFIED**, Custom Fields doc §2). A caller that needs a
  secret stores a `secret-reference` (`{ secretId }`); the value
  is never stored in the ITSM record, never returned with it,
  never logged, never indexed.
- No Layer 3 source snapshots in record tables: snapshots are a
  separate store with their own retention (S-12; see the
  Retention Policy Table).

## 2. Custom-field types

### 2.1 The contradiction in the governing docs (flagged, not resolved)

D-06 as decided names exactly five types:
**text / number / date / enum / boolean**. The Custom Fields doc
§2 — written before the decision and never updated to it —
defines a much larger type system: `text`, `textarea`, `integer`,
`decimal`, `boolean`, `choice`, `multi-choice`, `date`,
`datetime`, `duration`, `url`, `email`, `ip-address`, `subnet`,
`mac-address`, `hostname`, `ci-reference`, `user-reference`,
`record-reference`, `secret-reference`, `computed`, `attachment`
(21 types), each with detailed engine validation rules.

These two sources cannot both be the phase-1 type list. The
decision (D-06) is binding; the Custom Fields doc is a
recommendation. This note therefore adopts the following
**PROPOSED** reconciliation, which needs a user decision
(OPEN-1) before Step 2 code:

| D-06 type | Maps to (Custom Fields doc §2) | Phase |
|---|---|---|
| `text` | `text` (1–500 chars, `maxLength` ≤ 4,000) and `textarea` (≤ 64 KiB) | Phase 1 (Step 2) |
| `number` | `integer` and `decimal` (scale ≤ 4, stored exactly, never as a float) | Phase 1 (Step 2) |
| `date` | `date` (`YYYY-MM-DD`, no time component) and `datetime` (UTC instant) | Phase 1 (Step 2) |
| `enum` | `choice` (exactly one of `options[]`) and `multi-choice` (≤ 20 selections, configurable ≤ 50) | Phase 1 (Step 2) |
| `boolean` | `boolean` (real boolean only; the strings `"true"`/`"false"` are refused, not coerced) | Phase 1 (Step 2) |
| — | `duration`, `url`, `email` | Deferred to Step 4 (see OPEN-1) |
| — | `ip-address`, `subnet`, `mac-address`, `hostname`, `ci-reference`, `user-reference`, `record-reference` | Deferred to Step 4 (CMDB) — these exist because Molecule is a network orchestrator, but they are not needed for Step 2 incidents |
| — | `secret-reference` | Deferred — needs the secret-use permission and audit design (Custom Fields doc §2.2); not in Step 2 |
| — | `computed` | Deferred — the formula language is itself unresolved (Custom Fields doc §3.4) |
| — | `attachment` | Deferred — attachment storage is S-05 (referenced remotely by default); a field type that stores file metadata is a Step 4+ question |
| — | `json` (constrained) | **Not adopted in phase 1** — the Custom Fields doc itself recommends against it ("it reintroduces the untyped hole this design closes") |

The validation rules for the phase-1 types are taken verbatim
from Custom Fields doc §2 (they are the most detailed statement
available and are consistent with D-06's five types); the
*list* of types is taken from D-06. Where the two conflict on a
rule (they do not, on the five types), D-06 wins.

### 2.2 Type rules that apply to every custom field

- Every custom field has exactly one type. The engine validates
  the value against the type on every write; the renderer renders
  the matching input. There is no untyped fallback.
- A `pattern`, where allowed, is a regular expression evaluated
  by the engine with a bounded execution limit (ReDoS defence —
  **PROPOSED**: reject patterns the engine cannot bound).
- Normalisation is visible, never silent: e.g. a `subnet` value
  `10.0.0.5/24` is stored as `10.0.0.0/24` and the response
  returns the stored value so the caller sees it (Custom Fields
  doc §2.1 — stated for the deferred network types, adopted here
  as a general rule for every normalising type).

## 3. Definition schema and versioning

### 3.1 Definition record

**VERIFIED** (Custom Fields doc §3–§3.1): a custom-field
**definition** is a managed record, stored in SQLite,
administered through the engine, audited. Fields:

| Definition field | Rules |
|---|---|
| `key` | Machine name: lowercase letters/digits/underscore, 1–64 chars, must start with a letter; unique within its scope; **immutable** once created (rename = new field + migration of values, never a silent rename); must not collide with any canonical field name (engine refuses `title`, `priority`, `lifecycleState`, … — the canonical namespace is reserved) |
| `label` | Human name, 1–100 chars |
| `type` | One of §2; immutable once the definition has values (a type change requires a new field — enforced by the engine) |
| `scope` | Exactly one of `{ recordType }`, `{ recordType, category }`, `{ catalogItemId }`; overlapping scopes for the same key are refused |
| `required` | Boolean; enforced at creation and at the transitions the definition names |
| `requiredWhen` | Optional conditional requirement, e.g. `{ "lifecycleState": "resolved" }`; the condition language is a fixed, small set (equality on named fields) — not a scripting language |
| `validation` | Type-specific constraints (min/max, maxLength, pattern, options, allowed CI classes, …) |
| `helpText` | 0–500 chars |
| `defaultValue` | Must itself pass the type's validation; recorded as `defaulted: true` in provenance, never presented as user-entered |
| `options` | For `choice` / `multi-choice`: non-empty list; option values immutable once used (see §4) |
| `formula` | For `computed` only (deferred type — see §2.1) |
| `version` | Starts at 1; +1 on every definition change; values store the definition version they were validated against |
| `active` | Default `true`; deactivating hides the field from new records but preserves existing values |
| `createdBy` / `createdAt` / `updatedBy` / `updatedAt` | As Field Dictionary §1; definition changes are audited |

### 3.2 Who may define fields

**DECIDED** (D-06): definable by Admins only. **PROPOSED**
permission: `itsm.custom-fields:manage`, held by Admin by
default (Custom Fields doc §3.2). Definition changes are
high-leverage (they change what every operator is asked) and are
therefore audited with the old and new definition attached.
**OPEN-2:** whether a service-owner role also holds it (Custom
Fields doc §3.2 lists this as unresolved). Recommendation: no —
Admin-only in v1; revisit if a service-owner role is created.

### 3.3 Definition lifecycle

**VERIFIED** (Custom Fields doc §3.3):

- **Create:** a new definition starts at version 1, `active:
  true`. Existing records are unaffected (they simply have no
  value for the new field until edited).
- **Edit:** editing `label`, `helpText`, `required`,
  `requiredWhen`, `validation` (tightening or loosening within
  the same type), or `options` (adding options) creates a new
  version. Existing values are re-validated **lazily**: a value
  that fails the new validation is flagged on the record
  (`customFieldValidation: { key, issue }`) and blocks the next
  transition that requires the field — it is never silently
  deleted or coerced. (Whether re-validation is eager or lazy is
  unresolved in the Custom Fields doc; its recommendation is
  lazy with an on-demand validation job available — adopted here
  as **PROPOSED**.)
- **Deactivate:** the field disappears from new-record forms and
  from required-checks; existing values are preserved and remain
  visible on old records, labelled with the definition version.
  Reactivation restores it.
- **Delete:** definitions are never hard-deleted while values
  exist. Deleting a definition with no values is allowed (with
  audit); deleting one with values is refused — deactivate it
  instead. This mirrors the ITSM soft-delete caution (Field
  Dictionary §1, rule 7).
- **Options removal:** removing a `choice` option that existing
  records use does not rewrite those records; the value remains,
  displayed with a marker ("option retired"), and new records
  cannot select it.

### 3.4 Who writes values

**VERIFIED** (Custom Fields doc §4): the same permission that
writes the record writes its custom values (e.g.
`itsm.incident:write` for an incident's custom fields). There is
no separate per-field write permission in phase 1 (per-field
permissions are a later consideration, not a phase-1
requirement). Deleting a record soft-deletes its custom values
with it; restoring the record restores them.

## 4. Validation rules (engine)

The engine validates every custom-field value on every write,
against the definition version in force at that moment:

1. Type check first (value shape must match §2 for the
   definition's type); a type mismatch is `VALIDATION_FAILED`,
   naming the field and the expected type.
2. Constraint check (min/max, maxLength, pattern, options
   membership, date range). Constraint failures are
   `VALIDATION_FAILED`, naming the field and the rule.
3. Reference checks (`ci-reference`, `user-reference`,
   `record-reference` — deferred types): the referenced record
   must exist and not be deleted/suspended; a dangling reference
   is refused, never stored.
4. Required checks: a `required` field with no value fails
   creation; a `requiredWhen` condition that is true at a named
   transition fails that transition. The failure names the field
   and the transition.
5. A value that fails a *new* definition version's validation is
   flagged, never deleted or coerced (§3.3, lazy re-validation).
6. Unknown custom-field keys on write are refused (the key must
   match an active definition in the record's scope) — except on
   sync/import, where the unknown-field preservation rule applies
   (Custom Fields doc §5: unknown fields are preserved with
   provenance, never silently dropped, and never silently
   promoted to definitions).

## 5. Explicit-migration procedure for definition changes

**DECIDED** (D-06): definition changes preserve old values —
migration is explicit, never silent. The procedure below is the
**PROPOSED** implementation of that decision. No step runs
automatically as a side effect of editing a definition.

### 5.1 Which changes need a migration

| Change | Migration needed? | What happens |
|---|---|---|
| Edit `label`, `helpText` | No | New definition version; existing values untouched (they carry no label) |
| Tighten/loosen `validation` within the same type | No migration; lazy re-validation (§3.3) | New version; non-conforming values flagged on next touch, never deleted/coerced |
| Add an option to `choice`/`multi-choice` | No | New version; existing values unaffected |
| Remove an option | No | New version; existing values using it kept, marked "option retired" |
| Change `required` / `requiredWhen` | No | New version; enforced on next create/transition |
| Deactivate / reactivate | No | No version change needed for visibility; values preserved |
| Change `type` | **Yes — via new field, not in place.** The type is immutable once values exist; a type change means creating a new definition (new `key`) and migrating values explicitly (§5.2) | Old definition deactivated, never deleted while values exist |
| Rename (`key` change) | **Yes — via new field.** The key is immutable; a rename means a new definition + migration (§5.2) | Old definition deactivated, never deleted while values exist |
| Change `scope` | **Yes — via new definition.** A definition applies to exactly one scope; moving a field means a new definition in the new scope + migration (§5.2) | Old definition deactivated in the old scope |
| Delete a definition with values | Refused (§3.3) | Deactivate instead |

### 5.2 The explicit migration procedure

A migration is a named, audited, Admin-only operation
(`itsm.custom-fields:manage`). It is never a side effect of a
definition edit.

1. **Propose.** The Admin creates a migration proposal naming:
   source definition (`key`, version), target definition (`key`,
   version, type), the value transformation (identity, or a
   named mapping for enum renames — e.g. option `a` → option
   `b`), the record scope affected, and whether unmappable
   values are kept on the old field, flagged, or left for manual
   review. The proposal is stored as a record, not executed.
2. **Dry-run.** The engine runs the migration in read-only mode
   and reports: records affected, values that map cleanly,
   values that do not map, values that would fail the target
   validation. The dry-run report is shown to the Admin before
   any write. No values change in this step.
3. **Approve.** A second Admin (or the same Admin with an
   explicit confirmation — **OPEN-3**: whether migration approval
   needs a second person) approves the proposal. Approval is
   audited with the dry-run report attached.
4. **Apply.** The engine applies the migration in a transaction
   per record (or per bounded batch, with resume): for each
   record, it writes the new value (recording the new definition
   version, `setBy` = the migrating Admin, `origin` = `import`
   with a migration reference — **PROPOSED**: a distinct origin
   value `migration` would be clearer; the Custom Fields doc's
   origin enum has no `migration` value, so this needs a decision,
   OPEN-4), and leaves the old value in place, marked
   superseded, until the migration is confirmed complete.
   **Existing values are never overwritten in place and never
   deleted by the migration.**
5. **Verify.** After application, the engine re-validates every
   migrated value against the target definition and reports
   failures. Failures are flagged on their records
   (`customFieldValidation`), never silently dropped.
6. **Complete / roll back.** On success, the Admin confirms
   completion; the old definition is deactivated (not deleted)
   and the old values remain readable as history. On failure, the
   migration is rolled back by restoring the pre-migration
   values from the preserved old rows — the old rows are the
   rollback, which is why they are never deleted in step 4.
7. **Audit and outbox.** Every step emits audit entries (old/new
   definition, proposal, dry-run summary, approval, per-record
   value changes as field-level old/new for non-sensitive
   fields) and outbox events for the definition change and the
   migration completion — so adapters, search, and the audit
   trail all see the same facts. No snapshot payloads and no
   secret values appear in events or logs (S-12).

### 5.3 What happens to existing values — summary

- Never silently deleted, never silently coerced, never silently
  rewritten.
- A value that no longer conforms is flagged and blocks the next
  transition that requires the field; it does not block reads.
- A value whose option was retired stays visible with a marker.
- A value whose definition was deactivated stays visible on old
  records, labelled with its definition version.
- A value whose secret reference became unavailable resolves to
  "secret unavailable" with the reason; operations needing the
  value fail honestly, never as fake success.

## 6. Open questions

- **OPEN-1 — Type-list reconciliation.** D-06 names five types;
  the Custom Fields doc defines 21. This note proposes the
  five-type phase-1 set with the rest deferred to Step 4, but
  that phasing is a recommendation. The user must confirm the
  phase-1 type list, or the Custom Fields doc's full list stands
  and D-06's five types were illustrative. Blocks Step 2 field
  implementation.
- **OPEN-2 — Service-owner role for definitions.** Custom Fields
  doc §3.2 leaves open whether a service-owner role also holds
  `itsm.custom-fields:manage`. Recommendation: Admin-only in v1.
- **OPEN-3 — Migration approval: second person?** Whether an
  explicit migration needs approval by a second Admin, or an
  explicit confirmation by the same Admin suffices. The SoD note
  (R1) covers record approvals, not administrative migrations;
  this is a separate decision.
- **OPEN-4 — Migration origin value.** The Custom Fields doc's
  value-origin enum (`input` | `defaulted` | `sync` | `import` |
  `computed`) has no `migration` value. Either add one (a
  schema-level decision) or record migrations as `import` with a
  migration reference. Recommendation: add `migration` — it is
  more honest in provenance. Needs a decision.
- **OPEN-5 — Eager vs lazy re-validation.** The Custom Fields doc
  recommends lazy re-validation with an on-demand job. Confirm,
  or require eager re-validation (a job at definition-edit time)
  so non-conforming values are known immediately rather than on
  next touch.
- **OPEN-6 — Computed-field formula language.** Deferred with the
  `computed` type; the architecture requires only that it be
  declarative, bounded, and incapable of side effects. The
  implementation contract freezes the operators — not this note.

## 7. What this note does not decide

- Exact table/column names (implementation phase; Architecture §6
  gives the recommended `itsm_custom_field_*` prefix only).
- JSON-RPC method names and shapes for definition management.
- The formula language for `computed` fields (OPEN-6).
- Whether a constrained `json` type is ever added (Custom Fields
  doc recommendation: no in phase 1).
