# Molecule ITSM — Architecture Decision Records: 2026-12-01 Open Decisions Resolution

**Date:** 2026-12-01
**Source:** user record "Molecule — Open Decisions Resolution" (2026-12-01).
**Project state at the time:** Steps 6, 7 and 8 completed; Step 9
(Intelligence Foundation) in progress.

**Status discipline (applies to every ADR below).** Each ADR records a
decision whose status is **Accepted — direction only**. "Accepted"
here means the *direction* is approved; it does **not** mean the
decision is implemented, and it does **not** authorize implementation,
dependency installation, schema changes, migrations, source
modification, or scaffolding — each of those needs separate approval.
Conditional approvals stay conditional until their conditions are
verified and recorded. Where an ADR confirms something already
implemented, the implementation status is stated explicitly; where it
approves something new, the implementation status is "NOT YET
IMPLEMENTED" and the entry says so.

Related records: `MOLECULE_ITSM_OPEN_DECISIONS.md` ("Decision
resolution (2026-12-01)"), `MOLECULE_ITSM_PERMISSION_MATRIX.md`
(§§2, 3.1, 3.5, 3.7, 3.9, 5, 7.6, 7.7), `MOLECULE_ITSM_EVENT_CATALOGUE.md`
(§§11, 13, 16), `MOLECULE_ITSM_IMPLEMENTATION_ROADMAP.md` (§0.1),
`MOLECULE_ITSM_TEST_STRATEGY.md` (§8).

---

## ADR-2026-12-01-01 — Approver roles receive `itsm.incident:read`

- **Status:** Accepted — direction only. **NOT YET IMPLEMENTED.**
- **Context:** Since Step 2, an Approver deciding a change created
  from an incident could not open the linked incident (permission
  matrix OPEN-8). Approvers could decide changes, requests, and
  knowledge-publish approvals they could read, but not the incidents
  behind them.
- **Decision:** Approver roles receive `itsm.incident:read` for
  relevant incident context. Approvers must be able to inspect
  relevant incidents, changes, and approval context.
- **Consequences:** The grant must be added to the built-in Approver
  role (engine `BUILTIN_ROLES` seeding) under separate approval; the
  incident list/detail UI must show incidents to Approvers; search
  results for Approvers must include readable incidents (permission
  matrix §3.10). Until implemented, Approvers remain incident-blind
  and the UI must keep showing the honest permission-denied state.
- **Conditions:** none. **Verification:** Test Strategy §8.3
  (Approver incident read).

## ADR-2026-12-01-02 — Event permission boundaries: `events:manage`, `events:replay`, `events:admin`

- **Status:** Accepted — direction only. `events:read` and
  `events:manage` are **IMPLEMENTED** (Step 5); `events:replay`
  and `events:admin` are **NOT YET IMPLEMENTED**.
- **Context:** Step 5 introduced `events:manage` (Admin-only) for
  DLQ retry/discard/replay, consumer registration, ECA rule
  administration, and Kafka configuration. The choice of
  `events:manage` over `integration:admin` / `service:admin`
  (permission matrix OPEN-9) left open whether replay and
  destructive capabilities deserve their own permissions.
- **Decision:** Adopt dedicated `events:manage` (confirmed).
  Replay and destructive capabilities must not be implicitly
  granted by it. `events:replay` is a separate permission **if
  implemented**. `events:admin` exists only **if justified by a
  distinct boundary**.
- **Consequences:** Event configuration management stays separate
  from replay and destructive actions. The existing
  `itsm.outbox.replay` method gates on `events:manage` as
  implemented; re-gating it to `events:replay` needs separate
  approval and verification. `events:admin` must not be created
  speculatively.
- **Conditions:** none. **Verification:** Test Strategy §8.3
  (event permission boundaries).

## ADR-2026-12-01-03 — SLA historical evaluation context is immutable

- **Status:** Accepted — direction only. **NOT YET IMPLEMENTED.**
- **Context:** SLA policies and calendars can be edited after
  evaluations exist. Nothing in Steps 2–5 prevented an evaluation
  instance from being silently recalculated from a modified policy,
  which would rewrite history (breach verdicts, due dates) after
  the fact.
- **Decision:** The historical evaluation context must remain
  immutable. For every SLA evaluation instance, preserve: original
  SLA policy identity/version, original calculation inputs, start
  timestamp, original breach target, calendar version/reference,
  timezone context, initial evaluation context. Existing SLA
  instances must not be silently recalculated from modified policy
  definitions. Corrections must be auditable.
- **Consequences:** Evaluation instances must snapshot (or
  reference immutably) the policy/calendar version and inputs they
  were computed from; a policy edit must not rewrite existing
  instances; any correction to historical context needs an audit
  row with actor, reason, and before/after. This constrains the
  Step 4 SLA update paths (`updatePolicy` / `updateCalendar`),
  which currently refuse creation-only fields — the immutability
  design must be settled before those fields become editable (the
  SLA immutable-fields open item).
- **Conditions:** none. **Verification:** Test Strategy §8.3
  (SLA historical immutability).

## ADR-2026-12-01-04 — Helix AR-JWT lifecycle implemented in-engine

- **Status:** Accepted — direction only. **NOT YET IMPLEMENTED.**
- **Context:** Step 8 left Helix AR-JWT login + refresh unbuilt
  (permission matrix OPEN-8-1): the token is operator-obtained
  (POST `/api/jwt/login`, 1 h default lifetime) and stored as an
  engine secret. Simplified REST v2 (RSSO OAuth) is not in v1.
- **Decision:** The Helix AR-JWT lifecycle (login, refresh before
  expiry, failure handling) must be implemented in-engine.
  Operator-supplied tokens are a temporary workaround, not the
  design.
- **Consequences:** In-engine login is a credential-flow change:
  it needs the token lifecycle (acquire, store as engine secret,
  refresh, expiry handling) inside the engine, with failures
  surfaced honestly (expired token refused, refresh failure
  reported, never silently retried with a stale token). It does not
  change the Helix 26.2 first-profile decision (S-06, conditional
  on the user's estate) or the tenant-test requirement.
- **Conditions:** none beyond the existing S-06 conditional.
  **Verification:** Test Strategy §8.3 (Helix AR-JWT lifecycle);
  tenant test still required before any interoperability claim.

## ADR-2026-12-01-05 — Kafka client: `rdkafka 0.39.0` (conditional)

- **Status:** Accepted — direction only, **CONDITIONAL. NOT YET
  IMPLEMENTED.** No crate has been added; the Kafka producer
  remains trait-only (`NoopProducer`) and honestly
  `not-configured`.
- **Context:** Step 5 evaluated Kafka clients
  (`MOLECULE_ITSM_KAFKA_EVALUATION.md`) and recommended
  `rdkafka 0.39.0` behind the `kafka` feature flag (permission
  matrix OPEN-13). The recommendation was never a decision until
  this record.
- **Decision:** `rdkafka 0.39.0` is approved, conditionally on
  dependency, licensing, compatibility, security, and build
  verification.
- **Consequences:** None until the conditions are verified and
  recorded. The conditions gate the `Cargo.toml` addition itself:
  the crate must not be added, and the producer must not be wired
  to a real client, before verification. The Kafka producer
  additionally requires canonical topic mapping reconciliation
  (including `itsm.sync.*` / `itsm.catalog.*`) before it ships.
- **Conditions (all must be verified and recorded):** dependency
  (crate exists at the pinned version, transitive deps reviewed);
  licensing (compatible with the project's MIT/Apache-2.0 tree);
  compatibility (broker versions in scope, SASL/TLS support);
  security (no known unpatched vulnerability at the pinned
  version); build verification (clean build in the sandbox and on
  the target host). **Verification:** the conditions themselves,
  plus Test Strategy §8.2 (Kafka retry exhaustion wall-clock).

## ADR-2026-12-01-06 — TLS-capable HTTP client: `ureq` + `rustls` (conditional)

- **Status:** Accepted — direction only, **CONDITIONAL. NOT YET
  IMPLEMENTED.** No crate has been added; `https:` remains refused
  and real (non-loopback) platform connections cannot work yet.
- **Context:** Steps 7–8 left OPEN-7-1 open: no TLS client crate,
  so adapters can only reach loopback over plaintext HTTP. Real
  platform connections need a TLS-capable HTTP client.
- **Decision:** The TLS-capable HTTP client direction is `ureq` +
  `rustls`, approved conditionally on dependency verification.
  HTTPS must use proper certificate validation (standard CA
  validation per D-14; no TLS pinning, no validation bypass).
- **Consequences:** None until dependency verification is done and
  recorded. The crate must not be added before verification. Once
  added, `https:` URLs to configured platform instances become
  possible; plaintext HTTP stays loopback-only (D-18).
- **Conditions:** dependency verification (crate availability at
  the pinned version, transitive deps, licensing, security, build).
  **Verification:** the conditions themselves; adapter connection
  tests against tenant endpoints remain tenant-gated (Test
  Strategy §8.1).

## ADR-2026-12-01-07 — `chrono-tz` for IANA timezone-aware scheduling

- **Status:** Accepted — direction only. **NOT YET IMPLEMENTED.**
  No crate has been added.
- **Context:** Step 4 SLA calendars carry a fixed UTC offset plus
  an explicit admin-supplied `dstTransitions` list; without
  transitions a calendar is honestly fixed-offset. The choice
  between that model and IANA zone names was left open pending a
  crate decision (`chrono-tz` was not in the approved crate set).
- **Decision:** Approve `chrono-tz` for IANA timezone-aware
  scheduling, calendars, and SLA calculations.
- **Consequences:** Calendars may take IANA zone names; DST
  arithmetic becomes zone-correct without hand-supplied transition
  lists. The fixed-offset + explicit-transitions model remains the
  behaviour until implementation under separate approval. Adding
  the crate is itself part of the implementation and is NOT
  authorized by this record; dependency verification (per the
  roadmap's cross-cutting rules) applies.
- **Conditions:** dependency verification before the crate is
  added. **Verification:** Test Strategy §8.3 (chrono-tz DST
  boundary case).

---

## Decisions confirmed by this record (already implemented, no new ADR needed)

- **Companion grants confirmed:** `itsm.change:read`,
  `itsm.approval:decide`, `itsm.request:read`,
  `itsm.knowledge:read` — implemented in Steps 3–4, confirmed not
  rolled back. (Permission matrix §2.)
- **`change:approve` vs `itsm.change:approve` distinct** —
  implemented in Step 3, confirmed. AAA and ITSM approval
  permissions remain separate. (Permission matrix OPEN-6.)
- **Step 7 permission split** — implemented in Step 7, confirmed:
  `integration:admin` for connection tests and OpenAPI
  import/configuration administration; `itsm.sync:manage` for
  synchronization operational management. (Permission matrix §3.9.)
- **SoD R2 scope** — implemented in Step 3 and confirmed:
  approver/executor separation for high/critical risk only, not a
  blanket rule for all changes. (Separation-of-duties note.)
- **Notification topic** — `molecule.itsm.notifications.v1` is
  named as approved direction (ADR scope: the topic is part of
  ADR-2026-12-01-02's event-surface decision; the producer is NOT
  built). (Event catalogue §§11, 16.)

## Standing gates (restated, unchanged)

- Laya production wiring requires a second approval after
  prototype evaluation.
- Elasticsearch Model B requires licence sign-off and OpenSearch
  evaluation before it ships.
- Kafka producer requires canonical topic mapping reconciliation.
- Dependencies must be verified before implementation.
