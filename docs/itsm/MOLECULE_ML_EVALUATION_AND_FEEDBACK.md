# Molecule ML Evaluation and Feedback

> **Status: RESEARCH AND DOCUMENTATION ONLY — NOT IMPLEMENTED.**
> This document specifies evaluation and feedback method for a
> future, separately approved phase. No evaluation harness,
> dataset, feedback store, or metric described here exists in
> Molecule today. Nothing here claims any model has been evaluated
> or performs at any level.
>
> Evidence labels: `[VERIFIED]` checked against the current repo;
> `[ASSUMPTION]` working assumption; `[RECOMMENDATION]` design
> recommendation; `[UNRESOLVED]` open decision;
> `[PENDING DOSSIER]` depends on the parallel Laya dossier, which
> landed in `docs/itsm/` while this document set was being written;
> its verified facts have since been incorporated where cited (§10).
> Anything still marked this way could not be verified even against
> the delivered dossier.

## 1. Purpose

Evaluation is what separates a model that helps from a model that
merely sounds plausible. This document defines how Molecule
measures intelligence — before a model ships, while it runs, and
after humans correct it — and how human feedback re-enters the
system without corrupting it. Its central rule: **a model is
judged on data it has never seen, by metrics fixed before the test,
against the rule baseline it must beat.**

## 2. Verified baseline `[VERIFIED]`

- No ML, evaluation harness, dataset, or feedback mechanism exists.
- What is reused: SQLite as system of record; hash-chained audit;
  the approvals pattern (request/approve/reject with reason,
  separation of duties); the engine as the authority for policy.
- The existing verification discipline (Phases C–D: real tests
  against the real engine, honest reporting of what could not be
  verified) is the standard evaluation must meet: report what was
  measured, on what data, and what was not verified — never a bare
  "it works".

## 3. Evaluation principles

1. **Held-out first.** Performance is reported on a held-out set
   the model never trained on. Training-set performance is not
   evidence and must not be presented as such.
2. **Metrics fixed before the test.** The metric set and the pass
   thresholds for a use case are agreed (and recorded on the model
   card) before evaluation runs — not chosen after seeing results.
3. **Beat the baseline.** Every ML evaluation runs the
   rule/statistical baseline on the same held-out set. An ML model
   that does not beat the baseline by a pre-agreed margin does not
   ship, however sophisticated it is.
4. **Per use case, per kind.** Metrics are computed per use case
   and per finding kind (`rule_based` / `statistical` / `ml` /
   `human_confirmed`) — never blended into a single "accuracy".
5. **Operational metrics too.** Held-out metrics are necessary but
   not sufficient: acceptance rate, correction rate, abstention
   rate, review rate, and false-positive rate in live use are
   measured separately and can trigger review even when held-out
   metrics looked good.
6. **Reproducible.** An evaluation record pins the model version,
   input/feature schema versions, dataset ID and split, metric
   definitions, and the harness version, so it can be re-run and
   get the same result.

## 4. Datasets: training, calibration, held-out

`[RECOMMENDATION]` Three disjoint datasets per use case, with
strict separation:

| Dataset | Purpose | Rules |
|---|---|---|
| Training | Fit the model | May include human-confirmed labels only via the curation step (§6) |
| Calibration | Set thresholds; calibrate confidence (where applicable) | Disjoint from training; used to choose operating thresholds, not to report performance |
| Held-out | Report performance; the approval gate | Disjoint from both; never used for training, threshold tuning, or model selection. A record used here is never used to report performance after being used elsewhere. |

Further rules:

- **Splits are by time where the use case is temporal** (train on
  older records, evaluate on newer ones) so the evaluation reflects
  deployment reality rather than random-split optimism. Random
  splits are acceptable only where the use case has no time
  dependence, with the choice justified on the model card.
- **Splits are by entity where leakage is a risk** (e.g. all
  records for one service in one split) — `[UNRESOLVED]` per use
  case, decided at dataset design time.
- **Dataset records** are versioned (dataset ID + version), with
  provenance (source, time range, inclusion/exclusion criteria,
  labelling method, labeller identity where human-labelled).
- **Minimum sizes** per use case are set on the model card before
  training (see governance doc §3.4). Below the minimum, the honest
  outcome is "insufficient data" — training does not proceed on a
  hope.
- **No secrets in datasets.** Dataset construction passes through
  the same redaction as search indexing and feature extraction.
  A dataset containing a secret is a data incident: quarantine the
  dataset, delete the affected copies, audit it.
- **Synthetic data** may supplement (never replace) real held-out
  data for rare classes; the synthetic proportion and generation
  method are recorded, and held-out metrics are reported split by
  real vs. synthetic.

`[ASSUMPTION]` Molecule deployments are small, so held-out sets
will be small too. Small held-out sets mean wide confidence
intervals — the evaluation report must show the interval (or the
raw counts), not just a point estimate. A 90% precision on 20
samples is not the same evidence as 90% on 2,000.

## 5. Metrics

