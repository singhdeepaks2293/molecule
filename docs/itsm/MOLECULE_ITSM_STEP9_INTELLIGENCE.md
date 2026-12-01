# Molecule ITSM — Step 9: Intelligence Foundation (Decision Intelligence)

Status: **implemented** (2026-12-01). Builds on the Step 5 event
stream (`MOLECULE_ITSM_EVENT_DRIVEN_ARCHITECTURE.md`,
`MOLECULE_ITSM_CONSUMER_CONTRACT.md`) and the Step 6 redaction and
provider-interface pattern (`MOLECULE_ITSM_SEARCH_ARCHITECTURE.md`
— the ES provider stub is the model for the Step 9 provider
stubs); it does not rebuild either. Step 9 adds the
decision-intelligence contracts, feature extraction, evaluation
harness + model governance, feedback storage, and the provider
interface in `rust/src/itsm_step9.rs`, plus the `intel` event
consumer, 26 IPC methods, and the Decision Intelligence UI.

Governing docs: `MOLECULE_DECISION_INTELLIGENCE_CONTRACTS.md`,
`MOLECULE_INTELLIGENCE_ARCHITECTURE.md`,
`MOLECULE_DECISION_INTELLIGENCE_SECURITY.md`,
`MOLECULE_ML_EVALUATION_AND_FEEDBACK.md`,
`MOLECULE_ML_MODEL_GOVERNANCE.md`,
`MOLECULE_ITSM_OPEN_DECISIONS.md` (S-13–S-16, S-20, D-07, D-08),
master spec §20 Step 9.

## What Step 9 does not do

- **No Laya runtime (Step 10).** No `ort` crate, no ONNX Runtime,
  no tokenizer crate was added in Step 9 — the foundation needs
  none. `laya-onnx` and `onnx-local` are honest `not-configured`
  stubs (OPEN-9-1). Step 10's prototype is evaluation-only, and
  Laya production wiring needs a second explicit approval after
  prototype evaluation (standing gate, 2026-12-01 04:23 IST).
- **No cloud inference path (D-08).** Local-only by default; the
  allow-list starts empty and no cloud provider is approved. No
  cloud provider is built in Step 9.
- **No fake predictions, scores, suggestions, or model
  availability.** The rules provider carries no confidence; a
  decision shows rule evidence, never a model score. The UI
  never shows a confidence score.
- **No change-risk scoring (S-14).** `change.risk` is gated and
  requesting it stores an abstention with the gate reason.
- **No auto-application.** Feedback never auto-applies; no code
  path exists from a decision to a record mutation. The
  low-risk auto-acceptance list starts empty (contracts §5.2),
  so every decision requires human review.
- **No synthetic data presented as real evaluation results.**
  Evaluations run on labelled Molecule data only; synthetic
  supplements never replace real held-out data (S-20).
- **No secrets in features, datasets, logs, or events.**
  Redaction is fail-closed, as in Step 6.

## Migration v11

`rust/src/migrations.rs`, `MIGRATION_V11_SQL`: tables
`intel_providers`, `intel_use_cases`, `intel_models`,
`intel_decisions`, `intel_feedback`, `intel_datasets`,
`intel_dataset_rows`, `intel_evaluations`, plus indexes. Seeds:

- Providers: `rules` (`implemented` 1.0.0, kind `rule_based`);
  `laya-onnx` and `onnx-local` (honest `not-configured` stubs,
  version 0.0.0, disabled).
- Use cases: `incident.duplicate_detection` (active, rules),
  `incident.classification` (active, rules), `change.risk`
  (gated, no provider, gate reason cites S-14).
- Models: 2 seeded rule-pack cards, active —
  `rules-duplicate-detection` v1.0.0 and `rules-classification`
  v1.0.0 (slim cards, governance §3.6, owner `system`, review
  due 2027-03-01).

A fresh database migrates v1–v11; a Step 8 database (v10)
migrates to v11 with existing data intact (covered by the
migration tests, which pin the full version list as of v11 —
the same convention as v9/v10).

## Providers

| Provider | Kind | State | Health |
|---|---|---|---|
| `rules` | `rule_based` | implemented 1.0.0 | available |
| `laya-onnx` | `ml` | not-configured 0.0.0 | unavailable |
| `onnx-local` | `ml` | not-configured 0.0.0 | unavailable |

Health is computed live from the provider object, not the
stored seed columns. The provider trait (`IntelProvider` in
`rust/src/itsm_step9.rs`) is what the Step 10 Laya Option A
runtime will implement; the stub provider (`StubProvider`)
abstains with `provider_unavailable`.

