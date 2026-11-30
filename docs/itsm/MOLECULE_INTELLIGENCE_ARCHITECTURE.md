# Molecule Shared Intelligence Architecture

> **Status: RESEARCH AND DOCUMENTATION ONLY — NOT IMPLEMENTED.**
> This document is architecture for a future, separately approved phase.
> Nothing described here exists in the Molecule codebase today. Do not
> treat any section as a claim that a feature is built, tested, or
> available. No source code, configuration, migration, or database
> change accompanies this document.
>
> **Evidence labels used throughout this document set:**
> - `[VERIFIED]` — checked against the current repo (`README.md`,
>   `docs/phase-c-contract.md`, `rust/`) or the master spec's stated
>   baseline as corrected in memory (Phases A–D done and verified).
> - `[ASSUMPTION]` — a working assumption made for design purposes;
>   must be confirmed before implementation.
> - `[RECOMMENDATION]` — a design recommendation for the approving
>   phase; not a decision.
> - `[UNRESOLVED]` — an open decision for the user / approver.
> - `[PENDING DOSSIER]` — depended on a parallel track's dossier.
>   At the time of first writing (2026-12-01) neither dossier
>   existed; both landed in `docs/itsm/` while this document set
>   was being written and their verified facts have since been
>   incorporated where cited (see §12). Any statement still marked
>   this way could not be verified even against the delivered
>   dossier and must be re-checked before it is relied on.
>   Dossiers: `MOLECULE_LAYA_COMPATIBILITY_AND_INTEGRATION_DOSSIER.md`
>   (Laya) and `MOLECULE_ELASTICSEARCH_INTEGRATION.md`
>   (Elasticsearch, including its §8 ONNX Runtime / `ort` findings).

## 1. Purpose and scope

Molecule's shared intelligence subsystem is the single place where
machine assistance — rules, statistics, and (optionally) machine
learning — is produced for every other module: AAA, ITSM (incidents,
changes, problems, requests, CMDB, catalog, knowledge, SLA), and, in
future, network intelligence. It exists so that:

1. No module invents its own ad-hoc scoring, classification, or
   recommendation logic in isolation.
2. Every prediction is recorded, explainable, auditable, and
   attributable to a specific model/provider, version, and input.
3. Intelligence is always advisory by default and can never bypass
   Molecule's security or workflow controls (see §6).
4. Molecule works fully without any ML at all.

This document covers the subsystem's principles, components, data
flow, use cases, and the ONNX Runtime evaluation. Model governance
is specified in `MOLECULE_ML_MODEL_GOVERNANCE.md`; decision
contracts in `MOLECULE_DECISION_INTELLIGENCE_CONTRACTS.md`;
decision-intelligence security in
`MOLECULE_DECISION_INTELLIGENCE_SECURITY.md`; evaluation and
feedback in `MOLECULE_ML_EVALUATION_AND_FEEDBACK.md`.

## 2. Verified baseline `[VERIFIED]`

- Molecule is a local-first Electron app. The Rust AAA engine
  (`rust/`, binary `molecule-engine`) is authoritative for auth,
  authz, policy, and accounting, and speaks stdio NDJSON JSON-RPC 2.0
  with `apiVersion: "1"`. Electron main spawns it as a sidecar.
- System of record is a single SQLite file `molecule.db` (WAL,
  `0600`, directory `0700`), owned by the engine.
- Audit is an append-only, hash-chained SQLite table
  (`SHA-256(prev_hash || canonical_row)`), verifiable via
  `audit.verifyChain`. No secrets appear in audit records.
- 13 engine-enforced permissions exist
  (`aaa.intent:read/write`, `aaa.apply:request`, `change:approve`,
  `device:backup:read`, `audit:read`, `user:admin`, `role:admin`,
  `secret:reference:read/manage`, `session:revoke`, `policy:admin`,
  `service:admin`). Roles: Admin (13), Network Engineer/Operator (4),
  Read-Only (3), Approver (4). Self-approval is refused by the
  engine. Lockout after 5 failed logins; Argon2id passwords;
  TOTP + single-use recovery codes; opaque revocable sessions.
