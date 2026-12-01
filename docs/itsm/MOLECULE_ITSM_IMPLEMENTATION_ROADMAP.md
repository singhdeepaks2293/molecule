# Molecule ITSM — Implementation Roadmap

**Track G · Research and documentation only · 2026-12-01**

> Legend: **VERIFIED** = checked against the repo on 2026-12-01.
> **ASSUMPTION** = from the Track G brief (master spec §20); no spec
> text file exists in the repo. **RECOMMENDATION** = proposal.
> **UNRESOLVED** = needs a user decision. **No step below has begun.
> No step begins before the user approves the final architecture and
> implementation plan.** Steps are proposals, in the recommended
> sequence, with dependencies and entry/exit criteria. Durations are
> NOT estimated here — no basis exists for them yet; do not quote
> any date from this document as a commitment.

## 0. Where things stand (VERIFIED)

- Phases A–D DONE and verified: Electron app, real Rust AAA engine
  (Argon2id, TOTP, sessions, 13 permissions, hash-chained audit,
  AES-256-GCM secrets, SQLite WAL), Python SDK skeleton, 24 AAA
  screens, Phase D verification 2026-12-01 ~03:11 IST (12 defects
  fixed, 154 screenshots).
- NOT built: TACACS+/RADIUS protocol servers, vendor device
  adapters, packaging/installer, `users.delete`, per-user MFA
  enroll/reset, security-event acknowledge, password recovery,
  `auth.me`. PyO3 deferred pending approval.
- NOT built (ITSM scope): no event outbox, no search, no ML/Laya,
  no external adapter, no ITSM record of any kind.
- Hard project rules that bind every step: no dependency without
  user approval; no Postgres/Redis/Keycloak/Vault/Temporal/Docker
  as mandatory deps without separate approval; no second auth
  engine; renderer never touches DB/secrets; audit + architecture
  only until the user explicitly approves the final architecture
  and implementation plan — no code, no installs, no model
  downloads, no Elasticsearch install, no migrations, no DB
  changes, no repo modifications before that approval.

### 0.1 Status update (2026-12-01) — Steps 6–8 DONE, Step 9 in progress

- Steps 2–8 are DONE and verified (see README.md and
  `docs/phase-c-contract.md` for the per-step evidence). Step 9
  (Intelligence foundation) is in progress. The "NOT built" lines
  above are Step 1-era history; they are preserved, not rewritten.
