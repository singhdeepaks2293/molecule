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
| 14 | Workflow engine foundation | 2, 5 (events feed workflows) — DONE 2026-12-02 |
| 15 | Relay design (docs only) | 14 — DONE 2026-12-02 (design docs, no code) |
| 16 | Relay implementation (local first) | 15 + P1/P2/P3 approvals + A1 first platform |
| 17 | Renderers + remote Relay | 16 (local verified first); A2 renderers land here |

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

### Step 15 — Relay design (DONE 2026-12-02, design docs only)

- **Scope:** design docs only — no code, no migration, no
  dependency, no worker, no install. Six docs:
  `MOLECULE_ITSM_STEP15_RELAY_DESIGN.md` (one agent contract,
  two deployments; NDJSON stdio protocol; signed job envelope;
  11 capabilities; inventory-per-job; job lifecycle; offline
  policy; redaction; failure mapping — Netmiko class names
  NOT VERIFIED; concurrency bounds; intent→render→apply
  pipeline on the existing change methods; render whitelist
  schema), `MOLECULE_ITSM_RELAY_THREAT_MODEL.md` (Relay as a
  remote execution boundary; MUST-NOT list; T1–T11, including
  credential-in-Python-memory as an accepted residual risk),
  `MOLECULE_ITSM_DEVICE_MODEL.md` (OPEN-A3: device identity,
  endpoints, platform facts, credential references,
  per-platform capabilities, Relay Groups, scope resolution —
  verified against the actual schema; v18 tables PROPOSED),
  `MOLECULE_ITSM_STEP15_EVIDENCE_DESIGN.md` (OPEN-R5:
  content-addressed, hash-referenced, append-only evidence;
  files under the data dir recommended),
  `MOLECULE_ITSM_PYTHON_DEPENDENCY_REVIEW.md` (shortlist
  checked live 2026-12-02; per-package decision table
  PROPOSED, nothing approved), `MOLECULE_ITSM_STEP15_PACKAGING.md`
  (OPEN-P2: venv vs bundled interpreter vs system Python;
  bundled interpreter recommended, user decides).
- **Entry:** Step 14 done and verified. **Exit (met):** the
  six docs + roadmap/open-decisions/README updates; `git
  status` shows docs only; every factual claim about the tree
  cites the file read; every version/licence claim cites a
  2026-12-02 source or is marked NOT VERIFIED.
- **Decisions recorded (already made, not re-asked):** P1
  (Python required for automation only), A2 (renderers in
  Python, Core whitelist validation), W2 (delegated
  execution), W1 (workflows from the outbox; Kafka mirrors
  outward only).
- **Open items:** W3 (scheduler), W4 (notification topic),
  W5 (`sla_breached` alias), A1 (first platform/intent), A4
  (drift baseline), R1 (gateway shape), R2 (where Core runs),
  R3 (async stance for the gateway), R4 (credential
  delivery), R6 (PKI/rotation/revocation), R7
  (Windows/gNMI/Redfish), P2 (packaging), P3/P4 (per-package
  approvals) — all recorded in the open-decisions doc,
  Part C, status OPEN.
- **Risks:** the Relay is the first component that acts on
  production devices — its compromise is bounded by design
  (capability-restricted, Core-authorized, job-scoped
  secrets) but not prevented; the Python-memory credential
  risk is accepted explicitly (Threat Model T5).

### Step 16 — Relay implementation (local first; prerequisites)

- **Scope (proposed, needs the Step 16 brief):** migration
  v18 (Device Model §9 tables); the Python worker (stdlib +
  approved packages only) as a Core child over stdio NDJSON
  with the HMAC per-launch key; `relay.job.submit` made real
  (the Step 14 `RELAY_NOT_IMPLEMENTED` refusal replaced by
  dispatch; the `#[cfg(test)]` simulated relay deleted);
  `molecule.relay.*` events + the `relay` outbox consumer;
  the secret scan + the secret-canary test (must pass before
  any Relay ships); the failure-mapping table verified
  against Netmiko 4.8.0's actual exception classes; host
  verification of a real job against a lab device with Core
  evaluation of the evidence. Remote Relay (gateway +
  supervisor + mTLS) comes AFTER the local Relay is verified.
- **Entry (all required):** Step 15 design accepted — the
  Step 15 review returned CHANGES REQUIRED (2026-12-02) and
  its 10 amendments were applied to the six design docs
  before Step 16 started; P1 implementation approval (Python
  as a runtime for automation); P2 packaging decision —
  DECIDED 2026-12-02 (decision 5: Docker-first, Docker web
  container first, pinned Python + locked deps); P3
  per-package approvals — CONDITIONALLY APPROVED 2026-12-02
  (`nornir==3.6.1`, `nornir-netmiko==1.0.1`,
  `netmiko==4.8.0`, `paramiko==5.1.0`, subject to the
  security + licence review and the LGPL-2.1 record for
  Paramiko; the `nornir-netmiko` 1.1.0 pin question is with
  the user — do not substitute until confirmed); A1 first
  platform DECIDED (IOS-XE, 2026-12-02), first intent still
  open; R4 credential-delivery shape decided for local mode
  (decision 6: just-in-time from Core over the authenticated
  pipe; the Vault-backed / AWX half is out of scope for
  Step 16); the Step 16 brief confirming the `relay.*`
  permission names (single-colon forms) and the timeout /
  limit numbers (Recommended Plan limits: target cap 20,
  auth-failure suspension 3, connect timeout 15 s,
  per-command read 60 s, job wall-clock 10 min, per-group
  concurrency 5, max evidence 5 MiB).
- **Exit (proposed):** a real job runs end to end against a
  lab device; evidence is evaluated by Core; the canary test
  passes; `cargo test --release`, clippy, fmt, and the verify
  script pass; no simulated success remains in production
  code. Test sequencing (decision 4, 2026-12-02): Linux SSH
  host first (proves the worker end to end), then Drones
  virtual routers (proves the read-only capabilities against
  a real SSH server speaking the vendor CLI), then the IOS-XE
  lab device (proves against real hardware/OS; UNVERIFIED
  unless the user provides one).
- **Risks:** a first-platform driver gap; a supply-chain
  issue in the pinned tree (advisory check before ship);
  timeout/limit numbers proving wrong against real device
  timings (confirm or revise with evidence).

### Step 17 — Renderers + remote Relay (proposed)

- **Scope (proposed):** `automation.render` made real
  (Jinja2 sandboxed rendering + Core whitelist validation,
  per A2 and the Step 15 render schema); the remote Relay
  (Rust supervisor + `molecule-gateway` binary + outbound
  mTLS) after R1/R2/R3/R6 are decided; Relay Group routing
  end to end.
- **Entry:** Step 16 local Relay verified; R1, R2, R3, R6
  decided; P4 (Scrapli) re-evaluated if it is wanted.
- **Exit (proposed):** a remote Relay runs a job through the
  gateway with Core evaluation; a rendered plan passes the
  whitelist and is applied by the Relay; offline-policy
  behaviour (read-only after reconnect, execution never
  auto-runs) verified.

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