- TACACS+/RADIUS protocol servers are **not implemented** — config,
  client registry, server groups, health, and accounting records
  only.
- **No ML, no search, and no event outbox exist yet.** There is no
  model registry, no feature store, no inference path, no prediction
  table, and no provider adapter in the repo. Any design below that
  presupposes one of those is future work, not a description of
  current behaviour.
- No cloud AI provider is connected, and none is required by this
  design (see §4).

## 3. Principles

### 3.1 Rust is authoritative; intelligence is advisory

`[RECOMMENDATION]` All security and domain decisions — who may do
what, whether a change may proceed, whether a record may change state
— are made by the Rust engine using its existing permission and
policy machinery. Intelligence output is an *input* to a human or to
an explicitly approved low-risk policy; it is never itself an
authorization. This mirrors the existing rule that the renderer
contains no auth/authz logic: likewise, no provider, model, or
statistical routine may contain auth/authz logic.

### 3.2 ML is optional; degradation is graceful

`[RECOMMENDATION]` Normal ITSM operation — login, incident creation,
change request/approval, problem, request, CMDB read/write — must
continue unchanged when every ML component is absent, disabled,
unhealthy, or out of date. Intelligence features degrade to
"unavailable, with explanation" in the UI, exactly as TACACS+/RADIUS
protocol servers do today: disabled with an explanation, never
simulated, never silently replaced by invented values. A missing
model must never block a workflow, and must never be papered over
with a fabricated score.

### 3.3 Rules and statistics before complex ML

`[RECOMMENDATION]` For each use case, prefer in this order:
1. **Deterministic rules** (explicit, reviewable, testable — e.g.
   "5 failed logins in 10 minutes from one source → flag").
2. **Statistical detection** (thresholds derived from observed
   distributions, with the distribution and window recorded).
3. **Machine learning** — only where rules/statistics are demonstrably
   insufficient, where sufficient representative historical data
   exists, and where the model has passed the evaluation gate in
   `MOLECULE_ML_EVALUATION_AND_FEEDBACK.md`.

A use case must not jump to ML because ML is available. The burden
of proof is on the ML proposal: it must beat the rule/statistical
baseline on a held-out set by a pre-agreed margin, or it does not
ship.

### 3.4 No fabricated confidence or calibration

`[RECOMMENDATION]` A confidence value is shown only where it is
genuinely produced by the model/provider and its meaning is defined
in the model card (see governance doc). Rule-based findings have no
confidence — they have a rule ID and the matched evidence. Statistical
findings report the statistic (rate, z-score, count, window), not a
pseudo-probability. If a provider cannot supply a calibrated
confidence, the field is absent, and the UI says "confidence not
available" rather than inventing a number. Uncalibrated scores must
never be displayed as percentages.

### 3.5 No cloud dependency, no silent exfiltration

`[RECOMMENDATION]` Local inference is the default and the only
mode shipped without further approval. No cloud AI provider is
required. No operational data (tickets, configs, credentials,
identities, audit records) is transmitted to any external service
without explicit configuration **and** explicit user approval for
that destination, that data class, and that purpose. A future cloud
provider, if ever proposed, is a new approval, not an extension of
this design.

### 3.6 Provenance, retention, explainability

`[RECOMMENDATION]` Every prediction is stored with full provenance
(see §5.4), retained under the same retention rules as the records
it concerns, and explainable in terms a duty engineer can act on:
what was observed, which rule/model fired, what evidence it used,
and what it did *not* consider. "The model said so" is not an
explanation.

## 4. Subsystem components

```
                 ┌────────────────────────────────────────────┐
                 │        Rust engine (authoritative)         │
                 │  permissions · policy · audit · SQLite     │
                 └──────────────▲─────────────────────────────┘
                                │ JSON-RPC (stdio, apiVersion 1)
                 ┌──────────────┴─────────────────────────────┐
                 │      Shared Intelligence Subsystem         │
                 │                                            │
                 │  Model Registry ── Feature Extraction      │
                 │  Input Validation ── Inference Orchestr.   │
                 │  Prediction Store ── Feedback Store        │
                 │  Evaluation Harness ── Explainability      │
                 └──────▲───────────────▲─────────────────────┘
                        │               │
              ┌─────────┴───┐   ┌───────┴────────┐
              │ Providers   │   │ ITSM / AAA /   │
              │ Rules ·     │   │ Network modules│
              │ Statistical │   │ (consumers)    │
              │ ONNX local  │   └────────────────┘
              │ Laya adapter│
              │ (future)    │
              └─────────────┘
```

