# Molecule Decision Intelligence Contracts

> **Status: RESEARCH AND DOCUMENTATION ONLY — NOT IMPLEMENTED.**
> This document specifies typed contracts for a future, separately
> approved phase. No orchestrator, adapter, contract, or decision
> record described here exists in Molecule today. Illustrative JSON
> is documentation only — labelled illustrative, not a schema and
> not code.
>
> Evidence labels: `[VERIFIED]` checked against the current repo;
> `[ASSUMPTION]` working assumption; `[RECOMMENDATION]` design
> recommendation; `[UNRESOLVED]` open decision;
> `[PENDING DOSSIER]` depends on the parallel Laya dossier
> (`MOLECULE_LAYA_COMPATIBILITY_AND_INTEGRATION_DOSSIER.md`).
> It landed in `docs/itsm/` while this document set was being
> written and its verified facts have since been incorporated
> where cited (notably the correction to §3.3); anything still
> marked this way could not be verified even against the
> delivered dossier.

## 1. Purpose

Decision Intelligence is the structured form of Molecule's shared
intelligence: instead of free-form "suggestions", a module asks a
well-typed question ("which category?", "what risk band?",
"approve this standard change?") and gets a well-typed answer it
can validate, audit, and act on — or refuse. The contracts in this
document are the boundary that makes that safe: they pin down what
goes in, what may come out, and what happens in between, so that
no provider — Laya, rules, statistics, or a future local ML model —
can smuggle an authorisation, an execution, or an unrecorded
side effect through a "recommendation".

## 2. Architecture: provider-independent orchestrator

```
   ITSM Module (incident / change / problem / request / CMDB)
        │  typed decision request (versioned schema)
        ▼
   ┌──────────────────────────────────────────────────┐
   │  Decision Intelligence Orchestrator (Rust)       │
   │  request validation · context preparation ·      │
   │  provider routing · output validation · policy   │
   │  validation · lifecycle · audit · feedback       │
   └──────┬───────────────┬───────────────┬───────────┘
          │               │               │
   ┌──────┴──────┐ ┌──────┴───────┐ ┌─────┴──────┐
   │ Rules /     │ │ Local ML     │ │ Laya       │
   │ Statistical │ │ (ONNX,       │ │ Adapter    │
   │ Provider    │ │ future)      │ │ (future)   │
   └─────────────┘ └──────────────┘ └────────────┘
          ▲               ▲               ▲
          └───────────────┴───────────────┘
        Provider-independent interface (this document)
        — modules NEVER call a provider directly,
        and NEVER call Laya's Python API directly.
```

`[RECOMMENDATION]` The rules are structural:

1. **Modules depend only on the provider-independent interface.**
   A module sends a typed request to the Orchestrator and receives
   a typed decision. It knows the use case and the schema version;
   it does not know or care which provider answered.
2. **The Orchestrator is Rust, in the engine.** It owns request
   validation, context preparation, provider routing, output
   validation, policy validation, lifecycle, audit, and feedback
   linkage. It is the only component that talks to providers.
3. **Providers sit behind adapters.** Each adapter translates
   between the provider-independent contract and the provider's own
   API (including Laya's Python API). An adapter may fail, time
   out, or be disabled without affecting the Orchestrator or any
   module.
4. **Laya is one provider among several**, reached only through its
   adapter. Per the delivered Laya dossier (`MOLECULE_LAYA_COMPATIBILITY_AND_INTEGRATION_DOSSIER.md`):
   "Laya" names **two engines** — the classic encoder checkpoints
   (ModernBERT-large 421M / multilingual 322M, 512-token English /
   8,192-token multilingual context) and the vega engine (default
   since 0.5.0, frozen LLM reader 0.8B–27B, 73,728 tokens,
   multimodal). The Rust path (`laya-rust` / `laya-onnx`, added in
   v0.4.11) covers the **classic checkpoints only**, in-process on
   ONNX Runtime with no Python at runtime, after a one-time ONNX
   export; there is no evidence it supports vega. The Python path
   is first-class for vega/learning/HTTP server (Python ≥ 3.10,
   torch 2.14). The dossier recommends Option A (direct Rust/ONNX,
   classic checkpoints) as the only initially-shipped path and
   Option B (isolated local Python sidecar, loopback-only, opt-in)
   as a second phase; PyO3 is not justified. Any design saying
   "integrate Laya" must state which engine.
5. **Provider output is untrusted input.** The Orchestrator
   validates every provider response against the response schema
   (types, enums, ranges, record-version match) before it is
   stored, shown, or acted on. A response that fails validation is
   rejected, logged, and audited — never partially applied.

## 3. Decision types

`[RECOMMENDATION]` Three typed decision shapes cover the initial
use cases, matching Laya's own primitives (dossier §7: `choice`
picks from a caller-defined set; `score` places state on a
caller-defined ordinal scale; `noul` is a yes/no question).
Abstention is a cross-cutting outcome (§3.4), not a fourth type.
Each is versioned independently per use case.

