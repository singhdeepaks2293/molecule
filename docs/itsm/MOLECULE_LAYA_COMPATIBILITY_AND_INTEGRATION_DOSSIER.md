# Molecule — Laya Compatibility and Integration Dossier

| Field | Value |
|---|---|
| Track | C — Laya compatibility + Elasticsearch + ML runtime research |
| Status | **Research and documentation only. No code, no installs, no downloads were performed.** |
| Access date | 2026-12-01 |
| Primary sources | https://github.com/NandhaKishorM/laya (crawled 2026-11-30 21:46 UTC), https://nandhakishorm.github.io/laya/, https://pypi.org/project/laya/ |
| Molecule constraints applied | Python must not become a mandatory runtime dependency for normal operation unless separately approved. Laya is optional, must complement (never replace) the Rust domain engine, cannot approve / execute / modify authoritative records, and its output is untrusted input. |

## How to read this dossier

Every material claim carries **Source**, **Evidence**, and **Confidence** (High / Medium / Low).
Confidence means:

- **High** — stated in the upstream README / docs site / PyPI page read on 2026-12-01, or in Elastic's own FAQ for the Elasticsearch document.
- **Medium** — stated by a credible third-party summary that quotes or links upstream, but not re-verified against the upstream page in this pass.
- **Low / Unverified** — could not be verified from an official source in this pass; do not rely on it for a decision without a fresh check.

Where the upstream project changed behaviour between versions, the version is named. Laya moves very fast (see §11); **pin an exact version and an exact checkpoint revision before any integration work, and re-verify at build time.**

---

## 0. Executive summary