`[RECOMMENDATION]` The subsystem lives behind the engine's
JSON-RPC boundary (new methods under an `intel.*` namespace, to be
specified at implementation time), not in the renderer and not in
the Electron main process. The renderer never calls a provider
directly and never performs inference. Provider output is untrusted
input: the Rust engine validates it (schema, ranges, enums,
record-version match) before it is stored or shown — the same
trust posture as any other external input.

### 4.1 Model registry

`[RECOMMENDATION]` A registry (SQLite tables owned by the engine)
recording, per model: ID, purpose, owner, version, input/output
schema versions, training provenance, evaluation summary, integrity
hash, approval state, lifecycle state (see governance doc), and
retention. Only registered, integrity-verified, approved models may
run. An unregistered or tampered model is refused, and the refusal
is audited.

### 4.2 Version management

`[RECOMMENDATION]` Models, input schemas, feature extractors, and
provider adapters are versioned independently and pinned together
per prediction (model ID + version + input schema version + feature
extractor version). A prediction is meaningless without its versions;
re-running with a different version is a new prediction, not an
update of the old one. Rollback means re-pointing the active version
pointer to a previously approved version — never editing history.

### 4.3 Installation + integrity verification

`[RECOMMENDATION]` Model artifacts are installed only from an
explicit, approved source, with a recorded hash (SHA-256) verified
before first use and on every load. Installation is an admin-only,
audited action (`policy:admin` or a new intelligence-admin
permission, decision pending — see §8). No auto-download of models
from the internet; no model is fetched at runtime without an
explicit install step. `[UNRESOLVED]` Whether model artifacts live
inside the Molecule data directory or a separate models directory,
and their size/quota policy.

### 4.4 Feature extraction

`[RECOMMENDATION]` Feature extraction is deterministic, versioned,
and implemented in Rust (or in a versioned, reviewed extraction
spec executed by Rust). It reads only from authoritative SQLite
records the caller's session is permitted to read, and it must never
extract secrets, tokens, passwords, private keys, or raw credential
material into features. Features are derived values (counts,
durations, categories, hashed identifiers where identity must be
pseudonymised); raw sensitive fields are excluded by an explicit
allow-list per use case, reviewed at model-approval time.

### 4.5 Input validation

`[RECOMMENDATION]` Every inference request is validated in Rust
before it reaches a provider: schema version match, required fields
present, enums in range, numeric bounds, source record exists and
its version matches the request, caller holds the permission for
the source record's module. Invalid input is rejected with a typed
error and audited where it indicates misuse; it never reaches the
model, and a validation failure never produces a prediction.

### 4.6 Local inference orchestration

`[RECOMMENDATION]` A single orchestrator (in the engine) routes an
inference request to the registered provider for the use case:
rules engine → statistical detector → local ML (ONNX Runtime, §7)
→ Laya adapter (future, via the Decision Intelligence Orchestrator;
see `MOLECULE_DECISION_INTELLIGENCE_CONTRACTS.md`). The orchestrator
enforces timeouts, concurrency bounds, and a circuit-breaker: a
provider that repeatedly fails or times out is marked degraded and
its use cases fall back to rules/none, with the degradation visible
in health. Inference runs out-of-band from the request path where
latency allows (async, with the prediction attached when ready);
it must never block login, incident creation, or approval
submission. `[ASSUMPTION]` Inference is CPU-local; no GPU
requirement. `[UNRESOLVED]` Whether inference runs in-process in
the engine, as a supervised sidecar like the engine itself, or via
a small Rust inference service — to be decided at implementation
time against footprint and isolation needs.

### 4.7 Evaluation

