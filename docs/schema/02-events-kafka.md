# Molecule — Event System: Envelope, Registry, Kafka, ECA

> Scope: GitHub issue #14 (schema documentation). Repo `~/workspace/molecule`, HEAD `6c2953c` (schema v28; W11 refresh 2026-12-07).
> Method: every fact below is derived from the committed code at that HEAD —
> `rust/src/events.rs` (2,918 lines), `rust/src/kafka.rs` (752 lines),
> `rust/src/migrations.rs` (5,038 lines), `rust/event_catalogue.json`,
> `scripts/generate-event-catalogue.py` (1,364 lines), and the four docs in
> `docs/itsm/` (`MOLECULE_ITSM_EVENT_CATALOGUE.md`,
> `MOLECULE_ITSM_EVENT_DRIVEN_ARCHITECTURE.md`,
> `MOLECULE_ITSM_ECA_DESIGN_NOTE.md`, `MOLECULE_ITSM_CONSUMER_CONTRACT.md`).
> Supporting code consulted where the envelope/ECA cross module boundaries:
> `rust/src/itsm.rs` (`enqueue_event_for*`, the only emission path),
> `rust/src/workflow.rs` (`system:workflow`, `start_from_eca`),
> `rust/Cargo.toml` (the `kafka` feature flag), and
> `docs/itsm/MOLECULE_ITSM_KAFKA_EVALUATION.md` (only for the rdkafka recommendation).
>
> Read-only constraint honoured: no file under `~/workspace/molecule` was
> modified, created, or deleted, and no state-changing git command was run
> for this document's first draft. At refresh time the tree is clean at
> HEAD `3675af7` (the #13/#17/#21 work is committed); the six modified
> files noted in the first draft were all Step 16 Relay work, none of
> them a source for this document, so no committed-vs-working-tree
> divergence affects anything documented here. All counts below were
> verified independently (see §2.1) and re-verified at this HEAD.
>
> Verified counts at HEAD `6c2953c`: **registry 430 event types** (all v1;
> +5 in migration v25, +1 in v26), **catalogue 555 entries** (430 registered
> + 125 proposed), **20 Kafka topics** for registered events (28 distinct
> topics named in the catalogue including proposed-only topics), **218
> registered events emitted, 212 registered but not yet emitted, 125
> proposed (catalogue-only)** (catalogue `emission_status`).
>
> **Stale generator warning (W11):** `scripts/generate-event-catalogue.py`
> still hardcodes 549 entries / 424 registered and will fail its own count
> assertion against the current registry. `rust/event_catalogue.json` (555)
> is the current artefact, pinned by the kafka.rs catalogue test. Do not
> re-run the generator until it is refreshed (recorded in W11; docs-only
> scope, not fixed here).

---

## 1. The universal event envelope

One envelope for every domain event, local or Kafka. The envelope is not a
separate wire struct: it is rebuilt from an `itsm_outbox` row by
`outbox_envelope()` (`rust/src/events.rs`, `OutboxRow` + `OUTBOX_COLS`), and
the row is written by the single emission path
`enqueue_event_for` / `enqueue_event_for_actor` /
`enqueue_event_for_actor_with_envelope` in `rust/src/itsm.rs`. Every domain
operation writes its event to the SQLite outbox **in the same transaction**
as the state change (the Kafka mandate, S-10/S-11, 2026-12-01); the emitter
itself lives in `crate::itsm`, while `events.rs` owns the fail-closed checks
around it (registry, allow-list, secret scan, size cap).

### 1.1 Envelope fields

Field names are `snake_case` on the wire. `status`, `attempts`,
`dispatched_at`, and `last_error` are outbox bookkeeping fields that
`outbox_envelope()` includes in the returned JSON — they are not part of the
envelope as proposed in Architecture §4 (see Discrepancy D5).

| Field | Type | Required | Source / default | Meaning |
|---|---|---|---|---|
| `event_id` | string | required | `evt_` + UUID v4 (`crypto::new_uuid()`), minted at emission; never regenerated on retry or replay | Globally unique; the idempotency/dedupe key |
| `event_type` | string | required | caller-supplied; must have a v1 row in `event_schemas` or emission is refused | `<domain>.<aggregate>.<past-tense verb>`, e.g. `itsm.incident.created` |
| `event_version` | integer | required | hard-coded `1` in the INSERT (`itsm.rs`); every registered type is v1 | Schema version of *this event type* |
| `occurred_at` | string, RFC 3339 UTC, seconds precision (`now_str()`) | required | commit time | Never the dispatch time |
| `producer` | string | required | hard-coded `'molecule-engine'` | Emitting component |
| `source` | string | required | hard-coded `'molecule'` | Logical source system; `'servicenow'` etc. only for inbound normalized events (no inbound emitter exists in code — see §6) |
| `workspace` | string | required | hard-coded `'default'` | Tenant/workspace scope; single workspace today |
| `entity` | object `{type, id, aggregate_id}` | required | caller-supplied `entity_type`, `entity_id`, `aggregate_id` | `entity.type` is the aggregate kind (`incident`, `change`, `user`, …); `entity.id` is the record id; `aggregate_id` is the Kafka partition key and the ordering unit |
| `actor` | object `{type, id, roles}` | required | session user (`{type: "user", id: username, roles: [...]}`), or an explicit actor JSON for session-less emitters | Who caused the fact. Permissions *at emission time* are NOT embedded. Service actors: `{type: "service", id: "system:eca", roles: ["eca"]}` (see §4) |
| `correlation_id` | string, nullable | required (auto-generated if omitted) | caller-supplied, or auto-minted `corr_` + UUID when empty/absent | End-to-end trace across events of one business operation |
| `causation_id` | string, nullable | optional | caller-supplied, else NULL | `event_id` of the event that directly caused this one; drives the ECA loop guard (§4.3) |
| `aggregate_sequence` | integer | required | `MAX(aggregate_sequence)+1` over rows with the same `entity_id` (see §1.4) | Monotonic ordering number; starts at 1 |
| `payload` | JSON object | required (may be `{}`) | caller-supplied; must pass `validate_payload()` (§1.5) | Event-type-specific data. Ids, states, codes, reasons only — no free text, no secrets, no Layer-3 snapshots, attachments by reference only |
| `trace_id` | string, nullable | optional | caller-supplied via `enqueue_event_for_actor_with_envelope()` only; NULL otherwise (migration v17) | Observability trace correlation. Stored only; no code reads it (§1.3) |
| `idempotency_key` | string, nullable | optional | caller-supplied via `enqueue_event_for_actor_with_envelope()` only; NULL otherwise (migration v17) | Stable dedupe key for external requests/retries. Stored only; no uniqueness constraint and no code reads it (§1.3) |
| `data_classification` | string, nullable | optional | caller-supplied via `enqueue_event_for_actor_with_envelope()` only; NULL otherwise (migration v17) | Export-policy label. Stored only; no code reads or enforces it (§1.3) |
| `metadata` | object | required (in the read envelope) | built by `outbox_envelope()` | `{schema_id, instance_id, api_version}` — see below |
| `metadata.schema_id` | string | required | `{event_type}/v1` | Registry schema identity |
| `metadata.instance_id` | string | required | `engine.instance_id` | Engine instance id |
| `metadata.api_version` | string | required | `crate::engine::API_VERSION`, currently `"1"` | Engine API version |
| `status` | string | required (bookkeeping) | `'pending'` at insert; then `pending` / `failed` / `dispatched` / `dead_letter` | Outbox delivery state, not a domain fact |
| `attempts` | integer | required (bookkeeping) | `0` at insert; incremented per sweep touch | Delivery attempts against the outbox row |
| `dispatched_at` | string, nullable | optional (bookkeeping) | NULL until all deliveries complete | When the event finished dispatching |
| `last_error` | string, nullable | optional (bookkeeping) | NULL unless a delivery failed | Last delivery error |

### 1.2 Concrete example

Illustrative composite built only from code defaults (a real `event_id` /
`correlation_id` is a fresh UUID per event; `instance_id` is the engine's
own id). Payload fields shown are all declared for `itsm.incident.created`
(`INCIDENT` family + `COMMON_KEYS`, §1.5).

```json
{
  "event_id": "evt_3f8a1c2e-9b4d-4a1e-8c7f-2d5e6a7b8c9d",
  "event_type": "itsm.incident.created",
  "event_version": 1,
  "occurred_at": "2026-12-03T10:15:00Z",
  "producer": "molecule-engine",
  "source": "molecule",
  "workspace": "default",
  "entity": {"type": "incident", "id": "INC-000123", "aggregate_id": "INC-000123"},
  "actor": {"type": "user", "id": "deepak", "roles": ["admin"]},
  "correlation_id": "corr_7e2b1a4c-5d6f-4a3b-9c8e-1f2a3b4c5d6e",
  "causation_id": null,
  "aggregate_sequence": 1,
  "payload": {"title": "VPN gateway unreachable", "priority": "high", "category": "network", "reporterId": "deepak"},
  "trace_id": null,
  "idempotency_key": null,
  "data_classification": null,
  "metadata": {"schema_id": "itsm.incident.created/v1", "instance_id": "<engine instance id>", "api_version": "1"},
  "status": "pending",
  "attempts": 0,
  "dispatched_at": null,
  "last_error": null
}
```

### 1.3 Versioning

- Every registered type is **v1 only**. The INSERT in `enqueue_event_for_actor_with_envelope`
  hard-codes `event_version = 1` and `schema_id = "{event_type}/v1"`; there is
  no code path that emits v2, and no v2 row exists in the registry.
- `event_schemas` has primary key `(event_type, version)` and a UNIQUE
  `schema_id`; a new major version would be a new row, not an edit (the
  catalogue doc §2 rule 2 and Architecture §4 agree; nothing implements it yet).
- `superseded_by` is the only versioning transition in use, and only once:
  migration v8 (`MIGRATION_V8_SQL`, Step 6) runs
  `UPDATE event_schemas SET superseded_by = 'itsm.sla.breached' WHERE event_type = 'itsm.incident.sla_breached' AND version = 1;`.
  The superseded row stays in the registry and is still returned by
  `events.schema.list` / `events.schema.get`; the catalogue marks it
  `registered_not_yet_emitted` with the note "Superseded by itsm.sla.breached (Step 6); retained in the registry, not emitted."
- The `compatibility` column is free text, not a machine-checked enum.
  Values are provenance notes such as `'catalogue §15'`, `'catalogue §3 proposed'`,
  `'Step 2 addition'`, `'Kafka expansion 2026-12-02: proposal §4 Table 2'`.
- Unknown/future schema versions are refused, never silently accepted:
  emission requires a v1 row (`SELECT COUNT(*) FROM event_schemas WHERE
  event_type = ?1 AND version = 1`); `events.schema.get` with an unknown
  type/version returns a validation error ("No schema registered … unknown/future
  versions are refused, never silently accepted"), never a synthesized schema.
  There is no separate "quarantine" table for unknown versions — refusal is the
  quarantine: the whole domain transaction rolls back (see §1.5). The word
  "quarantined" in `events.rs` doc comments refers to this refusal, and to the
  unrelated Step 7 `integration_quarantine` table for external sync fields.

### 1.4 Idempotency keys and ordering

- **Dedupe key is `event_id`, not `idempotency_key`.** Delivery is at-least-once;
  consumers dedupe on `event_id` (Consumer Contract §2). Replay re-emits the
  *same* `event_id`s (`itsm.outbox.replay`, max 100 events per batch,
  `MAX_REPLAY_BATCH = 100`); it never mints new IDs for old facts.
- `idempotency_key` (v17) is **stored-only**: it is a nullable column with no
  UNIQUE constraint, no index, and no code path reads it — a grep over
  `rust/src/*.rs` finds it only in the INSERT/SELECT column lists, the
  `OutboxRow` struct, `outbox_envelope()`, and one call site
  (`rust/src/checks.rs`, passing `None`). No emitter in the tree sets it to a
  non-NULL value. The same holds for `trace_id` and `data_classification`.
  Deduplication therefore does **not** currently use `idempotency_key`.
- The workflow engine has its own idempotency backstop independent of the
  envelope: `UNIQUE (definition_id, trigger_event_id)` — a redelivered trigger
  emits `molecule.workflow.trigger_skipped_duplicate` instead of a second instance.
- `aggregate_sequence` is assigned inside the domain transaction as
  `SELECT COALESCE(MAX(aggregate_sequence), 0) + 1 FROM itsm_outbox WHERE entity_id = ?1`
  — keyed on **`entity_id`**, not on `aggregate_id`. In every emitter found,
  `entity_id` and `aggregate_id` are passed the same value (e.g. `emit_aaa`
  passes `entity_id` twice), so the two coincide in practice; the code does
  not guarantee gapless-per-aggregate sequencing if a caller ever passed
  different values. The docs claim "per aggregate, gapless from 1"
  (Consumer Contract §1/§3, Architecture §4) — that claim rests on the
  `entity_id == aggregate_id` convention, not on the SQL. See Discrepancy D6.
- Per-aggregate order is preserved downstream by the single-threaded dispatcher
  sweep (creation order) and, for Kafka, by keying the partition on
  `aggregate_id` (`NoopProducer.publish(topic, aggregate_id, envelope)`).

### 1.5 Payload validation — allow-list, secret scan, size cap

`validate_payload(event_type, payload)` (`rust/src/events.rs`) runs inside the
domain transaction, before the outbox INSERT — a refusal rolls the whole
transaction back. Three checks, in order:

1. **Payload must be a JSON object.** Anything else is refused.
2. **Allow-list.** Every payload key must be in the event type's family list
   (`allowed_fields()`) **or** in `COMMON_KEYS` (43 fields allowed on every
   type). Anything else is refused with "payload field '<key>' is not declared
   for this event type". The family is chosen by event-type prefix; there is
   no per-type list — per-type additions are folded into the family list, and
   the match is the declaration point ("a new event type adds an arm here,
   never a silent fallback"). An event type matching no arm gets an empty
   family list, so only `COMMON_KEYS` are allowed for it.
3. **Secret scan, then size cap.** `scan_for_secrets()` walks the payload
   recursively (objects and arrays); the size check serializes the payload
   and refuses it over `MAX_PAYLOAD_BYTES = 256 * 1024` (256 KiB).

Family allow-lists in `allowed_fields()` (counts are the raw slice lengths as
written in code; `COMMON_KEYS` is additional in every case):

| Family (prefix match) | Slice | Fields (raw / unique) |
|---|---|---|
| `itsm.incident.*` | `INCIDENT` | 49 / 48 (`assignmentGroup` is listed twice) |
| `itsm.change.*` | `CHANGE` | 66 / 66 |
| `itsm.problem.*`, `itsm.request.*`, `itsm.task.*` | `PROBLEM_REQUEST` | 48 / 48 |
| `itsm.cmdb.*`, `itsm.catalog.*` | `CMDB_CATALOG` | 50 / 49 (`discoverySource` twice) |
| `itsm.sla.*`, `itsm.approval.*`, `itsm.knowledge.*` | `SLA_APPROVAL_KNOWLEDGE` | 39 / 39 |
| `molecule.security.*`, `molecule.network.*` | `SECURITY_NETWORK` | 26 / 26 |
| `itsm.notification.*` | `NOTIFICATION` | 6 / 6 |
| `itsm.customfield.*` | `CUSTOMFIELD` | 14 / 14 |
| `molecule.workflow.*` | `WORKFLOW` | 23 / 23 |
| `molecule.relay.*` | `RELAY` | 29 / 29 |
| `molecule.checks.*`, `molecule.textfsm.*` | `CHECKS` | 17 / 17 |
| `itsm.integration.*`, `itsm.sync.*`, `itsm.webhook.*` | `INTEGRATION` (top-level const) | 56 / 53 (`reachable`, `authOk`, `versionOk` each listed twice) |
| every type | `COMMON_KEYS` | 43 |

`COMMON_KEYS` (43): `id, number, version, reason, updatedBy, recordId,
recordType, entityId, entityType, changes, changedFields, from, to, at, state,
fromState, toState, fromLifecycle, toLifecycle, fromLifecycleState,
toLifecycleState, deleted, deletedBy, createdBy, createdAt, updatedAt, action,
operation, status, result, resolvedBy, closedBy, cancelledBy, reopenedBy,
requestedBy, changeId, changeNumber, reopenCount, resolutionCode, decidedBy,
fieldKey, definitionId, definitionVersion`.

**Secret scan (`is_secret_key`, matched on the key only — values are never
inspected):** a key is refused if its lowercase form contains `password`,
`secret`, `token`, `seed`, or `apikey`, or is exactly `key`, or ends with
`_key` or `key_id`. Refusal is fail-closed — the key is **never stripped
silently**. Note the scan is substring-based, so innocent-looking keys such as
`secretId` are refused (the unit test asserts `secretId: sec_1` is refused),
while a secret *value* under an innocent key is explicitly the caller's bug
("values are never inspected … the allow-list is the backstop").
The catalogue's `catalogue_field_forbidden()` test helper in `kafka.rs` mirrors
this rule and adds the free-text/config keys below.

**Forbidden free-text / config keys** (refused by the catalogue test for
allow-lists, and absent from every `allowed_fields` list by design): `body`,
`description`, `notes`, `command`, `commandtext`, `output`, `deviceoutput`,
`config`, `fullconfig`, `freetext`. Consequences in code: the Checks family
uses `templateCommand`, never `command`; payloads carry ids, states, codes,
and reasons only, with `title` as the single documented exception (Step 2
contract). Note the catalogue's own `payload_allowlist` entries are *not*
identical to the engine lists — the generator filters the engine lists through
`is_forbidden_key` and, for §5 families with no engine allow-list, substitutes
a generic 20-field list (§3.3). Registered catalogue allow-lists run 49–106
fields (family + common, minus forbidden keys); proposed ones are exactly 20.

**Actor shapes** (`events.rs`): session actors are
`{"type": "user", "id": <username>, "roles": [...]}`;
`actor_for_username(username)` builds the same shape for login attempts;
`eca_actor_json()` builds `{"type": "service", "id": "system:eca", "roles": ["eca"]}`.
`actor_json` is stored verbatim for explicit-actor emitters.

### 1.6 Read API (JSON-RPC, all require a session)

| Method | Permission | Behaviour |
|---|---|---|
| `events.list` | `events:read` | Full envelopes, filters `module` (itsm/molecule/security/network/aaa/secrets/arbitrary prefix), `eventType`, `aggregateId`, `actorId`, `from`, `to`; `limit` default 50, clamp 1–200; `offset` default 0; returns `{events, total, limit, offset}` ordered by `created_at DESC, aggregate_sequence DESC` |
| `events.get` | `events:read` | One envelope by `eventId` |
| `events.schema.list` | `events:read` | Registry rows; optional `eventType` exact or `prefix` filter; ordered by type, version |
| `events.schema.get` | `events:read` | One registry row by `eventType` + `version` (default 1), plus `fields` = family list ∪ `COMMON_KEYS`, sorted and deduped |
| `itsm.outbox.status` | `events:read` | Counts (pending/dispatched/failed/deadLetter/total), oldest pending + age in seconds, per-consumer pending lag, `deadLetterDeliveries` |
| `itsm.outbox.list` | `events:read` | Envelopes filtered by `status` (pending/dispatched/failed/dead_letter), `eventType`, `entityId`, `aggregateId`; bare array (Step 2 shape preserved) |
| `itsm.outbox.dispatch` | `events:manage` **or** `itsm.incident:write` | Dispatcher sweep; `limit` default 100, clamp 1–1000; optional `consumer` filter |
| `itsm.outbox.retry` | `events:manage` (see §6) | Requeue a `failed`/`dead_letter` event; `reason` required, audited |
| `itsm.outbox.discard` | `events:manage` (see §6) | Discard a `pending`/`failed`/`dead_letter` event; `reason` required, audited; moves it to `dead_letter` with a note |
| `itsm.outbox.replay` | `events:manage` (see §6) | Re-emit same `event_id`s, max `MAX_REPLAY_BATCH = 100` per batch |
| `events.dlq.list` | `events:read` | Dead-letter deliveries, filters `consumer`, `eventType` |
| `events.kafka.status` / `events.kafka.configure` | read / `events:manage` | §3.4 |
| `events.rules.*` | read / `events:manage` (create/update/enable/disable), `events:read` (list/get/test) | §4 |

Permissions: `events:read` (Admin, Operator, Read-Only, Approver) and
`events:manage` (Admin only) — `PERM_EVENTS_READ` / `PERM_EVENTS_MANAGE` in
`events.rs`.

---

## 2. The event schema registry

### 2.1 Where the 430 types live, and how the count was verified

The registry is the **`event_schemas`** table, created and seeded by SQL string
constants in `rust/src/migrations.rs` and applied in order by the `MIGRATIONS`
array (versions 1–20; `latest_version() == 20`). There is no runtime
registration API — `events.schema.*` are read-only; new types arrive only via
a new migration. Each migration string is SHA-256-recorded in
`schema_migrations` and a mismatch aborts startup ("Never edit this string").
All seeds use `INSERT OR IGNORE`, all rows are version 1, `schema_id` is
`<event_type>/v1`, `created_at` is the migration date, `superseded_by` is NULL
except for the one v8 supersession (§1.3).

Independent count (this document): every `INSERT OR IGNORE INTO event_schemas`
line in the committed `migrations.rs` was extracted and counted — **430 lines,
430 unique event names, zero duplicates** (W11 re-count). Cross-checks that agree:
`kafka.rs::tests::catalogue_matches_registry_and_topics` asserts the migrated
in-memory DB holds 430 registry rows and the catalogue holds 555 entries; the
catalogue JSON holds exactly the same 430 names as `exportable: true` entries.
(`scripts/generate-event-catalogue.py` no longer agrees — it hardcodes the
pre-Phase-2 424/549 split; see the header stale-generator warning.)

| Migration constant | Step / date | Rows | What it seeds |
|---|---|---|---|
| `MIGRATION_V7_SQL` | Step 5 (ITSM events), 2026-12-01 | 141 | The registry itself (`event_schemas`, `event_deliveries`, `eca_rules`, `eca_rule_versions`, `eca_rule_runs`, `kafka_config` tables) + the catalogue §15 baseline + Step 5 additions; also backfills `itsm_outbox.source` / `workspace` / `schema_id` and seeds the 4 ECA seed rules (§4.4) |
| `MIGRATION_V8_SQL` | Step 6 (search), 2026-12-01 | 0 new types | Marks `itsm.incident.sla_breached` superseded by `itsm.sla.breached` (UPDATE, not an INSERT) |
| `MIGRATION_V9_SQL` | Step 7 (integrations) | 3 | `itsm.integration.connection_tested`, `itsm.integration.mapping_changed`, `itsm.integration.review_required` |
| `MIGRATION_V15_SQL` | Step 13 | 4 | `molecule.security.user_deleted`, `molecule.security.password_reset`, `molecule.security.mfa_reset`, `molecule.security.security_event_acknowledged` |
| `MIGRATION_V16_SQL` | Step 14 (workflow) | 20 | `molecule.workflow.*` lifecycle + the 9 seed workflow definitions (which subscribe to events, §4.5) |
| `MIGRATION_V17_SQL` | Kafka expansion, 2026-12-02 | 181 | Proposal §4 Tables 2–13 (185 proposed minus the 4 audit drops, §3.3); also adds the three nullable outbox columns `trace_id`, `idempotency_key`, `data_classification` |
| `MIGRATION_V18_SQL` | Step 16 (Relay) | 58 | Relay family + its `itsm.cmdb.*` side events (28 are §5 flips, 30 are new) |
| `MIGRATION_V19_SQL` | Step 17 (Checks) | 16 | `molecule.checks.*` (10) + `molecule.textfsm.*` (6) |
| `MIGRATION_V20_SQL` | Step 17 release, 2026-12-03 | 1 | `molecule.relay.credential_rotated` |
| `MIGRATION_V25_SQL` | Phase 2 W1, 2026-12-05 | 5 | `molecule.workflow.node.uncertain`, `.node.reconciled`, `.compensation.started`, `.compensation.completed`, `.recovered` |
| `MIGRATION_V26_SQL` | Phase 2 W8 | 1 | `molecule.workflow.compensation.unblocked` |
| **Total** | | **430** | 141 + 3 + 4 + 20 + 181 + 58 + 16 + 1 + 5 + 1 |

The generator's "baseline 168" = V7 141 + V9 3 + V15 4 + V16 20. The catalogue
doc §18 still says "registry total 168 → 349" and "502 entries" — that was the
state after v17 only; v18/v19/v20 added 75 more types (see Discrepancy D1).

### 2.2 Registry table schema

```sql
CREATE TABLE IF NOT EXISTS event_schemas (
    event_type TEXT NOT NULL,
    version INTEGER NOT NULL DEFAULT 1,
    schema_id TEXT NOT NULL UNIQUE,
    compatibility TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    superseded_by TEXT,
    PRIMARY KEY (event_type, version)
);
```

### 2.3 How registration and validation work

- **Emission-time (fail-closed):** `enqueue_event_for_actor_with_envelope`
  checks `SELECT COUNT(*) FROM event_schemas WHERE event_type = ?1 AND version = 1`;
  zero rows → validation error "Unknown event type '<type>': not registered in
  the event schema registry (refused, never silently accepted)" and the domain
  transaction rolls back. Then `validate_payload()` (§1.5) runs.
- **Subscription-time:** `validate_trigger_registered()` (shared by ECA rules
  and workflow triggers) refuses a trigger event type with no v1 registry row:
  "ECA trigger event type '<type>' is not registered in the event schema registry".
- **Read-time:** `events.schema.get` refuses unknown type/version;
  `events.schema.list` lists whatever is registered.
- **No schema body is stored.** The registry holds only the six columns above;
  the "schema" of a type is the declared-field set computed from
  `allowed_fields() + COMMON_KEYS` (§1.5) and, for Kafka consumers, the
  catalogue entry (§3.3). There is no JSON Schema / Avro / Protobuf artifact
  in the repo for any event type.
- **Compatibility is additive-only by convention, not enforcement:** the
  `validate_payload` test comment states "a payload with an extra *declared*
  optional field still validates (schema compatibility is additive-only)";
  nothing in code versions or migrates a payload shape.

### 2.4 Full list of the 430 registered event types, grouped by domain

Counts per group (registered only):

- `itsm.change`: 49
- `molecule.security`: 41
- `itsm.incident`: 34
- `molecule.workflow`: 34
- `molecule.relay (non-job)`: 33
- `itsm.cmdb`: 32
- `itsm.integration`: 26
- `itsm.problem`: 19
- `itsm.request`: 19
- `molecule.relay.job`: 19
- `itsm.approval`: 15
- `itsm.sla`: 14
- `itsm.sync`: 14
- `molecule.network`: 13
- `itsm.knowledge`: 10
- `itsm.webhook`: 10
- `molecule.checks`: 10
- `itsm.task`: 9
- `itsm.notification`: 7
- `molecule.textfsm`: 6
- `itsm.catalog`: 5
- `itsm.customfield`: 5

### itsm.change — 49

`itsm.change.approval_expired`, `itsm.change.approval_requested`, `itsm.change.approval_revoked`, `itsm.change.approved`, `itsm.change.assessment_completed`, `itsm.change.calendar_entry_created`, `itsm.change.cancelled`, `itsm.change.closed`, `itsm.change.conflict_detected`, `itsm.change.created`, `itsm.change.deleted`, `itsm.change.evidence_attached`, `itsm.change.execution_completed`, `itsm.change.execution_failed`, `itsm.change.execution_paused`, `itsm.change.execution_resumed`, `itsm.change.execution_started`, `itsm.change.execution_step_completed`, `itsm.change.execution_step_failed`, `itsm.change.execution_step_started`, `itsm.change.freeze_override_approved`, `itsm.change.freeze_override_denied`, `itsm.change.freeze_override_requested`, `itsm.change.impact_assessed`, `itsm.change.imported`, `itsm.change.outcome_recorded`, `itsm.change.precheck_completed`, `itsm.change.precheck_started`, `itsm.change.rejected`, `itsm.change.revalidated`, `itsm.change.revalidation_required`, `itsm.change.review_completed`, `itsm.change.risk_assessed`, `itsm.change.rollback_completed`, `itsm.change.rollback_failed`, `itsm.change.rollback_not_supported`, `itsm.change.rollback_required`, `itsm.change.rollback_started`, `itsm.change.scheduled`, `itsm.change.submitted`, `itsm.change.template_created`, `itsm.change.template_deactivated`, `itsm.change.type_changed`, `itsm.change.updated`, `itsm.change.verification_failed`, `itsm.change.verification_passed`, `itsm.change.window_changed`, `itsm.change.window_released`, `itsm.change.window_reserved`

### molecule.security — 41

`molecule.security.account_locked`, `molecule.security.api_credential_created`, `molecule.security.api_credential_revoked`, `molecule.security.api_credential_rotated`, `molecule.security.approval_approved`, `molecule.security.approval_rejected`, `molecule.security.approval_requested`, `molecule.security.login_challenge_started`, `molecule.security.login_failed`, `molecule.security.login_succeeded`, `molecule.security.mfa_challenge_failed`, `molecule.security.mfa_challenge_succeeded`, `molecule.security.mfa_changed`, `molecule.security.mfa_reset`, `molecule.security.password_changed`, `molecule.security.password_reset`, `molecule.security.permission_granted`, `molecule.security.permission_revoked`, `molecule.security.policy_changed`, `molecule.security.policy_evaluation_denied`, `molecule.security.recovery_codes_regenerated`, `molecule.security.role_created`, `molecule.security.role_deleted`, `molecule.security.role_membership_changed`, `molecule.security.role_updated`, `molecule.security.secret_access_denied`, `molecule.security.secret_created`, `molecule.security.secret_deleted`, `molecule.security.secret_rotated`, `molecule.security.security_event_acknowledged`, `molecule.security.session_created`, `molecule.security.session_expired`, `molecule.security.session_reauthenticated`, `molecule.security.session_revoked`, `molecule.security.session_suspicious_activity_detected`, `molecule.security.settings_changed`, `molecule.security.user_created`, `molecule.security.user_deleted`, `molecule.security.user_disabled`, `molecule.security.user_enabled`, `molecule.security.user_updated`

### itsm.incident — 34

`itsm.incident.assigned`, `itsm.incident.assignment_group_changed`, `itsm.incident.cancelled`, `itsm.incident.category_changed`, `itsm.incident.closed`, `itsm.incident.comment_added`, `itsm.incident.communication_issued`, `itsm.incident.created`, `itsm.incident.customer_impact_ended`, `itsm.incident.customer_impact_started`, `itsm.incident.deleted`, `itsm.incident.diagnosis_recorded`, `itsm.incident.escalated`, `itsm.incident.impact_assessed`, `itsm.incident.investigation_started`, `itsm.incident.linked`, `itsm.incident.major_cleared`, `itsm.incident.major_declared`, `itsm.incident.owner_changed`, `itsm.incident.pending_ended`, `itsm.incident.pending_started`, `itsm.incident.postmortem_completed`, `itsm.incident.postmortem_requested`, `itsm.incident.priority_changed`, `itsm.incident.reopened`, `itsm.incident.resolution_verified`, `itsm.incident.resolved`, `itsm.incident.sla_at_risk`, `itsm.incident.sla_breached`, `itsm.incident.status_changed`, `itsm.incident.updated`, `itsm.incident.urgency_changed`, `itsm.incident.workaround_applied`, `itsm.incident.worklog_added`

### molecule.workflow — 40

`molecule.workflow.cancelled`, `molecule.workflow.compensation_completed`, `molecule.workflow.compensation_started`, `molecule.workflow.completed`, `molecule.workflow.concurrency_limit_reached`, `molecule.workflow.dead_lettered`, `molecule.workflow.definition_archived`, `molecule.workflow.definition_created`, `molecule.workflow.definition_published`, `molecule.workflow.definition_updated`, `molecule.workflow.definition_validation_failed`, `molecule.workflow.disabled`, `molecule.workflow.enabled`, `molecule.workflow.failed`, `molecule.workflow.instance_paused`, `molecule.workflow.instance_resumed`, `molecule.workflow.instance_timed_out`, `molecule.workflow.manual_intervention_completed`, `molecule.workflow.manual_intervention_required`, `molecule.workflow.resumed_after_restart`, `molecule.workflow.signal_received`, `molecule.workflow.started`, `molecule.workflow.step_compensated`, `molecule.workflow.step_completed`, `molecule.workflow.step_failed`, `molecule.workflow.step_retried`, `molecule.workflow.step_skipped`, `molecule.workflow.step_started`, `molecule.workflow.step_timed_out`, `molecule.workflow.timer_fired`, `molecule.workflow.trigger_matched`, `molecule.workflow.trigger_skipped_duplicate`, `molecule.workflow.version_activated`, `molecule.workflow.waiting`, `molecule.workflow.node.uncertain`, `molecule.workflow.node.reconciled`, `molecule.workflow.compensation.started`, `molecule.workflow.compensation.completed`, `molecule.workflow.recovered`, `molecule.workflow.compensation.unblocked`

### molecule.relay (non-job) — 33

`molecule.relay.capability_changed`, `molecule.relay.credential_ref_changed`, `molecule.relay.credential_rotated`, `molecule.relay.endpoint_changed`, `molecule.relay.evidence_stored`, `molecule.relay.group_created`, `molecule.relay.group_member_added`, `molecule.relay.group_member_removed`, `molecule.relay.group_updated`, `molecule.relay.host_key_mismatch`, `molecule.relay.host_key_rotated`, `molecule.relay.host_key_trusted`, `molecule.relay.node.capabilities_reported`, `molecule.relay.node.capability_changed`, `molecule.relay.node.connected`, `molecule.relay.node.disconnected`, `molecule.relay.node.enrolled`, `molecule.relay.node.enrollment_rejected`, `molecule.relay.node.enrollment_requested`, `molecule.relay.node.health_changed`, `molecule.relay.node.heartbeat_missed`, `molecule.relay.node.identity_rotated`, `molecule.relay.node.revoked`, `molecule.relay.node.version_changed`, `molecule.relay.resumed`, `molecule.relay.runtime_recovered`, `molecule.relay.runtime_unavailable`, `molecule.relay.suspended`, `molecule.relay.worker_crashed`, `molecule.relay.worker_restarted`, `molecule.relay.worker_started`, `molecule.relay.worker_stopped`, `molecule.relay.worker_unresponsive`

### itsm.cmdb — 32

`itsm.cmdb.ci.created`, `itsm.cmdb.ci.identification_started`, `itsm.cmdb.ci.identified`, `itsm.cmdb.ci.location_changed`, `itsm.cmdb.ci.owner_changed`, `itsm.cmdb.ci.reconciliation_resolved`, `itsm.cmdb.ci.reconciliation_started`, `itsm.cmdb.ci.relationship_discovered`, `itsm.cmdb.ci.relationship_rejected`, `itsm.cmdb.ci.relationship_verified`, `itsm.cmdb.ci.retired`, `itsm.cmdb.ci.source_added`, `itsm.cmdb.ci.source_removed`, `itsm.cmdb.ci.updated`, `itsm.cmdb.ci_conflict_detected`, `itsm.cmdb.ci_deleted`, `itsm.cmdb.ci_discovered`, `itsm.cmdb.ci_status_changed`, `itsm.cmdb.class_created`, `itsm.cmdb.class_deprecated`, `itsm.cmdb.class_updated`, `itsm.cmdb.device_credential_created`, `itsm.cmdb.device_credential_revoked`, `itsm.cmdb.device_credential_suspended`, `itsm.cmdb.device_platform_facts_updated`, `itsm.cmdb.endpoint_created`, `itsm.cmdb.endpoint_retired`, `itsm.cmdb.endpoint_updated`, `itsm.cmdb.reconciliation_completed`, `itsm.cmdb.relationship.created`, `itsm.cmdb.relationship.deleted`, `itsm.cmdb.relationship.updated`

### itsm.integration — 26

`itsm.integration.authentication_failed`, `itsm.integration.authentication_succeeded`, `itsm.integration.capabilities_discovered`, `itsm.integration.capability_changed`, `itsm.integration.circuit_closed`, `itsm.integration.circuit_opened`, `itsm.integration.connected`, `itsm.integration.connection_tested`, `itsm.integration.disconnected`, `itsm.integration.health_changed`, `itsm.integration.import_completed`, `itsm.integration.import_failed`, `itsm.integration.import_started`, `itsm.integration.instance_created`, `itsm.integration.instance_deleted`, `itsm.integration.instance_disabled`, `itsm.integration.instance_updated`, `itsm.integration.mapping_changed`, `itsm.integration.rate_limited`, `itsm.integration.review_required`, `itsm.integration.sync_completed`, `itsm.integration.sync_conflict`, `itsm.integration.sync_failed`, `itsm.integration.sync_started`, `itsm.integration.webhook_subscription_created`, `itsm.integration.webhook_subscription_failed`

### itsm.problem — 19

`itsm.problem.assigned`, `itsm.problem.closed`, `itsm.problem.created`, `itsm.problem.deleted`, `itsm.problem.incident_linked`, `itsm.problem.incident_unlinked`, `itsm.problem.investigation_started`, `itsm.problem.known_error_created`, `itsm.problem.known_error_updated`, `itsm.problem.permanent_fix_applied`, `itsm.problem.permanent_fix_approved`, `itsm.problem.permanent_fix_proposed`, `itsm.problem.reopened`, `itsm.problem.resolved`, `itsm.problem.review_completed`, `itsm.problem.root_cause_identified`, `itsm.problem.root_cause_revised`, `itsm.problem.updated`, `itsm.problem.workaround_added`

### itsm.request — 19

`itsm.request.approval_requested`, `itsm.request.approved`, `itsm.request.assignment_changed`, `itsm.request.cancelled`, `itsm.request.closed`, `itsm.request.created`, `itsm.request.deleted`, `itsm.request.fulfilled`, `itsm.request.fulfilment_cancelled`, `itsm.request.fulfilment_failed`, `itsm.request.fulfilment_paused`, `itsm.request.fulfilment_resumed`, `itsm.request.fulfilment_started`, `itsm.request.priority_changed`, `itsm.request.rejected`, `itsm.request.returned_for_information`, `itsm.request.submitted`, `itsm.request.updated`, `itsm.request.withdrawn`

### molecule.relay.job — 19

`molecule.relay.job.acknowledged`, `molecule.relay.job.approved`, `molecule.relay.job.cancel_requested`, `molecule.relay.job.cancelled`, `molecule.relay.job.closed`, `molecule.relay.job.completed`, `molecule.relay.job.created`, `molecule.relay.job.credential_lease_issued`, `molecule.relay.job.credential_lease_revoked`, `molecule.relay.job.dispatched`, `molecule.relay.job.evaluated`, `molecule.relay.job.expired`, `molecule.relay.job.failed`, `molecule.relay.job.offline_buffered`, `molecule.relay.job.reconciled`, `molecule.relay.job.rejected`, `molecule.relay.job.started`, `molecule.relay.job.timed_out`, `molecule.relay.job.validated`

### itsm.approval — 15

`itsm.approval.approved`, `itsm.approval.assigned`, `itsm.approval.delegated`, `itsm.approval.expired`, `itsm.approval.expiry_warning`, `itsm.approval.quorum_failed`, `itsm.approval.quorum_reached`, `itsm.approval.reassigned`, `itsm.approval.rejected`, `itsm.approval.requested`, `itsm.approval.revalidated`, `itsm.approval.revalidation_required`, `itsm.approval.revoked`, `itsm.approval.sod_violation_blocked`, `itsm.approval.vote_recorded`

### itsm.sla — 14

`itsm.sla.at_risk`, `itsm.sla.breached`, `itsm.sla.calendar_changed`, `itsm.sla.defined`, `itsm.sla.exemption_applied`, `itsm.sla.exemption_revoked`, `itsm.sla.met`, `itsm.sla.paused`, `itsm.sla.policy_version_activated`, `itsm.sla.resumed`, `itsm.sla.started`, `itsm.sla.target_recalculated`, `itsm.sla.updated`, `itsm.sla.warning`

### itsm.sync — 14

`itsm.sync.batch_completed`, `itsm.sync.batch_failed`, `itsm.sync.batch_started`, `itsm.sync.checkpoint_saved`, `itsm.sync.conflict_resolved`, `itsm.sync.field_conflict_detected`, `itsm.sync.field_conflict_resolved`, `itsm.sync.quarantined`, `itsm.sync.record_created`, `itsm.sync.record_rejected`, `itsm.sync.record_skipped`, `itsm.sync.record_synchronized`, `itsm.sync.retry_exhausted`, `itsm.sync.retry_scheduled`

### molecule.network — 13

`molecule.network.aaa_client_changed`, `molecule.network.aaa_config_apply_failed`, `molecule.network.aaa_config_apply_started`, `molecule.network.aaa_config_apply_succeeded`, `molecule.network.aaa_config_approved`, `molecule.network.aaa_config_changed`, `molecule.network.aaa_config_drift_detected`, `molecule.network.aaa_config_rendered`, `molecule.network.aaa_config_verified`, `molecule.network.aaa_intent_created`, `molecule.network.aaa_intent_rejected`, `molecule.network.aaa_intent_validated`, `molecule.network.server_group_changed`

### itsm.knowledge — 10

`itsm.knowledge.archived`, `itsm.knowledge.created`, `itsm.knowledge.deleted`, `itsm.knowledge.expired`, `itsm.knowledge.feedback_recorded`, `itsm.knowledge.published`, `itsm.knowledge.review_approved`, `itsm.knowledge.review_rejected`, `itsm.knowledge.submitted_for_review`, `itsm.knowledge.updated`

### itsm.webhook — 10

`itsm.webhook.deduplicated`, `itsm.webhook.delivery_attempted`, `itsm.webhook.delivery_failed`, `itsm.webhook.delivery_succeeded`, `itsm.webhook.processing_completed`, `itsm.webhook.processing_failed`, `itsm.webhook.processing_started`, `itsm.webhook.received`, `itsm.webhook.rejected`, `itsm.webhook.validated`

### molecule.checks — 10

`molecule.checks.check_unevaluated`, `molecule.checks.pack_created`, `molecule.checks.pack_published`, `molecule.checks.pack_retired`, `molecule.checks.rollback_executed`, `molecule.checks.rollback_offered`, `molecule.checks.run_blocked`, `molecule.checks.run_completed`, `molecule.checks.run_started`, `molecule.checks.verification_failed`

### itsm.task — 9

`itsm.task.assigned`, `itsm.task.blocked`, `itsm.task.cancelled`, `itsm.task.completed`, `itsm.task.created`, `itsm.task.failed`, `itsm.task.reassigned`, `itsm.task.started`, `itsm.task.unblocked`

### itsm.notification — 7

`itsm.notification.delivery.cancelled`, `itsm.notification.delivery.completed`, `itsm.notification.delivery.failed`, `itsm.notification.delivery.retry_scheduled`, `itsm.notification.delivery.started`, `itsm.notification.requested`, `itsm.notification.sent`

### molecule.textfsm — 6

`molecule.textfsm.hash_mismatch`, `molecule.textfsm.parse_failed`, `molecule.textfsm.template_created`, `molecule.textfsm.template_overridden`, `molecule.textfsm.template_published`, `molecule.textfsm.template_stale_flagged`

### itsm.catalog — 5

`itsm.catalog.created`, `itsm.catalog.item.published`, `itsm.catalog.item.retired`, `itsm.catalog.item.versioned`, `itsm.catalog.updated`

### itsm.customfield — 5

`itsm.customfield.created`, `itsm.customfield.definition_published`, `itsm.customfield.deprecated`, `itsm.customfield.updated`, `itsm.customfield.validation_changed`


Emission status of the 430 (catalogue `emission_status`, W11): **218 emitted**,
**212 registered but not yet emitted**. The by-family split below predates
Phase 2 (213 emitted) and is retained as the pre-W1 baseline:

Emitted (213, pre-Phase-2 baseline):

- `molecule.security`: 25
- `itsm.change`: 24
- `molecule.relay (non-job)`: 22
- `molecule.workflow`: 20
- `itsm.cmdb`: 16
- `itsm.incident`: 15
- `molecule.relay.job`: 15
- `itsm.integration`: 12
- `itsm.problem`: 10
- `itsm.request`: 10
- `itsm.knowledge`: 8
- `itsm.sla`: 7
- `molecule.checks`: 7
- `molecule.textfsm`: 6
- `itsm.sync`: 4
- `itsm.approval`: 3
- `itsm.customfield`: 3
- `molecule.network`: 3
- `itsm.catalog`: 2
- `itsm.notification`: 1

Registered, not yet emitted (211):

- `itsm.change`: 25
- `itsm.incident`: 19
- `itsm.cmdb`: 16
- `molecule.security`: 16
- `itsm.integration`: 14
- `molecule.workflow`: 14
- `itsm.approval`: 12
- `molecule.relay (non-job)`: 11
- `itsm.sync`: 10
- `itsm.webhook`: 10
- `molecule.network`: 10
- `itsm.problem`: 9
- `itsm.request`: 9
- `itsm.task`: 9
- `itsm.sla`: 7
- `itsm.notification`: 6
- `molecule.relay.job`: 4
- `itsm.catalog`: 3
- `molecule.checks`: 3
- `itsm.customfield`: 2
- `itsm.knowledge`: 2

Notable registered-but-never-wired rows: `molecule.workflow.step_skipped`
(OPEN-14-5 — no skip outcome exists in the engine, and the generator states it
must NEVER be wired); `itsm.incident.sla_breached` (superseded, §1.3); all
15 non-wired v18 Relay events and all 3 non-wired v19 Checks events (listed
with reasons in the catalogue `notes`; see §3.3).

### 2.5 The §5 catalogue-only types — registry vs catalogue

The **125 proposed §5 types are in the catalogue only, NOT in the registry.**
They carry `emission_status: "proposed"`, `exportable: false`,
`gate: "awaiting domain state-machine approval"`, and a *proposed* topic that
`topic_for()` does not return (see §3.1). They cannot be emitted: emission
requires a registry row, and none exists. The `kafka.rs` test asserts every
proposed entry is absent from the registry and not exportable.

By proposed topic (125): discovery 19, automation 19, ITSM assets 19,
securityops 16, observability 15, topology 11, identity 11, PAM 9, relay
jobs 4, relay events 2. By event prefix: `molecule.discovery.*` 19,
`molecule.automation.*` 19, `itsm.asset.*` 19, `molecule.securityops.*` 16,
`molecule.monitoring.*` 15, `molecule.topology.*` 11, `molecule.identity.*` 11,
`molecule.pam.*` 9, `molecule.relay.*` 6 (of which 4 are `molecule.relay.job.*`).

History: §5 originally proposed 153 types (proposal Tables 14–21). 28 flipped
to registered in migration v18 (Step 16 Relay), leaving 125 proposed.
§4 originally proposed 185 types (Tables 2–13); 4 were dropped in audit §1.1
and exist in neither registry nor catalogue:
`itsm.cmdb.ci.discovered` (keep `itsm.cmdb.ci_discovered`),
`itsm.cmdb.ci.reconciliation_conflict` (keep `itsm.cmdb.ci_conflict_detected`),
`itsm.sync.record_quarantined` (keep `itsm.sync.quarantined`),
`itsm.customfield.definition_deprecated` (keep `itsm.customfield.deprecated`).
The `kafka.rs` test asserts all four are absent from both.

Full list of the 125 proposed types, grouped by family:

### itsm.asset — 19

`itsm.asset.assigned`, `itsm.asset.checked_in`, `itsm.asset.checked_out`, `itsm.asset.created`, `itsm.asset.discovered`, `itsm.asset.disposed`, `itsm.asset.identified`, `itsm.asset.license_assigned`, `itsm.asset.license_reclaimed`, `itsm.asset.lost`, `itsm.asset.maintenance_completed`, `itsm.asset.maintenance_started`, `itsm.asset.procurement_requested`, `itsm.asset.received`, `itsm.asset.retired`, `itsm.asset.stolen`, `itsm.asset.tagged`, `itsm.asset.transferred`, `itsm.asset.warranty_changed`

### molecule.automation — 19

`molecule.automation.diff.generated`, `molecule.automation.drift.accepted`, `molecule.automation.drift.detected`, `molecule.automation.plan.generated`, `molecule.automation.remediation.approved`, `molecule.automation.remediation.completed`, `molecule.automation.remediation.failed`, `molecule.automation.remediation.proposed`, `molecule.automation.run.approval_requested`, `molecule.automation.run.approved`, `molecule.automation.run.cancelled`, `molecule.automation.run.completed`, `molecule.automation.run.created`, `molecule.automation.run.denied`, `molecule.automation.run.dispatched`, `molecule.automation.run.failed`, `molecule.automation.run.scheduled`, `molecule.automation.run.started`, `molecule.automation.run.validated`

### molecule.discovery — 19

`molecule.discovery.credential_reference_selected`, `molecule.discovery.device_fingerprint_created`, `molecule.discovery.inventory_candidate_created`, `molecule.discovery.observation_conflict_detected`, `molecule.discovery.observation_recorded`, `molecule.discovery.protocol_detected`, `molecule.discovery.rate_limit_applied`, `molecule.discovery.run.cancelled`, `molecule.discovery.run.completed`, `molecule.discovery.run.failed`, `molecule.discovery.run.queued`, `molecule.discovery.run.requested`, `molecule.discovery.run.started`, `molecule.discovery.scope.approved`, `molecule.discovery.scope.created`, `molecule.discovery.scope.updated`, `molecule.discovery.target.reached`, `molecule.discovery.target.started`, `molecule.discovery.target.unreachable`

### molecule.securityops — 16

`molecule.securityops.case.closed`, `molecule.securityops.case.contained`, `molecule.securityops.case.created`, `molecule.securityops.case.eradicated`, `molecule.securityops.case.recovered`, `molecule.securityops.finding.acknowledged`, `molecule.securityops.finding.assigned`, `molecule.securityops.finding.confirmed`, `molecule.securityops.finding.created`, `molecule.securityops.finding.dismissed`, `molecule.securityops.finding.severity_changed`, `molecule.securityops.indicator.observed`, `molecule.securityops.policy_violation.detected`, `molecule.securityops.response.approval_requested`, `molecule.securityops.response.executed`, `molecule.securityops.response.failed`

### molecule.monitoring — 15

`molecule.monitoring.alert.acknowledged`, `molecule.monitoring.alert.correlated`, `molecule.monitoring.alert.created`, `molecule.monitoring.alert.escalated`, `molecule.monitoring.alert.resolved`, `molecule.monitoring.alert.suppressed`, `molecule.monitoring.alert.unsuppressed`, `molecule.monitoring.alert.updated`, `molecule.monitoring.maintenance_suppression.ended`, `molecule.monitoring.maintenance_suppression.started`, `molecule.monitoring.polling_failed`, `molecule.monitoring.polling_started`, `molecule.monitoring.source_health_changed`, `molecule.monitoring.source_registered`, `molecule.monitoring.threshold.changed`

### molecule.identity — 11

`molecule.identity.access_review_decided`, `molecule.identity.access_review_started`, `molecule.identity.account_correlated`, `molecule.identity.entitlement_granted`, `molecule.identity.entitlement_revoked`, `molecule.identity.import_completed`, `molecule.identity.import_started`, `molecule.identity.joiner_started`, `molecule.identity.leaver_started`, `molecule.identity.mover_started`, `molecule.identity.source_connected`

### molecule.topology — 11

`molecule.topology.dependency.changed`, `molecule.topology.graph.rebuild_completed`, `molecule.topology.graph.rebuild_failed`, `molecule.topology.graph.rebuild_started`, `molecule.topology.relationship.confirmed`, `molecule.topology.relationship.expired`, `molecule.topology.relationship.proposed`, `molecule.topology.relationship.rejected`, `molecule.topology.service.degraded`, `molecule.topology.service.impact_assessed`, `molecule.topology.service.restored`

### molecule.pam — 9

`molecule.pam.approved`, `molecule.pam.denied`, `molecule.pam.lease_expired`, `molecule.pam.lease_revoked`, `molecule.pam.lease_started`, `molecule.pam.requested`, `molecule.pam.session_ended`, `molecule.pam.session_recording_sealed`, `molecule.pam.session_started`

### molecule.relay — 6

`molecule.relay.group.created`, `molecule.relay.group.membership_changed`, `molecule.relay.job.evidence_uploaded`, `molecule.relay.job.progressed`, `molecule.relay.job.result_received`, `molecule.relay.job.result_rejected`


Nine §5 entries carry a `canonical_event` decision (audit §2) — the proposal
name is kept as `event`, the adopted name is recorded separately (see §3.3).
Five have a `canonical_event` field in the JSON:
`molecule.relay.group.created` → `molecule.relay.group_created`,
`molecule.relay.group.membership_changed` → `molecule.relay.group_member_added`,
`molecule.relay.job.result_received` → `molecule.relay.job.evaluated`,
`molecule.relay.job.evidence_uploaded` → `molecule.relay.evidence_stored`,
`molecule.automation.diff.generated` → `molecule.automation.diff_computed`.
`molecule.relay.job.progressed` is explicitly NOT adopted (no `canonical_event`;
note: "Not adopted; the plan's volume rule wins"). The remaining canonical
decisions (`molecule.relay.node.capability_changed`,
`molecule.automation.drift.detected` / `drift.accepted`) are recorded in `notes`
with `canonical_event` equal to the event itself or absent — see the JSON.

---

## 3. Kafka

### 3.1 The 20 topics

`topic_for(event_type)` in `rust/src/kafka.rs` maps by prefix, first match wins
(order matters: `molecule.relay.job.*` is checked before `molecule.relay.*`;
`itsm.request.*`/`itsm.task.*` share one topic). One topic per family, keyed by
aggregate ID. Every registered type maps to exactly one topic (asserted by the
`kafka.rs` test: 20 distinct topics over the 424 registered types).

| Topic | Registered events |
|---|---:|
| `molecule.itsm.approvals.v1` | 15 |
| `molecule.itsm.catalog.v1` | 5 |
| `molecule.itsm.changes.v1` | 49 |
| `molecule.itsm.checks.v1` | 16 |
| `molecule.itsm.cmdb.v1` | 32 |
| `molecule.itsm.customfields.v1` | 5 |
| `molecule.itsm.incidents.v1` | 34 |
| `molecule.itsm.integrations.v1` | 26 |
| `molecule.itsm.knowledge.v1` | 10 |
| `molecule.itsm.notifications.v1` | 7 |
| `molecule.itsm.problems.v1` | 19 |
| `molecule.itsm.requests.v1` | 28 |
| `molecule.itsm.sla.v1` | 14 |
| `molecule.itsm.sync.v1` | 14 |
| `molecule.itsm.webhooks.v1` | 10 |
| `molecule.network.events.v1` | 13 |
| `molecule.relay.events.v1` | 33 |
| `molecule.relay.jobs.v1` | 19 |
| `molecule.security.events.v1` | 41 |
| `molecule.workflow.events.v1` | 34 |

Prefix → topic (in `topic_for()` order):

- `itsm.incident.*` → `molecule.itsm.incidents.v1` (34)
- `itsm.change.*` → `molecule.itsm.changes.v1` (49)
- `itsm.problem.*` → `molecule.itsm.problems.v1` (19)
- `itsm.request.*`, `itsm.task.*` → `molecule.itsm.requests.v1` (28: 19 request + 9 task)
- `itsm.cmdb.*` → `molecule.itsm.cmdb.v1` (32)
- `itsm.catalog.*` → `molecule.itsm.catalog.v1` (5; split from CMDB in the 2026-12-02 expansion)
- `itsm.sla.*` → `molecule.itsm.sla.v1` (14)
- `itsm.approval.*` → `molecule.itsm.approvals.v1` (15)
- `itsm.integration.*` → `molecule.itsm.integrations.v1` (26)
- `itsm.sync.*` → `molecule.itsm.sync.v1` (14; split from integrations in the 2026-12-02 expansion)
- `itsm.knowledge.*` → `molecule.itsm.knowledge.v1` (10)
- `itsm.customfield.*` → `molecule.itsm.customfields.v1` (5)
- `itsm.notification.*` → `molecule.itsm.notifications.v1` (7; registration only — no notification service emits yet)
- `itsm.webhook.*` → `molecule.itsm.webhooks.v1` (10; no webhook listener in v1)
- `molecule.workflow.*` → `molecule.workflow.events.v1` (34)
- `molecule.security.*` → `molecule.security.events.v1` (41)
- `molecule.network.*` → `molecule.network.events.v1` (13)
- `molecule.relay.job.*` → `molecule.relay.jobs.v1` (19; Step 16)
- `molecule.relay.*` (other) → `molecule.relay.events.v1` (33; Step 16; includes the v20 `credential_rotated` event by prefix, no new topic)
- `molecule.checks.*`, `molecule.textfsm.*` → `molecule.itsm.checks.v1` (16; Step 17)

**No topic (returns `None`):** anything else — including all §5 proposed
families (`molecule.discovery.*`, `molecule.monitoring.*`,
`molecule.topology.*`, `molecule.automation.*`, `itsm.asset.*`,
`molecule.identity.*`, `molecule.pam.*`, `molecule.securityops.*`) and any
unregistered/unknown type. The dispatcher treats a missing topic as a
**terminal** delivery failure for the `kafka` consumer ("No Kafka topic
assigned … not retried"), never a guess. Note the `topic_for()` doc comment
claims unknown `itsm.*` families "fall back to the incidents topic" — the code
has no such fallback arm; the `else` branch returns `None` (Discrepancy D4).
The only `itsm.*` family without a topic is `itsm.asset.*` (proposed only).

Topic history: 11 topics before the 2026-12-02 expansion → 17 after it
(sync + catalog splits; knowledge, customfields, notifications, webhooks newly
mapped) → 19 in Step 16 (relay jobs + relay events) → 20 in Step 17 (checks).
v20 added no topic. The catalogue names 28 distinct topics in total: the 20
above plus 8 proposed-only topics — `molecule.discovery.events.v1`,
`molecule.automation.events.v1`, `molecule.itsm.assets.v1`,
`molecule.observability.events.v1` (carries `molecule.monitoring.*`, alerts only,
not metric samples), `molecule.identity.events.v1`, `molecule.pam.events.v1`,
`molecule.securityops.events.v1`, `molecule.topology.events.v1`.
Proposed relay entries reuse the two registered relay topics.

No topic configuration (partitions, replication, retention, compaction, ACLs)
exists in code: there is no broker, no topic-creation code, and no
retention/compaction setting anywhere in `kafka.rs` or `events.rs`. The
catalogue's retention classes (30-day standard / 90-day approval-security) are
labelled RECOMMENDATION, not approved policy, in both the catalogue and the
generator.

### 3.2 Producer state — what actually ships

**Only `NoopProducer` ships. No broker is ever contacted, in tests or by default.**

- `KafkaProducer` trait (`kafka.rs`): `publish(topic, key, payload) -> Result<(), KafkaError>`
  and `health() -> KafkaHealth`. Contract: `publish` sends one already-serialized
  envelope JSON to `topic` with `key` = aggregate ID (per-aggregate order within
  a partition); implementations must never log or return secret material.
- `KafkaError`: `NotConfigured`, `NoClient` (broker configured but no client
  compiled in), `Unavailable(String)`, `Unsupported(String)`. `NotConfigured`
  and `Unsupported` are terminal (no retry storm); network/broker errors are
  retryable. The `NoopProducer` only ever yields `NoClient`.
- `KafkaHealth`: `NotConfigured` (`not-configured`), `ConfiguredNoClient`
  (`configured-no-client`), `Connected` (`connected` — unreachable in this phase,
  exists for a future real producer), `Degraded` (`degraded`), `Unavailable`
  (`unavailable`).
- `NoopProducer::publish` always returns `Err(KafkaError::NoClient`);
  `health()` always returns `ConfiguredNoClient`. The dispatcher treats that
  error as a **retryable** delivery failure (up to the 10-attempt DLQ bound),
  never as success — so with a broker configured, `kafka` deliveries fail
  retryably forever until a client lands.
- **Feature flag:** `rust/Cargo.toml` declares `kafka = []` — an *empty* feature
  with no dependencies behind it. The comment in the file states: "a real client
  (`rdkafka` or a pure-Rust client) is a separate, separately approved decision.
  The flag exists so a future implementation can compile the producer in without
  touching the default build." No `rdkafka` dependency exists in `Cargo.toml` or
  `Cargo.lock` (verified by grep: the only `rdkafka` mentions in `rust/` are the
  doc comments quoted above).
- **rdkafka 0.39.0 is conditionally approved as a direction — but the
  producer is still not built.** `docs/itsm/MOLECULE_ITSM_OPEN_DECISIONS.md:1475`
  (decisions table, row 5, OPEN-13) records: "Kafka client `rdkafka 0.39.0`
  approved **conditionally** on dependency, licensing, compatibility, security
  and build verification — RESOLVED — APPROVED DIRECTION, CONDITIONAL
  (conditions not yet verified; no crate added; implementation NOT authorized)".
  The first draft of this file wrongly stated no conditional approval exists
  (it had checked only the four event-system source docs and the evaluation
  doc, which recommends rdkafka as "proposed, NOT decided" and lists the
  client choice as [UNRESOLVED] in Architecture §6). The approval is real
  but narrow: it authorises the *direction* only. The conditions are
  unverified, no crate is added, and implementation is NOT authorised — so
  `NoopProducer` still ships, `kafka = []` stays empty, and no broker, no
  rdkafka, and no producer code exist at this HEAD. See Discrepancy D3
  (corrected).
- **Honest status reporting:** `events.kafka.status` returns
  `not-configured` when no broker is configured, and `configured-no-client`
  (never `connected`) when one is. `health.list` reports the `kafka-producer`
  entry as `not-configured` (unconfigured) or `degraded` (configured, no client).

### 3.3 The catalogue — `rust/event_catalogue.json` (555 entries)

The machine-checkable source, pinned by the `kafka.rs` test
`catalogue_matches_registry_and_topics`, which fails the build on any
divergence between catalogue, registry, and `topic_for()`. It was
originally generated mechanically by `scripts/generate-event-catalogue.py`
("no hand-written entries"), but that generator is now stale (hardcodes
549/424; see the header warning) — the six Phase 2 workflow entries
(v25/v26) were added with the registry, and the test, not the generator,
is the current guard.

**What one catalogue entry contains** (keys present on every entry; `notes`,
`gate`, and `canonical_event` only where applicable):

| Key | Meaning |
|---|---|
| `event` | Event type name (e.g. `itsm.approval.approved`). Note: the key is `event`, not `event_type` |
| `owner` | Owning module/team, derived by prefix (e.g. `ITSM approvals`, `Security / AAA`, `Relay`, `Workflow engine`, `Discovery`) |
| `aggregate` | Aggregate the event belongs to, by the `aggregate_for()` derivation rule (57 distinct values, e.g. `incident`, `relay_job`, `check_run`, `textfsm_template`, `sync_record` vs `sync_run`, `sla_policy` vs `sla_instance`) |
| `topic` | Kafka topic (registered: from `topic_for()`; proposed: from proposal Table 22, not in `topic_for()`) |
| `partition_key` | Partition-key field name, from the `PARTITION_KEY` map keyed by aggregate (e.g. `incident` → `incident_id`, `relay_job` → `job_id`, `approval` → `approval_id`, `check_run` → `run_id`, `textfsm_template` → `template_id`). Note: this is a *field name*, not the key value — the runtime key is the event's `aggregate_id` (§1.4) |
| `schema_id` | `<event>/v1` |
| `trigger` | The domain operation that emits (or would emit) the event. For baseline events this is a pointer to the catalogue doc; for §4/v18/v19/v20 events it is the concrete operation (e.g. `relay.job.submit — job row created …`) |
| `payload_allowlist` | Declared payload fields, sorted. Registered: family list + `COMMON_KEYS` from `events.rs`, filtered to the scan-safe subset (no secret-named keys, no free-text keys). Proposed (§5, no engine allow-list): a generic 20-field ids/states/codes/counts list + one aggregate id |
| `classification` | `restricted` (security / approval / PAM / identity / securityops families) or `internal` (everything else). Registered: 368 internal / 56 restricted; proposed: 89 internal / 36 restricted; total 457 internal / 92 restricted |
| `retention_class` | `30-day standard (RECOMMENDATION — not approved policy)` for `internal`; `90-day approval/security (RECOMMENDATION — not approved policy)` for `restricted` |
| `local_only` | `false` on all 555 entries (the test asserts no registered event is `local_only`) |
| `exportable` | `true` for the 430 registered entries, `false` for the 125 proposed |
| `consumer_use_cases` | Intended consumers by owner (e.g. `audit` + `search-indexer` + `workflow-trigger` + `eca` for incidents; `audit` + `relay-control-plane` for Relay; `audit` alone for custom fields) |
| `emission_status` | `emitted` (218) / `registered_not_yet_emitted` (212) / `proposed` (125) |
| `gate` | Proposed entries only: `"awaiting domain state-machine approval"` |
| `canonical_event` | Only on 5 entries (§2.5) |
| `notes` | Only on 137 entries (drops/canonical notes, wired/not-wired reasons, supersession) |

Example entry (first entry in the file, `itsm.approval.approved`):

```json
{
  "event": "itsm.approval.approved",
  "owner": "ITSM approvals",
  "aggregate": "approval",
  "topic": "molecule.itsm.approvals.v1",
  "partition_key": "approval_id",
  "schema_id": "itsm.approval.approved/v1",
  "trigger": "Registered baseline event (Steps 2-14); trigger is the domain operation named in docs/itsm/MOLECULE_ITSM_EVENT_CATALOGUE.md.",
  "payload_allowlist": ["action", "approvalId", "approvers", "... (81 fields total in this entry)"],
  "classification": "restricted",
  "retention_class": "90-day approval/security (RECOMMENDATION — not approved policy)",
  "local_only": false,
  "exportable": true,
  "consumer_use_cases": ["audit", "workflow-trigger"],
  "emission_status": "registered_not_yet_emitted"
}
```

**How `scripts/generate-event-catalogue.py` builds it** (exit non-zero on any
count mismatch):

- **Inputs:** (1) the proposal text at the absolute path
  `/home/hatch/workspace/kafka-expansion-proposal.txt` (outside the repo — Tables
  2–21 parsed by regex; the script fails without it, so it is not re-runnable
  from the repo alone); (2) the registry, parsed out of `migrations.rs` by
  splitting on the `MIGRATION_V17_SQL` / `V18` / `V19` / `V20` raw-string blocks
  (baseline = everything else); (3) the allow-lists parsed out of `events.rs`;
  (4) hand-maintained tables in the script itself: `WIRED` (9 §4 events),
  `WIRED_V18` (43), `WIRED_V19` (13), `WIRED_V20` (1), `V18_TRIGGERS` /
  `V19_TRIGGERS` / `V20_TRIGGERS`, `V18_NOTES` / `V19_NOTES`, `CANONICAL`,
  `PARTITION_KEY`, `CONSUMERS`, and the §5 generic allow-list.
- **Emission-status derivation:** baseline events are `emitted` iff the event name
  appears as a string literal in `rust/src` (non-test code) or as a referenced
  `*_EVENT_*` / `CHG_EVENT_*` const — a heuristic, not a runtime fact. v18/v19/v20
  use the explicit `WIRED_V*` sets instead, because every `RELAY_*` / `CHECKS_*`
  const definition is itself a string literal and the scan would mark all of them
  emitted. The 9 wired §4 events are listed in `WIRED`.
- **Count assertions enforced by the script (STALE, W11):** §4 = 185, §5 = 153, baseline = 168,
  v17 = 181, v18 = 58, v19 = 16, v20 = 1, §5→v18 flips = 28, `WIRED_V18` = 43,
  `WIRED_V19` = 13, `WIRED_V20` = 1, total entries = 549, unique names = 549.
  These predate migrations v25/v26 (430 registry / 555 catalogue); the script
  will fail its own assertion if re-run. Recorded in W11, not fixed (docs-only).
- **Outputs (as generated pre-Phase-2):** `rust/event_catalogue.json` (now 555 entries);
  `/tmp/migration_v17_inserts.sql` (181 INSERT lines); `/tmp/checklist-new-rows.md`;
  `/tmp/proposed-rows.md`; `/tmp/catalogue-stats.json` (counts). The `/tmp` outputs
  are ephemeral by-products, not repo artifacts.
- **Where it lives:** the script is `scripts/generate-event-catalogue.py` in the
  repo; the generated file is committed at `rust/event_catalogue.json` (1,098,176
  bytes at HEAD) and `include_str!`-ed by the `kafka.rs` test — it is not read by
  production code paths, only by that test.

### 3.4 Kafka configuration — `kafka_config` table and API

```sql
CREATE TABLE IF NOT EXISTS kafka_config (
    id TEXT PRIMARY KEY,
    broker TEXT NOT NULL,
    tls INTEGER NOT NULL DEFAULT 0,
    sasl_mechanism TEXT NOT NULL DEFAULT 'none',
    sasl_username TEXT NOT NULL DEFAULT '',
    password_secret_ref TEXT,
    updated_by TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
```

- `events.kafka.configure` (`events:manage`): stores one row with `id = 'default'`.
  Validates: `broker` must be `host:port` (no URL scheme; port 1–65535);
  `saslMechanism` must be `none` / `plain` / `scram-sha-256` / `scram-sha-512`;
  `saslUsername` is required when a mechanism is set; `password` /
  `passwordValue` params are refused outright — only `passwordSecretRef` (a secret
  *reference*, never a value) is stored. Returns the status (§3.2).
- `events.kafka.status` (`events:read`): `{state, configured, broker, tls,
  saslMechanism, saslUsername, passwordSecretRef, note}` when configured;
  `{state: "not-configured", configured: false, note}` when not.
- A broker row existing is what makes the dispatcher create `kafka` deliveries
  (`consumers_for()` adds `kafka` only when `kafka_config` is non-empty). With no
  row, no `kafka` delivery rows exist at all.

### 3.5 Outbox, deliveries, DLQ — tables and dispatcher

**`itsm_outbox`** (created in the Step 2 migration, extended by v7 and v17):

```sql
CREATE TABLE IF NOT EXISTS itsm_outbox (
    event_id TEXT PRIMARY KEY,
    event_type TEXT NOT NULL,
    event_version INTEGER NOT NULL DEFAULT 1,
    occurred_at TEXT NOT NULL,
    producer TEXT NOT NULL DEFAULT 'molecule-engine',
    entity_type TEXT NOT NULL,
    entity_id TEXT NOT NULL,
    aggregate_id TEXT NOT NULL,
    actor_json TEXT NOT NULL DEFAULT '{}',
    correlation_id TEXT,
    causation_id TEXT,
    aggregate_sequence INTEGER NOT NULL,
    payload_json TEXT NOT NULL DEFAULT '{}',
    status TEXT NOT NULL DEFAULT 'pending',
    attempts INTEGER NOT NULL DEFAULT 0,
    next_attempt_at TEXT,
    created_at TEXT NOT NULL,
    dispatched_at TEXT,
    last_error TEXT,
    trace_id TEXT,               -- v17, nullable, no backfill
    idempotency_key TEXT,       -- v17, nullable, no backfill
    data_classification TEXT    -- v17, nullable, no backfill
);
-- indexes: (status, created_at), (entity_id, aggregate_sequence);
-- v7 adds: source TEXT NOT NULL DEFAULT 'molecule', workspace TEXT NOT NULL
--   DEFAULT 'default', schema_id TEXT NOT NULL DEFAULT '' (backfilled in place
--   as <event_type>/v<event_version>).
```

Outbox `status` values: `pending`, `dispatched`, `failed`, `dead_letter`.
`refresh_outbox_status()` derives the row status from its deliveries: any
`dead_letter` delivery → `dead_letter`; else any `failed`/`pending` delivery
after a sweep → `failed` (or stays `pending` if never swept); else `dispatched`
with `dispatched_at` set. `attempts` increments on every sweep touch.

**`event_deliveries`** (per-consumer delivery tracking, v7) — there is **no
separate DLQ table**: "dead-letter" is a *status value* in this table and in
`itsm_outbox`:

```sql
CREATE TABLE IF NOT EXISTS event_deliveries (
    event_id TEXT NOT NULL,
    consumer TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending',
    attempts INTEGER NOT NULL DEFAULT 0,
    next_attempt_at TEXT,
    last_error TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (event_id, consumer)
);
-- index: (status, next_attempt_at)
```

Delivery `status` values: `pending`, `dispatched`, `failed`, `dead_letter`.
`events.dlq.list` is a JOIN of `event_deliveries` (status `dead_letter`) with
`itsm_outbox` (for `event_type`), returning `{eventId, consumer, status,
attempts, lastError, createdAt, eventType}`.

**Consumers** (`consumers_for()`): always `eca`, `local-sweep`, `workflow`,
`search-indexer`, `intel`; plus `kafka` only when a broker is configured.
`local-sweep` is bookkeeping — its delivery always succeeds and it emits no
events. Delivery rows are created per event per consumer by `ensure_deliveries()`
(INSERT OR IGNORE, `pending`).

**Dispatcher** (`itsm.outbox.dispatch` → `dispatch_events()`): single-threaded
sweep, creation order (`ORDER BY created_at ASC`), one delivery attempt per
consumer per event, `limit` default 100 (clamp 1–1000), optional single-consumer
filter. Per-consumer behaviour in `process_delivery()`: `eca` → `run_eca_rules`
(§4); `workflow` → `workflow::apply_event`; `local-sweep` → always Ok;
`search-indexer` → `search::apply_event` (retryable vs terminal errors);
`intel` → `itsm_step9::apply_event` (retryable vs terminal); `kafka` →
`topic_for()` (missing topic = terminal) then `NoopProducer.publish` (always
`NoClient` = retryable). Unknown consumer = terminal.

**Retry / backoff / DLQ:** `MAX_DELIVERY_ATTEMPTS = 10`; exponential backoff
with deterministic per-(event, attempt) jitter, `BACKOFF_CAP_SECS = 60`
(1 s, 2 s, 4 s, … capped at 60 s, + 0–2 s jitter); a delivery that exhausts
attempts, or a terminal error, sets the delivery to `dead_letter`. Retryable
failures set `failed` with `next_attempt_at`. Rule-action failures are recorded
in `eca_rule_runs`, not as delivery failures (a failed notification must not
re-fire the rule on retry). `itsm.outbox.retry` and `itsm.outbox.discard` both
require a `reason` and are audited; retry requeues `failed`/`dead_letter` rows
to `pending`; discard moves the event to `dead_letter` with a note.
**No retention/purge code exists** for the outbox or DLQ in `events.rs` — the
Architecture §5.6 defaults (30-day outbox, 90-day DLQ) are proposals, not
implemented behaviour.

---

## 4. ECA (event-condition-action) rules

The in-engine ECA rules engine (`rust/src/events.rs`, `run_eca_rules()` and the
`events.rules.*` IPC methods) evaluates rules **on dispatch, for the `eca`
consumer — never inline in the domain transaction**. Service identity for rule
actions is `system:eca`.

### 4.1 Rule shape

Stored in `eca_rules` (v7), versioned in `eca_rule_versions`, runs recorded in
`eca_rule_runs`:

```sql
CREATE TABLE IF NOT EXISTS eca_rules (
    id TEXT PRIMARY KEY, name TEXT NOT NULL, version INTEGER NOT NULL DEFAULT 1,
    trigger_event_type TEXT NOT NULL,
    condition_json TEXT NOT NULL DEFAULT '{}',
    actions_json TEXT NOT NULL DEFAULT '[]',
    enabled INTEGER NOT NULL DEFAULT 1,
    created_by TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS eca_rule_versions (
    id TEXT PRIMARY KEY, rule_id TEXT NOT NULL, version INTEGER NOT NULL,
    condition_json TEXT NOT NULL DEFAULT '{}',
    actions_json TEXT NOT NULL DEFAULT '[]',
    created_by TEXT NOT NULL, created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS eca_rule_runs (
    id TEXT PRIMARY KEY, rule_id TEXT NOT NULL, rule_version INTEGER NOT NULL,
    triggering_event_id TEXT NOT NULL, correlation_id TEXT,
    condition_result INTEGER NOT NULL DEFAULT 0,
    actions_json TEXT NOT NULL DEFAULT '[]',   -- action *outcomes*, not the actions
    duration_ms INTEGER NOT NULL DEFAULT 0, created_at TEXT NOT NULL
);
```

JSON shape returned by the API (`eca_rule_json`): `{id, name, version,
triggerEventType, condition, actions, enabled, createdBy, createdAt,
updatedAt}`; `events.rules.get` adds `recentRuns` (latest 10 runs, newest
first, each `{id, ruleId, ruleVersion, triggeringEventId, correlationId,
conditionResult, actions, durationMs, createdAt}`).

**How rules reference event types:** a rule names exactly one
`trigger_event_type`. At create/update time `validate_trigger_registered()`
requires that type to have a v1 row in `event_schemas` — an ECA rule (like a
workflow trigger) cannot subscribe to a proposed §5 type or any unregistered
type. At dispatch, `run_eca_rules` loads only enabled rules whose
`trigger_event_type` equals the delivered event's type, ordered by `id`.
`events.rules.test` dry-runs a stored rule (or an inline rule) against a stored
event and returns `{ruleId, eventId, matched, actionsWouldFire, note}` without
executing anything or writing a run row. Updating a rule bumps `version` and
retains the old version in `eca_rule_versions` first; creating a rule writes
version 1 to both tables. Rule ids are caller-supplied (1–128 chars) or
auto-generated `rule-<uuid>`; `name` defaults to the id; `enabled` defaults to
true. Create/update/enable/disable are audited (`events.rules.*`).

### 4.2 Trigger / condition language

Conditions are evaluated by `eval_condition()` against the **full envelope**
(via `resolve_field()` dot-path lookup over the envelope JSON, so `payload.*`,
`event_type`, `entity.*`, `actor.*`, `aggregate_sequence`, `occurred_at`,
`correlation_id` are all addressable). Shapes:

- `{all: [<condition>, …]}` — every sub-condition must match (empty `all` matches everything — this is how the seed rules express "always").
- `{any: [<condition>, …]}` — any sub-condition matches.
- `{not: <condition>}` — negation.
- Leaf `{field, op, value?}` — `field` must start with `payload.` or be one of
  `event_type`, `entity.type`, `entity.id`, `entity.aggregate_id`, `actor.id`,
  `actor.type`, `aggregate_sequence`, `occurred_at`, `correlation_id`; anything
  else is refused at save time.
- Operators: `==`, `!=`, `<`, `<=`, `>`, `>=` (numbers compared numerically,
  strings lexicographically), `in` (requires a `value` array), `contains`
  (substring for strings, membership for arrays), `exists` (optional boolean
  `value`, default true).
- **Time-window / correlation conditions are explicitly refused** with
  `UnsupportedCapability` at save time (`validate_condition` /
  `condition_uses_time_window`): keys `window`, `within`, `timeWindow`,
  `countWithin`, `correlation`, op `within`, or fields starting `window.` /
  `correlation.` — e.g. "N events of type T within W" cannot be expressed. This
  is a later shared-phase capability, never a silent partial evaluation.
- A bare `{}` condition passed to `validate_condition` fails the leaf check
  ("needs a 'field'"); in practice rules carry `{all: []}` or a leaf, and
  `create_rule` defaults a missing condition to `{}` which then goes through the
  same validation.

### 4.3 Action shapes

Actions are a JSON array; at least one is required (`validate_actions`).
Exactly three action types exist in this phase; anything else is refused at
save time ("only sla.evaluate, notification.send, and workflow.start"):

| Action `type` | Required fields | What `execute_action` does |
|---|---|---|
| `sla.evaluate` | (none) | Evaluates SLA on the triggering record — only for `entity_type` `incident` or `request`, otherwise the action fails with a recorded outcome. Runs as `system:eca` via `eca_session_ctx()` (roles `eca`, permission `itsm.sla:read` only, `mfa_verified: true`). Emits its own events with `causation_id` = triggering event. |
| `notification.send` | `to`: non-empty array of recipient references — `payload.*` paths or literal ids | Resolves recipients from the triggering event (`payload.assignmentGroup` → type `assignment-group`, `payload.managerId` → `manager`, `payload.linkedRecordIds` → `record`, anything else → `user`; array values expand). For each recipient it emits `itsm.notification.sent` with payload `{recipientType, recipientId, subjectRef, triggerEventType, triggerEventId}`, actor `system:eca`, `causation_id` = triggering event. `subjectRef` defaults to the triggering event type. Empty recipient resolution fails the action. **No notification is actually delivered** — the action only emits the event; there is no notification sink/service (OPEN-10). |
| `workflow.start` | `definitionId`: non-empty string | Calls `workflow::start_from_eca` (§4.5). The definition is validated at fire time: unknown or disabled definition → refused with a recorded outcome, never silently skipped. |

Action failures do **not** fail the `eca` delivery: each action returns
`(ok, detail)`; outcomes are recorded as `{type, ok, detail}` in the run row's
`actions_json`, and the delivery succeeds. Only infrastructure (DB) failures
fail the delivery (retryable).

### 4.4 Loop guards and the `system:workflow` trigger rules

- **Max chain depth 5** (`MAX_CHAIN_DEPTH = 5`): `run_eca_rules` computes the
  causation chain (the event, then each `causation_id` hop, bounded at 20 hops
  so a corrupt chain cannot loop the reader) and fires no rule at all if the
  chain is longer than 5.
- **Same-rule guard:** a rule never fires on an event whose causation chain
  already contains a run of the same rule (`rule_already_in_chain`, checking
  `eca_rule_runs` for the rule id over the chain's event ids).
- **Service identity:** every rule action runs as `system:eca`
  (`ECA_ACTOR_ID = "system:eca"`, actor `{type: "service", id: "system:eca",
  roles: ["eca"]}`). It is a service identity, not a user or a role: no session,
  no password/TOTP, fixed minimal permissions (the code grants the ECA session
  context only `itsm.sla:read`; notification emission needs no separate permission
  in code — the ECA note's proposed `itsm.notification:send` permission, OPEN-10,
  was never created). Actions are separate engine domain operations; a rule
  creates an approval *request* at most and never executes a change on its own
  authority.
- **`system:workflow`** (`WORKFLOW_ACTOR_ID = "system:workflow"`,
  `rust/src/workflow.rs`) is the *workflow engine's* service identity, distinct
  from `system:eca`. A workflow instance is started from an ECA rule via the
  `workflow.start` action, or directly from an outbox event via the `workflow`
  consumer (`workflow::apply_event`, matching `workflow_definitions.trigger_json`).
  Its fixed permission set is `WORKFLOW_PERMISSIONS = ["itsm.change:read",
  "itsm.change:write", "itsm.sla:read"]` — it does **not** hold
  `itsm.change:execute`, `itsm.change:approve`, `itsm.change:verify`, any `aaa.*`
  write, or any secret permission; execution runs under a human delegation, never
  under this identity's own authority.
- **Workflow NEVER list** (`NEVER_ACTION_TYPES`, enforced at definition-save time
  *and* at step-dispatch time; a denied attempt is audited as
  `workflow.never-list.denied`): `itsm.change.approve`,
  `itsm.change.decideApproval`, `itsm.approval.decide`, `itsm.change.verify`,
  `itsm.change.recordExecution`, `itsm.change.execute`, `aaa.secrets.read`,
  `aaa.secrets.rotate`, `secret.read`, `secret:reference:read`,
  `secret:reference:manage` (plus further entries in `workflow.rs` — the full
  list was not reproduced here). `system:workflow` must never approve a change
  it may execute, verify its own execution, read secrets, or write AAA objects.
- **`start_from_eca` rules** (`workflow.rs`): the action's `definitionId` must
  exist and be enabled (else refused); `guard_chain()` must pass; the instance
  input is `{triggerEventType, entityType, entityId, aggregateId, viaEcaRule: true}`;
  a duplicate trigger returns the existing instance id instead of a second
  instance; on success the instance is advanced (`advance_instance`). The
  workflow's own events are emitted with actor `system:workflow` (via `system:eca`
  for the ECA-launched case, per the emission checklist) and `causation_id` =
  triggering event.
- **Workflow triggers** (Step 14, `workflow_definitions.trigger_json`):
  `{eventType, condition}` using the same condition language as ECA
  (`validate_condition` / `eval_condition` shared). The 9 seed definitions
  (migration v16) subscribe to: `itsm.change.approved`, `itsm.change.created`,
  `itsm.change.approval_requested`, `itsm.change.scheduled`,
  `itsm.cmdb.reconciliation_completed`, `molecule.network.server_group_changed`,
  `itsm.change.verification_failed`, `itsm.sla.breached`,
  `itsm.cmdb.ci_conflict_detected`. One seed (`wf-emergency-change`) adds a
  condition `{field: "payload.changeType", op: "==", value: "emergency"}`.
  Workflow steps may use action types `sla.evaluate`, `notification.send`,
  `itsm.change.requestApproval`, `itsm.change.schedule`,
  `itsm.change.checkConflicts`, `itsm.change.startPrecheck`,
  `itsm.change.completePrecheck`, `automation.render`, `relay.job.submit`,
  `wait.signal`, `wait.timer`, `wait.window`, `human.task` — each maps to exactly
  one existing engine operation, never a back door.

### 4.5 The 4 seed ECA rules (migration v7, all enabled, created by `system`)

| id / name | Trigger | Condition | Actions |
|---|---|---|---|
| `itsm.sla.evaluate-on-incident-created` | `itsm.incident.created` | `{"all":[]}` (always) | `[{type: "sla.evaluate"}]` |
| `itsm.sla.breach-notify` | `itsm.sla.breached` | `{"all":[]}` (always) | `[{type: "notification.send", to: ["payload.assignmentGroup", "payload.managerId"], subjectRef: "sla-breach"}]` |
| `itsm.change.approved-reminder` | `itsm.change.approved` | `{field: "payload.scheduledStart", op: "exists", value: false}` | `[{type: "notification.send", to: ["payload.requesterId"], subjectRef: "change-approved-no-window"}]` |
| `itsm.knowledge.published-notify` | `itsm.knowledge.published` | `{"all":[]}` (always) | `[{type: "notification.send", to: ["payload.authorId", "payload.linkedRecordIds"], subjectRef: "knowledge-published"}]` |

---

## 5. Consumer contract — what a consumer must implement

The contract doc (`MOLECULE_ITSM_CONSUMER_CONTRACT.md`, Step 5, 2026-12-01) is
a design note; §7 records what exists in code. The table below states each
requirement and whether the code enforces it, implements it, or leaves it to
the consumer.

| Requirement (contract §) | What the code does |
|---|---|
| Subscribe by event type + version; never parse topic names for semantics (§1) | Code: topics are a transport grouping (`topic_for`); local consumers match on `event_type` (ECA rules, workflow triggers). No version-based subscription exists — everything is v1 and consumers receive the envelope as built. |
| Dedupe on `event_id`; re-delivery is a no-op (§2) | Code: replay reuses `event_id`s; the dispatcher does not dedupe for the consumer — each local consumer must implement its own dedupe. The search indexer does (version-aware apply); the workflow engine does (UNIQUE trigger backstop); ECA does not dedupe beyond the chain guard. External consumers: entirely their own responsibility. |
| Apply state transitions, never blind increments (§2) | Consumer's responsibility; not enforced by the dispatcher. |
| Per-aggregate order via `aggregate_sequence`; on a gap, pause that aggregate, never apply out of order (§3) | Code: the dispatcher sweep preserves creation order and Kafka keys by `aggregate_id`, but **no gap detection exists in the dispatcher or in any local consumer found** — the pause-on-gap rule is a consumer obligation the code does not implement or check. The workflow consumer comment claims delivery pauses on a gap "per the consumer contract" (`events.rs` consumer comment) — no such pause logic was found in `events.rs` or `workflow.rs` in the sources read. See Discrepancy D7. |
| Consumer groups: one group per logical consumer, group IDs versioned (`molecule-sync-v1` pattern) (§3) | Not applicable in code — no Kafka consumer exists; no group id is defined anywhere in `kafka.rs`/`events.rs`. |
| Deletes win over earlier upserts; tombstones honoured (§3) | Search indexer: applies deletes and ignores out-of-order deletes (per §7.4). Other consumers: their own responsibility. |
| Bounded retry, exponential backoff + jitter, 60 s cap, max 10 attempts, then DLQ; terminal errors dead-letter immediately (§3.2) | Code: exactly this, in the dispatcher (§3.5). Note the contract's "or 24 h, whichever first" and the `429`/`Retry-After` rule are **[UNRESOLVED]** in the doc and **not** implemented — the dispatcher has no `Retry-After` handling and no 24 h bound. |
| DLQ inspectable, replayable, discardable only with a reason, audited; 90-day retention proposed (§3.2) | Code: `events.dlq.list`, `itsm.outbox.retry`/`discard`/`replay`, all reason-gated and audited where applicable. No retention/purge code (§3.5). |
| Never store secret values; redaction fail-closed (§4) | Code: emission-time allow-list + secret scan (§1.5) is the enforcement point. Consumers are not independently checked. |
| Fetch record text via an authorized engine call, never from the payload (§1, §5.2) | Code: payloads carry no free text by construction (§1.5); the search indexer re-fetches the authoritative record on every event. |
| ES indexer (§5.1): subscribe to incident/change/problem/request/CMDB/SLA/approval/integration+sync/network/security families | Code (Step 6, FTS5 — not ES): `search-indexer` consumer in `search.rs`, with the §7.4 registration record. The ES provider is a stub reporting `not-configured` until Step 11. The doc's claim that `molecule.security.user_deleted` does not exist is now **wrong**: v15 registers it (see Discrepancy D8). |
| Laya suggestion consumer (§5.2): subscribe to `itsm.incident.created` only; one suggestion set per triggering `event_id`; never auto-merge; local-only inference | Code: `intel` consumer (`itsm_step9::apply_event`) exists in the dispatcher; the Laya specifics (subscription scope, suggestion dedupe, model-card allow-list) live in Step 9 code, not in `events.rs` — not verified here. |
| ECA rules engine (§7.1): subscribes to rule trigger types; actions as separate domain ops under `system:eca`; loop guard + depth 5; time-window conditions refused | Code: exactly as §4. |
| Kafka transport (§7.3): forwards the whole stream unchanged, original `event_id`, key = aggregate ID, in `aggregate_sequence` order; publish failure keeps the event `pending` | Code: the `kafka` consumer arm does this *except* nothing is ever published — `NoopProducer` always fails (§3.2). The "publish in sequence order" holds only via the sweep order; there is no per-aggregate publish sequencing beyond it. Health `configured-no-client` matches the doc. |
| Consumer registration record (§8): name, topics/event_types (no `*`), idempotency, ordering, delivery (at-least-once only), retry, DLQ, permissions, redaction — stored, versioned, auditable, gated on `events:manage` | **Not implemented as a runtime operation.** Consumers are compiled in (`consumers_for()` is a hard-coded list) and register at startup — the doc's own §8 [OPEN] (runtime vs build-time registration) is unresolved, and the code took the build-time side. No registration table, API, or audit trail for consumers exists. |
| Replay (§6): explicit, authorized, audited, reason required, rate-limited (batch 100), same `event_id`s, must not bypass chain-depth guards | Code: `itsm.outbox.replay` (batch cap 100); reason/audit behaviour is in the replay handler (not fully read here — see §6). ECA loop/depth guards apply on replayed events because replay goes through normal dispatch. |

---

## Discrepancies

Code (HEAD `3675af7`) vs the four existing docs. "Doc" means the doc as committed
at HEAD; several docs carry stale "NOT IMPLEMENTED" headers with later amendments.

**D1 — Catalogue doc §18 is two steps stale (counts).** The amendment header
and §18 say: registry 349, 156 emitted / 193 not yet emitted, 17 topics,
catalogue 502 entries (349 + 153), "registry total 168 → 349". At HEAD the true
figures are registry **430** (349 + 58 v18 + 16 v19 + 1 v20 + 5 v25 + 1 v26), **218 emitted / 212
not yet emitted**, **20 topics**, catalogue **555 entries** (430 + 125 proposed,
§5 now 125 not 153 after the 28 v18 flips). The §18.4 table (baseline 147/21,
new §4 9/172) is likewise pre-v18. The machine-checkable sources (registry,
catalogue JSON, `kafka.rs` test, generator) all agree on the new figures; only
the prose doc lags.

**D2 — Architecture doc header is stale, and §1 baseline is false at HEAD.**
The header still says "RESEARCH AND DOCUMENTATION ONLY — NOT IMPLEMENTED …
Nothing in it describes behaviour that exists today", and §1 says "No event
outbox exists yet, no search, no ML … There is no `itsm_*` table, no outbox
table, no dispatcher, no Kafka/Elasticsearch dependency". All of that was true
when written; at HEAD the outbox, dispatcher, registry, ECA engine, search
indexer, and Kafka config surface all exist in code. The ECA design note and
the Consumer Contract carry the same stale "NOT IMPLEMENTED / DESIGN NOTE ONLY"
headers (the Consumer Contract §7 already records Step 5/6 implementation, so
its header contradicts its own body). The Catalogue doc header has the same
problem, partially corrected by its 2026-12-02 amendment — which is itself now
stale per D1.

**D3 — "rdkafka 0.39.0 conditional approval" — CORRECTED: the approval
exists.** The first draft of this file claimed no conditional approval
exists in the sources, having checked only the four event-system docs and
the Kafka evaluation doc (which recommends rdkafka as "proposed, NOT
decided"; Architecture §6 lists the client choice as [UNRESOLVED],
OPEN-13). That claim was wrong. `docs/itsm/MOLECULE_ITSM_OPEN_DECISIONS.md:1475`
(decisions table, row 5) records the approval: "Kafka client `rdkafka 0.39.0`
approved **conditionally** on dependency, licensing, compatibility, security
and build verification — RESOLVED — APPROVED DIRECTION, CONDITIONAL
(conditions not yet verified; no crate added; implementation NOT authorized)".
What is still true: no crate is added, no producer code is built
("Kafka producer is NOT built (OPEN-13 stands); no broker, no rdkafka, no
producer code"), and `rust/Cargo.toml` has an empty `kafka = []` feature
with no rdkafka dependency. The approval covers the direction only; it does
not authorise implementation.

**D4 — `topic_for()` doc comment promises a fallback the code does not have.**
The comment above `topic_for()` says "Unknown families fall back to the
incidents topic only when the event type starts with `itsm.`". The code has no
fallback arm: the final `else` returns `None` for every unmatched type,
including unmatched `itsm.*` types (in practice only `itsm.asset.*`). The
dispatcher then treats that as a terminal Kafka-delivery failure, not a routing
to the incidents topic.

**D5 — The read envelope has four fields the Architecture §4 proposal lacks.**
`outbox_envelope()` adds `status`, `attempts`, `dispatched_at`, `last_error`
(outbox bookkeeping) and the v17 fields `trace_id`, `idempotency_key`,
`data_classification` (nullable). Architecture §4's illustrative envelope has
none of these, and states "`dispatched_at` lives in outbox bookkeeping, not in
the envelope — consumers must not confuse the two" — the code puts it in the
envelope. Conversely the proposal's `recorded_at` field does not exist as an
envelope field (the catalogue §18.3 maps it to the `created_at` column, which
is not returned by `outbox_envelope()` either).

**D6 — `aggregate_sequence` is keyed on `entity_id`, not `aggregate_id`.**
Architecture §4 and Consumer Contract §§1/3 state the sequence is per aggregate,
gapless from 1, assigned in the domain transaction. The SQL assigns
`MAX(aggregate_sequence)+1 … WHERE entity_id = ?1`. The two coincide only
because every emitter passes the same value for both. A future emitter passing
different values would silently produce per-entity, not per-aggregate, sequences.

**D7 — Gap-pause and `Retry-After` are contract, not code.** The Consumer
Contract (§3, §3.2) requires consumers to pause an aggregate on a sequence gap
and the dispatcher to honour `429`/`Retry-After`; Architecture §5.3/§5.6 propose
the same plus a 24 h retry bound and 30/90-day retention. No gap detection, no
`Retry-After` handling, no 24 h bound, and no retention/purge code was found in
`events.rs`/`kafka.rs`. The `events.rs` comment claiming workflow delivery
"pauses on a gap per the consumer contract" has no corresponding logic in the
sources read. The 10-attempt / 60 s-cap / DLQ mechanics *are* implemented.

**D8 — Consumer Contract §5.1's user-deletion gap is closed, and its §10.2
divergence is resolved.** The contract says there is "no
`molecule.security.user_deleted` event, because no `users.delete` method exists"
— migration v15 now registers `molecule.security.user_deleted` (along with
`password_reset`, `mfa_reset`, `security_event_acknowledged`). Whether a
`users.delete` method exists was not verified here. Separately, §10.2 records
three `topic_for` vs Catalogue §11 divergences (sync→integrations,
catalog→CMDB, notification→`None`); all three were resolved by the 2026-12-02
expansion, which gave sync, catalog, and notifications their own topics — the
contract's "one of the two must change before the producer ships" is satisfied
on the `topic_for` side. The Catalogue doc §18.2 says the splits moved "6
already-registered events" (4 sync + 2 catalog); the `kafka.rs` comment says
"4 sync + 2 catalog already-registered events change topic" — consistent.

**D9 — Envelope `event_id` is UUID v4, not v7.** Architecture §4 recommends
UUID v7 for `event_id`; the emitter mints `evt_` + `crypto::new_uuid()`
(UUID v4 — `uuid` crate with feature `v4`). Ordering therefore comes only from
`aggregate_sequence` / `created_at`, not from the id.

**D10 — Catalogue payload tables vs engine allow-lists are not the same list.**
The Catalogue doc §§3–10 propose payload fields including free-text fields
(e.g. `itsm.incident.comment_added` proposes a `body`; §3 incident `created`
proposes `description`) that the engine allow-list deliberately excludes
(§1.5). The catalogue *JSON* allow-lists are derived from the engine lists,
so the JSON and the doc tables disagree wherever the doc proposes a forbidden
field. The doc's §15 conformance tables are prose; the JSON is the
machine-checkable contract.

**D11 — Minor count/wording mismatches in code comments.** (a) The `kafka.rs`
comment says the 2026-12-02 expansion moved "4 sync + 2 catalog" events; the
Catalogue doc §18.2 says the same — consistent — but the expansion actually
registered 181 new types while moving 6, and the comment's "11 topics -> 17;
zero registered events are unmapped" was true then and is now superseded by 20
topics. (b) The generator docstring still describes the catalogue as built from
"registered baseline (168)" etc. — accurate, but its `Outputs` line ("549
entries: 424 registered + 125 proposed") is the only place the current totals
are stated in prose inside the script. (c) `allowed_fields()` contains duplicate
entries (`assignmentGroup` ×2 in INCIDENT, `discoverySource` ×2 in CMDB_CATALOG,
`reachable`/`authOk`/`versionOk` ×2 in INTEGRATION) — harmless (membership test)
but the slices are not deduped in code; the generator dedupes when building the
catalogue.

---

## Not documented

- **Per-event payload field tables for all 430 types.** The full declared-field
  set per type is computable (`allowed_fields()` family + `COMMON_KEYS`, or the
  catalogue JSON's `payload_allowlist`), but reproducing 430 tables in this
  document would duplicate the JSON. The family lists and the derivation rule
  are in §1.5; the authoritative per-type lists are `rust/event_catalogue.json`
  and `events.schema.get`'s `fields` output.
- **The `compatibility` free-text values per type.** Each registry row carries a
  provenance note (e.g. `catalogue §15`, `Step 2 addition`); the full 430-row
  mapping was not reproduced — it is readable directly from `migrations.rs`.
- **Individual `notes` / `trigger` strings for all 555 catalogue entries.**
  Summarised by family and mechanism in §3.3; the full text is in the JSON and
  in the generator's `V18_TRIGGERS` / `V19_TRIGGERS` / `V20_TRIGGERS` tables.
- **Whether a `users.delete` method exists** (relevant to D8): the Consumer
  Contract asserts it does not; only the event registration was verified here.
- **`itsm.outbox.replay` full semantics** (filters, rate limiting, audit record):
  the batch cap (100) and same-`event_id` rule are documented; the handler's
  filter parameters and audit call were not read in full.
- **`events.rules.*` permission details for retry/discard/replay:** the table in
  §1.6 marks these "`events:manage` (see §6)" because the exact `require_*` call
  in each handler was not re-read; `outbox.dispatch` is confirmed as
  `events:manage` **or** `itsm.incident:write` and the others are manage-gated
  per the Consumer Contract, but the precise permission expression per method
  was not verified line-by-line.
- **Laya / intel consumer internals** (`itsm_step9::apply_event`, Step 9/10):
  the dispatcher arm and the contract requirements are documented; the consumer's
  own subscription scope, dedupe, and model-card behaviour live outside the
  assigned sources and were not verified.
- **Search-indexer internals** (`search.rs`, Step 6): only the registration
  record and contract points from the Consumer Contract §7.4 are repeated here;
  the indexer's own event handling was not re-read.
- **Inbound / adapter events:** the envelope's `source` field anticipates
  external platforms (`servicenow`, …) and the catalogue lists adapter-only
  events (e.g. `itsm.change.imported`, "adapter only; not emitted in Step 5"),
  but no inbound emission path or adapter event producer exists in the assigned
  sources, so no inbound envelope shape could be documented from code.
- **Kafka topic configuration** (partitions, replication factor, retention,
  compaction, ACLs, TLS/SASL broker settings beyond the `kafka_config` row):
  nothing exists in code; the catalogue's retention classes are recommendations
  only. Any such values would have to come from a future producer decision
  (OPEN-13), not from this repo state.
- **The proposal document itself** (`kafka-expansion-proposal.txt`, Tables 2–21):
  it lives outside the repo at `/home/hatch/workspace/kafka-expansion-proposal.txt`
  and is an input to the generator, not a repo source; its table contents are
  summarised via the generator's assertions, not reproduced here.

> Vault amendment (2026-12-07, issue #36 Phase 1): event registry
> **436** (430 + 6 in migration v29: `molecule.security.secret_used`,
> `secret_bind`, `secret_unbind`, `secret_revoked`,
> `vault_kek_rotated`, `vault_degraded`), catalogue **561** entries
> (555 + 6), emitted 224 (218 + 6). Counts above are the W11/v28
> baseline; this amendment supersedes them.