1. **A real Rust integration exists — but only for the classic checkpoints.** The upstream repo contains `laya-rust`, a Rust crate published under the package name `laya-onnx`, added in v0.4.11 (PR #672). It runs the three classic encoder checkpoints in-process on ONNX Runtime with no Python process at runtime. It was **not** on crates.io as of 2026-11-04 according to a third-party release tracker (unverified as of 2026-12-01); it is consumed from the repository. It requires a one-time ONNX export of the checkpoint with the bundled `tools/export_onnx.py` script (which itself needs Python/PyTorch at export time, not at runtime).
2. **The Rust SDK does not cover the new default engine.** Since v0.5.0 (2026-11-19), `laya.Agent()` defaults to the **vega** engine (a frozen LLM reader, 0.8B–27B, 73,728 tokens, image/audio/video input) supplied by the separate `vegaml` package. No evidence was found that `laya-rust` / `laya-onnx` supports the vega engine, its 73k-token context, multimodal input, or its `Learner`/`Escalator` learning loop. **Do not assume the Rust path gives you the v0.5 default behaviour. It gives you the classic encoder path.**
3. **Python is the first-class integration path.** The Python package (`pip install laya`, Python ≥ 3.10, PyTorch + transformers) is the only path that exposes the full feature set, including vega, learning, MCP, LangChain, and the HTTP server.
4. **Licence split — the trap to avoid.** The `laya` package and its weights are **Apache 2.0, free for any use**. Continuous learning (`laya.Learner`, `laya.Escalator`, `laya.vllm_teacher`) moved in v0.5.4 to the separate package **`vegaml-learn`, which is PolyForm Noncommercial 1.0.0 — noncommercial only; commercial use needs a paid licence** (embedding.in/licence). Do **not** assume the learning packages share the main repo's licence. They do not.
5. **Calibration is not trustworthy out of the box.** Upstream says so itself: the shipped classic checkpoints are over-confident, and the multilingual checkpoint ships with no fitted temperatures. Any Molecule use must fit temperatures / conformal thresholds on Molecule's own labelled data, and must gate on the `route` (`auto`/`review`) field, never on a raw confidence number.
6. **Recommendation (§10): adopt the direct Rust/ONNX path (Option A) for the classic checkpoints as the only shipped path, and treat the Python/vega path as a separate, opt-in, separately-approved phase.** PyO3 is **not** justified at this time: there is no upstream PyO3 binding, and it would put a Python interpreter inside the Rust engine process — the worst option on isolation and on the "no mandatory Python" constraint.

---

## 1. Identity, release and commit (verified 2026-12-01)

| Item | Finding | Source / Evidence | Confidence |
|---|---|---|---|
| Repository | `NandhaKishorM/laya`, public, default branch `main`, created 2026-09-18 | GitHub repo header | High |
| Current commit (main, as crawled) | `e799f059b37deb8ea58a9f3232d0047cbb8915a8` | GitHub repo header, crawled 2026-11-30 21:46 UTC | High (as of crawl) |
| Stars / forks / commits | 36,078 stars; 3,228 forks; 3,026 commits | GitHub repo header, same crawl | High (as of crawl) |
| Releases / tags | 82 releases, 82 tags | GitHub repo header | High |
| Repo licence badge | Apache License 2.0 | GitHub repo header (`LICENSE` file at repo root) | High |
| Latest version documented in README | **0.5.7** — README has a "What's new in 0.5.7" section; 0.5.6 and 0.5.5 also documented | GitHub README, crawled 2026-11-30 | High |
| Latest version, third-party tracker | **0.5.8, released 2026-11-30** (PyPI `laya` 0.5.8) | anchorterminal.com/tools/convai-laya, "updated 2026-11-30 14:20 UTC" | **Low — not verified against PyPI/GitHub releases directly in this pass** |
| PyPI page directly read | The PyPI page opened in this pass was the **0.5.3** snapshot (URL `pypi.org/project/laya/0.5.3/`); its text already describes the 0.5 engine | PyPI | High for 0.5.3 text; **the 0.5.7/0.5.8 delta was not directly verified on PyPI** |
| v0.5.0 date | 2026-11-19 — vega became the default engine | Third-party summary (innfactory.ai, updated 2026-11-30) corroborating README "Since 0.5.0 …" | Medium |
| Paper | M, N.; M, A. *From Laya to Vega: Open Non-Autoregressive Decision Models with Calibrated Probabilities.* Preprints 2026, 2026110781. DOI 10.20944/preprints202611.0781.v1 | README citation block | High |

**Implication:** the project is ~10 weeks old at access date and has shipped 82 releases. Any integration must pin `laya==<exact>` and a checkpoint revision, and must expect breaking/default changes (the 0.5.0 default-engine switch is the precedent). Re-verify the latest release at implementation time; do not trust the 0.5.7/0.5.8 numbers above beyond the crawl date.

---

## 2. What Laya is (two engines, one name)

This is the single most important fact in the dossier: **"Laya" now names two different engines**, and most integration questions have different answers for each.

| | Classic encoder checkpoints (pre-0.5 default) | Vega engine (default since 0.5.0) |
|---|---|---|
| Invocation | `laya.Agent("convaiinnovations/laya")`, `laya.Agent("convaiinnovations/laya-multilingual")`, `laya.Agent("convaiinnovations/laya-typed-decisions")`, or `vegaml=False`; also `from laya import Router` | `laya.Agent()` with no argument, or `laya.Agent(vegaml=…)` |
| Model | ModernBERT-large encoder (421M) / mmBERT-base (322M) + typed decision head | Frozen LLM reader (default Qwen3.5-0.8B; selectable 4B, Gemma-3-1B, up to 27B) + small "physics" decision engine from the `vegaml` package |
| Context | English 512 tokens; multilingual up to 8,192 tokens with `max_len=8192` | **73,728 tokens** in one pass |
| Inputs | Text | Text, images, audio, video |
| Latency claim | 33 ms per decision on a Tesla T4 (README) | ~50 ms per decision (vega Proxy material, PyPI) |
| Rust SDK support | **Yes** — `laya-rust` / `laya-onnx` (§5) | **No evidence found** |
| Learning (`Learner`) | Fine-tuning path exists (notebook/script, RLCD) | `fit()` fits small logistic heads over frozen features; no gradient step, no weight rewrite (§7) |

Source: GitHub README §§ "Quickstart", "The laya checkpoints, without vegaml", "vega inside laya". Confidence: **High**.

**Molecule consequence:** any design that says "integrate Laya" must state *which engine*. The Rust-only, no-Python constraint is satisfiable for the classic engine only, on current evidence.

---

## 3. Supported languages

| Claim | Source / Evidence | Confidence |
|---|---|---|
| Classic multilingual checkpoint covers **100+ languages**; `Router` detects script/language and routes non-English text to `laya-multilingual` | README (repeated in repo description, docs site, PyPI) | High |
| English checkpoint is English-only (ModernBERT-large) | README checkpoint table; `laya.Agent("convaiinnovations/laya")` described as "English, 33 ms on a T4" | High |
| Multilingual benchmark measured on **51 languages** (MASSIVE intent, 20 options) | README outline: "Multilingual (51 languages, MASSIVE intent, 20 options, random = 0.050)"; `BENCHMARKS.md` consolidates all 51 | High that the benchmark covers 51; the "100+ languages" claim itself is upstream marketing, not independently verified here |
| Vega engine: multilingual via the reader LLM; non-English / non-Latin text routes to vega in the `laya.vega.Router` | README "Model switching" — rule order: image/audio → vega; over fast-model context → vega; non-English/non-Latin → vega; fitted head → vega | High |
| No per-language accuracy table was verified in this pass | `BENCHMARKS.md` exists in repo but was not opened line-by-line | **Unverified** — do not quote per-language accuracy |

**Molecule consequence:** for ITSM triage text (mostly English, with possible multilingual tickets), the multilingual checkpoint is the relevant classic choice; its accuracy on ITSM-like text is unmeasured and must be evaluated on Molecule's own labelled set before any reliance.

---

## 4. Python integration (the reference path)

| Item | Finding | Source / Evidence | Confidence |
|---|---|---|---|
| Install | `pip install -U laya` (or `uv add laya` / `uv pip install laya`) | README Quickstart; PyPI Installation | High |
| Python floor | **Python 3.10 or newer**. Floor set by dependencies: `huggingface_hub` 1.x, `transformers` 5.x, `torch` 2.14 all require 3.10 | README "Installation details" | High |
| Core deps | `torch` 2.14, `transformers` 5.x, `huggingface_hub` 1.x | README "Installation details" | High |
| Optional extras | `laya[serve]` (HTTP server), `laya[mcp]` (MCP server), `laya[langchain]`, `laya[llamaindex]`, `laya[crewai]`, `laya[onnx]` (ONNX Runtime), `laya[fast]` (TileLang GPU fast path), `laya[structured]` (pydantic in `decide`), `laya[vision]` (Pillow + torchvision), `laya[audio]` (soundfile) | README / PyPI Installation | High |
| Platforms documented | macOS / Linux install commands; Windows PowerShell commands; Intel GPU (XPU) notes; macOS Intel (x86_64) pinned-stack workaround | README "Installation details" | High |
| Intel Mac caveat | PyTorch stopped publishing macOS x86_64 wheels at 2.2.2; plain `pip install laya` on Intel Mac resolves an unrunnable stack (torch 2.2.2 + transformers 5.x + NumPy 2.x). Pinned workaround: `numpy<2`, `torch==2.2.2`, `transformers==4.57.6` | README "macOS, including Intel Macs" | High |
| Device selection | Automatic CUDA → MPS → XPU → CPU; mixed precision on CUDA; CPU and MPS run fp32; overridable with `device=` | README "Command line" / device section | High |
| First-run network | Loading a Hub checkpoint requires Hugging Face access on first download; checkpoints cached afterwards (`HF_HUB_CACHE` relocates cache); `Router()` is lazy — first prediction downloads only the selected checkpoint | README "Model setup and troubleshooting" | High |
| Main API | `agent = laya.Agent()`; `agent.predict(state, questions)`; `agent.predict_long(...)`; `agent.fit(...)` / `agent.calibrate(...)`; `agent.save_calibration(...)` / `load_calibration(...)`; `Router()`, `Router(preload=True)`, `Router(max_loaded=…)` | README Quickstart + fit/calibrate walkthrough | High |
| CLI | `laya "…"` / `--predict` / `--preset triage|email|guard|moderation|router` / `--batch` / `--json` / `--min-confidence` / `--lang` / `--lang-guess` | README "Command line" | High |
| HTTP server | `laya-serve`, Jev-compatible wire protocol; docs guide "HTTP API" and "Docker quickstart" on the docs site; `laya[serve]` extra | README "Self-Hosting: HTTP Server (Jev-compatible)"; docs site index | High for existence; **Medium** for wire details (not read in full) |
| HTTP auth | Since 0.5.6, **`laya-serve` warns at startup when it listens beyond loopback with no `LAYA_API_KEY` set** (#1542) | README "What's new in 0.5.6" | High |
| `/health` behaviour | Third-party tracker reports that release 0.3.23 stopped `/health` showing checkpoint names, revision hashes and device state to callers without the key (#812) | anchorterminal.com (third-party) | **Low — not verified against upstream** |
| MCP | Optional MCP server (`laya[mcp]`); CLI/MCP guide on docs site | README extras; docs site index | High for existence; details unverified |
| Prediction hooks | Guides for prediction hooks (log, redact, cache, gate every decision without forking Laya) | Docs site index | High for existence; API details unverified |
| Schema-driven decisions | Guide for typed values back from a JSON schema or pydantic model; `laya[structured]` extra | Docs site index; README extras | High for existence; details unverified |
| LangChain / LangGraph, LlamaIndex, CrewAI, Agno | Integrations exist as extras / documented guides | README extras; release notes (Agno in 0.4.11) | Medium |

**Molecule consequence:** the Python path is the only path that exposes vega, learning, and the HTTP server. Any Molecule design using it must budget for a Python 3.10+ venv, a PyTorch install (CPU wheel is large — size not verified in this pass; do not quote a number), and a first-run Hugging Face download unless checkpoints are vendored.

---

## 5. Rust integration — the verdict the task asked for

### 5.1 Verdict

> **A real, upstream Rust SDK exists. It is NOT a Rust reimplementation of the whole Laya project, and it is NOT the v0.5 default engine. It is an ONNX Runtime port of the classic encoder checkpoints, in the `laya-rust/` directory, crate/package name `laya-onnx`, imported as `laya`. Direct Rust integration is therefore supported — for the classic checkpoints only, with a one-time Python-based ONNX export step.**

This corrects the naive assumption in either direction: neither "there is no Rust" nor "Rust covers all of Laya" is true.

### 5.2 Evidence

| Claim | Source / Evidence | Confidence |
|---|---|---|
| `laya-rust/` directory exists at repo root, alongside `laya-cpp/`, `laya-go/`, `laya-java/`, `laya-dotnet/`, `laya-ts/` | GitHub repo root listing, crawled 2026-11-30 | High |
| Added in **v0.4.11** by PR #672 ("feat(rust): add Rust SDK (laya-onnx)") | Release notes v0.4.11 (stags.cn mirror of GitHub release) + PyPI 0.4.11 changelog text: "A Rust SDK. `laya-rust` is an ONNX Runtime port of the Python SDK" | High |
| What it ports | "typed questions, the sequence builder and collator, calibration and typed answers, language detection, email cleaning, the embedding shortlist and the checkpoint router, with **210 offline tests checked against goldens generated from the Python implementation** (#672, issue #674)" | PyPI 0.4.11 changelog (quoted in search results) | High |
| Runtime | "runs the three checkpoints in-process on ONNX Runtime, with **no Python process at runtime**" | Third-party release tracker (laya-ai.com/releases) summarising 0.4.11 | Medium |
| Features added after 0.4.11 | `predict_long` in 0.4.13; `predict_batch`, `min_confidence` gate, `jev_confidence` in 0.4.16; per-language temperatures in 0.4.17 | laya-ai.com/releases | Medium |
| Caller-supplied ONNX Runtime environment | 0.5.6: "Rust: a caller can pass its own ONNX Runtime environment (#1539)" | README "What's new in 0.5.6" | High |
| ONNX Runtime sourcing (C++ sibling) | 0.5.6: "C++: ONNX Runtime 1.30.0 now comes from Microsoft's NuGet package, checked by SHA-512 (#1541)" | README "What's new in 0.5.6" | High — but this is the C++ port, not necessarily the Rust port's version; **do not conflate** |
| crates.io availability | "on November 4 it was not on crates.io yet, so add it from the repository" | laya-ai.com/releases (0.4.11 note) | **Low / stale** — a 2026-11-04 observation; **current crates.io status was NOT verified in this pass and must be re-checked before depending on it** |
| Export step | "export the ONNX model once with the bundled script" — `tools/export_onnx.py` (upstream exporter; also referenced by third-party ONNX mirrors: `uv run tools/export_onnx.py <checkpoint-dir> <output-dir>`) | laya-ai.com/releases; huggingface.co/codenamev/laya-onnx | Medium |
| Export cost (third-party) | Exporting the 644 MB fp16 multilingual checkpoint upcasts to a ~1.29 GB fp32 ONNX; takes ~5 min, done once | hub.docker.com/r/codecoradev/laya-service-rust (community image, not upstream) | **Low — community figure, not upstream; verify by running the exporter** |
| Third-party ONNX mirrors exist | `mariojcr/laya-onnx`, `codenamev/laya-onnx` on Hugging Face: pre-exported ONNX graphs (opset 18), `model.onnx` + `tokenizer/` + `rl_agent_config.json`; verified against PyTorch with max |Δlogits| ~1.8e-6–2.5e-5 | Hugging Face model pages (search results) | Medium — these are **community conversions, not upstream artifacts**; Molecule must not treat them as upstream releases |
| Vega-engine support in `laya-rust` | **No evidence found** in README, release notes, or docs-site index | Absence of evidence across sources read | **Unverified (negative)** — treat as unsupported until upstream says otherwise |
| `Learner` / learning in Rust | **No evidence found** | Same | **Unverified (negative)** |

### 5.3 What the Rust SDK does NOT give Molecule

- No vega engine (73k context, multimodal, 0.8B–27B readers).
- No continuous learning (`Learner`/`Escalator` — and those are PolyForm Noncommercial in any case, §9).
- No HTTP server, MCP server, or LangChain integration (those are Python extras).
- No guarantee of crates.io availability — budget for a git dependency with a pinned commit, which needs the dependency-approval process Molecule already uses.
- The ONNX export is a **build-time** Python/PyTorch step. That does not violate the "no mandatory Python at runtime" constraint (Python is needed to *produce* the artifact, not to *run* Molecule), but it must be recorded as a build-time dependency and the exported artifact must be pinned by hash and versioned like any other model asset.

### 5.4 Other language SDKs (context only)

`laya-ts/` (TypeScript/Node/browser, npm `laya-ts` from `laya-ts-v*` tags), `laya-go/` (ONNX Runtime via cgo, `Predict`/`PredictLong` from 0.4.8), `laya-cpp/`, `laya-java/`, `laya-dotnet/` (`Laya.Onnx`) exist in the same repo. They corroborate that the ONNX/export architecture is the project's cross-language strategy — the Rust SDK is not a one-off. Confidence: **Medium** (directory listing + release notes; individual SDKs not audited).

---

## 6. APIs and bindings (summary)

| Surface | Language | Notes |
|---|---|---|
| Python SDK | Python ≥ 3.10 | `laya.Agent`, `laya.Router`, `laya.load`, `laya.vega.Router`, `laya.Learner` (separate licence, §9), `laya.Escalator`, `laya.vllm_teacher`, prediction hooks, `decide` (schema/pydantic) |
| Rust SDK | Rust | `laya-onnx` crate, `laya` import; ONNX Runtime; classic checkpoints only (§5) |
| TypeScript SDK | TS/Node/browser | `laya-ts/`, npm `laya-ts` |
| Go / C++ / Java / .NET | Various | ONNX-based ports in-repo |
| HTTP | Any | `laya-serve`, Jev-compatible wire protocol; `LAYA_API_KEY` warning beyond loopback (§4) |
| MCP | Any MCP client | Optional MCP stdio server |
| CLI | Shell | `laya` command (§4) |
| **PyO3** | — | **No PyO3 binding was found in the Laya project.** PyO3 appears nowhere in the README, docs-site index, or release notes read. A PyO3 integration would be Molecule-built, not upstream. See §10.4. |

Full Python API reference is on the docs site (`nandhakishorm.github.io/laya` → "Python API reference"); it was not exhaustively read in this pass. Confidence: **High** for the table's existence claims; **Medium** for completeness.

---

## 7. Typed decision primitives (`choice`, `score`, `noul`)

| Primitive | Semantics (upstream) | Source | Confidence |
|---|---|---|---|
| `choice` | Picks one option from a caller-defined set. Each option has `instructions`/`criteria` text. Returns the chosen label, a per-option `probabilities` dict, `prediction_set`, `abstain`, `unbound`, `route`, `answer_confidence`. | README Quickstart example (`department` question) | High |
| `score` | Places the state on an ordinal scale defined by an ordered `criteria` list (e.g. `["not urgent", "soon", "blocking"]`). Returns a level/score with probabilities. | README Quickstart (`urgency` question) | High |
| `noul` | Yes/no question. Returns `noul` = probability the answer is yes. ("noul" = no/yes + null? Upstream does not expand the acronym in the material read — **do not expand it**.) | README Quickstart (`churn_risk` question) | High |
| Option order | There is a documented "Option order" section and "Order-invariant checkpoints (`option_layout: parallel`)" — option order can affect answers in some checkpoints; the parallel layout is order-invariant | README outline | Medium (section title only; body not read in full) |
| `predict_tournament` | For more options than fit in one pass: answers labels in groups of ≤ 16 in one forward pass, then re-asks over group winners; up to 256 labels in two calls | Release notes (0.3.28) via laya-ai.com | Medium |
| Output shape (vega) | Keeps Laya's shape (`choice`, `score`, `noul`, `probabilities`, `answer_confidence`) and adds vega fields (`prediction_set`, `abstain`, `unbound`, `route`, `route_reason`, `readout`) | README Quickstart | High |
| `min_confidence` | Opt-in abstention gate: `--min-confidence 0.9` / `min_confidence` parameter marks answers the model is unsure of | README CLI + 0.4.16 notes | High for existence; exact semantics per-engine unverified |

**Molecule mapping (design guidance, not a decision):** `choice` fits triage/routing/prioritisation labels; `score` fits severity/urgency/confidence-graded fields; `noul` fits yes/no gates (e.g. "does this incident need escalation?"). In every case the *label set and criteria text are caller-defined* — Molecule must own the question definitions, and must validate them on its own data. Laya never defines ITSM semantics.

---

## 8. Training, inference, model format, serialisation

### 8.1 Inference workflow

1. **Classic:** `Router()` lazily downloads the routed checkpoint from Hugging Face on first use; `Router(preload=True)` loads all three up front; `Router(max_loaded=2)` keeps at most two resident (default), evicting LRU; `max_loaded=1` reduces memory at reload cost. Batch via `predict_batch` / `Router.predict_batch`; long docs via `predict_long` (multilingual `max_len=8192`).
   Source: README. Confidence: **High**.
2. **Vega:** `laya.Agent()` loads the 0.8B reader + physics engine; `agent.predict(state, questions)`; `agent.predict_long(...)` for long documents; image/audio/video via `image=`/`audio=`/`video=` kwargs (extras + ffmpeg for video).
   Source: README. Confidence: **High**.
3. **Rust:** load an exported ONNX directory (`model.onnx`, `tokenizer/`, `rl_agent_config.json`) via `laya-onnx`; call `predict` / `predict_long` / `predict_batch`.
   Source: §5 evidence. Confidence: **Medium** (API names from release notes; exact Rust call signatures not read).

### 8.2 Training / fine-tuning workflows

| Workflow | Description | Source | Confidence |
|---|---|---|---|
| Classic fine-tuning | Fine-tune a checkpoint on your own domain decisions (RLCD / soft-CE). Worked example: browser-agent decision head; notebook (Kaggle 2×T4) + Apple Silicon script. Effect: typed-decisions benchmark 0.362 → **0.766** accuracy after fine-tuning (2,000 decisions, four workflows). | README "Fine-tune for better accuracy" | High for the headline numbers; Medium for the training procedure (notebook not run) |
| Vega `fit()` / `calibrate()` | **No gradient step.** Fits a small logistic head per question over frozen reader features (convex, one solution); keeps a head only if it beats chance under cross-validation *and* beats the zero-shot engine on the same rows; holds out a quarter of rows to calibrate (temperature, conformal threshold for 90% coverage, review line at 95% precision with Wilson bound). Minimum rows: 35 for the worked example (5 per option of widest question + calibration holdout, never fewer than 10). `agent.save_calibration(dir)` / `load_calibration(dir)` persists heads + calibration. | README fit/calibrate walkthrough (with printed run output) | High |
| Vega `Learner` (continuous learning) | Learns from confirmed answers on-device, seconds on CPU, no fine-tuning. **Separate package + separate licence — see §9.** Learning cost (upstream): 300 answers in 34 s on 8 CPU threads, 0.72 s/answer, 6.4 GB RAM; on GPU 40 ms, 2 GB. | README "What learning costs" + Learner section | High for the quoted numbers; the numbers are upstream's, on upstream's data |
| `Escalator` / teacher loop | Sends only abstained / unbound / unsure records to a teacher (review queue, rules engine, or self-served model via `laya.vllm_teacher`); serves the teacher's answer and learns from it. **Also in `vegaml-learn` (PolyForm Noncommercial).** | README Learner/Escalator section | High |

### 8.3 Model / checkpoint format

| Item | Finding | Source | Confidence |
|---|---|---|---|
| Hub repo | `convaiinnovations/laya` on Hugging Face; three checkpoints in one repo: root (English), `multilingual/`, `typed-decisions/` | README; HF model card (search result) | High |
| Weight format | `model.safetensors` + `rl_agent_config.json` + tokenizer files per checkpoint (safetensors stated in README troubleshooting: "this file ships with a Laya checkpoint alongside `model.safetensors`") | README | High |
| Sizes (parameters) | English ~421M; multilingual ~322M; typed-decisions ~421M | README | High |
| Download sizes (files) | Third-party pin records: root 842 MB, `multilingual/` 644 MB (+ 34 MB tokenizer), `typed-decisions/` 842 MB, at HF revision `55cf4c4e` (as pinned by an unrelated downstream project) | 1bit-MONSTER engine docs (third-party) | **Low — downstream pin, not upstream; verify from the Hub at implementation time** |
| ONNX export format | `model.onnx` (+ `model.onnx.data` for large graphs), `tokenizer/`, `rl_agent_config.json`; community exports use opset 18, fp32, 1.3–1.7 GB per graph; inputs `input_ids`, `attention_mask`, `marker_pos`, `marker_mask`, `qtype`; outputs `logits`, `act_logits` | HF community export pages (mariojcr/codenamev) | Medium for the community format; **upstream exporter's exact output layout not verified** |
| Calibration serialisation | `agent.save_calibration(dir)` writes heads + calibration; `load_calibration(dir)` restores them; `agent.thresholds()` prints current routing thresholds | README fit/calibrate walkthrough | High |
| Checkpoint revision pinning | Upstream does not prominently document a revision-pinning workflow in the material read; downstream projects pin HF revision hashes (e.g. `55cf4c4e`) | Third-party practice | **Unverified as upstream guidance** — Molecule must define its own pinning (repo + revision + sha256) |

---

## 9. Runtime dependencies, CPU/memory, OS/architecture

| Item | Finding | Source | Confidence |
|---|---|---|---|
| Python runtime deps | torch 2.14, transformers 5.x, huggingface_hub 1.x; Pillow/torchvision (vision), soundfile (audio), ffmpeg binary (video), TileLang (GPU fast path) | README | High |
| CPU inference | Eager CPU fp32 inference path documented (packed decision-head projections, SDPA); CPU regression harness checks unrounded outputs vs original path | README "Command line" device section | High for existence; performance numbers below are claims, not measurements |
| Latency claims | Classic: 33 ms/decision on Tesla T4; ~18–33 ms on GPU (third-party); ~75 ms on CPU (third-party review); vega Proxy: ~50 ms | README; dev.to/andrew.ooo reviews | **Medium** — upstream T4 figure is High as a *claim*; CPU figures are third-party |
| Learning memory | 6.4 GB RAM on CPU (300 answers, 8 threads); 2 GB on GPU | README "What learning costs" | High as upstream claim |
| Inference memory | **No official minimum RAM is published in the material read.** Inference memory must be derived: one 322–421M-parameter fp16 checkpoint (~0.6–0.8 GB weights) + PyTorch/transformers runtime + activations. `Router(max_loaded=1)` is the documented lever. **Do not quote a vendor minimum — there is none verified.** | README memory-limits note; absence of a minimum in install docs | High (absence) / estimate is Molecule's, not upstream's |
| OS | macOS, Linux, Windows install paths documented; Dockerfiles + compose files in repo (`Dockerfile`, `compose.yaml`, `compose.cuda.yaml`, `compose.http.yaml`, `compose.spark.yaml`, `compose.modelscope.yaml`); Nix flake (`flake.nix`) | README; repo root listing | High |
| Architectures | ARM64 and DGX Spark container guide exists on docs site; Apple Silicon (MPS) supported; Intel Mac x86_64 has the pinned-stack workaround (§4); **no consolidated supported-architecture matrix was found** | Docs site index; README | Medium |
| GPU | CUDA, MPS, XPU auto-selected; TileLang fast path (`laya[fast]`); GPU builds need a GPU-specific PyTorch wheel installed before Laya | README | High |
| Rust runtime deps | ONNX Runtime (version for Rust port not verified; C++ port moved to 1.30.0 from Microsoft NuGet in 0.5.6 — do not assume the Rust port tracks it); tokenizer (from checkpoint); no Python, no PyTorch at runtime | §5 | Medium |

---

## 10. Calibration, prediction sets, abstention, out-of-distribution behaviour

This section matters most for Molecule: it determines whether Laya output can ever be trusted as *advice* (never as authority).

| Behaviour | Upstream statement | Source | Confidence |
|---|---|---|---|
| **Calibration (classic)** | Shipped checkpoints are **over-confident as released**; probabilities look sharper than they are. Multilingual ships with **no fitted temperatures at all**. Upstream tells users to fit temperatures on their own held-out data before trusting the numbers. | README "Honest limits" / "Calibration" (corroborated by dev.to review and the independent recalibration paper arXiv:2611.16499, which found pooled ECE 0.073 hiding bucket-macro ECE 0.143) | **High** |
| **Calibration (vega)** | Vega reports ECE 0.010–0.021 across readers on 50,676 held-out records; banking77 after learning: ECE 0.028. These are upstream's held-out numbers, not Molecule's. | README "Benchmarks at a glance" | High as upstream claim; **not transferable to ITSM data** |
| **Prediction set** | Conformal set: every option the answer could still be at `alpha` 0.10 (default). One option = sure; ≥ 2 = genuinely ambiguous. | README "How abstain and unbound work" | High |
| **Abstain** | Declines to commit. Threshold calibrated so that among answers it *does* give, the error rate stays under configured risk (**10% by default**). | README, same section | High |
| **`route`** | `auto` or `review`. Without labels: `review` when it abstains or the set holds > 1 option. With labels (`fit`/`calibrate`): a band placed where precision holds at 95% decides. **Upstream instruction: "Gate on `route`, never on a confidence number."** | README, same section + fit walkthrough | High |
| **`unbound` (out-of-distribution)** | Particle settled far from every valley → input looks unlike anything it knows (likely off-distribution). **Reported on every answer but does not route on its own.** Reason, measured: it also fired on **71% of normal banking77 rows**, so routing on it would have sent most good answers to review. | README, same section | High |
| **`min_confidence`** | Opt-in abstention: a `min_confidence` threshold marks unsure answers. Only meaningful **after** validating thresholds against your own labels. | README CLI; dev.to review | High for existence; Medium for semantics |
| **Fit failure modes** | A fitted head can *lose* and say so (worked example: urgency head refused because it did not beat the engine; review line `None` where 10 calibration rows could not certify 95% precision). "A route you can act on wants a few hundred rows." | README fit walkthrough | High |
| **Honest limits (classic)** | Zero-shot base English checkpoint: **0.362** accuracy on typed-decisions benchmark (vs 0.318 random, per third-party review) — near chance; fine-tuned variant 0.766. Zero-shot on generic public suites: a large hosted model leads. Prompt-injection gate: Jev untaught catches 79.1% vs 73.0% for a fitted head (ToxicChat). | README "Honest limits" + benchmarks | High for the 0.362/0.766 figures; Medium for the rest |
| **Evaluation tools** | Docs site has an "Evaluation harness" guide (score a labelled dataset, compare to a baseline, gate a build on it); `research/` contains the harnesses that produce the benchmark numbers and how to re-run them; `BENCHMARKS.md` consolidates runs. Metrics used upstream: accuracy, MAE, ECE, Brier, AURC, selective accuracy (per third-party harness description). | README outline; docs site index; Medium article (third-party) | **Medium** — harness guide itself not read in full; metric list partly third-party |
| **Determinism** | "Physics, not text generation… Deterministic, constant cost, nothing generated." (Vega engine description.) Classic encoder is a single forward pass; floating-point results "can differ slightly, including decisions at exact ties" on the CPU fp32 path. | README | High |

**Molecule rules that follow (recommendations, not upstream claims):**

1. Never auto-apply a Laya suggestion to an authoritative record. `route == "auto"` is necessary but not sufficient — Molecule's own policy (human approval for high-risk changes, per the AAA design) still governs.
2. Treat `abstain == true`, `prediction_set` size > 1, and `route == "review"` as "send to a human / rules engine", never as a silent default.
3. Treat `unbound == true` as informational only — upstream's own data says it fires on most normal rows.
4. Fit temperatures and conformal thresholds on Molecule's own labelled ITSM data (a few hundred rows minimum for a usable review band); ship with no fitted calibration rather than with upstream's generic calibration.
5. Log every Laya input/output (redacted) with model version, checkpoint revision, question set version, and calibration version, so a bad suggestion is auditable — Laya's prediction hooks exist for exactly this.

---

## 11. Integration examples, maintenance, release activity

| Item | Finding | Source | Confidence |
|---|---|---|---|
| Examples | 41 runnable examples as an eight-stage learning path (`examples/README.md`); `examples/42_fit_and_calibrate_vegaml.py` is the canonical fit/calibrate loop; `examples/data/routing_labels.csv` (60 rows) | README "Where to go next" | High for existence; examples not run |
| Fine-tuning example | Browser-agent decision head worked example; fine-tuning notebook (Kaggle 2×T4) + Apple Silicon script | README | Medium |
| Notebooks / research | `notebooks/`, `research/` (harnesses + re-run instructions), `benchmarks/` | Repo root listing | High for existence |
| Community tools | "Community Tools" section in README; third-party wrappers exist (e.g. `laya-as-judge`, `laya-service-rust` Docker image, `ollaya`) — **community, not upstream; not evaluated here** | README outline; search results | Low — listed only to note they exist; do not depend on them |
| Release cadence | 0.2.1 → 0.4.22 between 2026-09-19 and 2026-11-03 (third-party tracker); 0.4.33–0.4.38 in 2026-11-15–19; 0.5.0–0.5.7 in 2026-11-19–29. Roughly daily releases at times. | laya-ai.com/releases; tomrochette.com tracker | Medium |
| Maintenance risk | Single-author-led project (Nandakishor M / Convai Innovations / Embedding Space) with heavy community contributions (PRs from many contributors in 0.4.11 notes). Very high velocity = high churn risk; the 0.5.0 default-engine switch broke the "what `Agent()` does" contract within 10 weeks of the project's creation. | README; release notes | **Assessment** (judgement, not a verified fact) |
| Support channels | GitHub issues (158 open as of 2026-09-25 per third-party review — stale), Discussions, docs site, hosted Studio/Proxy (commercial) | Third-party review | Low (stale) |
| Preprint | Peer-review status: *Preprints* (2026) — a preprint server, not a peer-reviewed venue, as far as verified here | README citation | Medium |

---

## 12. Licences and redistribution rights

> **This section is research, not legal advice. Any bundling/redistribution decision needs a licence review before implementation.**

| Artifact | Licence | Evidence | Confidence |
|---|---|---|---|
| `laya` package (code) | **Apache 2.0** | GitHub `LICENSE` + repo badge; README "License" section; PyPI classifier | **High** |
| Laya weights (checkpoints `convaiinnovations/laya`, incl. multilingual + typed-decisions) | **Apache 2.0** ("These weights and the `laya` package are Apache 2.0, free for any use") | README licence note; HF model card `license: apache-2.0` | **High** |
| `vegaml` engine (dependency of `laya` ≥ 0.4.23/0.5) | **Apache 2.0** (per third-party summaries: "`vegaml` and `laya` themselves stay Apache-2.0") | blog.mornati.net; HF radar summary | **Medium — not verified against the `vegaml` repo's own LICENSE in this pass** |
| `vegaml-learn` — provides `laya.Learner`, `laya.Escalator`, `laya.vllm_teacher` | **PolyForm Noncommercial 1.0.0 — noncommercial only.** "Research, study, personal projects, charities, schools and government are free. Using it in a company, a product or a paid service needs a commercial licence: embedding.in/licence, or write to nandakishor@embedding.in. Everything else in laya is unaffected." Split happened in **0.5.4** ("From 0.5.4: continuous learning has its own package and licence"). | README licence callout (repeated in HF model card + PyPI author profile: "NONCOMMERCIAL licence: commercial use needs a paid licence") | **High** |
| vega Proxy / Studio / hosted API | Commercial hosted service; 10,000 decisions/month free tier mentioned on PyPI; API key (`x-vega-key`) | PyPI header | Medium — hosted terms not reviewed; **Molecule must not use the hosted proxy (local-first, offline-first)** |
| ONNX exports (community mirrors) | Apache 2.0 "inherited from the source checkpoints" (community statement) | HF codenamev/laya-onnx | Medium — community assertion, not upstream |
| Third-party ONNX Runtime | MIT (Microsoft) — see Elasticsearch document §9 for the `ort` crate; the Python `onnxruntime` package is also MIT-licensed (not re-verified here) | General knowledge corroborated in ES doc research | **Low in this dossier — verify at implementation** |

### Redistribution rights — what the licences mean for Molecule

- **Apache 2.0 (laya + weights):** permits use, modification, and redistribution (including in a commercial product) subject to Apache 2.0 conditions (preserve copyright/licence notices, state changes, no trademark grant). On the evidence above, **bundling the `laya` package and/or the Apache-2.0 checkpoints inside Molecule, or shipping them alongside it, is permitted under Apache 2.0** — but (a) this is not legal advice, (b) the checkpoints are ~0.6–0.8 GB each, so bundling has packaging costs independent of licence, and (c) Molecule must still pin and disclose the checkpoint revision.
- **PolyForm Noncommercial 1.0.0 (`vegaml-learn`):** Molecule is a product under development; whether a given Molecule use counts as "commercial" is a legal question, not a technical one. **Do not bundle, depend on, or invoke `vegaml-learn`, `Learner`, `Escalator`, or `vllm_teacher` without a commercial-licence decision.** The safe default is to exclude them entirely from Molecule's dependency tree and to design the learning loop (if ever wanted) around Molecule's own mechanisms or a differently-licensed approach.
- **Do not assume optional learning packages share the main licence.** This was the specific trap in the brief, and it is real: the learning capability is the one most likely to be wanted (continuous improvement from confirmed answers) and it is exactly the one that is not Apache 2.0.

---

## 13. Integration options — assessment against Molecule constraints

Scored qualitatively. **Process isolation** = a fault/crash in Laya cannot take down or corrupt the Rust engine. **Reliability** = Molecule keeps working when Laya is absent/broken/slow. **Packaging** = what the user must install/download. **Resource** = CPU/RAM/disk at runtime. **Security** = attack surface and trust boundary. The governing constraints: no mandatory Python; Laya optional; Laya complements, never replaces, the Rust domain engine; Laya cannot approve/execute/modify authoritative records; Laya output is untrusted input.

### Option A — Direct Rust integration (`laya-onnx`, classic checkpoints)

| Dimension | Assessment |
|---|---|
| How | Depend on `laya-rust` (`laya-onnx`) from the pinned repo commit; ship a pre-exported ONNX checkpoint directory (exported once at build time with `tools/export_onnx.py`); call it in-process from the Rust engine via ONNX Runtime (`ort` — see Elasticsearch document §9). |
| Process isolation | **Weakest of the in-process options, best of the direct options:** in-process, so a native crash (ORT/tokenizer) can crash the engine process. Mitigations: run inference on a dedicated thread, never on the auth/audit path; time-box calls; treat every failure as "Laya unavailable". Still, an in-process native library is a larger blast radius than a sidecar. |
| Reliability | **Best:** no second process, no socket, no Python. If the model file is missing/corrupt, Molecule starts normally with Laya reported unavailable. No network at runtime. |
| Packaging | **Best for the user:** one extra native library (ONNX Runtime) + one model directory (~0.6–1.7 GB depending on fp16/fp32 export — verify at export time). No Python, no PyTorch, no venv, no Hugging Face download at runtime. Build-time cost: Python + PyTorch needed once to run the exporter (CI/build machine only). |
| Resource | One checkpoint resident (~0.6–0.8 GB fp16 weights + ORT overhead + activations). `max_loaded=1` equivalent: load one checkpoint only. No PyTorch runtime. |
| Security | Smallest network surface (none at runtime). Model file is untrusted data: verify sha256 + pinned revision before loading; load from a read-only, Molecule-owned directory; never auto-download a checkpoint at runtime. ORT is a large native dependency — pin its version and track its advisories. |
| Coverage | **Classic checkpoints only.** No vega, no multimodal, no `Learner`. 512-token (English) / 8,192-token (multilingual) context caps. |
| Verdict | **Recommended as the primary (and only initially-shipped) path** — it is the only option that satisfies "no mandatory Python" *and* "in-process Rust" simultaneously, and it is upstream-supported. |

### Option B — Isolated local Python inference service (sidecar process)

| Dimension | Assessment |
|---|---|
| How | Molecule spawns (or connects to, if already running) a separate local Python process running `laya` (full Python SDK, including vega + `fit`/`calibrate`), communicating over a private loopback channel (stdio NDJSON or a Unix socket — the same pattern the engine already uses for JSON-RPC). The sidecar is optional and disabled by default. |
| Process isolation | **Best:** a crash, hang, or memory blow-up in Python/PyTorch cannot crash the Rust engine; the engine kills/restarts or abandons the sidecar and continues. |
| Reliability | **Good, with a failure mode to design for:** sidecar start-up is slow (interpreter + torch + model load, seconds to tens of seconds — not measured here); requests must time out and degrade to "unavailable" without blocking auth/approvals. Health-check + restart budget required. |
| Packaging | **Worst:** requires a Python 3.10+ venv + PyTorch + `laya` + a checkpoint download (or vendored weights) on the user's machine. Directly conflicts with the lightweight/offline-first Electron posture unless the sidecar is a clearly-separated optional add-on with its own installer step. |
| Resource | Highest: Python + PyTorch runtime + model (vega 0.8B reader is larger than the classic 322M checkpoint; learning needs 6.4 GB RAM on CPU per upstream). |
| Security | Sidecar must bind loopback only (or Unix socket), require a per-install token, and never accept input from anywhere except the engine. Python supply chain (pip) is a larger attack surface than a pinned Rust crate + ORT. Model/input data crossing the process boundary must be treated as untrusted both ways. |
| Coverage | **Full:** vega, multimodal, `fit`/`calibrate`, `Learner` (licence-blocked — §9, exclude). |
| Verdict | **Recommended as a second, opt-in phase only** — for users who explicitly enable "intelligence" and accept the Python sidecar, and only after the Rust path is proven. Never the default, never mandatory, never on the critical path. |

### Option C — Controlled local HTTP service (`laya-serve`)

| Dimension | Assessment |
|---|---|
| How | Run upstream `laya-serve` (Jev-compatible HTTP API) on loopback, behind `LAYA_API_KEY`, and call it from the Rust engine over HTTPS/HTTP-loopback. Effectively Option B with HTTP instead of stdio/sockets, reusing upstream's server rather than Molecule's own sidecar protocol. |
| Process isolation | Same as B (separate process). |
| Reliability | Same as B, plus HTTP failure modes (port conflicts, stale server from a previous run, half-open connections). Needs a readiness probe and a stale-lock/port strategy. |
| Packaging | Same as B (Python + PyTorch + weights), plus the `laya[serve]` extra. |
| Resource | Same as B. |
| Security | **Weakest of the three if misconfigured:** an HTTP listener is a larger surface than a stdio pipe. Upstream itself warns when `laya-serve` listens beyond loopback without `LAYA_API_KEY` (0.5.6). Molecule would need to enforce loopback-only binding, a strong per-install key, and ideally mTLS or a Unix socket — none of which upstream guarantees. An HTTP service also invites "just expose it on the LAN" scope creep. |
| Coverage | Same as B (full Python feature set, minus nothing — but the Jev wire protocol may expose a narrower typed-decision surface than the Python SDK; not verified). |
| Verdict | **Not recommended as the primary design.** Prefer Option B's stdio/Unix-socket sidecar (same coverage, smaller surface, no port). Keep Option C only as a fallback if an operator already runs `laya-serve` for other tools and wants Molecule to consume it — in which case treat it as an untrusted external service with the same token + loopback rules. |

### Option D — PyO3 (Rust ↔ Python in-process binding)

| Dimension | Assessment |
|---|---|
| How | Build a PyO3 extension so the Rust engine calls Python `laya` in-process (or vice versa). |
| Evidence | **No upstream PyO3 binding exists** (§6). Molecule would be writing and maintaining it. |
| Process isolation | **Worst:** the Python interpreter lives inside the engine process. A segfault, GIL stall, or memory blow-up in torch takes the engine down with it. |
| Reliability | Worst: engine start now depends on a Python interpreter + torch being importable; a broken venv bricks the engine, not just the intelligence feature. |
| Packaging | Worst: Python becomes a mandatory runtime dependency for normal operation — **directly violating the stated Molecule constraint** unless separately approved (and the approval would need to weigh this cost). |
| Resource | Same Python + torch cost as B/C, but inside the engine's memory budget. |
| Security | Largest trusted-computing-base inside the security-critical process (the AAA engine). |
| Verdict | **Not justified. Do not pursue** unless (a) the user separately approves Python as a mandatory runtime dependency, *and* (b) a concrete capability is identified that cannot be delivered by Options A or B. No such capability was identified in this research. |

### Recommendation (with reasoning)

1. **Ship Option A first (classic checkpoints via `laya-onnx` + `ort`), disabled by default, one checkpoint at a time, with Molecule-owned question sets and Molecule-fitted calibration.** It is the only option that is upstream-supported, Rust-native, Python-free at runtime, and packaging-light. Its coverage limit (classic only) is acceptable for ITSM triage/scoring, which is text-only and short-context.
2. **Design the intelligence interface so the backend is swappable** (a `DecisionProvider` trait in Rust terms — interface, not code): the Rust engine calls "ask a typed question, get a typed answer + route + provenance" without knowing whether the provider is ONNX-in-process or a sidecar. That keeps Option B available later without re-architecting the call sites.
3. **Defer Option B (Python sidecar, vega engine) to a separately-approved phase**, gated on: (i) user approval of an optional Python runtime, (ii) a demonstrated ITSM accuracy gain from vega over the classic checkpoints on Molecule's own labelled data, and (iii) a commercial-licence decision if any `vegaml-learn` capability is in scope (default: excluded).
4. **Do not pursue Option C as a design** (use B's private channel instead) and **do not pursue Option D (PyO3)**.
5. **Hard rules for any option:** Laya output is advisory only; it never approves, executes, or modifies an authoritative record; every suggestion carries model + checkpoint + question-set + calibration provenance in the audit trail; Laya failure (missing model, timeout, crash, low calibration) degrades to "unavailable" and never blocks login, incident, change, or approval flows.

---

## 14. Unresolved decisions (for the user / architect)

| # | Decision | Why it is unresolved |
|---|---|---|
| D1 | Is the classic-checkpoint coverage (text-only, 512/8,192 tokens) sufficient for Molecule's ITSM intelligence, or is the vega engine (73k tokens, multimodal) required? | Determines A-only vs A-then-B. Needs ITSM use cases enumerated (triage text length, attachments, etc.). |
| D2 | crates.io status of `laya-onnx` at implementation time; git-dependency vs crates.io; ORT version pin for the Rust port | Not verified in this pass (§5.2). |
| D3 | Commercial-licence position on `vegaml-learn` (PolyForm Noncommercial) if continuous learning is ever wanted | Legal/commercial question; default is exclusion (§12). |
| D4 | Checkpoint hosting: vendor the exported ONNX + weights in Molecule's release, or download on first enable with hash verification? | Packaging size vs first-run network; offline-first posture points to vendoring or an explicit opt-in download. |
| D5 | Which ITSM question sets, and who owns their wording/criteria? | Laya accuracy is entirely determined by question design + fitted calibration on Molecule data; no upstream ITSM question set exists. |
| D6 | Evaluation gate: minimum labelled set size, target accuracy/ECE/selective-accuracy thresholds before Laya suggestions are shown to users at all | Upstream says a usable review band wants "a few hundred rows"; Molecule must set its own bar. |
| D7 | Whether the intelligence feature is in scope for the current phase at all, or deferred until after AAA/ITSM core is stable | Sequencing decision for the coordinator. |

---

## 15. What could not be verified

- Current crates.io status of `laya-onnx`, and the exact Rust API signatures (only release-note summaries were read).
- Whether `laya-rust` supports the vega engine (no evidence found either way; treated as unsupported).
- Exact ONNX export output sizes / layout from the *upstream* exporter (community figures quoted, flagged Low).
- Per-language accuracy for the multilingual checkpoint; `BENCHMARKS.md` not read in full.
- Full Python API reference, HTTP wire protocol details, MCP surface, and prediction-hook API (guides exist; bodies not read).
- The `vegaml` repo's own licence text (third-party "Apache 2.0" claim only).
- Inference RAM/CPU minima (none published upstream), and any measured latency on Molecule-representative hardware (no runs were performed — installs/downloads were forbidden for this track).
- The 0.5.8 release (third-party claim only) and any releases after the 2026-11-30 crawl.
- Whether the `laya` PyPI package's bundled `vegaml` dependency version is pinned or floating (affects reproducibility).

---

## 16. Source list

| # | Source | URL | Accessed | What it established |
|---|---|---|---|---|
| S1 | Laya GitHub repo (README + root listing) | https://github.com/NandhaKishorM/laya | 2026-12-01 (crawled 2026-11-30 21:46 UTC) | Commit `e799f059`, 82 releases, Apache-2.0, `laya-rust/` dir, install/quickstart/fit-calibrate/licence text, 0.5.6/0.5.7 notes |
| S2 | Laya docs site | https://nandhakishorm.github.io/laya/ | 2026-12-01 | Guide index (schema, hooks, staged adoption, LangChain, CLI/MCP, routing, HTTP API, Docker, ARM64/DGX, fine-tuning, benchmarks, API reference, evaluation harness) |
| S3 | Laya on PyPI (0.5.3 page) | https://pypi.org/project/laya/0.5.3/ | 2026-12-01 | Install extras, vega default, Learner costs, licence note |
| S4 | Laya model card (Hugging Face) | https://huggingface.co/convaiinnovations/laya/blob/main/README.md | 2026-12-01 (via search) | `license: apache-2.0`; licence split wording |
| S5 | PyPI author profile (nandakishor) | https://pypi.org/user/nandakishor/ | 2026-12-01 (via search) | `laya` last released 2026-11-27; `vegaml-learn` NONCOMMERCIAL wording |
| S6 | Laya release tracker | https://laya-ai.com/releases | 2026-12-01 (via search) | Rust SDK 0.4.11 detail, crates.io-not-yet note (2026-11-04), feature history |
| S7 | Laya review (andrew.ooo) | https://andrew.ooo/posts/laya-review-open-weight-jev-alternative-system-1-decision-model/ | 2026-12-01 (via search) | Stars/forks timeline, checkpoint sizes, "honest limits", calibration caveat |
| S8 | Laya review (dev.to) | https://dev.to/aifrontierpost/laya-replace-your-llm-as-a-judge-with-a-322m-parameter-decision-engine-2bdf | 2026-12-01 (via search) | CPU latency, calibration caveat, checkpoint table |
| S9 | Laya 0.5 summary (innfactory.ai) | https://innfactory.ai/en/ai-models/laya/ | 2026-12-01 (via search) | 0.5.0 date 2026-11-19; 0.5.7 current at 2026-11-29 |
| S10 | ONNX community exports | https://huggingface.co/mariojcr/laya-onnx ; https://huggingface.co/codenamev/laya-onnx | 2026-12-01 (via search) | ONNX graph contract, opset 18, parity figures |
| S11 | Community Rust service image | https://hub.docker.com/r/codecoradev/laya-service-rust | 2026-12-01 (via search) | Export size/time figures (flagged Low) |
| S12 | Fine-tuning field report | https://medium.com/@stphanerigaux/laya-from-zero-shot-to-production-fine-tuning-an-open-source-decision-engine-1a308be100d9 | 2026-12-01 (via search) | Eval harness metrics (accuracy, MAE, ECE, Brier, AURC, selective accuracy) |
| S13 | Recalibration paper | https://pith.science/paper/2611.16499 (arXiv:2611.16499) | 2026-12-01 (via search) | Pooled vs bucket-macro ECE; per-bucket temperatures |
| S14 | Laya 0.5.8 claim | https://www.anchorterminal.com/tools/convai-laya | 2026-12-01 (via search) | 0.5.8 released 2026-11-30 (flagged Low) |
| S15 | Preprint DOI | https://doi.org/10.20944/preprints202611.0781.v1 | 2026-12-01 (via README) | Citation for the Laya/Vega paper |

*No source code was written or modified, and nothing was installed or downloaded, in producing this dossier.*
