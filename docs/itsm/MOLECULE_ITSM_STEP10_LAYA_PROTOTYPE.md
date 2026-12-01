# Molecule ITSM Step 10 — Laya prototype (evaluation-only)

Step 10 builds the Laya prototype on the Step 9 intelligence
foundation: the prototype harness, the checkpoint registry, and
the prototype-run evaluation pipeline behind the Step 9 provider
interface — with the `laya-onnx` provider still honestly
`not-configured`, because **no `ort` / ONNX Runtime / tokenizer /
`laya-onnx` crate is approved (OPEN-9-1, still open)**. Live Laya
inference cannot run until the user approves the exact crates +
versions + supply-chain choice in §8 below. Nothing in Step 10
presents Laya as production-ready, default-on, or wired into live
decisions: the rules provider stays active, the prototype is
evaluation-only, and production wiring needs a second explicit
approval after prototype evaluation (standing gate 2026-12-01
04:23 IST).

Scope is exactly master spec §20 Step 10. S-13 (Laya = optional
bundled provider, Option A only, disabled by default, one
checkpoint at a time), S-14 (similar-incident suggestions first,
read-only, never auto-merge; change-risk last, gated), S-15
(Python-free runtime; Python only at export/build time), S-16
(ONNX on ONNX Runtime via `ort` only; opset 18 pinned), S-20
(only redacted, approved, labelled Molecule data; three disjoint
versioned datasets per use case; a secret in a dataset = a data
incident), D-08 (local-only inference; cloud allow-list starts
empty, no cloud path built).

Engine: `rust/src/itsm_step10.rs` (~1,200 lines) + migration v12
in `rust/src/migrations.rs` (2 new tables) + 7 new IPC methods in
`rust/src/handlers.rs`. No new crates; `Cargo.toml` /
`Cargo.lock` untouched. No new mandatory infrastructure; no
Elasticsearch (Step 11, gated); no external services.

## 1. What was built

### 1.1 Prototype harness (`intel.prototype.*`, 7 methods)

| Method | Who | What it does |
|---|---|---|
| `intel.prototype.status` | any session | Harness state: `evaluationOnly: true`, `activeProvider: "rules"`, runtime `not-configured` with the blocked reason, the 5 ordered load checks, the missing crates, production wiring (`allowed: false`, standing-gate note), cloud inference (`allowed: false`, D-08), the registered checkpoint identity (or `null`), run counts. |
| `intel.prototype.checkpoint.register` | `intel:admin` | Registers a checkpoint *identity only* (id, revision, licence, opset, source URL, artifact size, export provenance, notes). Only `apache-2.0` + opset 18 accepted; source URL must be https; SHA-256 must be 64 hex or omitted (omitted = `null`, "not verified"). Duplicate (id, revision) → `CONFLICT`. Audited (`intel.prototype.checkpoint.registered`). No artifact is downloaded, bundled, or loaded by the engine. |
| `intel.prototype.checkpoint.list` / `.get` | any session | The registry. |
| `intel.prototype.run` | `intel:admin` | Runs the prototype against a held-out dataset. See §2. |
| `intel.prototype.run.list` / `.get` | `intel:admin` | Run records (ids `PR-000001` …). |

`intel.status` counts gained `prototypeCheckpoints` and
`prototypeRuns` (error-tolerant: 0 on a pre-v12 database).

### 1.2 The blocked `laya-onnx` provider

`LayaPrototypeProvider` implements the Step 9 `IntelProvider`
trait (`rust/src/itsm_step9.rs`): health reports `unavailable`,
`infer` returns a `provider_unavailable` abstention, and
`load_checkpoint` is the loading contract — it returns the
ordered load checklist (`laya_load_checklist`, 5 checks) instead
of loading anything:

1. `crate_approval` — blocked. OPEN-9-1: no `ort` / `laya-onnx` /
   tokenizer crate is approved for the Molecule build.
2. `runtime_binary` — blocked. No ONNX Runtime binary is bundled;
   the default `ort` download-binaries fetch from a third-party
   CDN is not acceptable for shipped builds (S-16); vendored
   load-dynamic or build-from-source is the proposed supply chain.
3. `checkpoint_artifact` — blocked (no checkpoint registered) or
   not-verified (registered but no SHA-256 recorded).
4. `production_wiring` — blocked. Standing gate: second explicit
   approval required after prototype evaluation.
