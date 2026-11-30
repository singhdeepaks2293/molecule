# Molecule ML Model Governance

> **Status: RESEARCH AND DOCUMENTATION ONLY — NOT IMPLEMENTED.**
> This document is architecture for a future, separately approved
> phase. No model registry, model card, approval workflow, or
> governance process described here exists in Molecule today.
> Nothing here claims any model is built, evaluated, approved, or
> running.
>
> Evidence labels: `[VERIFIED]` checked against the current repo;
> `[ASSUMPTION]` working assumption; `[RECOMMENDATION]` design
> recommendation; `[UNRESOLVED]` open decision;
> `[PENDING DOSSIER]` depends on the parallel Laya dossier
> (`MOLECULE_LAYA_COMPATIBILITY_AND_INTEGRATION_DOSSIER.md`) or
> Elasticsearch doc (`MOLECULE_ELASTICSEARCH_INTEGRATION.md`).
> Both dossiers landed in `docs/itsm/` while this document set
> was being written and their verified facts have since been
> incorporated where cited; anything still marked this way could
> not be verified even against the delivered dossier.

## 1. Purpose

Model governance answers, for every model Molecule might ever run:
what it is for, who owns it, what it was trained on, how well it
actually works, what it must never be used for, who approved it,
how it can be rolled back, and when it must be retired. Without
this, "ML" is an unaccountable black box inside a security product
— unacceptable for an orchestrator that touches production network
changes. Governance is therefore a precondition for running any
model, not paperwork after the fact.

Scope: all statistical and ML models, the rules engine's versioned
rule packs (lighter-weight governance — see §3.5), and provider
adapters (Laya and any future provider) insofar as they produce
predictions. It does not cover deterministic application logic.

## 2. Verified baseline `[VERIFIED]`

- No model, registry, or governance process exists in the repo.
- What does exist and is reused: the Rust engine as the authority
  for policy and audit; hash-chained append-only audit; 13
  permissions with Admin/Operator/Read-Only/Approver roles;
  self-approval refused by the engine; SQLite as system of record;
  the "no dependency without approval" discipline and the approved
  Phase C crate list (`docs/CRATE_REVIEW.md`).
- The approval-workflow pattern already exists for AAA changes
  (`aaa.approvals.*`: request/approve/reject with reason,
  separation of duties). Model approval should reuse this pattern
  rather than invent a second one — see §6.

## 3. Model card (per-model record)

`[RECOMMENDATION]` Every model has a model card stored in SQLite
(owned by the engine) and viewable in the UI. No model runs without
a complete card. Fields:

### 3.1 Identity and purpose

| Field | Content |
|---|---|
| Model ID | Stable ID, e.g. `incident-classifier` |
| Version | SemVer; each version is immutable once approved |
| Purpose | The single use case it serves (one model, one use case) |
| Owner | Named person/role accountable for the model |
| Status / lifecycle | `proposed / evaluating / approved / active / deprecated / retired / quarantined` |
| Input schema version | Version of the input contract it accepts |
| Output schema version | Version of the output contract it produces |
| Feature extractor version | Version of the feature code it depends on |
| Runtime | Rules / statistical / ONNX / Laya-adapter / other provider |
| Licence | Licence of the model artifact and of its training data, where applicable |

### 3.2 Training provenance

| Field | Content |
|---|---|
| Training data description | Source, time range, record counts, inclusion criteria |
| Data provenance | Where the data came from (production export, synthetic, public dataset); consent/licence basis |
| Preprocessing | Exact steps (tokenisation, normalisation, pseudonymisation) with versions |
| Training code / pipeline version | Reference to the (offline) training pipeline version |
| Base model | If fine-tuned or derived, the base model ID/version/licence |
| Known gaps | Populations, vendors, or scenarios under-represented in training data |

`[RECOMMENDATION]` Training data must never contain secrets,
tokens, passwords, or private keys. Any training export passes
through the same redaction as the search indexer (see
`MOLECULE_SEARCH_SECURITY_AND_INDEXING.md`). Training on
production data requires explicit approval naming the data class
and the purpose.

