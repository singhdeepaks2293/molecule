# ITSM Step 12 — Advanced intelligence

Advanced intelligence on the Step 9 foundation + Step 10
prototype harness (master spec §20 Step 12): the S-14 second
use case (triage classification); feedback-driven improvement
grounded in the Step 9 feedback loop; model comparison across
providers on held-out data; calibration fitting on Molecule's
own calibration-split data; and intelligence wired into the
places the architecture says it belongs (event-driven
suggestion generation on new-incident events; search-adjacent
surfacing via the contextual intelligence panel). Change-risk
stays GATED per S-14 — Step 12 evaluates whether the gate
conditions are met and records the verdict honestly; it does
not ship change-risk scoring. UI: the Decision Intelligence
page gains an "Advanced intelligence (Step 12)" card
(Admin-only); incident detail gains a contextual intelligence
panel (UI spec §4).

**No live Laya inference ran in Step 12.** OPEN-9-1 is still
open: no ONNX graph was loaded, no `LayaEngine` constructed,
no ONNX/Laya crate added to `Cargo.toml`/`Cargo.lock` (zero new
crates in Step 12). Laya production wiring still needs the
second explicit approval; the rules provider stays the active
provider. OPEN-11-1 (ES licence sign-off) is untouched and
still open; nothing here presents Model B as shipped/approved.

## What was built, per Step 12 item

### 1. Triage classification — the S-14 second use case

`incident.classification` is live on the rules provider
(keyword-stem rules, `class-keywords-v1`), with the same
read-only, never-auto-apply, abstention-first rules as
duplicate detection: `intel.decision.request` returns a
`proposed` choice (or an `insufficient_data` abstention when
no category reaches the threshold); recording feedback never
changes the source record — applying a suggestion stays a
separate, human, permission-checked ITSM action (verified:
feedback accepted, incident category still `other`). The
held-out Step 9 fixture reproduces the baseline (macroF1
≈ 0.857, abstention 1/7). Classification carries no
confidence, so it has no calibration (see §4).

### 2. Feedback-driven improvement — `intel.feedback.summary`

Per-use-case and per-model aggregates (decisions, feedback,
accepted/edited/rejected, acceptance rate, awaiting review,
top correction reasons), new-feedback-since-last-evaluation
count, and advisory recommendation text only. It changes
nothing: a recommendation to re-run `intel.evaluation.run`
is text, not an action; thresholds, providers, and models are
never touched. Verified end to end: 1 accepted feedback
before the evaluation → 0 new since; a rejected feedback
after it → 1 new since, recommendation names the re-run.
`intel:admin` only.

### 3. Model comparison — `intel.compare.run` / `.list` / `.get`

Every provider runs over the same held-out dataset through
the shared Step 9 harness (`run_provider_over_rows`,
extracted verbatim from `evaluation_run`), with identical
metrics and margins against the rules baseline. The rules
margin is 0 by construction (it *is* the baseline). A
not-configured provider (`laya-onnx`, `onnx-local`) is
recorded `blocked` with its reason and NULL metrics / NULL
headline F1 / NULL margin — never faked. If the caller
excludes `rules`, all margins are NULL with a note.
Change-risk and train-split comparisons are refused
(`VALIDATION_FAILED`). Verified: CM-000001 on the
classification fixture — rules completed, headline F1 0.857,
margin 0.000, passed, 7 rows evaluated; both stubs blocked.
`intel:admin` only.

### 4. Calibration fitting — `intel.calibration.fit` / `.list` / `.get`

Temperature scaling (`temperature-scaling-grid-v1`, T ∈
{0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 3.0, 4.0}) minimising ECE
over 5 equal bins on [0,1] (`ece_5bins`). Fits only on
calibration-split datasets (S-20), never held-out (refused);
minimum 5 scored rows else `insufficient_data`. The Step 10
`calibration_bins` were not reused: their bins start at 0.35
and drop 0.0 scores. Classification is recorded
`not-applicable` (rules carry no confidence); a
not-configured provider is recorded `blocked` (OPEN-9-1).
**A fitted calibration is a recorded analysis artifact
only — it is NOT applied to live decisions.** No code path
reads a calibration row when deciding; duplicate scores are
token-overlap similarities, labelled as such, not calibrated
probabilities. Verified: CAL-000001 on a 6-row duplicate
calibration fixture (two twin pairs + two singles) —
temperature 2, ECE 0.175 → 0.079, 6 rows evaluated, 5 bins
(0.00–0.20 n 1 · mean 0.001 · observed 0; 0.20–0.40 n 0;
0.40–0.60 n 1 · mean 0.525 · observed 1; 0.60–0.80 n 4 ·
mean 0.75 · observed 0.75; 0.80–1.00 n 0). `intel:admin`
only.