`[RECOMMENDATION]` Measured per use case, on the held-out set,
and (separately) on operational feedback:

### 5.1 Classification-style use cases

- **Precision, recall, F1** — per class, plus macro-averaged;
  the risky/important class is reported individually (e.g. for
  change risk, recall on the "high risk" class matters more than
  overall accuracy).
- **Confusion matrix** — the full matrix is stored with the
  evaluation record; the model card carries a summary. The matrix
  is what reveals the costly confusions (e.g. high-risk changes
  called low-risk).
- **Accuracy is reported but never the headline metric** — it hides
  class imbalance.

### 5.2 Ranking / recommendation use cases

- Precision@k / recall@k for the rank depth the UI actually shows;
  mean reciprocal rank where a single correct answer is expected
  (e.g. duplicate detection: is the true duplicate in the top 3?).

### 5.3 Score use cases

- Calibration: measured calibration error (e.g. expected
  calibration error) where the score is presented as a probability;
  otherwise, band-wise outcome rates (of changes scored "low risk",
  what fraction actually failed?).
- Discrimination: e.g. AUC-ROC/AUC-PR where appropriate — reported
  with the caveat that discrimination without calibration does not
  justify showing a probability.

### 5.4 Operational metrics (all use cases)

| Metric | Definition | Why it matters |
|---|---|---|
| Abstention rate | Share of requests the provider declined | High abstention = low coverage; low abstention with low accuracy = overconfidence |
| Human-review rate | Share of decisions requiring human review | Measures the human load the system creates |
| Acceptance rate | Share of surfaced recommendations accepted unchanged | Low acceptance = the model is not helping |
| Edit rate / rejection rate | Share edited / rejected, with correction reasons | The signal for improvement — and for drift |
| False-positive rate | Share of positive predictions that were wrong (held-out + operational) | The cost driver: false alarms erode trust and waste triage |
| Time-to-decision | Inference duration (p50/p95) | A slow model that blocks triage is a failed model |
| Coverage | Share of eligible records that received a prediction | Reveals silent gaps (e.g. a provider failing for one record class) |

### 5.5 Calibration and confidence

`[RECOMMENDATION]` Confidence is reported only where the model
is genuinely calibrated (see intelligence architecture doc §3.4):

- Calibration is measured on the calibration set and verified on
  the held-out set; the method (e.g. Platt scaling, isotonic
  regression, or "not calibrated") is recorded on the model card.
- An uncalibrated score is shown as a score on its defined scale,
  never as a percentage probability.
- Where calibration is claimed, the evaluation reports the
  calibration error and a reliability summary; a model whose
  calibration degrades in operation (band-wise outcome rates
  drifting from predicted rates) is flagged for review.
- Rule-based and statistical findings have no confidence field at
  all — they carry a rule ID or a statistic.

## 6. Feedback: what is recorded

`[RECOMMENDATION]` Every surfaced decision/prediction links to a
feedback record, filled when the human acts:

| Field | Content |
|---|---|
| Decision/prediction ID | Link to the original record |
| Original recommendation | The exact recommendation as surfaced (choice/score + evidence snapshot) |
| Final engineer decision | `accepted` / `edited` / `rejected` |
| Final values | Where edited: the corrected values |
| Correction reason | Coded reason (e.g. `wrong_category`, `missing_context`, `outdated_information`, `duplicate_not_actual`) + free-text note |
| Model/provider + versions | Copied from the decision record (immutable) |
| Input/schema versions | Copied from the decision record |
| Reviewer | User ID (from the session — never caller-supplied) |
| Timestamp | Engine-assigned |

Rules:

- Feedback is append-only and linked; it never edits the original
  decision record.
- Feedback without a correction reason on edit/reject is
  incomplete — the UI requires a reason (coded, with optional
  note), because reason-less corrections cannot be curated.
- Feedback is permission-scoped: a user gives feedback only on
  decisions about records they may act on.
- Feedback volume is itself monitored: a sudden spike in
  rejections for a use case is a drift/safety signal, not just
  "users disagreeing".

## 7. Feedback: how it re-enters the system (and how it does not)

### 7.1 Never auto-train on every correction

`[RECOMMENDATION]` This is absolute. A correction is a feedback
record. It becomes training data only through an explicit,
approved curation step:

1. **Collection** — feedback accumulates in the feedback pool,
   linked to decisions.
2. **Curation** — a dataset curator (a role, not an automated
   job) builds a candidate training/calibration set from the pool:
   deduplication, exclusion of anomalous/bulk patterns, exclusion
   of feedback that contradicts the audit trail, exclusion of any
   record containing secrets, and labelling review for a sample.
   The curation rules and the resulting dataset ID/version are
   recorded.
3. **Approval** — the curated dataset's use for training is part
   of the model version's approval (governance doc §6). Training
   on an unapproved dataset is not permitted.
4. **Retraining** — produces a *new* model version, which goes
   through evaluation (§4–§5) and approval as a new version. The
   old version stays active until the new one is approved and
   activated.