### 3.3 Evaluation summary

The card records the latest evaluation (see
`MOLECULE_ML_EVALUATION_AND_FEEDBACK.md` for method):

- Evaluation dataset ID, size, time range, and split
  (train/calibration/held-out)
- Precision, recall, F1 (per class where relevant), confusion
  matrix (summary or link to the full stored evaluation record)
- Calibration status: calibrated / uncalibrated / not applicable,
  with the method and the measured calibration error where
  applicable
- Abstention rate (how often the model declined to predict) and
  the abstention rule
- False-positive rate, and the false-positive cost for this use
  case (e.g. a false "high risk" blocks work; a false duplicate
  wastes triage time)
- Baseline comparison: the rule/statistical baseline's metrics on
  the same held-out set, and the margin by which the model beats
  it (or does not)
- Evaluation date, evaluator, and the approval decision it
  supported

`[RECOMMENDATION]` A card whose evaluation is older than its
review cadence (see §7) is flagged stale; a stale model keeps
running only until its review date, then requires re-evaluation
or deprecation — it does not silently keep running forever.

### 3.4 Minimum data

| Field | Content |
|---|---|
| Minimum training records | Count below which the model must not be trained |
| Minimum inference context | What a single inference needs (e.g. "incident needs title + description + service") |
| Minimum operational history | For prediction use cases (esp. change risk): count of past cases with known outcomes per class |
| Behaviour below minimum | Abstain with "insufficient data" — never guess |

### 3.5 Integrity, approval, rollback, retention, privacy, limitations

| Field | Content |
|---|---|
| Integrity | SHA-256 of the artifact; signing key/method if signed; verification result and date |
| Approval | Approver, date, approval record ID (linked to the approvals workflow, §6), conditions attached |
| Rollback | Previous active version ID; rollback procedure reference; last rollback test date |
| Retention | Prediction-history retention for this model; artifact retention after retirement |
| Privacy | Data classes the model touches; pseudonymisation applied; who may see its predictions |
| Limitations | Explicit non-goals and known failure modes (e.g. "not validated for non-English text", "unreliable when history < N") |
| Kind | `rule_based` / `statistical` / `ml` / `human_confirmed` — see §4 |

### 3.6 Rules packs (lighter governance)

`[RECOMMENDATION]` Versioned rule packs get a slim card: rule
pack ID/version, owner, rule list with IDs, change history, test
results (rules are unit-testable against fixtures), and approval.
Rules change more often than models and are reviewable by reading
them; their governance is correspondingly lighter, but they are
still versioned, approved, and auditable — never edited live
without a version bump.

## 4. Distinguishing finding kinds

`[RECOMMENDATION]` The four kinds are a first-class, visible
distinction everywhere a finding is shown, stored, or evaluated:

| Kind | How it is produced | What "correct" means | Confidence? |
|---|---|---|---|
| `rule_based` | Deterministic rule matched | Rule fired on the stated facts | No |
| `statistical` | Threshold/statistical detector | Statistic crossed a recorded threshold | No — statistic shown |
| `ml` | Registered ML model | Model output on held-out evaluation | Only if genuinely calibrated |
| `human_confirmed` | Human confirmed/corrected a finding | A named reviewer decided | No — reviewer shown |

Rules for handling:

1. A finding's kind is immutable once recorded; a human
   confirmation creates a *new* linked record of kind
   `human_confirmed`, it does not rewrite the original kind.
2. Evaluation metrics are computed **per kind and per use case** —
   never blended into one "accuracy" across kinds.
3. The UI renders each kind distinctly (label + evidence style);
   an ML output must never be styled as a verified fact, and a
   rule hit must never be styled as an AI prediction.
4. Feedback and training eligibility differ by kind: rule
   corrections go to rule-pack review; ML corrections go to the
   labelled feedback pool (see evaluation doc); statistical
   corrections go to threshold review.