Covered in `MOLECULE_ML_EVALUATION_AND_FEEDBACK.md`. The subsystem
must be able to run a registered model against a held-out dataset
and record precision/recall/F1/confusion matrix/calibration/
abstention/false-positive rates per use case, without touching
production records.

### 4.8 Prediction history

`[RECOMMENDATION]` Every prediction is persisted (see §5.4) and
queryable by source record, use case, model, and time. History is
how feedback, evaluation, audit, and rollback work; a prediction
that is not stored did not happen. Prediction records are
append-only; corrections are new records linked to the original,
never edits.

### 4.9 Analyst feedback

`[RECOMMENDATION]` Every surfaced prediction carries an explicit
feedback affordance (accept / edit / reject + reason). Feedback is
stored linked to the prediction (see evaluation doc) and is the only
route by which operational experience re-enters the system. There
is no silent learning from clicks, and no auto-training on
corrections (see §5.5).

### 4.10 Model rollback and lifecycle

`[RECOMMENDATION]` Lifecycle states: `proposed → evaluating →
approved → active → deprecated → retired` (plus `quarantined` on
integrity/evaluation failure). Only one active version per use
case. Rollback is an audited admin action that re-activates the
previous approved version and marks the faulty version deprecated
or quarantined, with the reason recorded. Retired models' artifacts
are deleted or archived per retention policy; their prediction
history is retained.

## 5. Data model (design — not a migration)

### 5.1 Finding kinds

Every intelligence output is labelled with exactly one kind, and
the UI must show the kind:

| Kind | Meaning | Confidence? |
|---|---|---|
| `rule_based` | A deterministic rule matched. Evidence = the matched facts. | No — rule ID + evidence |
| `statistical` | A statistical detector fired. Evidence = statistic, window, baseline. | No — statistic + threshold |
| `ml` | A registered ML model produced it. Evidence = model output + top contributing features where available. | Only if genuinely calibrated (see §3.4) |
| `human_confirmed` | A human confirmed or corrected a finding. Evidence = the human decision record. | No — reviewer + timestamp |

`[RECOMMENDATION]` Kinds must never be conflated in the UI: a
rule hit must not be presented as an "AI prediction", and an ML
output must not be presented as a verified fact.

### 5.2 Prediction record contents

`[RECOMMENDATION]` Each stored prediction contains at minimum:

- prediction ID (stable Molecule ID), use case, finding kind
- model/provider ID and version; input schema version; feature
  extractor version
- source record type + ID + record version at inference time
- request timestamp, inference duration (ms)
- result (typed per use case — label, score, ranked list, or
  structured recommendation; schema-versioned)
- evidence (rule ID / statistic / top features / provider
  explanation, as applicable)
- validation status (`validated` / `rejected_by_validation` with
  reason / `abstained` with reason)
- human decision and feedback (initially none; filled by §4.9)
- retention/expiry marker per policy

Illustrative JSON (documentation only — not a schema, not code):

```json
{
  "predictionId": "pred_illustrative_001",
  "useCase": "incident.classification",
  "kind": "ml",
  "modelId": "incident-classifier",
  "modelVersion": "1.2.0",
  "inputSchemaVersion": "3",
  "sourceRecord": {"type": "incident", "id": "INC-0001", "version": 7},
  "requestedAt": "2026-12-01T03:30:00Z",
  "durationMs": 42,
  "result": {"category": "network", "confidence": 0.81},
  "evidence": {"topFeatures": ["title tokens: bgp, flap", "source: monitoring"]},
  "validationStatus": "validated",
  "humanDecision": null
}
```

### 5.3 Retention and privacy

`[RECOMMENDATION]` Prediction history follows the retention of
its source record's module, with a default cap to be set at
implementation time (suggestion: aligned to audit retention, with
per-use-case overrides in the model card). Predictions derived
from personal data (auth behaviour, sessions) are subject to the
same access control as the source data: a prediction about a user's
auth anomalies is visible only to roles permitted to see that
user's security events. Deleting/retaining a source record
propagates to its predictions per the retention policy (anonymise
or delete — decision per data class, see §8).

### 5.4 Provenance