### 7.2 What feedback is used for (without retraining)

- **Rule-pack review**: repeated corrections with the same reason
  against a rule-based finding go to the rule-pack owner as a
  revision proposal.
- **Threshold review**: statistical detectors' thresholds are
  reviewed against correction patterns.
- **Drift signal**: acceptance/rejection trends feed the model
  review cadence (governance doc §7).
- **UX review**: corrections citing `missing_context` or
  `outdated_information` may indicate a context-preparation gap,
  not a model gap.

### 7.3 Feedback poisoning defences

- Curation excludes bulk/anomalous correction patterns and
  feedback from sessions lacking the relevant permission.
- The feedback pool's provenance (reviewer, timestamp, record) is
  preserved so a poisoned batch can be identified and removed.
- A model trained on suspect feedback is quarantined pending
  re-evaluation (governance doc §5).

## 8. Evaluation gate (approval)

`[RECOMMENDATION]` A model version passes its evaluation gate only
when **all** of these are recorded:

1. Held-out metrics meet the pre-agreed thresholds for the use
   case (including the risky-class recall where applicable).
2. The model beats the rule/statistical baseline on the same
   held-out set by the pre-agreed margin.
3. Calibration status is as claimed on the card (or the card says
   uncalibrated and the UI shows no probability).
4. Abstention behaviour is demonstrated (the model abstains on
   genuinely insufficient input rather than guessing).
5. False-positive rate is within the agreed bound for the use
   case's cost profile.
6. The evaluation report (dataset IDs, splits, metrics, confusion
   matrix, calibration, reviewer) is complete and reproducible.

Failure of any item means the version is not approved. There is no
"approve with a note that metrics were missed" — the thresholds
are the gate, and changing them requires a new, recorded decision
before re-evaluation, not after.

## 9. Ongoing evaluation (in operation)

`[RECOMMENDATION]` Evaluation does not end at approval:

- **Scheduled re-evaluation** at the model's review cadence
  (governance doc §7) on recent held-out-style data.
- **Operational dashboards** (per use case): acceptance/edit/
  rejection rates, abstention rate, false-positive rate as
  revealed by corrections, latency. Visible to intelligence
  admins; summaries visible to module users where useful.
- **Drift triggers**: a sustained move in any operational metric
  beyond its agreed band triggers a review (not an automatic
  retrain, not an automatic deprecation — a human review that
  decides).
- **Evaluation records** for operational reviews are stored like
  pre-ship evaluations (same fields, marked operational), so a
  model's lifetime performance is auditable.

## 10. The controlled sample dataset and prototype phase

`[RECOMMENDATION]` (Master spec §12.10 phased approach.) Before
any production use of a provider such as Laya:

1. **Prototype only after approval** of this architecture.
2. **Controlled sample dataset** — a small, curated, explicitly
   approved dataset (contents and source `[UNRESOLVED]`), used
   only for the prototype. It must not contain production secrets
   or unredacted personal data.
3. **Held-out evaluation** on that dataset (or a held-out split of
   it) using the metrics in §5, against the rules baseline.
4. **Production adapter only after a second explicit approval**,
   informed by the prototype evaluation. The prototype must not
   be wired into production Orchestrator routing until then.

`[PENDING DOSSIER]` Laya-specific evaluation considerations
that the dossier left unverified (exact Rust call signatures;
the evaluation-harness guide read in full) remain open. What the
dossier does establish (high confidence, §10): shipped classic
checkpoints are over-confident and multilingual ships with no
fitted temperatures — fit temperatures / conformal thresholds on
Molecule's own labelled data, gate on `route` (`auto`/`review`),
never on a raw confidence number, and treat `abstain`, a
multi-option prediction set, or `route: review` as "send to a
human". Upstream's own benchmark figures (zero-shot classic
0.362 accuracy on typed-decisions vs 0.766 after fine-tuning on
2,000 decisions) are upstream numbers on upstream data and are
**not transferable to ITSM text**; Molecule must measure on its
own labelled set. A usable review band "wants a few hundred rows"
per the dossier's fit walkthrough.

## 11. Open decisions

1. Per-use-case pass thresholds and baseline-beat margins (§8) —
   to be set per use case at implementation time.
2. Entity-based vs. time-based splits per use case (§4).
3. Dataset minimum sizes per use case (§4).
4. Controlled sample dataset contents and source (§10).
5. Laya evaluation specifics: resolved in outline by the dossier
   (§10 above). Still open: exact Rust signatures and the
   evaluation-harness guide read in full.

## 12. Document control

- Author: Track F — research/documentation only. Date: 2026-12-01.
- Baseline: no evaluation harness, dataset, or feedback exists.
- Companions: `MOLECULE_ML_MODEL_GOVERNANCE.md`,
  `MOLECULE_INTELLIGENCE_ARCHITECTURE.md`,
  `MOLECULE_DECISION_INTELLIGENCE_CONTRACTS.md`.
