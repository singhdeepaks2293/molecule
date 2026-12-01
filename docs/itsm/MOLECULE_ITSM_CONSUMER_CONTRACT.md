# Molecule ITSM — Consumer Contract (Step 5)

**Status: DESIGN NOTE ONLY — NOT IMPLEMENTED. This document is the
contract future consumers are built against. No consumer described
here exists in code today except where §7 says so. Nothing here
grants a permission, creates a topic, or starts a consumer.**

- **Date:** 2026-12-01
- **Step:** Step 5 (shared events), Track B — design note
- **Decides:** the consumer contract only. It does not decide the
  Kafka crate (see `MOLECULE_ITSM_KAFKA_EVALUATION.md`, OPEN-13),
  the dispatcher threading model (Architecture §11 item 1), or any
  consumer's implementation.
- **Governing sources:** `MOLECULE_ITSM_EVENT_DRIVEN_ARCHITECTURE.md`
  (§§2, 4, 5, 6, 9, 10), `MOLECULE_ITSM_EVENT_CATALOGUE.md` (§§2,
  10, 11, 13), `MOLECULE_ITSM_OPEN_DECISIONS.md` (S-10, S-11, S-19,
  S-20, D-09, D-10 + the 2026-12-01 Kafka/Laya/ES decision update),
  `MOLECULE_ELASTICSEARCH_INTEGRATION.md` (§§7.2–7.8),
  `MOLECULE_LAYA_COMPATIBILITY_AND_INTEGRATION_DOSSIER.md` (§§5, 13),
  `docs/phase-c-contract.md` (Step 2 outbox contract; Step 4 SLA /
  knowledge methods).
- **Legend:** **[VERIFIED]** checked against the repo or a governing
  doc. **[DECIDED]** user decision record 2026-12-01. **[PROPOSED]**
  this note's recommendation, not a decision. **[OPEN]** unresolved;
  do not implement until decided.

## 0. What a consumer is

A consumer is anything that reads events from the outbox/dispatcher
and does something with them. The transport's job ends at delivery
(Architecture §7); what a consumer does is its own, permission-checked,
audited domain operation. **Consumers never originate a trusted domain
fact** (Architecture §2.1): a consumer may react, index, suggest, or
forward — it may never write a domain row, change a state machine, or
approve anything except through an engine call with its own
authorization.

Every consumer, local or external, present or future, obeys §§1–6.
There are no exceptions for "internal" consumers: the ECA rules engine
is held to the same contract as the Elasticsearch indexer.

## 1. The envelope every consumer receives

One envelope for every domain event, local or Kafka (Architecture §4).
Consumers subscribe by **event type + version** and filter on the
envelope; they do not parse topic names for semantics (a topic is a
transport grouping — Catalogue §11 — not a type system).

Fields a consumer may rely on (all **[VERIFIED]** against
Architecture §4):

| Field | Consumer's use |
|---|---|
| `event_id` | **Idempotency key** (§2). Globally unique; never regenerated on retry |
| `event_type` | Subscription + routing (`<domain>.<aggregate>.<past-tense verb>`) |
| `event_version` | Schema version of *this event type*; consumers ignore unknown fields (forward compatibility) and must handle the version they subscribed to |
| `occurred_at` | Commit time (RFC 3339 UTC). Never confused with dispatch time |
| `producer` / `source` | `molecule-engine` / `molecule` for local events; external platform name for inbound normalized events |
| `workspace` | Scope; `default` today (single workspace) |
| `entity.type` / `entity.id` / `aggregate_id` | The aggregate the event belongs to; `aggregate_id` is the Kafka key and the ordering unit (§3) |
| `actor` | Who caused the fact (user / service identity). Permissions *at emission time* are NOT embedded — the audit log is the record of what was permitted when |
| `correlation_id` | End-to-end trace across events (one business operation) |
| `causation_id` | `event_id` of the event that directly caused this one, if any. The loop-detection and chain-depth mechanism (ECA note §§2–3) reads this field |
| `aggregate_sequence` | Monotonic per aggregate from 1, gapless by construction (§3) |
| `payload` | Event-type-specific, versioned. **Ids, states, codes, reasons only — never free-text bodies, never secrets** (Step 2 contract: description / comment bodies / resolution notes are fetched via an authorized `get`, never carried in the payload). Payload size soft cap 256 KiB (Architecture §4) |
| `metadata.schema_id` | `<event_type>/v<event_version>`; the schema-registry/local-store question is unresolved (Architecture §11 item 3) — consumers must not assume a registry exists |