### 3.1 Choice decision

The provider selects one option from a closed, caller-supplied
set, optionally ranked.

- Examples: incident category, request catalog item, problem
  classification, change type.
- Output: selected option ID, ranked alternatives (with scores
  only where genuinely available), abstention flag.
- The option set comes from the caller (the module's real taxonomy),
  never invented by the provider. A provider that returns an option
  outside the set fails output validation.

### 3.2 Score decision

The provider returns a numeric score and/or a band on a defined
scale, with its basis.

- Examples: change risk score (0–100 + band low/medium/high),
  SLA breach probability, duplicate similarity score.
- Output: score, band, scale definition ID, contributing factors
  (evidence), calibration status.
- Scores without a defined scale, or a band inconsistent with the
  score, fail output validation. A score is never displayed as a
  probability unless the model card states it is calibrated as one.

### 3.3 `noul` decision (yes/no)

> **CORRECTION (2026-12-01, from the delivered Laya dossier §7):**
> an earlier draft of this section misread Laya's `noul` as
> "no-decision" / abstention. That is wrong. In Laya, `noul` is a
> **yes/no question primitive**: it returns `noul` = the
> probability the answer is yes (upstream does not expand the
> acronym in the material read — do not expand it). Abstention is
> a separate outcome (Laya's `abstain` flag / `route: review`),
> covered in §3.4 below. This correction is recorded here rather
> than silently fixed, so a reader of an earlier draft is not
> misled.

- Examples: "does this incident need escalation?", "is this change
  eligible for the standard path?" (as a yes/no gate — note the
  eligibility verdict itself still comes from Molecule's rules,
  §5.3).
- Output: yes/no answer with its probability (only where genuinely
  calibrated — see the calibration warning in §3.4), plus the
  abstention/route fields where the provider supplies them.
- A `noul` answer is a decision like any other: it is validated,
  recorded, and subject to human review. A yes/no answer must
  never be treated as an approval or an execution authorisation.

### 3.4 Abstention (no-decision) — a cross-cutting outcome

Abstention is not a decision type; it is an outcome any decision
type can produce. The provider declines to decide, and the
decline is a first-class, successful outcome, not an error.

- Output: abstention reason code (`insufficient_data`,
  `low_confidence`, `out_of_scope`, `conflicting_evidence`,
  `provider_unavailable`), plus what would be needed to decide.
- Laya mapping (dossier §7/§10): `abstain == true`, a conformal
  `prediction_set` with > 1 option, or `route == "review"` all
  mean "send to a human / rules engine". Upstream instruction:
  **"Gate on `route`, never on a confidence number."** `route`
  is `auto` or `review`; `unbound` (out-of-distribution) is
  informational only — upstream's own data says it fires on 71%
  of normal rows, so it must not route on its own.
- The Orchestrator treats abstention as a normal result: the module
  proceeds without intelligence input (human decides, or the
  rules path is tried). Abstention rate is a measured metric
  (see evaluation doc).
- Calibration warning (dossier §10, high confidence): Laya's
  shipped classic checkpoints are **over-confident as released**,
  and the multilingual checkpoint ships with **no fitted
  temperatures at all**. Any Molecule use must fit temperatures /
  conformal thresholds on Molecule's own labelled data before
  trusting the numbers. Ship with no fitted calibration rather
  than with upstream's generic calibration.

`[RECOMMENDATION]` Every decision response carries exactly one of:
a choice, a score, or a `noul` yes/no answer — or an abstention
(§3.4) — plus common metadata (§4). A response with none, or with
more than one, fails validation.

## 4. Request / response fields

### 4.1 Request (module → Orchestrator)

`[RECOMMENDATION]` Common fields for every use case:

| Field | Meaning |
|---|---|
| `decisionId` | Caller-assigned stable ID for idempotency / tracing |
| `useCase` | e.g. `incident.classification`, `change.risk`, `problem.root_cause` |
| `schemaVersion` | Version of the use-case request schema |
| `decisionType` | `choice` / `score` / `noul` (yes/no, §3.3); abstention (§3.4) is available for every type |
| `sourceRecord` | Record type + ID + record version |
| `context` | Use-case-specific input (see §4.3), already permission-checked by the caller |
| `optionSet` | For choice decisions: the closed option set + version |
| `requestedBy` | Session/user (from the engine, not caller-supplied) |
| `requestedAt` | Timestamp (engine-assigned) |
| `timeoutMs` | Caller timeout; Orchestrator enforces its own cap |

### 4.2 Response (Orchestrator → module)

| Field | Meaning |
|---|---|
| `decisionId` | Echo of the request ID |
| `useCase` / `schemaVersion` | Echo + response schema version |
| `state` | Decision state (§6) |
| `kind` | `rule_based` / `statistical` / `ml` / `human_confirmed` (never for a fresh provider output) |
| `providerId` / `providerVersion` | Which provider answered (or `rules` / `statistical`) |
| `modelId` / `modelVersion` | Where applicable |
| `result` | Choice / score / abstention (§3) |
| `evidence` | Rule ID, statistic, top features, or provider explanation |
| `confidence` | Only where genuinely calibrated; otherwise absent |
| `validationStatus` | `validated` / `rejected_by_validation` (+ reason) |
| `durationMs` | Provider + orchestration time |
| `producedAt` | Timestamp |
| `expiresAt` | For cacheable decisions (§8); absent if not cacheable |
| `auditRecordId` | Link to the audit entry for this decision |

### 4.3 Per-use-case context (initial set)

`[RECOMMENDATION]` Each use case defines its own versioned
context schema. Illustrative sketches (not schemas):

- `incident.classification`: title, description, service, source,
  reporter context (no secrets).
- `incident.priority_assignment`: incident fields + queue load +
  group capabilities (no individual performance data without a
  privacy basis).
- `incident.duplicate_detection`: incident fields + candidate
  window + similarity inputs.
- `change.risk`: change fields, scope (CIs, services), history
  summary, rollback/pre-check presence flags.
- `change.standard_eligibility`: change fields + the standard-change
  eligibility ruleset version — see §5.3.
- `problem.root_cause`: linked incidents, known errors, knowledge
  excerpts.
- `request.classification`: request text + catalog taxonomy version.
- `cmdb.duplicate_detection` / `cmdb.relationship_suggestion`:
  CI attributes + candidate CIs.

`[UNRESOLVED]` The exact field lists and versions are specified
at implementation time, per use case, with the model cards.

### 4.4 Illustrative examples

Illustrative request (documentation only):

```json
{
  "decisionId": "dec_illustrative_001",
  "useCase": "incident.classification",
  "schemaVersion": "1",
  "decisionType": "choice",
  "sourceRecord": {"type": "incident", "id": "INC-0001", "version": 7},
  "context": {"title": "BGP flapping on edge-01", "service": "wan"},
  "optionSet": {"id": "incident-category-v3", "options": ["network", "compute", "storage"]}
}
```

Illustrative response (documentation only):

```json
{
  "decisionId": "dec_illustrative_001",
  "useCase": "incident.classification",
  "schemaVersion": "1",
  "state": "proposed",
  "kind": "ml",
  "providerId": "onnx-local",
  "modelId": "incident-classifier",
  "modelVersion": "1.2.0",
  "result": {"choice": "network", "alternatives": [{"option": "compute", "score": 0.12}]},
  "evidence": {"topFeatures": ["title tokens: bgp, flap"]},
  "validationStatus": "validated",
  "durationMs": 42,
  "producedAt": "2026-12-01T03:30:00Z"
}
```

## 5. Decision lifecycle

### 5.1 Pipeline stages

```
Created / Updated
  → Requested
  → Input Validation
  → Context Preparation
  → Provider Inference
  → Output Validation
  → Policy Validation
  → Human Review  OR  explicitly authorised low-risk acceptance
  → Confirmation
  → Native Workflow Action
  → Audit
  → Feedback
```

`[RECOMMENDATION]` Each stage is explicit and recorded:

1. **Created / Updated** — the module creates (or re-creates, on
   record update) a decision request. Re-requesting after a
   material record change is a new decision, not an edit.
2. **Requested** — the Orchestrator accepts the request (session
   valid, permission for the source record held, use case enabled).
3. **Input Validation** — schema, enums, ranges, option-set
   version, record-version match. Failure → state
   `rejected_by_validation`, audited.
4. **Context Preparation** — the Orchestrator assembles the
   provider input from authoritative records (re-read in Rust, not
   trusted from the caller), applying the feature allow-list and
   redaction. If required context is missing, the decision
   abstains (`insufficient_data`) rather than guessing.
5. **Provider Inference** — routing to the configured provider for
   the use case (rules → statistical → ML → Laya, per policy),
   with timeout and circuit-breaker. Provider failure → the
   Orchestrator falls back per policy (next provider, rules-only,
   or abstention) and records the failure.
6. **Output Validation** — response schema, option-set membership,
   score/band consistency, record-version match, provider identity
   match. Failure → `rejected_by_validation`, audited, provider
   failure counted toward its circuit-breaker.
7. **Policy Validation** — the Orchestrator checks the decision
   against policy: is this use case allowed to auto-accept? Is the
   provider/model approved and active? Are the decision's
   conditions met (e.g. change-risk minimum data)? A decision that
   passes provider validation but fails policy validation is
   rejected, not shown as valid.
8. **Human Review OR explicitly authorised low-risk acceptance** —
   the default is human review. Auto-acceptance is permitted only
   where a low-risk policy has been explicitly approved for that
   use case (see §5.2), and even then only for the bounded actions
   that policy names.
9. **Confirmation** — the human (or the authorised policy) confirms
   the decision, possibly edited. An edited decision records both
   the original and the final values.
10. **Native Workflow Action** — the module performs the resulting
    action through the normal engine path (permission-checked,
    audited): e.g. setting the incident category, linking a
    duplicate, creating a problem candidate. The decision does not
    perform the action itself.
11. **Audit** — the decision, its validation outcomes, the human
    confirmation, and the resulting action are audit records.
12. **Feedback** — the human outcome (accepted / edited / rejected
    + reason) is linked to the decision record for evaluation
    (see §9 and the evaluation doc).

### 5.2 Low-risk auto-acceptance

`[RECOMMENDATION]` Auto-acceptance is the exception, narrowly
scoped, and separately approved per use case. It is permitted only
when **all** hold: (a) the use case is on the approved low-risk
list; (b) the action is reversible and low-blast-radius (e.g.
suggesting a knowledge article link, pre-filling a non-authoritative
field the human can change); (c) the provider/model is approved and
active; (d) the decision passed all validations; (e) the policy
names the exact action. Auto-acceptance never covers: approvals,
executions, state transitions on changes/incidents, priority on a
major incident, RBAC, or anything touching credentials or audit.
`[UNRESOLVED]` The initial low-risk list — recommendation: start
with an empty list (everything requires human review) and add use
cases only after operational evidence.

### 5.3 Laya cannot approve or execute a change

`[VERIFIED]` (master-spec constraint, restated as a contract rule):
no provider — Laya included — can approve a change, execute a
change, or transition a change's lifecycle. A Laya recommendation
about a change is a decision in state `proposed` awaiting human
review, exactly like any other provider's. A Standard-change
recommendation must still pass Molecule's own standard-change
eligibility rules (rules-based, in Rust) before it can even be
presented as a standard-change candidate; the provider's opinion
that a change "looks standard" is not eligibility. Eligibility
failure means the recommendation is not offered, with the failing
rule shown.

### 5.4 Approval ≠ execution; execution ≠ verification

`[RECOMMENDATION]` The lifecycle keeps these separate by
construction: a decision's confirmation is not the workflow action
(§5.1 stage 10), and the workflow action's completion is not its
verification. Verification is a separate recorded step owned by
the module (post-checks, as in the existing Molecule safety model:
dry-run-first, backup-before-apply, verification as a separate
state). A decision record must never be cited as proof that an
action was executed or verified.

## 6. Decision states

`[RECOMMENDATION]` The decision state machine:

| State | Meaning |
|---|---|
| `proposed` | Provider output validated; awaiting human review (or auto-acceptance evaluation) |
| `auto_accepted` | Accepted under an explicitly approved low-risk policy (§5.2); policy ID recorded |
| `requires_human_review` | Needs a human (default; also the state when auto-acceptance is not applicable) |
| `abstained` | Provider declined to decide (§3.3); reason recorded |
| `rejected_by_validation` | Failed input, output, or policy validation; reason recorded |
| `failed` | Provider/orchestrator error (timeout, provider down, circuit open); may be retried per §8 |
| `expired` | Decision superseded (source record changed materially) or past its `expiresAt` |

Transitions: `proposed` → (human confirms → confirmation stage)
or → `expired` (record changed). `requires_human_review` →
confirmed / rejected-by-human (recorded as feedback, not as a
validation rejection — the distinction matters for metrics).
`failed` → re-requested (new decision) or `abstained` if fallback
policy says so. No state transitions backwards except
re-requesting as a new decision. `[UNRESOLVED]` Whether a human
rejection of a decision is a terminal state (`rejected_by_human`)
or feedback on a `proposed` decision — recommendation: feedback
on the decision record, keeping the state machine to the seven
states above, with the human outcome in the feedback fields.

## 7. Provider adapter contract

`[RECOMMENDATION]` Every adapter (Rules, Statistical, ONNX local,
Laya, future) implements the same interface:

- `providerId`, `providerVersion`, `adapterVersion`
- `supportedUseCases[]` with supported schema versions
- `infer(request) → response | abstention | error`, within the
  Orchestrator's timeout
- `health() → available / degraded / unavailable` with a reason
- `capabilities()` — decision types supported, whether confidence
  is genuinely available, whether explanations are available

Adapter rules:

1. The adapter translates; it does not decide policy. It must not
   add, remove, or reinterpret options, scores, or bands.
2. The adapter must not retain source-record data after the call,
   except where the provider's own documented behaviour requires
   it — in which case the retention is declared in the adapter
   card and approved.
3. The adapter must not make network calls except to its declared
   provider endpoint (for Laya Option A: none — no network at
   runtime; for Option B/C: loopback only, per the dossier).
4. The adapter must surface provider errors distinctly from
   abstentions: an error is `failed`, not a low score.
5. Laya adapter specifics per the delivered dossier: Option A
   transport is in-process ONNX Runtime via `laya-onnx` (classic
   checkpoints; load an exported ONNX directory — `model.onnx`,
   `tokenizer/`, `rl_agent_config.json` — call `predict` /
   `predict_long` / `predict_batch`); Option B/C transports are a
   local Python sidecar (stdio NDJSON or Unix socket, same pattern
   the engine already uses) or `laya-serve` (Jev-compatible HTTP on
   loopback, behind `LAYA_API_KEY`). Still open: exact Rust call
   signatures (medium confidence in the dossier), the error
   taxonomy, and timeout behaviour — to be pinned from the adapter
   implementation, not assumed.

## 8. Resilience

Covered in detail in the security companion and summarised here
as contract behaviour:

- **Laya unavailable must not block ITSM.** If the Laya adapter
  is down, the Orchestrator routes to the next configured provider
  (rules/statistical/local ML) or abstains. Incident creation,
  change submission, and approvals proceed with "intelligence
  unavailable" shown honestly.
- **Timeouts and bounded retries.** Each provider call has a
  timeout (default suggestion: 5 s, per use case). Retries are
  bounded (suggestion: at most 1 retry) and only for idempotent,
  read-only inference calls. **No retry of non-idempotent actions**
  — and inference itself must be side-effect-free, so a retry can
  never double-apply anything.
- **Caching.** Only safe, cacheable decisions may be cached
  (suggestion: classification-type decisions on immutable input),
  only with the source record version in the cache key, and only
  until `expiresAt` or record change. A cached decision is
  re-validated against the current record version before use; a
  version mismatch invalidates it. Risk/score decisions and
  anything time-sensitive are not cached by default.
  `[UNRESOLVED]` Cache storage location and TTL defaults.
- **Audit of failures/rejections.** Every `failed`,
  `rejected_by_validation`, and `abstained` outcome is recorded
  (decision record + audit entry where it indicates misuse or a
  provider problem). Silent failures are not permitted.
- **Provider disablement.** An admin can disable a provider (or a
  single use case's provider) without disabling ITSM: the
  Orchestrator routes around it, the UI shows the provider as
  disabled with an explanation, and in-flight decisions complete
  or fail cleanly — they are never left hanging.

## 9. Feedback and evaluation (summary)

Full specification: `MOLECULE_ML_EVALUATION_AND_FEEDBACK.md`.
Contract-level requirements:

- Every decision record stores: the original recommendation, the
  final engineer decision (accepted / edited / rejected), the
  correction reason where edited/rejected, model/provider and
  schema versions, reviewer identity, and timestamp.
- **Never auto-train on every correction.** Corrections enter a
  labelled feedback pool; training (or rule-pack revision) uses
  curated datasets built from that pool by an explicit, approved
  curation step.
- Training, calibration, and held-out datasets are separate; a
  record used for training is never used to report the model's
  performance.
- Per-use-case metrics: precision, recall, F1, confusion matrix,
  calibration, abstention rate, human-review rate, false-positive
  rate — measured on held-out data and on operational feedback
  separately, and never blended.

## 10. Initial use cases (§12.3 of the master spec)

`[RECOMMENDATION]` Initial scope, each with its own versioned
schemas, model card (or rule-pack card), and evaluation gate:

| Use case | Decision type | First provider |
|---|---|---|
| Incident classification | choice | Rules → statistical → ML |
| Incident priority / assignment | choice (+ score) | Rules → ML |
| Incident duplicate / related | choice (ranked) | Statistical (similarity) |
| Change risk | score | Rules (checklists) until the sufficient-data gate passes; ML only after |
| Change standard-eligibility | choice | Rules (eligibility ruleset in Rust) — provider input advisory only |
| Problem root-cause suggestion | choice (ranked) | Rules → ML |
| Request classification | choice | Rules → ML |
| CMDB duplicate / relationship | choice (ranked) | Statistical → ML |

`[ASSUMPTION]` The rules provider ships first for every use case;
statistical/ML/Laya providers are added per use case only after
their evaluation gate passes. No use case launches with Laya as
its only provider.

## 11. Admin UI and phased approach (summary)

- **Laya admin UI** (§12.8 of the master spec): provider status
  and health, per-use-case provider routing, enable/disable,
  timeouts, model/version inventory, decision history and audit
  linkage, feedback review. It is an admin surface (`policy:admin`
  or the intelligence-admin permission — see governance doc §6);
  it configures providers, it never lets an admin bypass the
  hard prohibitions through configuration.
- **Phased approach** (§12.10): prototype only after approval of
  this architecture; a controlled sample dataset first; held-out
  evaluation before any production use; the production adapter
  only after a second, explicit approval. The prototype must not
  be wired into the production Orchestrator routing until that
  approval lands. `[UNRESOLVED]` The controlled sample dataset's
  source and contents.

## 12. Open decisions

1. Human-rejection state vs. feedback-only (§6).
2. Initial low-risk auto-acceptance list — recommendation: empty (§5.2).
3. Cache location and TTLs (§8).
4. Timeout and retry defaults per use case (§8).
5. Controlled sample dataset for the prototype (§11).
6. Laya adapter: transport resolved in outline by the dossier —
   Option A (`laya-onnx`, classic checkpoints, in-process ONNX
   Runtime) is the recommended primary path; Option B (isolated
   Python sidecar) is a later opt-in phase. Still open: crates.io
   availability of `laya-onnx` (re-check at implementation time),
   verification of the ONNX export, and the exact Rust call
   signatures (medium confidence in the dossier).
7. Per-use-case schema field lists and versions (§4.3).

## 13. Document control

- Author: Track F — research/documentation only. Date: 2026-12-01.
- Baseline: no orchestrator, adapter, or decision record exists.
- Companions: `MOLECULE_DECISION_INTELLIGENCE_SECURITY.md`
  (hard prohibitions, validation, threat model),
  `MOLECULE_ML_EVALUATION_AND_FEEDBACK.md`,
  `MOLECULE_INTELLIGENCE_ARCHITECTURE.md`,
  `MOLECULE_ML_MODEL_GOVERNANCE.md`.