`[RECOMMENDATION]` Provenance is the prediction record itself
(§5.2) plus the model card (governance doc) and the audit entries
for install/approve/activate/rollback. An auditor must be able to
answer, for any surfaced recommendation: which model version, which
input, which evidence, who acted on it, and what happened next.

## 6. Hard prohibitions

These are absolute, regardless of provider, model quality, or
configuration. `[VERIFIED]` They restate the master spec's
constraints and the existing engine's authority model:

ML / Laya / any provider can **NEVER**:

1. Grant permissions, change RBAC, or alter roles.
2. Bypass MFA or any AAA check, or authenticate anyone.
3. Approve a change (or any approval-gated action).
4. Execute network configuration or any device-affecting action.
5. Directly modify authoritative records (it proposes; the engine
   applies only via the normal, permission-checked, audited path).
6. Alter, delete, or suppress audit records.
7. Run arbitrary commands, or invoke any tool/shell/network call
   outside its registered provider boundary.
8. Transmit data to a cloud provider without explicit configuration
   and approval (§3.5).

`[RECOMMENDATION]` These prohibitions are enforced in Rust, not by
provider configuration: the orchestrator exposes no code path from
a provider to any of the above operations, and the engine's
permission checks apply identically to intelligence-initiated
actions as to user-initiated ones. Any future proposal to relax one
is a user decision, not an engineering optimisation.

## 7. Use cases

### 7.1 AAA intelligence

`[RECOMMENDATION]` All AAA use cases are **detection and alerting
only**. They inform a human (or a policy-defined alert); they never
change an auth outcome.

- **Auth anomaly detection** — login patterns deviating from a
  user's established baseline (unusual hour, new device/network
  context, velocity). Rules first (e.g. impossible-travel heuristics
  need care on a LAN-first product — see §7.1 note); statistical
  baselines second.
- **Brute-force detection** — rate/count rules over failed logins
  per account and per source; feeds the existing lockout (5 failures
  → 15 min) with earlier warning, never replaces it.
- **Password-spraying detection** — many accounts, few passwords,
  one source; statistical/rule-based; alert, never auto-block
  beyond existing lockout policy without approval.
- **MFA abuse detection** — repeated MFA failures, recovery-code
  use patterns, MFA fatigue (repeated push-style prompts — not
  applicable to TOTP today; note for future MFA methods).
- **UEBA (user and entity behaviour analytics)** — per-user and
  per-service baselines for session, admin-action, and API-ish
  behaviour; deviations are findings, not verdicts.
- **Suspicious sessions** — session context anomalies (concurrent
  sessions from disjoint contexts, privilege escalation patterns
  within a session).
- **Privileged behaviour monitoring** — unusual volume or timing of
  Admin/Approver actions; supports (never replaces) the approval
  workflow.
- **TACACS+/RADIUS accounting anomalies** — unusual authz/accounting
  patterns per device/client; note the protocol servers are not
  implemented, so this use case is dormant until accounting data
  exists from real protocol operation or imported records.
- **Risk scoring** — a composite, per-session or per-user score is
  permitted **only** as an advisory display with its components
  shown; it must never silently raise/lower an auth requirement.
  `[UNRESOLVED]` Whether risk scoring ships at all in the first
  intelligence phase, given the small-data problem below.

`[ASSUMPTION]` Molecule deployments are small (single team, one
site). Baselines will be thin; statistical/ML AAA detection must
abstain honestly when data is insufficient rather than fire on
noise. Minimum-data thresholds per use case belong in the model
card (governance doc).

### 7.2 ITSM intelligence

`[RECOMMENDATION]` All ITSM use cases produce recommendations or
candidate findings for a human to accept, edit, or reject.

- **Classification** — suggest incident/request category and
  subcategory from title/description.
- **Priority / assignment recommendations** — suggest priority and
  assignee/group from content, history, and (where available) CMDB
  context. Priority suggestion never auto-sets priority on a
  major incident without human review.
- **Duplicate / related detection** — candidate duplicates and
  related incidents/problems, with the shared evidence (overlapping
  entities, time window, text similarity).
- **Clustering** — group related incidents for triage; clusters are
  proposed, never auto-merged.