### 5. Change-risk gate verdict — `intel.changerisk.gate` / `.list` / `.get`

Evaluates the S-14 gate against real data and records the
verdict. Conditions: (a) closed non-deleted changes total ≥
`minHistoryPerClass` (30, total-based Step 12 default;
per-class minimums still open), (b) a passed held-out
evaluation for `change.risk` exists, (c) a fitted calibration
AND a recorded abstained decision for `change.risk` exist.
Verified on a fresh database: GV-000001 `refused`, all three
conditions unmet, evidence closedTotal 0, requiredMinHistory
30, passedEvaluations 0, fittedCalibrations 0,
abstainedDecisions 0. **Recording a verdict never un-gates
the use case** (OPEN-12-1). Running the gate needs
`intel:admin`; listing/reading verdicts needs only a valid
session.

### 6. Per-use-case thresholds — `intel.usecase.thresholds.get` / `.set`

Thresholds live on the use-case row (source of truth).
`intel.evaluation.run` now defaults to the stored thresholds
(params override). The rules provider reads
`minSimilarity`/`maxCandidates` (duplicate) and
`minKeywordHits` (classification, default 1) from the row.
Validation ranges: minSimilarity (0,1], maxCandidates 1–20,
minKeywordHits 1–5, minHistoryPerClass 1–1000, eval keys 0–1.
Eval keys are settable on every use case; behavioural keys
only on their own use case. `set` returns previous values
and is audited; it affects the next run, never stored
history. Verified: minKeywordHits 2 makes a single-stem
("WiFi is down in the lobby") classification abstain; back
to 1 it proposes `network.wireless`. Setting needs
`intel:admin`; reading needs only a valid session.

### 7. Wiring into the architecture's places