**Payload rule, restated because consumers keep getting it wrong:**
if a consumer needs record text (a description, a comment body, a
resolution note), it fetches it through an authorized engine call
with its own authorization — it does not find it in the event. This
is what makes the Laya contract in §5.2 workable without ever
putting raw record text in the stream.

## 2. Idempotency — delivery is at-least-once

- **Delivery semantics: at-least-once, always.** A crash between
  dispatch and consumer ack redelivers. Exactly-once end-to-end is
  **not** promised (Architecture §2.4). A consumer that cannot
  tolerate a duplicate is not a consumer — it is a bug.
- **Dedupe key: `event_id`.** Every consumer persists the set of
  processed `event_id`s (or a natural key derived from
  `entity.id + aggregate_sequence`, which is equivalent because
  `aggregate_sequence` is gapless per aggregate — Architecture §5.2).
  Re-delivery of a processed `event_id` is a no-op, acknowledged
  without re-applying any effect.
- **State transitions, not increments.** Consumers apply effects as
  state-machine moves (re-applying the same transition is a no-op),
  never as blind increments or appends that double-count on
  redelivery. A consumer that counts events must count distinct
  `event_id`s.
- **Replay reuses `event_id`s.** A replay re-emits the *same*
  `event_id`s, never mints new IDs for old facts (§6) — so
  idempotent consumers dedupe replayed events naturally.

## 3. Ordering — per aggregate, never global

- **Order unit: one aggregate** (one incident, one change, one CI).
  A consumer processes events for one aggregate in
  `aggregate_sequence` order. Cross-aggregate order is **not**
  guaranteed; causal order across aggregates travels via
  `correlation_id` / `causation_id` only (Architecture §2.8).
- **Gap rule: pause that aggregate, never apply out of order.**
  On a gap in `aggregate_sequence`, the consumer pauses processing
  for that aggregate (buffers, alerts after a threshold) rather
  than applying later events out of order (Architecture §5.2). A
  gap can only mean a lost/undelivered event, never a race in
  assignment — sequence numbers are assigned inside the same SQLite
  transaction as the domain write (Architecture §4).
- **Kafka ordering follows from the key.** Topics are keyed by
  aggregate ID (Catalogue §11), which preserves per-aggregate order
  within a partition. A consumer must never key by `event_id`
  (destroys ordering) or leave the key null (random partition
  assignment). Consumer groups: one group per logical consumer, group
  IDs versioned with the consumer (`molecule-sync-v1` pattern —
  Architecture §6), so a breaking consumer change starts a fresh
  group deliberately, not accidentally.
- **Deletes win over earlier upserts.** A `*.deleted` tombstone (or
  an outbox `delete` row) must win over any earlier upsert for the
  same record even if redelivered out of order — apply per-record
  in sequence order, or carry the record version and refuse an
  upsert older than the latest applied version/delete (ES doc §7.6;
  same rule applies to every consumer that holds derived state).

### 3.1 Lag and alerting

Consumer lag is a first-class metric (Architecture §5.2, §9):
`oldest pending event age` and `pending count` per consumer,
surfaced in health/status and logs. Proposed defaults (Architecture
§5.6 — **[UNRESOLVED]** numbers, to be confirmed): warn at 5 min /
1,000 pending; critical at 30 min / 10,000 pending. "Alert" initially
means a visible health state + audit/security event — Molecule has no
paging integration yet.

### 3.2 Retry, dead-letter, and the failure taxonomy

- **Bounded retry with backoff:** exponential backoff with full
  jitter, capped (Architecture §5.3: e.g. 1 s … 60 s cap, max ~10
  attempts or 24 h, whichever first — exact numbers **[UNRESOLVED]**,
  configurable per consumer). `429` / `Retry-After` responses are
  honoured: the next attempt is no earlier than the header demands.
- **Retryable vs. terminal:** transient network / rate-limit /
  broker-unavailable → retry; validation / unsupported capability /
  permanently rejected payload → dead-letter immediately, no retry
  storm. The distinction is by typed error, not by string matching
  (Architecture §5.3).