## Use cases and thresholds (S-14 deliverable)

| Use case | Decision type | Provider | Status |
|---|---|---|---|
| `incident.duplicate_detection` | duplicate suggestion | rules | active |
| `incident.classification` | triage classification | rules | active |
| `change.risk` | risk score | — | gated |

Thresholds set in Step 9 (defaults, not tuned on hidden data;
user confirmation welcome — OPEN-9-2): duplicate
minSimilarity 0.35, maxCandidates 5; evaluation defaults
minPrecision 0.70, minRecall 0.60, minF1 0.65, maxFPR 0.25,
maxAbstention 0.50. Thresholds live on the use-case row (the
source of truth); the constants are the seeded defaults.

## Feature extraction v1

`FEATURE_EXTRACTOR_VERSION = 1`. Allow-list-only per record
type (incident, change, problem, request, knowledge, user
display fields). Free text goes through Step 6
`search::redact_text` fail-closed: an unterminated PEM (or any
other unredactable content) refuses the extraction — nothing
unredacted is stored, and the decision is recorded as `failed`
with the reason. Identifiers are SHA-256-hashed (first 16
hex). Non-allow-listed fields never appear in features — e.g.
incident `resolution_notes`, change plan texts (only presence
flags), problem root cause / workaround, request
`requested_fields_json`, knowledge body, user password / MFA /
recovery fields.

The incident allow-list (verified by the integration tests,
exactly these 14 keys): `assigneeHash`, `assignmentGroup`,
`category`, `configurationItemId`, `createdAt`, `description`,
`impact`, `lifecycleState`, `priority`, `reporterHash`,
`service`, `subcategory`, `title`, `urgency`.

## Rules provider

Deterministic, in-process, kind `rule_based`, no confidence.

- **Duplicate detection:** token-overlap Jaccard × 0.7 + 0.2
  same category + 0.1 same service; threshold 0.35 (from the
  use-case row), top 5; ties break by record number
  (deterministic). Candidates whose text cannot be redacted are
  skipped and counted (Step 6 poison-record lesson), never
  indexed unredacted, never blocking the other candidates.
- **Classification:** keyword stems per category, rule-priority
  tie-break order; abstains with `insufficient_data` when no
  stem matches.

Provider output is validated before storage (option-set
membership vs the real `itsm::CATEGORIES`, score in [0,1],
candidate record-version match). A rejected output never
produces a surfaced recommendation — not even a partial one
(`rejected_by_validation`, result emptied).

## Orchestrator (`intel.decision.request`)

Validates use case / schema version, re-reads the record in
Rust, version-mismatch → CONFLICT. Caller-supplied
`decisionId` is honoured for idempotency (≤64 chars,
`[A-Za-z0-9_-]`); a `decisionId` that already exists for a
different record is a CONFLICT. No caller-supplied context is
accepted. Gated use case → stored abstention. Stub/disabled
provider → abstention. Rules provider requires an active
rule-pack card. States per contracts §6: `proposed`,
`abstained`, `rejected_by_validation`, `failed`. Failed
extraction stores a `failed` decision with the reason and
returns it. Every mutation is audited; the decision JSON
includes `auditRecordId` and the latest feedback inline.

## Feedback loop

One append-only record per decision (accepted / edited /
rejected + coded reason required on edit/reject; reasons:
`wrong_category`, `wrong_duplicate`, `missing_context`,
`outdated_information`, `duplicate_not_actual`, `other`).
**Feedback never auto-applies — no code path exists from a
decision to a record mutation.** A second feedback record on
one decision is a CONFLICT. Feedback is the curation input
for later evaluation (`intel.feedback.list`, admin only).

## Model governance

Register (`proposed`) → approve → activate → deprecate /
quarantine → rollback. Approval requires a passed evaluation
for that exact model version (passed in as `evaluationId`) +
separation of duties (approver ≠ owner/registrant). Activation
is separate from approval and supersedes the current active
version to `deprecated`. Deprecate/quarantine/rollback require
a reason and are audited. Rollback re-activates an
approved/deprecated version.

## Datasets (S-20)

Splits `train` / `calibration` / `held-out`, disjoint per use
case (a record id lives in at most one split of a use case;
same-dataset dup → CONFLICT). Features are extracted live
(redacted, allow-listed) and stored as the row's snapshot.

**Secret scan on the label:** redaction must be a no-op on the
label's non-reference content, or secret-shaped content was
present — the row is refused, the dataset is quarantined, and
`intel.dataset.secret_found` is audited (a data incident).
Label string values that exactly equal an existing record id
are foreign-key references, not secrets, and are neutralised
before the scan — otherwise the search high-entropy rule flags
every UUID record reference (a duplicate label legitimately
holds a record id). A `duplicateOf` value that does not
reference an existing record is a validation error, not a
secret. The **original** label is stored; the scan copy is
used only for the check (storing the neutralised copy made
evaluation MRR unmatchable — fixed during the build, see
"Defects" below).