- **2026-12-01 open-decisions resolution (approved direction
  ONLY):** the user approved 13 decisions as architectural
  direction — Approver `itsm.incident:read`; companion grants
  confirmed; `change:approve` vs `itsm.change:approve` distinct;
  Step 7 permission split; `rdkafka 0.39.0` (conditional);
  `ureq` + `rustls` (conditional, proper certificate validation);
  Helix AR-JWT in-engine; `molecule.itsm.notifications.v1` topic;
  dedicated `events:manage`; `chrono-tz`; governed knowledge
  publish approval; SLA historical immutability; restricted
  class-definition management. **None of these is authorized for
  implementation by that record** — each needs separate approval,
  and the conditional ones (rdkafka, ureq + rustls, chrono-tz)
  need their dependency/licensing/compatibility/security/build
  verification done and recorded first. Full record:
  `MOLECULE_ITSM_OPEN_DECISIONS.md` ("Decision resolution
  (2026-12-01)"), ADRs in
  `MOLECULE_ITSM_ADR_DECISION_RESOLUTION_2026-12-01.md`.
- **Kafka producer gate (unchanged, now explicit):** the producer
  requires canonical topic mapping reconciliation, including the
  `itsm.sync.*` / `itsm.catalog.*` reconciliation, before it ships.
- **Standing gates (unchanged):** Laya production wiring needs a
  second approval after prototype evaluation; Elasticsearch Model B
  requires licence sign-off + OpenSearch evaluation before it
  ships; dependencies must be verified before implementation.

## 1. Recommended sequence

| Step | Name | Depends on |
|---|---|---|
| 0 | Continuity audit | — (in progress by other tracks) |
| 1 | Architecture & research | 0 |
| 2 | Native ITSM foundation | 1 + architecture approval |
| 3 | Change management | 2 |
| 4 | Other native modules | 2 (3 for change-linked parts) |
| 5 | Shared events (outbox) | 2 |
| 6 | Search foundation (FTS5) | 2, 5 (events feed the index) |
| 7 | Adapter framework | 1, 5, 6 |
| 8 | External adapters (ordered 1–8) | 7 |
| 9 | Intelligence foundation | 1, 2, 6 |
| 10 | Laya prototype | 9 |
| 11 | Elasticsearch (optional) | 6, 9 |
| 12 | Advanced intelligence | 10, 11 (if ES adopted) |
| 13 | Hardening | 2–12 (runs last; findings feed back) |

Adapter order for Step 8 (ASSUMPTION from the brief — spec's
recommended order): **1 ServiceNow, 2 BMC Helix, 3 Jira Service
Management, 4 ManageEngine, 5 Ivanti, 6 Freshservice, 7 OpenText
SMAX, 8 SolarWinds.** Change the order only with documented
technical justification AND verified API research — never on
preference alone.

## 2. Steps in detail

### Step 0 — Continuity audit

- **Purpose:** correct the stale §1 baseline (which describes
  Phase A only) against the actual repo; inventory what exists,
  what is verified, and what is open.
- **Entry:** audit mandate (given). **Exit:** audit documents
  accepted; the corrected baseline (Phases A–D done) is the
  shared reference for Step 1.
- **Produces:** the 38 named docs under `docs/itsm/` (this track
  writes 6 of them).

### Step 1 — Architecture & research

- **Purpose:** final architecture + implementation plan; vendor
  API research for all 8 adapter platforms; Laya/ML research;
  search and events design.
- **Entry:** Step 0 accepted. **Exit:** user explicitly approves
  the final architecture and implementation plan. **Nothing in
  Steps 2–13 starts before this approval.**
- **Produces:** architecture doc, per-adapter API research notes
  (verified against vendor docs, not guessed), data-model design,
  permission design, decision log (the 22 open decisions resolved
  or explicitly deferred with owners).

### Step 2 — Native ITSM foundation

- **Scope:** incidents (+ requests intake), core record model,
  state machines, audit/outbox-ready writes, SLA definitions,
  ITSM dashboard, ITSM permissions (engine-enforced).
- **Entry:** Step 1 approved; open decisions D-01 (permissions),
  D-05 (separation of duties), D-06 (data model) resolved.
- **Exit:** incident lifecycle works end-to-end against the real
  engine; §19.6 steps 1–2, 13, 17–18 (incident portions) pass;
  Test Strategy §1 categories pass; no fake data; UI per the
  UI/UX spec.
- **Risks:** data-model choices made here constrain Steps 3–12;
  get D-06 right or pay for a migration later.

### Step 3 — Change management

- **Scope:** change records, approval workflow with revalidation,
  scheduling + conflict detection, dry-run/execution/verification
  evidence, rollback.
- **Entry:** Step 2 exit criteria met. **Exit:** §19.6 steps
  4–12 pass on the real engine; approval revocation/revalidation
  tested; execution never reports simulated success.
- **Risks:** execution semantics (what "execute" means without
  vendor adapters yet) must be defined honestly in Step 1.

### Step 4 — Other native modules

- **Scope:** problems, requests/catalog, CMDB (+ relationships),
  knowledge base, SLA breach handling.
- **Entry:** Step 2 done; change-linked parts need Step 3.
- **Exit:** §19.6 step 3 passes; CMDB integrity tests pass;
  knowledge + SLA tests pass.
- **Risks:** CMDB scope creep — the model must stay bounded
  (D-04).

### Step 5 — Shared events

- **Scope:** SQLite outbox (transactional with record writes),
  in-process delivery, consumer idempotency, dead-letter, replay
  (permission-gated, audited). Kafka is an *optional* transport
  evaluated here, not a default.
- **Entry:** Step 2 done (outbox attaches to record writes).
- **Exit:** Test Strategy §3 passes, including crash/restart and
  duplicate-delivery tests; local no-Kafka behaviour verified.
- **Risks:** outbox schema decisions constrain Steps 6–8; Kafka
  adoption is a separate approval (D-09).

### Step 6 — Search foundation

- **Scope:** SQLite FTS5 indexing fed by outbox events, global
  search UI, saved searches, permission-aware queries,
  sensitive-field exclusion, deletion propagation,
  reconciliation + rebuild controls.
- **Entry:** Steps 2 + 5 done. **Exit:** Test Strategy §4 (FTS5
  portions) passes; permission-filtering verified per role.
- **Risks:** index drift if events are missed — reconciliation
  is mandatory, not optional.

### Step 7 — Adapter framework

- **Scope:** provider registry, credential storage (engine secret
  store), per-provider health checks, field-mapping engine,
  sync-runner (bounded, idempotent, loop-safe), webhook receiver
  *only if approved* (default: polling/outbound-only), SSRF
  allowlist, rate-limit/backoff handling.
- **Entry:** Steps 1, 5, 6 done. **Exit:** framework passes
  Test Strategy §2 categories against a stub provider; generic
  REST/OpenAPI adapter works against a fixture API.
- **Risks:** framework assumptions that fit one provider and
  break the next — validate against at least two providers'
  real API shapes (from Step 1 research) before freezing.

### Step 8 — External adapters (in order 1–8)

- **Scope:** one adapter at a time, in the §1 order above, each
  with mapping, incremental sync, conflict handling, attachments,
  and fixture tests; live tests only with explicit credentials
  on a non-production tenant.
- **Entry:** Step 7 done; per-adapter API research verified.
- **Exit (per adapter):** Test Strategy §2 matrix passes for
  that adapter; §19.6 steps 14–15 pass for that adapter;
  provider health shown only when verified.
- **Risks:** provider API drift/deprecation; each adapter needs
  a named owner for deprecation fixtures. Order changes need
  documented justification + verified research.

### Step 9 — Intelligence foundation

- **Scope:** recommendation data model (provenance, record
  version, confidence), human-review queue UI, correction
  capture, evaluation harness + held-out sets per use case,
  provider abstraction (local-first; cloud opt-in design).
- **Entry:** Steps 1, 2, 6 done. **Exit:** recommendations can
  be issued, reviewed, accepted/rejected/corrected, and audited
  with a stub provider; no recommendation path can mutate a
  record, grant a permission, or approve anything (tested).
- **Risks:** building the harness before any model exists is
  deliberate — it prevents untestable intelligence later.

### Step 10 — Laya prototype

- **Scope:** first real Laya/ML use case(s) (which use case is
  D-11), local inference first, schema-validated outputs,
  abstention behaviour, stale-version revalidation.
- **Entry:** Step 9 done; model/provenance decisions resolved.
- **Exit:** Test Strategy §5 passes for the prototype use case;
  held-out evaluation reported with false-positive rate.
- **Risks:** model quality is unknown until evaluation; the
  prototype must be allowed to *fail evaluation* and be cut.

### Step 11 — Elasticsearch (optional)

- **Scope:** only if approved: ES as an optional search backend
  alongside FTS5, with secure credentials/transport, index
  isolation, fallback behaviour when ES is down, and migration
  path from FTS5.
- **Entry:** Steps 6 + 9 done; explicit user approval for ES.
- **Gate (2026-12-01, unchanged):** ES Model B (one-command local)
  requires licence sign-off + OpenSearch evaluation before it
  ships. Model A (operator-managed external) remains supported.
  No ES work starts before the gate is cleared.
- **Exit:** Test Strategy §4 (ES portions) passes; ES-down
  behaviour verified; no secrets in the ES index.
- **Risks:** operational burden (a second datastore in a
  local-first product) — the "optional" must stay real; FTS5
  must keep working with ES absent.

### Step 12 — Advanced intelligence

- **Scope:** additional use cases, cross-record reasoning,
  evaluation-driven tuning, model rollback, per-use-case
  thresholds.
- **Entry:** Step 10 evaluated; Step 11 if ES adopted.
- **Exit:** each new use case passes Test Strategy §5 with its
  own held-out evaluation; rollback tested.
- **Risks:** scope creep into "AI does everything" — every new
  capability re-passes the §9 security rules (no execution
  authority, no approval bypass).

### Step 13 — Hardening

- **Scope:** full threat-model re-check, leak audit (extended
  32-check pattern), log-redaction adversarial tests, lockout/
  expiry wall-clock verification if feasible, performance
  smoke, accessibility pass, packaging decision revisited,
  documentation + retention/deletion verification.
- **Entry:** Steps 2–12 exit criteria met (or explicitly
  deferred items logged).
- **Exit:** all Test Strategy categories pass or are listed as
  explicitly not-verified with reasons; residual risks updated
  in the Security doc; release readiness stated honestly.
- **Risks:** hardening finds architectural issues late — mitigate
  by running the security checklist at each step's exit, not
  only here.

### Step 14 — Workflow engine foundation (DONE 2026-12-02, engine only)

- **Scope:** migration v16 (5 workflow tables, 20
  `molecule.workflow.*` event types, grants, 9 seed
  definitions); synchronous `WorkflowEngine` trait, 15
  `workflow.*` methods, 3 permissions; outbox consumer
  `"workflow"` (idempotent start, per-aggregate ordering);
  `system:workflow` identity with an enforced NEVER list;
  delegated execution (DECIDED W2) with fail-closed
  dispatch-time validation; ECA action `workflow.start`;
  restart recovery (stale leases → `state-check`, never blind
  re-execute); compensation; `relay.job.submit` refuses
  honestly (`RELAY_NOT_IMPLEMENTED`) — no real Relay, no
  simulated success in production (simulated relay is
  `#[cfg(test)]` only). No UI (Step 15), no new crate, no
  listener, no Python. Design doc:
  `docs/itsm/MOLECULE_ITSM_STEP14_WORKFLOW.md`.
- **Entry:** Steps 2–13 done and verified.
- **Exit (met):** `cargo test --release` 259 passed, 0
  failed; `cargo clippy` 0 warnings; `cargo fmt --check`
  clean; `node scripts/step14-verify.mjs` 57 checks, 0
  failed. Method count corrected: 343 → 358 (the recorded
  "201" was a case-sensitive counting error — see the Step 14
  doc §10).
- **Risks:** a seed workflow (`wf-sla-breach-followup`) now
  double-notifies on the same event as ECA seed rule 2 — by
  design, but any consumer counting notifications per breach
  must scope by actor (`system:eca` vs `system:workflow`).
- **Open items:** OPEN-14-1 (payload-only recipient
  resolution), OPEN-14-2 (no delegate/rotate method),
  OPEN-14-3 (tz-aware `wait.window` awaits chrono-tz),
  OPEN-14-4 (no `itsm.change.rollback` compensation action);
  live end-to-end relay execution awaits a real Relay
  (Step 15+).

## 3. Cross-cutting rules for every step

1. No step starts before its entry criteria (including user
   approvals) are met. No step claims exit before its exit
   criteria are evidenced (tests + screenshots where UI is
   involved, as in Phase D).
2. No dependency is added without user approval (per project
   rules). Each step's plan names its proposed dependencies;
   approval is per dependency, not per step.
3. Engine-enforced authorization for every new privileged
   operation; renderer gating is presentation only.
4. Audit + architecture only until the Step 1 approval lands —
   this rule is already in force and is restated here so no
   step mistakes documentation for permission to build.
5. Every step records what could NOT be verified, in the same
   style as the README Phase D notes.
6. An approved direction is not an implementation authorization.
   A decision recorded as "RESOLVED — APPROVED DIRECTION" (e.g.
   the 2026-12-01 open-decisions resolution) approves the
   direction only; implementation, dependency installation, schema
   changes, migrations, source modification, and scaffolding each
   need separate approval. Conditional approvals (rdkafka, ureq +
   rustls, chrono-tz) need their verification done and recorded
   before the dependency is added. The Kafka producer additionally
   requires canonical topic mapping reconciliation first.