- **Major-incident candidates** — surface incidents matching
  major-incident signals (blast radius, service criticality,
  duplicate volume); declaring a major incident stays human.
- **Change risk / failure prediction** — permitted **only with
  sufficient historical data** and a passed evaluation gate; see
  §7.4. Without that, the honest output is "insufficient data".
- **Impact estimation** — estimate affected services/users from
  CMDB relationships and change scope; presented as an estimate
  with its basis.
- **Missing rollback / pre-check detection** — deterministic checks
  first (change has no rollback plan? no pre-check recorded?);
  these are rules, not ML, and should ship as rules.
- **Problem / root-cause suggestions** — candidate causes from
  linked incidents, known errors, and knowledge articles.
- **SLA breach prediction** — statistical projection from elapsed
  time, queue, and historical resolution times; shown with its
  uncertainty, never as a guarantee.
- **Request classification** — route service requests to the right
  catalog item / team.
- **Catalog / knowledge recommendations** — suggest relevant
  catalog items or knowledge articles for an incident/request.
- **CMDB duplicate / relationship suggestions** — candidate
  duplicate CIs and missing relationships; never auto-merge or
  auto-link CIs.
- **Field-mapping recommendations** — suggest mappings when
  importing from an external ITSM (see external-adapter docs);
  a human confirms every mapping.

### 7.3 Network intelligence (future)

`[RECOMMENDATION]` Network intelligence (config-drift prediction,
failure prediction from device telemetry, capacity forecasting) is
**explicitly future work**. The caution is structural, not
temporary: do not claim reliable failure prediction without
adequate, representative data **and** evaluation against that data.
Molecule has no device telemetry pipeline today, and no vendor
adapters in this phase. Any future network-intelligence proposal
must first define its data source, its minimum-data threshold, and
its evaluation protocol — and pass them — before any prediction is
shown. Until then, network "intelligence" is the deterministic
analysis the existing platform already does (parsing, diff, drift
detection as rules), labelled as such.

### 7.4 Change risk: the sufficient-data rule

`[RECOMMENDATION]` Change risk / failure prediction is the
highest-risk ITSM use case (a wrong "low risk" can green-light a
bad change; a wrong "high risk" can block good work). It ships
only when **all** of these hold: (a) a defined minimum history
(count of past changes with known outcomes, per change class);
(b) a held-out evaluation meeting pre-agreed precision/recall
thresholds for the risky class; (c) calibration or abstention
behaviour demonstrated; (d) the model card records its limitations.
Otherwise the UI shows "insufficient historical data for a risk
prediction" — an honest state, not a failure. `[UNRESOLVED]`
The numeric minimums and thresholds (per change class).

## 8. ONNX Runtime evaluation (local inference)

`[RECOMMENDATION]` ONNX Runtime is the recommended evaluation
target for local ML inference, to be evaluated in the approved
implementation phase — not adopted by this document. The evaluation
must cover:

### 8.1 Compatibility