- **Dead-letter:** after retries exhaust (or on a terminal error)
  the event moves to `dead_letter` status with the last error,
  attempt count, and payload preserved — still no secrets (if a
  payload ever contained one, that is a separate security incident,
  not a DLQ feature). DLQ is inspectable, replayable, and
  discardable only with a reason, recorded in the audit log
  (Architecture §5.4). DLQ operations gate on `events:manage`
  (Permission Matrix, Step 5 section). DLQ retention: 90 days
  proposed (Architecture §5.6), aligned with the audit retention
  pattern. DLQ entries never auto-delete silently.
- **A failed consumer action never silently vanishes** — it retries
  per this section or dead-letters (Architecture §7.2 rule 5).

## 4. Redaction — what consumers may and may not hold

The envelope rule (Architecture §2.6) binds every consumer: **no
tokens, passwords, shared secrets, TOTP secrets, recovery codes, API
keys, or DEK material in any event payload, log line, or dead-letter
record.** Secret *references* (IDs, names, rotation timestamps) are
permissible; values never are. Enforcement is at emission time via a
payload allow-list per event type (Architecture §8). Consumers must
not assume the stream is clean — they must also not *store* anything
the stream should not have carried:

| Consumer | May store | Must never store |
|---|---|---|
| All consumers | `event_id`, `event_type`, `aggregate_sequence`, entity ids, states, codes, timestamps, correlation/causation ids | Secret values of any kind; credentials; tokens; passwords; keys; TOTP/recovery material |
| Elasticsearch indexer (§5.1) | Only fields on the reviewed, versioned **allow-list field mapping** for the record type (S-19). Index carries authorization metadata for query-time filtering (defence in depth, not the guarantee — ES doc §7.4) | Anything not on the mapping; secret values, tokens, passwords, private keys, TOTP seeds, recovery codes, session tokens, credential material pasted into any record. Redaction is fail-closed: if it fails, the document is **not indexed** (S-19) |
| Laya suggestion consumer (§5.2) | Only **redacted, explicitly approved, labelled** data (S-20): the features named on the use case's model card, nothing else | Secrets/tokens/passwords/keys in any dataset (a dataset containing a secret is a data incident: quarantine, delete affected copies, audit it — S-20); raw audit payloads; unredacted personal data |
| ECA rules engine (§7.1) | Rule definitions, rule-run records (rule id/version, triggering event, condition result, action outcomes, duration) | Secrets in conditions or actions; credentials in notification content (Architecture §7.3) |
| Kafka transport (§7.3) | Nothing beyond the envelope itself (it forwards; it does not persist consumer state beyond delivery bookkeeping) | Anything — it forwards the envelope unchanged and logs `event_id`/outcome only, never payloads (Architecture §9) |

**Personal data:** event payloads may contain personal data
(requester names, emails in ITSM records). Retention, export, and
deletion follow the same policy as the underlying records; deleting
a record should tombstone its events (a `*.deleted` event + payload
redaction on replay — Architecture §8, **[UNRESOLVED]** detail, to
be decided with the data-retention track). A consumer that caches
personal data must honour the tombstone.

## 5. Future consumers (do not exist yet — contract only)

### 5.1 Elasticsearch indexer (Steps 6/11)

**Purpose:** keep the search index fresh from the event stream
(event-driven indexing — **DECIDED** 2026-12-01, S-19 update).
The ES provider is optional; FTS5 is the default. ES is never on the
write path's critical path and never on the auth path (ES doc §7.3):
any code path that *requires* ES to return before a core flow
completes is a bug.

**Subscribed event types (by family/topic, Catalogue §11):**