`intel.dataset.unquarantine` is admin + reason.

## Evaluation harness

`HARNESS_VERSION = "1.0.0"`. Runs a provider over a held-out
dataset only (a train split is refused). Thresholds are fixed
before the run (defaults above). Metrics: per-class
precision/recall/F1 (macro over supported classes only —
zero-support classes excluded), confusion matrix, abstention
rate, false-positive rate, coverage, latency p50/p95.
Duplicate metrics add mean reciprocal rank. Baseline is the
rules provider itself (no ML model exists to beat it);
baseline margin recorded as 0 with that note. The evaluation
summary is written back onto the model card.

## Events: the `intel` consumer

Registered in `rust/src/events.rs` (`consumers_for` +
`process_delivery` arm; `outbox_dispatch` consumer-name
validation includes `"intel"`). On `itsm.incident.created` it
runs duplicate detection and stores a `proposed` decision only
when candidates exist, idempotent by `trigger_event_id`,
requested by `system:event`. Gone/deleted record → no-op;
unredactable record → Terminal (dead-letter, like search's
poison record). The consumer evaluates the record's **current**
state at dispatch time, not its state at event time — so if
both twins exist by dispatch, each incident's created-event
finds the other as a candidate (two suggestions, one per
record). Events already fully dispatched before the Step 9
upgrade have no `intel` delivery; still-pending events pick
it up via `ensure_deliveries` at dispatch time.

**Step 12 extension (2026-12-01):** the consumer now runs
BOTH active use cases per new incident — duplicate detection
AND triage classification — one `proposed` decision per
(event, use case); abstentions store nothing. A twin now
gets 2 decisions (duplicate + classification) instead of 1;
the Step 9 event test and `step9-verify.mjs` were updated
accordingly. Full detail:
`docs/itsm/MOLECULE_ITSM_STEP12_ADVANCED_INTELLIGENCE.md`.

## IPC methods (apiVersion 1)

26 methods, wired in `rust/src/handlers.rs`
(`is_known_method` + `dispatch`); typed in
`src/shared/ipc.ts` (Intel* types, reconciled from the live
handlers), pass-throughs in `src/preload/preload.ts`,
session-injecting wrappers in `src/renderer/lib/api.ts`,
presentation labels in `src/renderer/lib/step9.ts`.

| Method | Permission |
|---|---|
| `intel.status` | any valid session |
| `intel.provider.list`, `intel.provider.health` | any valid session |
| `intel.features.extract` | the record's `:read` permission |
| `intel.decision.request` | the record's `:read` permission |
| `intel.decision.list`, `intel.decision.get` | the source record's `:read` permission (per decision) |
| `intel.feedback.record` | the source record's `:write` permission |
| `intel.feedback.list` | `intel:admin` |
| `intel.model.list/get/register/approve/activate/deprecate/quarantine/rollback` | `intel:admin` |
| `intel.dataset.create/list/get/addRow/quarantine/unquarantine` | `intel:admin` |
| `intel.evaluation.run/list/get` | `intel:admin` |