5. `[UNRESOLVED]` Whether `human_confirmed` findings may be used
   as training labels — default recommendation: only via the
   explicit dataset-curation step in the evaluation doc, never
   automatically.

## 5. Lifecycle

```
proposed → evaluating → approved → active
                              ↓
                       deprecated → retired
                              ↓
                        quarantined (from any state, on
                        integrity failure / evaluation failure /
                        safety incident)
```

`[RECOMMENDATION]` Transitions and their rules:

- **proposed → evaluating**: card drafted; artifact installed and
  integrity-verified; evaluation dataset assigned.
- **evaluating → approved**: evaluation gate passed (metrics +
  baseline margin + calibration/abstention behaviour); approval
  granted via the approvals workflow (§6) with conditions recorded.
- **approved → active**: activation is a separate, audited admin
  action (approval ≠ activation, mirroring approval ≠ execution
  in the wider design). Only one active version per use case.
- **active → deprecated**: superseded by a newer version, or
  review overdue, or performance degradation observed. Deprecated
  models keep serving only until their replacement is active or
  their sunset date, whichever is first.
- **deprecated → retired**: artifact removed/archived per
  retention; predictions retained per policy; no further inference.
- **→ quarantined** (any state): integrity check fails, evaluation
  on new data fails badly, a safety incident implicates the model,
  or its provider is disabled. Quarantine stops inference
  immediately; the model cannot return to active without a fresh
  evaluation and approval.
- **Rollback**: re-activating a previous approved version. It is an
  audited action with a reason, it requires the previous version
  to still be approved and integrity-verified, and it is tested
  (a rollback drill per release cycle is recommended).

`[ASSUMPTION]` Model activation/deactivation is infrequent and
human-driven; there is no auto-promotion of a newly evaluated model
to active.

## 6. Approval workflow

`[RECOMMENDATION]` Reuse the existing approvals pattern
(`aaa.approvals.*` semantics: request with reason → approve/reject
with reason → separation of duties — the requester cannot approve
their own request; the engine enforces it):

- **Who requests**: the model owner (or delegate) submits the model
  version + card + evaluation report for approval.
- **Who approves**: a role holding an intelligence-approval
  permission. `[UNRESOLVED]` Whether this is `policy:admin`, a new
  `intel:admin` permission, or an Approver-role action — a contract
  decision for the implementation phase. Default recommendation: a
  dedicated permission, so model approval is not silently bundled
  with unrelated policy administration.
- **What is approved**: the specific version + evaluation + the
  conditions (use-case scope, data limits, review date). Approval
  of v1.2.0 is not approval of v1.3.0.
- **Separation of duties**: the person who trained/evaluated the
  model cannot be its sole approver. At least one approver must be
  independent of the model's production.