| Topic | Events | What the indexer does with them |
|---|---|---|
| `molecule.itsm.incidents.v1` | §3: `itsm.incident.*` (created/updated/assigned/status_changed/resolved/closed/reopened/deleted, …) | Upsert/delete the incident document |
| `molecule.itsm.changes.v1` | §4: `itsm.change.*` | Upsert/delete the change document |
| `molecule.itsm.problems.v1` | §5: `itsm.problem.*` | Upsert/delete the problem document |
| `molecule.itsm.requests.v1` | §6: `itsm.request.*`, `itsm.task.*` | Upsert/delete request/task documents |
| `molecule.itsm.cmdb.v1` | §7: `itsm.cmdb.ci.*`, `itsm.cmdb.relationship.*` | Upsert/delete CI documents (compacted topic — latest CI state is the replay artifact) |
| `molecule.itsm.sla.v1` | §8 SLA: `itsm.sla.*` | SLA state is searchable via the owning record; the indexer does not build standalone SLA documents unless a mapping review approves one |
| `molecule.itsm.approvals.v1` | §8 approvals: `itsm.approval.*` | Approval metadata (action/actor/record reference only — never payloads, per S-19 audit rule) |
| `molecule.itsm.integrations.v1` + `molecule.itsm.sync.v1` | §9 | Not indexed as searchable records in v1; sync/import events feed indexer health and reconciliation, not the index |
| `molecule.network.events.v1` | §10 network: `molecule.network.*` | Device/client documents (hostname, address, client name — S-19) |
| `molecule.security.events.v1` | §10 security: `molecule.security.*` | Audit metadata (action/actor/record reference only, never payloads — S-19); secret *metadata* only (name, description, references — never values) |

**Classes not yet subscribable — user gap CLOSED (Step 6,
2026-12-01, verified in code):** `molecule.security.user_created`
and `molecule.security.user_updated` **do** exist in the Step 5
schema registry and **are** emitted (`users_create` in
`rust/src/handlers.rs`); the FTS5 search-indexer subscribes to
them and indexes display name + username only. The gap note below
predated Step 5. What remains open: there is **no**
`molecule.security.user_deleted` event, because no `users.delete`
method exists — a deleted user leaves the index only via
reconcile/backfill, not via an event. **Client gap CLOSED too:**
`molecule.network.aaa_client_changed` exists and is emitted by
client add/update/disable/rotate, so clients index from events
(no sweep gap). **Alias closed:** `itsm.incident.sla_breached`
was marked SUPERSEDED by `itsm.sla.breached` in migration v8
(Step 6), closing the Step 5 registered-but-never-emitted alias.

**Step 6 implementation note (FTS5, not ES):** the §5.1 indexer is
implemented in Step 6 as the FTS5 provider (`rust/src/search.rs`,
consumer name `search-indexer` — see §7.4), not as an ES indexer.
It subscribes to the same families, re-fetches the authoritative
record on every event (never trusts the outbox payload), applies
only newer versions, deletes on `*.deleted` / soft-delete, and
dead-letters immediately on redaction failure. The ES provider is
a stub honestly reporting `not-configured` until Step 11; the D-10
fallback (ES primary when configured, FTS5 fallback with a visible
degraded notice, never serve stale ES results as current, both
indexes maintained while ES is configured) is documented above
and implemented when ES lands. The versioned allow-list mappings
are in `MOLECULE_ITSM_SEARCH_MAPPINGS_V1.md`.

**Idempotency:** ES document ids are deterministic
(`<entity-type>:<record-id>`, with the record version in the
document — ES doc §7.2), so redelivery is an idempotent overwrite.
The indexer applies outbox rows strictly in sequence order per
record and ignores (never resurrects) deletes that arrive out of
order (§3).

**Ordering:** per-aggregate `aggregate_sequence` (§3). A gap pauses
that aggregate's indexing; the index is allowed to be *behind*,
never *wrong*.

**Replay:** full rebuild truncates/recreates the ES indices and
replays the searchable corpus from SQLite (paged, batched,
resumable — ES doc §7.2). Replay re-emits the same `event_id`s (§2).
Reconciliation (periodic + on-demand) compares ES against SQLite
(count per entity type, checksum/sample of ids); orphaned ES
documents are deleted, missing documents re-indexed (ES doc §7.7).
Mapping changes mean a new versioned index + alias swap, never an
in-place mapping mutation (ES doc §7.7).

**Redaction:** §4 table. The indexer builds the ES document from an
explicit allow-listed field list, never by serialising a whole
record (ES doc §7.5). A redaction pass runs over indexed text for
known secret patterns; if in doubt, the field is excluded. New
module or new field = mapping review before indexing; never drift
(S-19 update).

**Delivery semantics:** at-least-once (§2). A single bad document
must not stall the whole outbox: log it, dead-letter the outbox
row(s) after N retries with the error attached, keep indexing
everything else (ES doc §7.3).