- Runs on the platforms Molecule targets (Linux first; the Electron
  app's other targets as applicable) without a Python runtime.
- Model format: ONNX (opset version pinned per model; opset
  support verified against the chosen ONNX Runtime version).
- Integration shape: the `ort` crate (safe Rust wrapper around
  Microsoft ONNX Runtime) is the evaluated route — see the
  Elasticsearch dossier §8 for the verified findings, summarised
  here: `ort` 2.0.0-rc.15 (in release candidates since 2024, no
  stable release on crates.io — pin an exact RC, never a floating
  `2.0`), MIT OR Apache-2.0, ONNX Runtime itself MIT, ONNX Runtime
  1.31 behind that RC. API shape: one `Environment` per process →
  `SessionBuilder` → `Session` → `session.run(...)`. CPU execution
  provider is always the final fallback; CUDA/TensorRT/CoreML and
  others are Cargo features. `[PENDING DOSSIER]` The `ort` repo /
  docs themselves were not opened in the dossier pass — re-verify
  version and features against docs.rs/crates.io at implementation
  time. The crate, its exact RC, and the ONNX Runtime version must
  be approved exactly as the Phase C crate list was, under the
  "no dependency without approval" rule.
- Laya's Rust path (`laya-rust` / `laya-onnx`) is an ONNX Runtime
  port of the classic encoder checkpoints only (see Laya dossier
  §5, §13 Option A — the dossier's recommended primary path): it
  runs in-process with no Python at runtime, after a one-time ONNX
  export with the bundled `tools/export_onnx.py` (Python/PyTorch
  needed at export/build time only, not at runtime). It does **not**
  cover the vega engine (default since Laya 0.5.0), multimodal
  input, or learning. PyO3 is not justified (dossier §13): there
  is no upstream PyO3 binding and it would put a Python interpreter
  inside the engine process.

### 8.2 Footprint

- Binary size, memory, and CPU cost of the runtime + a reference
  small model (e.g. a text classifier), measured on a representative
  host; Molecule is a lightweight local-first app and the runtime
  must not dominate its footprint. Reference figures from the
  Elasticsearch dossier §8 (medium confidence, one measured case):
  a statically-linked ONNX Runtime adds ~22 MB to the binary
  (97.8 MB `libonnxruntime.a` in the build); peak RSS is dominated
  by the model + activations, not by `ort`. Laya classic
  checkpoints are ~0.6–0.8 GB fp16 weights, with ONNX fp32 exports
  of 1.3–1.7 GB per graph (dossier §8.3) — the model, not the
  runtime, is the footprint question, and it must be re-measured
  for the pinned export.
- Model artifact sizes and load times; lazy loading (load on first
  use per use case, unload on idle) vs. eager loading.

### 8.3 Redistribution

- Licence of ONNX Runtime and of any Rust binding (permissive
  licences required, consistent with the existing dependency policy);
  redistribution terms for bundled models (each model's licence
  recorded in its model card). Verified per the Elasticsearch
  dossier §8: `ort` is MIT OR Apache-2.0 and ONNX Runtime is MIT,
  so redistributing a binary statically linking ONNX Runtime is
  permitted under MIT terms (licence/notices included). Supply-chain
  caution from the same dossier: `ort`'s default `download-binaries`
  feature fetches a precompiled ONNX Runtime from pyke's CDN at
  build time — for a security-critical build, prefer `load-dynamic`
  with a vendored, hash-verified runtime, or build from source, and
  record the choice. Laya weights are Apache 2.0 (Laya dossier §12);
  the alternative pure-Rust backend `candle` (MIT OR Apache-2.0,
  ~+2 MB binary impact in one measured case) is the documented
  fallback if the C++ runtime becomes a problem — do not adopt both.
- Whether the runtime can be bundled with the Electron/Rust build
  or must be a separate install step; packaging implications
  (packaging tool still unchosen — see README open items).

### 8.4 Local inference without Python

`[RECOMMENDATION]` The inference path must not require Python at
runtime. Feature extraction and orchestration are Rust; the model
runs in ONNX Runtime (or the rules/statistical path). Python may
appear in the *training* pipeline (offline, outside the product),
but the shipped product must not depend on a Python interpreter,
and no Python code runs in the request path. This preserves the
offline, lightweight, no-unnecessary-services architecture.
Per the Laya dossier §5/§13, Laya fits this constraint only via
the classic-checkpoint Rust path (Option A: `laya-onnx` + ONNX
Runtime, in-process, no Python at runtime; Python needed once at
build time for the ONNX export). The full Python path (Option B:
an isolated local Python sidecar, loopback-only, opt-in) is a
separate, later phase for vega/full-feature access; the hosted
vega Proxy must not be used (local-first, offline-first). Laya is
accessed via a provider adapter behind the orchestrator, never as
an in-process Python dependency of the engine; see
`MOLECULE_DECISION_INTELLIGENCE_CONTRACTS.md` §2.

### 8.5 Evaluation exit criteria

`[UNRESOLVED]` The evaluation is complete when it reports, in
writing: compatible ONNX Runtime + binding versions with licences
(`ort` =2.0.0-rc.15 / ONNX Runtime 1.31 per the Elasticsearch
dossier §8 — re-verify at implementation time, and re-check
whether a stable `ort` 2.0 has since shipped); measured footprint
on a reference host; a working local inference smoke test (load
model → infer → validate output → audit) with no Python in the
path; and a recommendation (adopt / adopt with conditions / do not
adopt). If the evaluation fails, the rules and statistical paths
still ship — ML is optional (§3.2).

## 9. Interfaces and integration points (summary)

| Consumer | What it asks for | What it gets back |
|---|---|---|
| AAA module | Anomaly/risk findings for a user/session/event | Typed findings with kind + evidence; never an auth verdict |
| ITSM modules | Classification, priority, duplicates, risk, SLA, recommendations | Ranked recommendations with evidence + validation status |
| Decision Intelligence Orchestrator | A decision for a structured choice | Via typed decision contracts (separate doc) |
| Search | (none — search is a separate subsystem; see search docs) | — |
| UI | Predictions for a record, feedback affordance, model health | Permission-filtered predictions; honest unavailable states |

`[RECOMMENDATION]` All intelligence reads go through the
engine's JSON-RPC boundary with the caller's session; the engine
re-checks the caller's permission for the source record before
returning a prediction about it. Predictions never leak across
permission boundaries (e.g. a Read-Only user sees only predictions
about records they may read).

## 10. Risks and trade-offs

| Risk | Mitigation in this design |
|---|---|
| Small data → noisy models | Minimum-data thresholds; abstention; rules first |
| False confidence | No fabricated confidence; kind labels; calibration gate |
| Provider as privilege-escalation path | Rust-authoritative; provider output untrusted; hard prohibitions (§6) |
| Model drift / stale models | Versioning, evaluation cadence, rollback, deprecation |
| Privacy (behavioural data) | Allow-listed features; permission-filtered predictions; retention policy |
| Footprint creep | ONNX evaluation with measured footprint; lazy loading; ML optional |
| Laya coupling | Provider-independent orchestrator; Laya behind an adapter (contracts doc) |

## 11. Open decisions

1. Inference hosting: in-process vs. sidecar (§4.6).
2. Intelligence-admin permission: reuse `policy:admin` or a new
   permission (needs a contract change; coordinator decision).
3. Risk scoring: ship in phase 1 or defer (§7.1).
4. Change-risk minimums and thresholds (§7.4).
5. Model artifact storage location and quotas (§4.3).
6. ONNX Runtime + binding adoption (§8) — pending evaluation.
7. Laya adapter shape: resolved in outline by the dossier —
   Option A (`laya-onnx`, classic checkpoints, in-process ONNX
   Runtime) is the recommended primary path; Option B (isolated
   Python sidecar) is a later opt-in phase. Still open: crates.io
   availability of `laya-onnx` (not on crates.io as of 2026-11-04
   per a third-party tracker — re-check; budget for a pinned git
   dependency), verification of the ONNX export (community figures
   cite ~1.29 GB fp32 from a 644 MB fp16 checkpoint — verify by
   running the exporter), and the exact Rust call signatures
   (medium confidence in the dossier).
8. Prediction retention defaults (§5.3).

## 12. Document control

- Author: Track F (shared intelligence, decision intelligence,
  search) — research/documentation only.
- Date: 2026-12-01. Baseline: Molecule Phases A–D complete and
  verified; no ML, search, or outbox exists.
- Companion documents: `MOLECULE_ML_MODEL_GOVERNANCE.md`,
  `MOLECULE_DECISION_INTELLIGENCE_CONTRACTS.md`,
  `MOLECULE_DECISION_INTELLIGENCE_SECURITY.md`,
  `MOLECULE_ML_EVALUATION_AND_FEEDBACK.md`,
  `MOLECULE_SEARCH_PROVIDER_ARCHITECTURE.md`,
  `MOLECULE_SQLITE_FTS5_SPECIFICATION.md`,
  `MOLECULE_SEARCH_SECURITY_AND_INDEXING.md`.
- External references (parallel tracks, delivered during writing
  of this document set — facts from them are incorporated where
  cited above): `MOLECULE_LAYA_COMPATIBILITY_AND_INTEGRATION_DOSSIER.md`,
  `MOLECULE_ELASTICSEARCH_INTEGRATION.md`.