- **Event-driven suggestion generation** (Step 5 consumer
  contract, `itsm.incident.created` only, idempotent per
  event id, replay must not re-run inference): the `intel`
  consumer now runs BOTH active use cases per new incident —
  duplicate detection AND triage classification — one
  `proposed` decision per (event, use case); abstentions
  store nothing. Verified: a BGP twin gets 2 decisions,
  re-dispatch still 2, a dissimilar incident ("Printer jam
  on floor 3") gets 0. This changes Step 9's consumer
  contract (Step 9 was duplicate-only); the Step 9 test and
  `step9-verify.mjs` expectations were updated accordingly
  (1 → 2 decisions per twin; Part B seed 2 → 4).
- **Search-adjacent surfacing:** the IncidentDetail
  contextual intelligence panel (UI spec §4) — read-only,
  links to /app/intelligence, stale version forces
  recompute/abstain on the next request. No new product
  surface was invented.
- **Decision Intelligence page:** the "Advanced
  intelligence (Step 12)" card (Admin-only) — feedback
  summary, thresholds editor, comparison runner + provider
  details, calibration fitter + bins, gate verdict +
  evaluate button. No dialogs for Step 12 details (inline
  expandable sections). Non-admins see the admin-only note
  instead.

### 8. Model rollback — roadmap exit criterion

Exercised end to end: register `rules-classification`
v1.1.0 → evaluate (passed) → owner approval refused (SoD)
→ second admin approves → activate (v1.0.0 deprecated) →
rollback to v1.0.0 (active, v1.1.0 deprecated).

## IPC methods (apiVersion 1)

12 new methods, wired in `rust/src/handlers.rs`
(`is_known_method` + `dispatch`); typed in
`src/shared/ipc.ts` (new `Intel*` types, `IntelStatus`
counts extended), pass-throughs in
`src/preload/preload.ts`, session-injecting wrappers in
`src/renderer/lib/api.ts`, presentation labels in
`src/renderer/lib/step12.ts`:

`intel.usecase.thresholds.get`, `intel.usecase.thresholds.set`,
`intel.feedback.summary`, `intel.compare.run`,
`intel.compare.list`, `intel.compare.get`,
`intel.calibration.fit`, `intel.calibration.list`,
`intel.calibration.get`, `intel.changerisk.gate`,
`intel.changerisk.gate.list`, `intel.changerisk.gate.get`.

**No new permission (Step 12 decision, matrix §3.11).**
All privileged operations reuse the existing `intel:admin`
(Admin only): thresholds set, feedback summary, compare run,
calibration fit, gate run. Reads exposing no record text
need only a valid session: thresholds get, gate list/get.
The contextual panel and review queue stay gated by the
source record's `:read` permission, as in Step 9.

## Schema — migration v14

`rust/src/migrations.rs`, forward-only, checksummed:
`intel_comparisons`, `intel_calibrations`,
`intel_gate_verdicts` (3 new tables); `change.risk` gains
gate defaults (`minHistoryPerClass` 30; eval thresholds
0.70/0.60/0.65/0.25/0.50; `min_data` 30). Fresh DB migrates
to v14; Step 11 DB migrates forward without data loss
(Rust migration tests). `intel.status` counts now include
comparisons / calibrations / gateVerdicts (0 on a fresh DB
— the live assertion in `step12-verify.mjs` Part A).

## Files

- `rust/src/itsm_step12.rs` (~1,400 lines, 8 unit tests):
  thresholds, feedback summary, comparison, calibration
  fitting, gate verdict, typed IPC handlers.
- `rust/src/itsm_step9.rs`: harness extracted to
  `run_provider_over_rows` (pub(crate), verbatim);
  `evaluation_run` defaults to stored row thresholds;
  classification `minKeywordHits` wired into
  `RulesProvider::infer`; `intel.status` counts extended;
  consumer refactored into `apply_event` +
  `generate_event_suggestion` and extended to both use
  cases; `stub_reason` now names OPEN-9-1 explicitly.
- `rust/src/main.rs` (`mod itsm_step12;`),
  `rust/src/handlers.rs` (12 methods),
  `rust/src/migrations.rs` (v14).
- `src/shared/ipc.ts`, `src/preload/preload.ts`,
  `src/renderer/lib/api.ts`, `src/renderer/lib/step12.ts`
  (new), `src/renderer/pages/DecisionIntelligence.tsx`
  (Step 12 card), `src/renderer/pages/IncidentDetail.tsx`
  (intelligence card).
- Tests: `rust/tests/itsm_step12_tests.rs` (8 tests),
  `scripts/step12-verify.mjs` (82 checks),
  `docs/screenshots/step12/` (4 screenshots, visually
  checked).

## Verification (2026-12-01)

- `cargo test --release`: **226 passed, 0 failed** (93 unit
  incl. 8 Step 12 + 133 integration incl. 8 Step 12; Step
  11 was 210). `cargo clippy --release --all-targets`: 0
  warnings/errors. `cargo fmt --check` clean.
  `npm run typecheck` clean. `npm run build` clean
  (pre-existing chunk-size warning only; engine copied to
  `dist/engine/molecule-engine`).
- `node scripts/step12-verify.mjs`: **82 checks, 0
  failures** — 61 Part A engine checks + 21 Part B
  headless-Electron (Xvfb + CDP) checks, 4 screenshots in
  `docs/screenshots/step12/` (01 Advanced intelligence
  card, 02 comparison details, 03 calibration bins,
  04 incident intelligence panel), all visually checked.
  Usage: `node scripts/step12-verify.mjs [--engine-only]`.
- Regression re-runs, all 0 failures:
  `scripts/step9-verify.mjs`, `scripts/step10-verify.mjs`,
  `scripts/step11-verify.mjs` (their screenshots were
  regenerated from the re-runs; Step 9's review queue now
  shows both use cases per twin).
- **No live Laya inference ran** — no ONNX graph, no
  `LayaEngine`, no new crates. The only provider that
  answers is the deterministic rules provider; Laya/ONNX
  comparisons and calibrations are verified as honestly
  `blocked`, never faked as evaluated.

## Defects found and fixed

1. **Step 9 consumer/test/verify fallout (expected):** the
   consumer extension to both use cases changed Step 9's
   event test (1 → 2 decisions per twin, one per use case)
   and `step9-verify.mjs` Part A (1 → 2) + Part B seed
   (2 → 4 proposed decisions). Updated, not worked around.
2. **`stub_reason` did not name OPEN-9-1:** the
   calibration test asserted the blocked reason cites
   OPEN-9-1; the reason text said only "Not configured".
   Fixed the engine text to cite OPEN-9-1 explicitly — and
   kept the "Step 10 prototype concern" phrase, which the
   Step 9 unit test
   `change_risk_is_gated_and_stubs_abstain_honestly`
   asserts on (that test failed once on the first wording
   and passes now).
3. **Feedback-summary timing flake (test, not engine):**
   the summary compares second-precision timestamps; a
   feedback recorded in the same second as the evaluation
   is not "new since" it. The test now sleeps 1.2 s past a
   second boundary after the evaluation (same in
   `step12-verify.mjs`).
4. **S-20 disjointness in the new tests (test bugs):** the
   compare train-split refusal and the calibration
   held-out refusal reused fixture records already in
   another split; the engine correctly refused with
   CONFLICT. Both now use fresh incidents.
5. **Verify-script UI labels:** the calibration table's
   button is labelled "Bins", not "Details" (script bug);
   screenshots 02/03 first showed the top of the card
   because the script did not scroll to the expanded
   section — now scrolls to the "Providers — CM-000001"
   / "Calibration bins — CAL-000001" heading first.
6. **DecisionIntelligence JSX insert** dropped the
   Evaluations `</Card>`/`</div>` closers — repaired;
   typecheck then clean.
7. **Migration splice** dropped the v13 raw string's
   closing `"#;` — fixed by re-adding it; migration test
   pins updated (latest 13 → 14, throwaway version 14 → 15,
   renamed tests); `cargo fmt` drift in `migrations.rs`
   committed.
8. **Harness extraction compile errors** (`&engine.conn`
   → `conn`, iterator and `&str` mismatches); clippy dead
   code (removed the now-unused Step 9 `eval_thresholds`
   wrapper and unread `EvalOutcome` fields); unit-test
   ECE expectation 0.2 → 0.25 (top bin 0.2 + bottom bin
   0.05).

## What could NOT be verified

- **Any live Laya inference** — OPEN-9-1 is open; the
  prototype harness still reports `not-configured`, and
  Step 12 deliberately adds no ONNX/Laya crate. The
  comparison/calibration `blocked` outcomes are the
  verified behaviour, not a gap in the harness.
- **Live-cluster behaviour** — unchanged from Step 11:
  Docker is not available in this sandbox; no real
  Elasticsearch/OpenSearch cluster ran (OPEN-11-2).
- **Host deployment** — nothing was deployed to the user's
  Fedora host; all verification used fresh throwaway data
  dirs in this sandbox plus headless Electron.
- **Change-risk scoring itself** — intentionally not built;
  the gate verdict is `refused` on any fresh database, and
  the gate's evaluation condition cannot currently be
  satisfied because `intel.evaluation.run` refuses gated
  use cases (see OPEN-12-1).

## Open items

- **OPEN-12-1 (new):** un-gating procedure is a separate
  future approved step. Recording a `met` verdict does NOT
  un-gate `change.risk`; the gate's evaluation condition
  cannot currently be satisfied because evaluation refuses
  gated use cases. How a `met` verdict is reached and what
  un-gating requires needs the user.
- **OPEN-12-2 (new):** Step 12 defaults await user
  confirmation, like OPEN-9-2 — `minHistoryPerClass` 30 and
  the eval threshold defaults (0.70/0.60/0.65/0.25/0.50) on
  `change.risk`, and the behavioural threshold defaults
  (duplicate 0.35/5, classification `minKeywordHits` 1).
- **OPEN-9-1 (standing):** ort/laya-onnx/tokenizers crate
  approval still open; Step 10 proposal unchanged.
- **OPEN-9-2 (standing):** Step 9 per-use-case evaluation
  thresholds were set as defaults; user confirmation
  welcome.
- **OPEN-9-3 (standing):** model approval reuses the
  approvals *pattern*, not the `aaa.approvals.*` table;
  full reuse is a possible later refinement.
- **OPEN-11-1 (standing):** ES licence sign-off (ELv2 vs
  OpenSearch) still needs the user; Model B is not
  shipped/approved.
- **OPEN-11-2 (standing):** live-cluster verification
  pending on the host.