**Failure handling:** ES down at start → engine starts normally,
search falls back to FTS5 with a visible "search degraded —
Elasticsearch unavailable" notice; never serve stale ES results as
current (D-10, **DECIDED**). ES down mid-session → in-flight searches
fail over to FTS5; mutations keep working; outbox rows accumulate;
indexer retries in the background. ES slow → short timeout + circuit
breaker (consecutive failures → open the breaker, stop calling ES,
serve FTS5). ES disk full / index read-only → indexer stops, alerts,
keeps outbox rows pending. ES data lost → rebuild from SQLite; no
data loss, because ES held only derived data (ES doc §7.3).

**Permission-awareness:** the index carries authorization metadata
and queries are permission-aware, but the guarantee is
**source-record revalidation**: every hit is resolved against SQLite
by id, Molecule's own RBAC check runs on the authoritative record,
hits that fail revalidation are dropped silently from the result set
(and from the count, so existence cannot be probed), and the returned
payload is built from SQLite, not from the ES document (ES doc §7.4).
A stale or tampered ES document can never inject content into a
response. No ES-side authorisation decisions: ES roles/API keys are
coarse (index-level); the ES credential has the minimum index
privileges to do its job.

**What the indexer must never do:** write to SQLite authoritatively;
decide permissions; serve a search result from ES content; index a
field not on its mapping; block a core flow.

### 5.2 Laya suggestion consumer (Steps 9/10)

**Purpose:** similar-incident / duplicate-and-related suggestions —
read-only recommendations with shared evidence, never auto-merge
(S-14, **DECIDED**). The first use case is suggestions only; triage
classification is second; change-risk assessment is last and gated
(S-14). Production wiring needs a second explicit approval informed
by evaluation (S-14 / ML Evaluation doc §10) — this contract does
not grant it.