- **Conditions**: approval may carry conditions (e.g. "active only
  for incident classification, not change risk", "review in 90
  days", "abstain below N records"). Conditions are stored on the
  card and enforced by the orchestrator.
- **Audit**: every request, approval, rejection, activation,
  deprecation, quarantine, and rollback is an audit record in the
  hash-chained audit log, with actor, reason, model ID/version,
  and the approval record ID.

## 7. Review cadence and drift

`[RECOMMENDATION]` Every active model has a review date (default
suggestion: 90 days, set per model in its card). At review:

1. Re-run evaluation on recent held-out data; compare with the
   card's recorded metrics.
2. Check prediction/feedback trends (acceptance rate, correction
   rate, abstention rate) for drift.
3. Confirm the training-data limitations still hold for current
   operations (new services, new vendors, new terminology).
4. Decide: keep active (new review date), retrain/re-evaluate,
   deprecate, or quarantine.

`[UNRESOLVED]` Automated drift alerts (statistical monitoring of
input distributions) are desirable but are a later enhancement;
the first phase relies on scheduled review + feedback trends.
A model whose review is overdue is flagged in health/UI and — after
a grace period set in policy — auto-deprecated, not silently kept.

## 8. Privacy, retention, and data handling

- **Data minimisation**: models receive only the features their
  card allow-lists. Raw record text is passed only where the card
  justifies it (e.g. a text classifier needs the title/description);
  secrets and credentials are never features.
- **Prediction retention**: predictions inherit their source
  record's retention class; model-specific retention is recorded
  on the card. On source-record deletion, predictions are deleted
  or anonymised per the retention policy — `[UNRESOLVED]` the
  per-class choice (delete vs. anonymise for training value).
- **Training data retention**: training datasets are versioned and
  retained long enough to reproduce an evaluation (suggestion:
  retain the exact evaluation split for the life of the model
  version + one review cycle), then deleted per policy.
- **Access control**: model cards are readable by roles that may
  administer intelligence; prediction visibility follows source-
  record permissions (see intelligence architecture doc §9).
- **No cloud**: training and inference are local unless a cloud
  provider is explicitly configured and approved (see intelligence
  architecture doc §3.5). A model card must state its runtime
  location; a card claiming local execution must not depend on a
  network call.

## 9. Provider governance (Laya and future providers)

`[RECOMMENDATION]` A provider adapter (Laya, a future local ML
provider, a future cloud provider) is governed like a model with
an adapter card: provider ID/version, adapter version, transport,
capabilities, limitations, evaluation (per use case, through the
adapter), approval, and lifecycle. The provider itself is not a
model — its outputs are still validated by Rust, still recorded
as predictions with provider ID + version, and still subject to
the hard prohibitions (never grants permissions, never approves,
never executes). Laya facts from the delivered dossier
(`MOLECULE_LAYA_COMPATIBILITY_AND_INTEGRATION_DOSSIER.md`):
`laya` package and weights are Apache 2.0; continuous learning
(`laya.Learner`, `laya.Escalator`, `laya.vllm_teacher`) moved in
v0.5.4 to the separate `vegaml-learn` package under **PolyForm
Noncommercial 1.0.0 — do not bundle, depend on, or invoke it
without a commercial-licence decision** (safe default: exclude
entirely). The Rust path (`laya-onnx`) covers classic checkpoints
only, not vega; the project is ~10 weeks old with ~daily releases
and a 0.5.0 default-engine switch as precedent — pin exact Laya
version + checkpoint revision and expect churn. Calibration: the
shipped classic checkpoints are over-confident and multilingual
ships with no fitted temperatures; Molecule must fit temperatures
on its own labelled data and gate on `route`, never on a raw
confidence number. `[PENDING DOSSIER]` The dossier did not verify
`laya-onnx`'s current crates.io status nor the exact Rust call
signatures — re-check both at implementation time.

## 10. Risks and trade-offs

| Risk | Governance response |
|---|---|
| Unaccountable model in a security product | No model runs without a complete card + approval |
| Stale model silently degrading | Review cadence, drift checks, overdue auto-deprecation |
| Training-data leakage (secrets in data) | Redaction at export; allow-listed features; card records data classes |
| Approval theatre (self-approval) | Separation of duties; engine-enforced |
| Over-governance slowing rules | Slim rule-pack cards (§3.6) |
| Version confusion | Immutable versions; one active version per use case; rollback = re-activation |

## 11. Open decisions

1. Intelligence-approval permission: new vs. reuse `policy:admin` (§6).
2. Review cadence default and overdue grace period (§7).
3. Delete vs. anonymise predictions on source-record deletion (§8).
4. Whether `human_confirmed` findings may become training labels (§4).
5. Laya adapter card contents: resolved in outline by the
   delivered dossier (§9 above). Still open: `laya-onnx` crates.io
   status and exact Rust signatures (re-check at implementation).

## 12. Document control

- Author: Track F — research/documentation only. Date: 2026-12-01.
- Baseline: no ML/governance exists; Phases A–D verified.
- Companions: `MOLECULE_INTELLIGENCE_ARCHITECTURE.md`,
  `MOLECULE_ML_EVALUATION_AND_FEEDBACK.md`,
  `MOLECULE_DECISION_INTELLIGENCE_CONTRACTS.md`.