One new permission: `intel:admin` (Admin only; added to
`ALL_PERMISSIONS` in `rust/src/engine.rs`, auto-seeded on
startup via the engine's idempotent built-in role seeding).
Step 9 decision (matrix §3.11): the implemented admin
permission is `intel:admin`, not the design doc's
`ml:configure` (unseeded).

## UI (Decision Intelligence page)

`/app/intelligence`, in the new "Intelligence & Search" nav
section (D-07) — Search and Search Index moved out of the
ITSM section into it. Provider status panel (rules available,
laya-onnx/onnx-local not-configured, D-08 cloud allow-list
empty indicator); use-case table with gate notes; review queue
with accept/reject + coded reason; request-suggestion
affordance (features shown first, so the caller sees exactly
what the provider sees); model registry + datasets +
evaluations summaries for admins; honest empty states
everywhere. The page never shows a confidence score.

## Verification

- `cargo test --release`: 186 tests pass (76 unit incl. 8 new
  Step 9 unit tests + 14 + 23 + 22 + 16 + 12 + 9 + 5
  integration). `cargo clippy --release --all-targets` clean,
  `cargo fmt --check` clean.
- `rust/tests/itsm_step9_tests.rs`: 9 stdio integration tests
  (status honesty; feature allow-list + redaction; duplicate
  suggestion + feedback never auto-applying; classification
  abstention + version conflict; change-risk gate; dataset
  disjointness + secret quarantine; evaluation + model
  lifecycle with SoD; event-consumer idempotency;
  unredactable-record failure). Classification fixture:
  macroF1 ≈ 0.857, abstention 1/7; duplicate evaluation:
  precision/recall/MRR 1.0.
- `scripts/step9-verify.mjs`: 48 engine checks over stdio
  against the built binary + headless-Electron CDP checks, 0
  failures. Screenshots in `docs/screenshots/step9/` (overview,
  review dialog, model registry, request-a-suggestion — dark,
  1440), all four visually checked.
- `npm run typecheck` and `npm run build` clean.

## Defects found and fixed

1. **UUID record references flagged as secrets.** The S-20
   secret scan on dataset labels used the search redaction
   directly, and its high-entropy rule redacts any ≥20-char
   mixed-class token — a UUID. A duplicate label legitimately
   holds a record id, so every `duplicateOf` label quarantined
   its dataset. Fixed: label string values that exactly equal
   an existing record id are neutralised before the scan, and
   a `duplicateOf` referencing no existing record is a
   validation error.
2. **Neutralised label stored instead of the original.** The
   scan copy (`duplicateOf: "RECORD_REF"`) was stored as the
   row's label, so evaluation MRR could never match the real
   record id (precision/recall 1.0, MRR 0.0). Fixed: the
   original label is stored; the scan copy is used only for
   the check. Regression coverage: the duplicate evaluation
   test asserts MRR 1.0.
3. **`intel.model.approve` contract backwards.** The contract
   had `reason` required and no `evaluationId`; the engine
   requires `evaluationId` and never reads a reason. Caught
   by the verify script (`Missing or empty parameter:
   evaluationId`). Fixed in ipc.ts, preload, api.ts, and the
   approve dialog (which now takes an evaluation id,
   prefilled from the model card).
4. **Test-fixture issues (expectations, not engine):** the
   duplicate fixture tied with an earlier same-title incident
   (both 0.55, tie-break by record number) — the verify check
   now asserts the twin is found, ranking is covered by the
   Rust tests' MRR 1.0 on a tie-free fixture; the event
   consumer evaluates current state at dispatch time, so both
   twins get a suggestion (seed expectation 1 → 2); the
   built-in Admin role is named `Admin`, not `Administrator`.

## Open items

- **OPEN-9-1:** no `ort`/ONNX/tokenizer crate added in Step 9.
  Step 10 verified the exact crates + versions + supply chain
  and recorded the approval proposal in
  `docs/itsm/MOLECULE_ITSM_STEP10_LAYA_PROTOTYPE.md` §8:
  `ort =2.0.0-rc.15` (crates.io, MIT OR Apache-2.0, no stable
  2.0 exists), `laya-onnx 0.1.0` (NOT on crates.io — pinned git
  dependency `github.com/NandhaKishorM/laya`, `laya-rust/`,
  commit `e799f059b37deb8ea58a9f3232d0047cbb8915a8`),
  `tokenizers 0.23` (resolved 0.23.2); 125-package closure,
  zero non-permissive licences; vendored `load-dynamic` with a
  hash-verified vendored `libonnxruntime` (the default
  download-binaries CDN fetch FAILS in this environment,
  cdn.pyke.io 403; load-dynamic builds and runs). Still OPEN:
  the user has not approved it, and the runtime binary
  sourcing decision (vendored 1.31.0 vs build-from-source) is
  still open alongside it.
- **OPEN-9-2:** per-use-case evaluation thresholds above were
  set by Step 9 as defaults — user confirmation welcome (S-14
  deliverable).
- **OPEN-9-3:** model approval reuses the approvals *pattern*
  (SoD, reason) via dedicated `intel.model.approve`, not the
  `aaa.approvals.*` table (which has no resource link); full
  reuse is a possible Step 10/12 refinement.
- Step 9 decision (matrix §3.11): `intel:admin` is the
  implemented admin permission, not the design doc's
  `ml:configure` (unseeded); whether to split provider
  configuration from data governance later is still open.
- Pre-existing open items still standing: OPEN-7-1 (no TLS
  client crate), OPEN-8-1 (Helix AR-JWT in-engine login +
  refresh), OPEN-13 (Kafka client crate pick, rdkafka 0.39.0),
  Approver has no `itsm.incident:read` (OPEN-8), change:approve
  vs itsm.change:approve distinct (needs confirmation), SMAX
  gate (S-08), S-06/S-07 conditionals await a tenant test.