**Subscribed event types:** `itsm.incident.created` (primary trigger
— "new-incident events from the universal stream can trigger
suggestion generation automatically", Kafka/Laya/ES decision update).
`itsm.incident.updated` is **not** subscribed in v1: re-suggesting
on every edit multiplies inference cost for no decided benefit; if
a later use case needs it, the subscription is extended by a
contract amendment, not by silent widening. No other event type is
subscribed in v1. (Change/problem/request events are not Laya inputs
until their use cases are approved.)

**How it gets record text:** the event payload carries ids, states,
and codes only (§1) — it does **not** carry the incident's title or
description. The consumer fetches the text it needs through an
authorized engine call (`itsm.incident.get`) under its own service
authorization, exactly as a user would. It receives only the fields
its model card allow-lists (S-20 data minimisation), and only for
records its authorization permits it to read. If the fetch is
refused, the suggestion is skipped — never faked from the event.

**Data it may use:** only redacted, explicitly approved, labelled
Molecule data (S-20, **DECIDED**): three disjoint versioned datasets
per use case (train/calibration/held-out) with provenance; model-card
feature allow-list; synthetic data supplements, never replaces, real
held-out data. Production-data training requires explicit approval
naming the data class and purpose. `human_confirmed` findings become
labels only via explicit curation, never automatically. First
prototype uses a controlled sample dataset with no production secrets
or unredacted personal data; below the per-use-case minimum the
outcome is "insufficient data", not a trained model (S-20).

**Idempotency:** one suggestion set per triggering `event_id`. A
redelivered `itsm.incident.created` must not produce a second,
duplicate suggestion set, and must not re-run inference. Suggestions
are stored against the incident + triggering `event_id`, so a replay
of the same event is a no-op.

**Ordering:** suggestions are advisory and derived, so strict
per-aggregate ordering is not required for correctness — but the
consumer must still respect §3 for the *trigger*: a suggestion
generated from a superseded incident state must be labelled with
the `event_id` / `aggregate_sequence` it was generated from, so a
stale suggestion is never presented as current. If a newer event
for the same incident arrives, the older suggestion is marked stale,
not silently replaced.

**Replay:** replaying `itsm.incident.created` events must not
re-run inference (idempotency, above). A deliberate re-suggestion
run is a separate, authorized operation with a reason — not a
side effect of replay.

**Redaction:** §4 table. Local-only inference by default (D-08,
**DECIDED**); cloud requires explicit per-provider Admin opt-in +
visible indicator + per-call field exclusion, and no cloud provider
is approved at present — the allow-list starts empty. The consumer
never sends record content to any cloud provider. Laya runs bundled
Option A (direct Rust/ONNX, Python-free runtime), one resident
checkpoint, disabled by default (S-13).

**Delivery semantics:** at-least-once (§2). Inference failure is
**not** a domain failure: the incident was created successfully
whether or not a suggestion was produced. A failed suggestion run
retries per §3.2 or dead-letters; the incident, the outbox, and the
user are unaffected. Every Laya failure is treated as "Laya
unavailable" (S-13), never as a degraded incident.

**Failure handling:** model unavailable / checkpoint missing /
inference error → no suggestion, logged, health reports the Laya
provider degraded. The consumer must never block incident creation,
never invent a suggestion, and never present a low-confidence
suggestion as confident (calibration/abstention rules belong to the
Step 9 evaluation, not this contract).

**What the consumer must never do:** auto-merge duplicates; change
any record; train on production data without the S-20 approval;
send data to a cloud provider; present a suggestion without its
evidence and its triggering `event_id`.

## 6. Replay rules (all consumers)

- Replay is an explicit, authorized, audited operation: replay events
  for (aggregate | event type | time window | consumer) from the
  outbox or Kafka (subject to retention). Replay requires a **reason**
  and is **rate-limited** (bounded batch size — 100 events proposed,
  Architecture §5.6 — pause/resume supported). There is no "replay
  everything since the beginning" button without a confirmation +
  reason (Architecture §5.5).
- Replay re-emits the **same `event_id`s** (§2); it never mints new
  IDs for old facts. Idempotent consumers dedupe naturally.
- Replay beyond retention is honestly reported as unavailable, not
  silently partial (Architecture §5.5; Catalogue §11 retention is
  30/90 days proposed, **[UNRESOLVED]** — Catalogue §13 item 4).
- Replay is permission-gated on `events:manage` (Permission Matrix,
  Step 5 section).
- A replay that would re-trigger workflows (ECA rules) replays the
  *events*, and the rules engine applies its normal loop/depth
  guards (ECA note §§2–3) — replay must not become a way to bypass
  the max chain depth.

## 7. Local consumers (exist now or in Step 5)

### 7.1 ECA rules engine (workflow consumer)

The in-engine event-condition-action rules engine (S-11). It is a
local consumer of the outbox, not part of the transport. Full design:
`MOLECULE_ITSM_ECA_DESIGN_NOTE.md` (service identity `system:eca`,
max chain depth 5, condition language, the 4 seed rules). Contract
points that belong here:

- Subscribes to ITSM event types named by its rules (seed rules:
  `itsm.incident.created`, `itsm.sla.breached`,
  `itsm.change.approved`, `itsm.knowledge.published`).
- Each THEN action is a separate domain operation through the engine
  under the `system:eca` identity, emitting its own event with
  `causation_id` set to the triggering event (Architecture §7.2).
- Approval ≠ execution: a rule creates an approval *request* and
  stops; it never executes a high-risk change on its own authority.
- Loop guard + max chain depth 5 (ECA note §§2–3). A rule never fires
  on an event whose causation chain already contains a run of the
  same rule.
- Time-window / correlation conditions are **refused** with
  `UnsupportedCapability` in this phase (ECA note §4) — they belong
  to the later shared phase (S-11).

### 7.2 Local-sweep bookkeeping (outbox dispatcher)

The local dispatcher sweep (`itsm.outbox.dispatch`, Step 2 contract):
marks pending events dispatched (`dispatched_at` + `attempts`) and
retains outbox rows for replay by future consumers. Honesty note
carried from Step 2: in Step 2 no local consumers were registered,
so dispatch marked events dispatched to an empty consumer set. In
Step 5 the dispatcher gains a real consumer registry (§8); the sweep
marks an event dispatched only when every registered local consumer
has accepted it (or the event has dead-lettered for that consumer) —
it must not mark an event dispatched while a registered consumer has
not yet seen it. The sweep is bookkeeping, not a consumer with
opinions: it applies no transformations and emits no events of its
own.

### 7.3 Kafka transport (outbox → broker)

The optional Kafka producer (Kafka Evaluation note). It is a
consumer of the outbox in exactly the sense of this contract:

- Subscribes to **all** event types (it forwards the whole stream;
  filtering by topic happens by family, not by consumer choice).
  Topics per Catalogue §11; key = aggregate ID.
- Idempotency: the producer publishes the envelope unchanged,
  including its original `event_id`. It never regenerates IDs, never
  rewrites payloads, never drops fields.
- Ordering: per-aggregate order is preserved by the key (§3). The
  producer publishes in `aggregate_sequence` order per aggregate;
  a publish failure keeps the event `pending` (Architecture §6) —
  it never skips ahead to a later event for the same aggregate.
- Failure: broker down → local operation continues, outbox
  accumulates (bounded — Architecture §2.2, §5.4). Publish failures
  retry per §3.2; the domain transaction that already committed is
  never affected.
- Health: `not-configured` with detail `configured-no-client` while
  no client is approved/configured (Kafka Evaluation note §8).
  `not-implemented` is never used for the producer.
- The transport never filters by content, never redacts (emission
  already redacted — §4), and never decides what an event *means*.

### 7.4 Search indexer — FTS5 (`search-indexer`, Step 6)

The Step 6 implementation of §5.1 for the FTS5 provider
(`rust/src/search.rs`, migration v8). It is a registered local
consumer of the Step 5 dispatcher named `search-indexer`
(`consumers_for`, a `process_delivery` arm, `only_consumer`
validation in `outbox.dispatch`). Registration record (§8):

- `name`: `search-indexer` (compiled in; registers at startup —
  a build-time consumer, which is the Step 6 data point for the
  §8 [OPEN] on runtime vs build-time registration).
- `topics` / `event_types`: the §5.1 families — `itsm.incident.*`,
  `itsm.change.*`, `itsm.problem.*`, `itsm.request.*`,
  `itsm.cmdb.ci.*`, `itsm.cmdb.relationship.*`,
  `itsm.knowledge.*`, `molecule.security.user_created/updated`,
  `molecule.security.role_created/updated/deleted`,
  `molecule.security.secret_created/deleted`,
  `molecule.network.aaa_client_changed`. Audit rows have no events
  and are indexed by a sweep (documented deviation, §5.1 note).
- `idempotency`: `event_id` + version-aware apply — the indexer
  re-fetches the authoritative record on every event and applies
  only if its version is newer than the indexed version; deletes
  win over earlier upserts.
- `ordering`: per-aggregate (via the dispatcher's per-consumer
  delivery tracking).
- `delivery`: at-least-once, max 10 attempts, exponential backoff
  + jitter (60 s cap), DLQ.
- `dlq`: yes. Redaction failure is TERMINAL (dead-letter
  immediately, never index unredacted); database errors are
  retryable.
- `permissions`: system indexer identity — it acts under no user's
  session. Query-time permission-awareness is separate: every hit
  is re-fetched and revalidated against the *caller's* `:read`
  permission (§5.1), so the index never leaks across roles.
- `redaction`: versioned allow-list field mappings v1 + redaction
  pattern list v1 (`MOLECULE_ITSM_SEARCH_MAPPINGS_V1.md`).

Freshness: `search.query` performs a bounded synchronous catch-up
(pending search-consumer deliveries, cap 200/call; audit sweep,
cap 200; backfill batch, cap 500) and returns the remaining `lag`
in the response — staleness is always visible, never hidden.
`lag` counts outbox rows with no `dispatched` search-indexer
delivery.

## 8. Registration contract — how a consumer declares itself

A consumer joins the dispatcher registry by declaring, in one
registration record (stored, versioned, auditable — not code):

| Field | Meaning |
|---|---|
| `name` | Stable consumer name, e.g. `eca-rules`, `es-indexer`, `laya-suggestions`, `kafka-transport`, `outbox-sweep`. Versioned with the consumer (`<name>-v<n>`) so a breaking change re-registers deliberately |
| `topics` / `event_types` | The topics (Kafka) and/or event types (local) subscribed. `*` is not allowed: a consumer names what it reads, so a new event type is never silently consumed |
| `idempotency` | How it dedupes: `event_id` (required) + where it persists processed IDs |
| `ordering` | `per-aggregate` (required for stateful consumers) or `unordered` (only for consumers that hold no derived state and can prove it — e.g. a pure log sink). The dispatcher enforces the declared mode |
| `delivery` | `at-least-once` (the only mode offered). A consumer asking for exactly-once is refused at registration with an explanation |
| `retry` | Max attempts + backoff for this consumer (within the Architecture §5.3 bounds), or `default` |
| `dlq` | Whether its failures dead-letter (default: yes). A consumer that opts out must state where its failures go instead — "nowhere" is refused |
| `permissions` | The identity it acts under and the permissions that identity holds (e.g. `system:eca` + `itsm.sla:read` + notification emission; the ES indexer acts under the search provider's identity, never a user's session). A consumer with no identity is refused |
| `redaction` | The allow-list it stores under (§4). A consumer that cannot state its allow-list is refused |

Registration is an engine operation, gated on `events:manage`
(Permission Matrix, Step 5 section), audited, and reversible
(deregistration stops delivery for events arriving after the
deregistration; in-flight deliveries complete or dead-letter per
policy — they are not silently dropped).

**[OPEN]** Whether consumer registration is a runtime operation
(Admin registers a consumer through the API) or a build-time one
(consumers are compiled in and register at startup). Recommendation:
runtime registration for the registry record, build-time for the
consumer code — the dispatcher must not execute a consumer it has no
code for. Needs a Step 5 implementation decision (Track A).

## 9. What this contract does not decide

- The dispatcher threading model (Architecture §11 item 1).
- The Kafka crate (OPEN-13, Kafka Evaluation note).
- Schema registry vs. local schema store (Architecture §11 item 3).
- Exact retry/backoff/retention numbers (Architecture §5.6 table —
  all proposed, unresolved).
- Consumer-lag alerting thresholds and channel (Architecture §11
  item 6; §3.1 proposes 5 min / 30 min as health states, not paging).
- Whether outbox rows join the audit hash chain (Architecture §11
  item 4; recommendation: no).
- Event payload redaction / tombstoning on record deletion
  (Architecture §11 item 10).
- Metrics backend (Architecture §11 item 11; logs + health first).

## 10. Reconciliation notes — where this contract and other material differ

### 10.1 ES doc §7.2 vs. the universal event mandate

The Elasticsearch doc §7.2 sketches an indexer outbox with rows of
(source table, record id, record version, operation, sequence
number). That sketch predates the 2026-12-01 Kafka mandate
(universal envelope, every module emits). The **event envelope is
now the contract**: the indexer subscribes to events per §5.1 and
derives upsert/delete from event types; it does not get a second,
separate outbox. Where the ES doc's sketch and this contract differ,
this contract governs for Step 5+ work, and the ES doc should be
amended at Step 6 to say so. The underlying guarantees the sketch
wanted (same-transaction outbox write, at-least-once, idempotent
application, crash recovery from the oldest unapplied row) are all
preserved by the event outbox — they are restated here in §§2–3, 6.

### 10.2 Track A `topic_for` vs. Catalogue §11 (found 2026-12-01)

Track A's `topic_for` (`rust/src/kafka.rs`, uncommitted at the time
of this note) diverges from Catalogue §11 in three places:

| Event prefix | Catalogue §11 says | `topic_for` does |
|---|---|---|
| `itsm.sync.*` | Separate topic `molecule.itsm.sync.v1` | Maps to `molecule.itsm.integrations.v1` |
| `itsm.catalog.*` | No topic assigned | Maps to `molecule.itsm.cmdb.v1` |
| `itsm.notification.*` | No topic assigned | Returns `None` (no topic; dispatcher treats as terminal delivery failure, not a silent drop) |

The `None` for notification events is the honest behaviour (no topic
is guessed), and the catalog→CMDB mapping is defensible (catalog
items are CMDB-adjacent records), but both differ from the catalogue
as written, and the sync→integrations mapping collapses a topic the
catalogue lists separately. **One of the two must change before the
producer ships:** either the catalogue is amended to match
`topic_for`, or `topic_for` is amended to match the catalogue
(including a decision on whether `itsm.notification.*` events get a
topic at all — the ECA note's `itsm.notification.sent` event needs
somewhere to go if it is ever published to Kafka). This contract
does not pick the winner; it records the divergence so it is not
discovered at first-connect time. The §5.1 subscription table above
follows the catalogue; if the catalogue is amended, §5.1 follows it.