5. `calibration` — not-verified. Shipped classic checkpoints are
   over-confident (upstream's own account); no temperatures are
   fitted on Molecule data; any future Laya run must fit
   calibration on Molecule's own held-out data and gate on the
   `route` field, never on raw confidence.

The checklist JSON is served by `intel.prototype.status`
(`runtime.loadChecklist`); blocked-run records carry a
human-readable one-line summary of it (`checklist_summary`),
not a raw JSON dump.

### 1.3 Checkpoint registry (migration v12)

- `intel_prototype_checkpoints`: id, checkpoint_id, revision,
  licence, opset, source_url, sha256 (NULL until verified),
  artifact_size_bytes, export_provenance_json, status
  (`proposed` by default), registered_by/at, notes;
  `UNIQUE(checkpoint_id, revision)`. Nothing is seeded:
  registration is an admin action, and no artifact has been
  hash-verified yet.
- `intel_prototype_runs`: id, run_id (`PR-…`, unique), use_case,
  provider_id, checkpoint_id, dataset_id, dataset_version,
  harness_version (`1.0.0`), status (`completed` | `blocked`),
  blocked_reason, metrics/calibration/abstention/baseline_metrics
  JSON, baseline_margin, thresholds_json, passed (NULL for a
  blocked run), rows_evaluated/skipped, evaluated_by/at, notes.
  3 indexes.

Migration tests: fresh DB migrates 1..=12 with the prototype
tables present and empty; the v10 test now upgrades to v12 with
the intel + prototype tables. (One bulk-sed slip in the test
pins — a search-mapping count `11` → `12` — was reverted; the
count is genuinely 11.)

## 2. Prototype runs (`intel.prototype.run`)

Held-out datasets only (a train split is refused, S-20 /
evaluation doc §3); the dataset must be active and for the
same use case. `change.risk` is refused with the S-14 gate
message — no run is recorded for it. A named checkpoint must
exist in the registry.

- **`rules` provider — a real run.** Reuses Step 9's
  `extract_features` + `RulesProvider` + evaluation metric code
  (`percentile` is now `pub(crate)`), so the prototype run
  computes Step 9-identical metrics on the same held-out rows,
  plus:
  - **calibration analysis** — duplicate: computed (5 bins from
    0.35, ECE-style error = |observed precision − mean score|
    weighted by bin share); classification: `not-applicable`
    (the rules provider carries no confidence, so there is
    nothing to calibrate). See §3.
  - **abstention analysis** — rate, by reason, by actual class
    (classification only; duplicate has no abstention path).
  - **baseline comparison** — the latest Step 9
    `intel_evaluations` row for the same use case + dataset;
    margin = this run's F1 minus the baseline F1. When no Step 9
    evaluation exists, margin is NULL with the note "run
    `intel.evaluation.run` first, then re-run the prototype".
    The baseline is the rules provider itself, so the margin is
    0 by construction until a real model runs.
  - **pass/fail** vs the Step 9 default thresholds
    (minPrecision 0.70, minRecall 0.60, minF1 0.65, maxFPR 0.25,
    maxAbstention 0.50). Audited
    (`intel.prototype.run.completed`).
- **`laya-onnx` / `onnx-local` — a recorded blocked run.** The
  run is stored with status `blocked`, `blocked_reason` citing
  OPEN-9-1 and the checklist summary, and metrics /
  calibration / abstention / passed all NULL, rows evaluated 0.
  Audited (`intel.prototype.run.blocked`). A blocked run is not
  an evaluation: no scores are invented, and the UI shows no
  metrics for it.

## 3. Calibration / abstention findings (rules baseline)

Measured on the Step 9 fixtures, reproduced by the prototype
harness (`scripts/step10-verify.mjs`, Part A):

- **Classification (7-row fixture):** macroF1 **0.857**,
  abstention **1/7** (14.3%), confusion `other → abstained: 1`,
  baseline margin **0.0** — the prototype reproduces the Step 9
  baseline exactly. Calibration is honestly `not-applicable`:
  the rules provider has no confidence to calibrate. Abstention
  by reason `insufficient_data: 1`, by actual class `other: 1`
  (the "office plants" row matches no keyword stem; the
  provider declines to guess).
- **Duplicate detection (twin fixture):** precision / recall /
  MRR **1.0**, calibration computed, ECE **0.1**. The twin
  scores **0.9, not 1.0**: neither record has a service, so the
  +0.1 same-service bonus does not apply — the similarity scale
  has a 0.9 ceiling for service-less records, and the top bin
  (0.90–1.01, n=1, mean score 0.9, observed precision 1.0)
  carries the whole ECE. Scored rows 1, no-candidate rows 1,
  abstentions 0. Duplicate scores are token-overlap
  similarities, not calibrated probabilities; a future Laya run
  must fit real calibration on Molecule data and gate on
  `route`, never on raw confidence (shipped checkpoints are
  over-confident; `unbound` fired on 71% of normal banking77
  rows in Step 1 research).

## 4. Checkpoint identity (verified 2026-12-01)

The recommended prototype checkpoint — the only one the
registry will accept in practice (Apache 2.0 + opset 18) and
the only one the verify script registers:

- **Checkpoint:** `convaiinnovations/laya-multilingual`
  (classic encoder, mmBERT-base 322M — the relevant classic
  choice for ITSM text; the English `convaiinnovations/laya`
  is ModernBERT-large 421M).
- **Revision:** `44240c3b14f06c5559c20adeb61eb6aa89fa2007`
  (repo last modified 2026-11-30).
- **Licence:** Apache 2.0 (weights). Note the licence split:
  the `laya` package + weights are Apache 2.0, but continuous
  learning moved in v0.5.4 to `vegaml-learn` under PolyForm
  Noncommercial 1.0.0 (commercial use needs a paid licence) —
  `vegaml-learn` is never depended on.
- **Source:** `https://huggingface.co/convaiinnovations/laya`
  (repo sha above); safetensors
  `multilingual/model.safetensors` **643,835,514 bytes**
  (~614 MiB). SHA-256 of the artifact: **not recorded** — no
  artifact file was downloaded (identity only, per the gate);
  the registry stores NULL until a hash-verified artifact
  exists.
- **Opset:** 18 (community-export convention; the upstream
  exporter's output is unverified — see §7).
- **ONNX export:** **no upstream ONNX export exists yet.**
  Upstream `laya-rust/MODELS.md`: "The ONNX export is not on
  Hugging Face yet, so exporting it yourself is the only way to
  get the artifacts today." The artifact must be produced by
  running upstream `tools/export_onnx.py` (Python 3.9+, torch
  >= 2.9, onnx 1.23.0, onnxscript 0.7.2, onnxruntime 1.30.0,
  transformers 5.17.0, safetensors 0.8.0, huggingface_hub
  1.32.0; ~2.5 GB free per checkpoint; `python
  laya-rust/tools/export_onnx.py --model all`, `LAYA_ONNX_ROOT`
  to the resulting `onnx/` folder) and hash-verified.
  Community mirrors (opset 18, fp32, 1.3–1.7 GB per graph) are
  NOT upstream artifacts and must not be treated as such.
- **Vega engine:** no evidence the Rust SDK supports it.
  `laya-onnx` (the `laya-rust` dir) is classic-encoder only;
  the vega engine is the default since Laya 0.5.0 but the Rust
  SDK has no vega path. Classic checkpoints only.

## 5. Crate + supply-chain verification (2026-12-01)

Done in throwaway crates under `/tmp/laya-verify/` (never in
the repo); the repo's `Cargo.toml` / `Cargo.lock` are untouched.

- **`ort`:** crates.io max version **2.0.0-rc.15** (no stable
  2.0 exists), MIT OR Apache-2.0, published 2026-10-19, not
  yanked. Wraps ONNX Runtime 1.31. Pin exact RC, never
  floating `2.0`.
- **`laya-onnx`:** **404 on crates.io and 404 on docs.rs** —
  NOT published, despite its manifest saying "Published on
  crates.io as `laya-onnx`". It must be a pinned git
  dependency: `github.com/NandhaKishorM/laya`, `laya-rust/`,
  commit `e799f059b37deb8ea58a9f3232d0047cbb8915a8` (HEAD,
  pushed 2026-11-30), package `laya-onnx` v**0.1.0**,
  Apache-2.0, edition 2024, rust-version 1.92. Its manifest
  deps: serde 1, serde_json 1, indexmap 2, thiserror 2, ureq 3
  (optional), **tokenizers 0.23** (default-features off, onig +
  progressbar), **ort `=2.0.0-rc.15`** (default-features off,
  std/ndarray/tracing/api-27), unicode-general-category 1.1.0,
  unicode-normalization 0.1, regex 1.13.1, log 0.4. Default
  features = [download, download-binaries];
  `load-dynamic` = [ort/load-dynamic].
- **`tokenizers`:** 0.23 per laya-onnx's manifest (resolved
  0.23.2, Apache-2.0); crates.io latest is 1.0.0-rc.5, but the
  proposal uses 0.23.
- **Call shape verified from upstream source
  (`laya-rust/src/`):** `LayaEngine::create` /
  `from_directory`, `predict(state, questions) ->
  LayaResult`, `predict_long`, `predict_batch`,
  `ModelArtifacts::from_directory` auto-detecting fused
  (`model.onnx` + `model.onnx.data`) vs split (`encoder.onnx`
  + `head.onnx`) layouts; env vars `LAYA_ONNX_ROOT` /
  `LAYA_ONNX_DIR`. No vega in the Rust SDK.
- **Build evidence — default features FAIL:** `ort =
  "=2.0.0-rc.15"` with default features fails in this sandbox:
  `ort-sys` build script `failed to download prebuilt binaries
  from https://cdn.pyke.io/0/pyke:ort-rs/ms@1.31.0/x86_64-unknown-linux-gnu.tar.lzma2:
  http status: 403` (direct curl to that CDN URL also 403).
  The default CDN supply chain does not work here; vendored
  load-dynamic is required, not just preferred.
- **Build evidence — load-dynamic SUCCEEDS:** with
  `default-features = false, features = ["load-dynamic"]` the
  throwaway `ort` crate built in 13.11s and runs
  (`ort-smoke: ort linked`, exit 0).
- **Build evidence — laya-onnx SUCCEEDS:** `laya-onnx 0.1.0`
  with `default-features = false, features =
  ["load-dynamic"]` (path dep on a sparse clone of the laya
  repo at `e799f059…`) compiled and linked in **4m 28s** and
  runs (`laya-smoke: laya-onnx linked`, exit 0). Closure:
  **125 unique packages, zero non-permissive licences** (via
  `cargo metadata`): dominant MIT OR Apache-2.0 (81 tree
  lines), MIT (16), Unlicense OR MIT (6), Apache-2.0 OR MIT
  (6), Apache-2.0 (5), Unicode-3.0 (4), BSD-2-Clause OR
  Apache-2.0 OR MIT (2), Apache-2.0 OR MIT OR Zlib (2), Zlib
  OR Apache-2.0 OR MIT (1), Zlib (1), ISC (1, libloading),
  Apache-2.0 OR BSL-1.0 (1). Key resolved versions: ort
  2.0.0-rc.15, ort-sys 2.0.0-rc.15, tokenizers 0.23.2,
  indexmap 2.14.2, regex 1.13.2, serde 1.0.229, serde_json
  1.0.154, thiserror 2.0.21, unicode-general-category 1.1.0,
  log 0.4.35. `vegaml-learn` (PolyForm Noncommercial 1.0.0)
  is nowhere in the closure.

## 6. UI (`/app/intelligence`)

A **"Laya prototype (evaluation-only)"** Card sits after the
Providers card and before Use cases, with Prototype +
Evaluation-only badges and the plain-language statement that
no `ort` / `laya-onnx` crate is approved (OPEN-9-1), no live
inference runs, a run against `laya-onnx` is recorded as
blocked with the reason — never evaluated — the rules provider
stays active, and production wiring needs a second explicit
approval after prototype evaluation. It shows: runtime state +
blocked reason, the missing crates, the 5 ordered load checks,
production wiring (Not wired — second approval required), run
counts, the checkpoint-identities table (identity only, hash
"Not verified" until recorded) + an admin register form
(licence fixed Apache 2.0, opset fixed 18), the admin prototype
runs table + run form (use case, provider, held-out dataset
filtered by use case, checkpoint select), and a note for
non-admins that runs are admin-only. A run-details dialog
shows metrics (latency rendered as p50/p95 ms, not
`[object Object]`), calibration bins (mean score / observed
precision), abstention analysis (by reason / by actual class),
the blocked reason for blocked runs ("No metrics were computed
and none are shown: a blocked run is not an evaluation"), and
the baseline margin (with the "run `intel.evaluation.run`
first" note when NULL). The page never presents the prototype
as production inference.

## 7. What could NOT be verified

- **Live Laya inference.** No `ort` / `laya-onnx` crate is in
  the build (OPEN-9-1), so no ONNX graph was loaded, no
  `LayaEngine` was constructed, and no Laya suggestion was
  generated or scored. The `laya-onnx` runs in the verify
  script are recorded blocked runs, not evaluations.
- **Runtime binary sourcing.** The vendored `libonnxruntime`
  1.31.0 has not been obtained or hash-verified: the choice
  between a vendored binary from the PyPI wheel / Microsoft
  release vs build-from-source is still open. (Note:
  microsoft/onnxruntime on GitHub returned 404 in mid-Nov
  2026 per third-party reports — re-check at approval time.)
- **Opset 18 of the actual exported artifact.** Opset 18 is
  the community-export convention and the upstream exporter's
  documented output; no exported artifact has been produced
  or inspected yet.
- **The checkpoint artifact hash.** No artifact file was
  downloaded; the registry stores SHA-256 NULL until a
  hash-verified artifact exists.
- **Vega support.** No evidence the Rust SDK supports the
  vega engine; the prototype is classic-encoder only.
- **Real-host behaviour.** As with Step 9, Docker compose up,
  real KVM VMs, real netlink, Terraform containers, nginx
  image and TLS compose override were unverified in the
  sandbox; the Electron checks ran headless under Xvfb.

## 8. OPEN-9-1 approval proposal (headline — needs the user)

Step 10 is complete **except** for this one decision. Approving
it unlocks: adding the three crates below (with
`ort`/`laya-onnx` default-features off + `load-dynamic`),
wiring `LayaPrototypeProvider` to a real `LayaEngine` (call
shape verified, §5), and running the prototype harness against
`laya-onnx` on held-out data. Production wiring still needs
the SECOND explicit approval after prototype evaluation
(standing gate 2026-12-01 04:23 IST).

- **Crates:** `ort =2.0.0-rc.15` (crates.io, MIT OR
  Apache-2.0, wraps ONNX Runtime 1.31.0; no stable 2.0 exists
  — pin the exact RC); `laya-onnx 0.1.0` (NOT on crates.io —
  pinned git dependency `github.com/NandhaKishorM/laya`,
  `laya-rust/`, commit
  `e799f059b37deb8ea58a9f3232d0047cbb8915a8`, Apache-2.0);
  `tokenizers 0.23` (crates.io, Apache-2.0, default-features
  off, onig backend) — per laya-onnx's own manifest (resolved
  0.23.2). Transitive closure: 125 unique packages, zero
  non-permissive licences. Excluded: `vegaml-learn` (PolyForm
  Noncommercial 1.0.0) — never depended on.
- **Supply chain:** vendored `load-dynamic` (ort
  `load-dynamic` feature, `ORT_DYLIB_PATH` at runtime) with a
  hash-verified vendored `libonnxruntime`; NOT the default
  `download-binaries` CDN fetch. Evidence: the default-features
  build FAILS in this environment (cdn.pyke.io 403, both via
  cargo and direct curl); the load-dynamic build SUCCEEDS and
  runs (§5). Runtime binary sourcing (vendored 1.31.0 from the
  PyPI wheel / Microsoft release vs build-from-source) still
  needs a decision at approval time.
- **Checkpoint:** `convaiinnovations/laya-multilingual`
  (classic encoder, mmBERT-base 322M), revision
  `44240c3b14f06c5559c20adeb61eb6aa89fa2007` (2026-11-30),
  Apache 2.0, safetensors 643,835,514 bytes, opset 18. No
  upstream ONNX export exists yet — the ONNX artifact must be
  produced by running upstream `tools/export_onnx.py` and
  hash-verified; community mirrors are NOT upstream artifacts.
  Vega engine: classic checkpoints only.

## 9. Verification

- `cargo test --release`: **189 pass** (79 unit incl. 3 new
  Step 10 unit tests for `calibration_bins` + 14 + 23 + 22 +
  16 + 12 + 9 + 5 + 9 integration, incl. 5 new Step 10 stdio
  tests in `rust/tests/itsm_step10_tests.rs` — status honesty,
  checkpoint registry validation + gating, rules runs
  reproducing the Step 9 baseline with calibration, duplicate
  calibration, blocked Laya runs).
- `cargo clippy --release --all-targets` clean,
  `cargo fmt --check` clean, `npm run typecheck` clean,
  `npm run build` clean.
- `scripts/step10-verify.mjs`: **0 failures** — Part A engine
  checklist (status honesty, checkpoint register/validation/
  gating, rules prototype runs vs the Step 9 baseline,
  duplicate calibration ECE 0.1, laya-onnx/onnx-local blocked
  with NULL metrics, change.risk + train-split refusals,
  `intel:admin` gating, audit chain valid) + Part B headless
  Electron (Xvfb + CDP) with 3 screenshots in
  `docs/screenshots/step10/` (prototype overview, completed-run
  details dialog, blocked-run details dialog — all visually
  checked, dark, 1440).
- `scripts/step9-verify.mjs` re-run in full after the Step 10
  UI changes: **0 failures** (no Step 9 regression).

## 10. Defects found and fixed

1. **Engine (2):** two `Err(ApiError::validation(format!(…)))`
   calls missing a closing paren for `Err(`; `filter(|(_, c)|
   **c)` → `*c` (a bool cannot be dereferenced, E0614).
2. **Clippy:** `too_many_arguments` on `store_run` —
   `#[allow(clippy::too_many_arguments)]`, as Step 9 did for
   `store_decision`.
3. **Dead code:** `LayaPrototypeProvider::load_checkpoint`
   was unused — the blocked path in `prototype_run` now calls
   it instead of `laya_load_checklist` directly.
4. **Calibration unit test:** ECE expectation 0.063 → 0.06
   (the bin mean is 0.94, not 0.95).
5. **Duplicate integration test:** ECE expectation 0.0 → 0.1
   (the twin scores 0.9 — no service, no +0.1 bonus; the
   honest gap in the similarity scale, §3).
6. **`cargo fmt` diffs** in the test file and engine file.
7. **Typecheck — `MoleculeApi` interface gap (8 errors):**
   the 7 prototype methods were added to the Method union and
   to the api.ts wrappers, but the `MoleculeApi` interface
   declaration in `src/shared/ipc.ts` still lacked them; the
   preload imports were also missing the 4
   `IntelPrototype*` types. Fixed in both files; typecheck
   clean.
8. **UI — run-details dialog never opened (real bug, caught
   by the verify script):** the `selectedRun` dialog JSX was
   appended *inside* the `dsAction` dialog's children instead
   of after its closing `</Dialog>` — so it could only render
   when a dataset quarantine dialog was also open. The dialog
   is now a sibling at page level. The verify script's dialog
   checks (which failed 2/2 before the fix) now pass, and the
   screenshots prove it.
9. **UI — metrics `[object Object]`:** the metrics list
   rendered `latencyMs` (an object) with `String(v)`; it now
   renders `p50 … ms · p95 … ms`, with a JSON fallback for any
   other object value.
10. **Blocked reason dumped raw JSON:** a blocked run's
    reason embedded the whole checklist JSON; it now carries a
    human-readable `check=status` summary
    (`checklist_summary`); the full checklist JSON stays
    available from `intel.prototype.status`.

## Open items

- **OPEN-9-1:** still open — the approval proposal in §8
  awaits the user. Nothing else in Step 10 is blocked on it
  except live inference.
- **OPEN-9-2:** evaluation thresholds are Step 9 defaults,
  user confirmation welcome (unchanged).
- **OPEN-9-3:** model approval reuses the approvals *pattern*
  via `intel.model.approve`, not the `aaa.approvals.*` table
  (unchanged).
- **New:** runtime binary sourcing for vendored
  `libonnxruntime` 1.31.0 (PyPI wheel / Microsoft release vs
  build-from-source) needs a decision alongside the OPEN-9-1
  approval; opset 18 of the exported artifact and the artifact
  SHA-256 need verification once the export is produced.
- Pre-existing open items still standing: OPEN-7-1 (no TLS
  client crate), OPEN-8-1 (Helix AR-JWT in-engine login +
  refresh), OPEN-13 (Kafka client crate pick, rdkafka 0.39.0),
  Approver has no `itsm.incident:read` (OPEN-8),
  change:approve vs itsm.change:approve distinct (needs
  confirmation), SMAX gate (S-08), S-06/S-07 conditionals
  await a tenant test.
