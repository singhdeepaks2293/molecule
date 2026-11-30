# Molecule ITSM — Dependency & Licence Audit

**Track G · Research and documentation only · 2026-12-01**

> Legend: **VERIFIED** = checked against the repo on 2026-12-01
> (including `package-lock.json` resolved versions and
> `docs/CRATE_REVIEW.md`, whose licences were verified with
> `cargo metadata` on 2026-12-01). **RESEARCH** = assessed from
> public knowledge of the package, with a confidence level —
> **not** verified in this run, and **not** an adoption decision.
> No dependency in §5 is adopted, installed, or downloaded.
> **No dependency may be added without user approval** (project
> rule, restated in every section below).
>
> Note on versions: `Cargo.toml` uses caret ranges; the resolved
> versions below come from `rust/Cargo.lock` via
> `docs/CRATE_REVIEW.md` (resolved 2026-12-01). Where the range
> and the resolved version differ (e.g. `uuid 1.18` → resolved
> 1.29.3), both are shown. npm resolved versions come from
> `package-lock.json`, read 2026-12-01.

## 1. Summary verdict

- **Current tree: clean.** All direct dependencies (npm + Rust)
  are permissive (MIT and/or Apache-2.0). No copyleft, no
  proprietary, no network-service dependency. (VERIFIED via
  CRATE_REVIEW + package-lock licences.)
- **Known transitive exceptions:** `subtle` (BSD-3-Clause) and
  `foldhash` (Zlib) — both permissive. SQLite (bundled via
  rusqlite) is public-domain. No action needed.
- **Biggest licence risk in the proposal set: Elasticsearch
  server** (Elastic Licence 2.0 / SSPL — source-available, not
  OSI open source; AGPLv3 option added in later versions —
  verify at adoption time). It is the only proposed addition
  whose licence would change the project's licensing posture
  for a *server* component.
- **Second licence trap, now identified: Laya's learning
  packages.** A sibling track (Step 1, `MOLECULE_LAYA_COMPATIBILITY_AND_INTEGRATION_DOSSIER.md`,
  crawled 2026-11-30/12-01) established Laya's identity: the
  `laya` Python package (convaiinnovations,
  github.com/NandhaKishorM/laya) is **Apache 2.0, package and
  weights** — but continuous learning (`laya.Learner`,
  `laya.Escalator`, `laya.vllm_teacher`) moved in v0.5.4 to the
  separate package **`vegaml-learn`, PolyForm Noncommercial
  1.0.0 — noncommercial only; commercial use needs a paid
  licence**. Do NOT assume the learning packages share the main
  package's licence. (See §5.4.)
- **No dependency was added by this track.** This document
  audits only.

## 2. npm dependencies (Electron side)

### 2.1 Runtime

| Package | Declared | Resolved (lock) | Licence (lock) | Actual use in repo (VERIFIED) | Maintenance |
|---|---|---|---|---|---|
| react | ^18.3.1 | 18.3.1 | MIT | Renderer UI, all pages/components | Actively maintained (Meta); 18.x is the stable line, 19.x exists — staying on 18 is a deliberate, still-supported choice |
| react-dom | ^18.3.1 | 18.3.1 | MIT | Renderer mounting | Same as react |
| electron | ^37.0.0 (devDep, but the app shell) | 37.10.3 | MIT | App shell, main process, sidecar spawn | Actively maintained; Electron majors move fast (~8-week cadence) — pinning to ^37 is fine now, but major bumps need a deliberate step |

### 2.2 Build / dev

| Package | Declared | Resolved | Licence | Actual use | Maintenance |
|---|---|---|---|---|---|
| vite | ^6.0.3 | 6.4.6 | MIT | Renderer build/dev server | Actively maintained |
| @vitejs/plugin-react | ^4.3.4 | 4.7.0 | MIT | React Fast Refresh / JSX | Actively maintained |
| typescript | ^5.7.2 | 5.9.3 | Apache-2.0 | Type safety, main+preload+renderer | Actively maintained |
| @types/node | ^22.10.0 | 22.20.7 | MIT | Types for main-process Node APIs | Actively maintained (DefinitelyTyped) |
| @types/react | ^18.3.12 | 18.3.32 | MIT | React types | Actively maintained |
| @types/react-dom | ^18.3.1 | 18.3.7 | MIT | React-DOM types | Actively maintained |

### 2.3 npm findings

- **No runtime dependency beyond React + Electron.** No router,
  state library, UI framework, or HTTP client — routing and
  components are hand-built (VERIFIED, `package.json`, README).
  This is a deliberate minimalism; ITSM work must not smuggle
  in a UI framework as a transitive side-effect.
- **Electron is a devDependency that is also the runtime.**
  That is the existing (working) arrangement; a packaging step
  (D-22) should confirm it still resolves correctly in the
  packaged build rather than assuming so.
- **No known licence risk** in the npm tree. Re-check with
  `npm ls` / lockfile audit at each release; lockfile is the
  source of truth, not the caret ranges.
- **Python SDK:** zero runtime dependencies (stdlib only),
  MIT licence, `requires-python >=3.12` (VERIFIED,
  `python-sdk/pyproject.toml`). Nothing to audit beyond that.

## 3. Rust crates (engine side)

All rows VERIFIED against `docs/CRATE_REVIEW.md` (licences checked
with `cargo metadata`, 2026-12-01) and `rust/Cargo.toml`.

### 3.1 Direct dependencies

| Crate | Declared | Resolved | Licence | Actual use | Maintenance |
|---|---|---|---|---|---|
| argon2 | 0.6 | 0.6.0 | MIT OR Apache-2.0 | Argon2id password + recovery-code hashing (OWASP params m=19 MiB, t=2, p=1) | Actively maintained (RustCrypto) |
| totp-lite | 2.0 | 2.0.1 | MIT | TOTP RFC 6238 (SHA-1, 6 digits, 30 s, skew ±1) | Small, stable, single-purpose; no maintained alternative offers more |
| rusqlite | 0.43 (bundled) | 0.43.0 | MIT | SQLite access; bundled libsqlite3 (no system SQLite needed) | Actively maintained |
| serde | 1.0 (derive) | 1.0.229 | MIT OR Apache-2.0 | Serialisation for JSON-RPC / DB rows | Standard; actively maintained |
| serde_json | 1.0 | 1.0.154 | MIT OR Apache-2.0 | NDJSON parsing/serialisation | Standard; actively maintained |
| keyring | 4.2 | 4.2.0 | MIT OR Apache-2.0 | OS credential store for the DEK (Secret Service / Keychain / Credential Manager) | Actively maintained; Linux backend is `zbus`-based — the largest part of the dependency tree |
| aes-gcm | 0.10 | 0.10.3 | Apache-2.0 OR MIT | AES-256-GCM for secret values, TOTP secrets at rest | Actively maintained (RustCrypto) |
| rand | 0.10 | 0.10.4 | MIT OR Apache-2.0 | CSPRNG: session tokens, recovery codes, nonces, DEK | Actively maintained |
| sha2 | 0.11 | 0.11.3 | MIT OR Apache-2.0 | SHA-256: session-token hashes, audit hash chain | Actively maintained (RustCrypto) |
| uuid | 1.18 | 1.29.3 | Apache-2.0 OR MIT | v4 UUIDs for row/session/instance ids | Actively maintained |
| chrono | 0.4 (clock) | 0.4.45 | MIT OR Apache-2.0 | UTC timestamps, lockout/session expiry arithmetic | Actively maintained |
| thiserror | 2.0 | 2.0.21 | MIT OR Apache-2.0 | Typed `EngineError` enum | Actively maintained |
| tracing | 0.1 | 0.1.44 | MIT | Structured logging (stderr only) | Actively maintained |
| tracing-subscriber | 0.3 (fmt, env-filter) | 0.3.23 | MIT | Logging subscriber | Actively maintained |
| base32 | 0.5 | 0.5.1 | MIT OR Apache-2.0 | Base32 TOTP secrets | Tiny, stable, unchanged for years because the encoding is finished — not abandonment |
| zeroize | 1.8 | 1.9.2 | Apache-2.0 OR MIT | Zeroing the in-memory DEK on drop | Actively maintained (RustCrypto) |
| data-encoding | 2.9 | 2.11.1 | MIT | Hex/base64 for hashes, nonces, ciphertext blobs | Maintained; small |
| libc | 0.2 | 0.2.x (transitive; declared direct) | MIT OR Apache-2.0 | Exactly two syscalls: `poll(2)` on stdin, `signal(2)` handler | Actively maintained (rust-lang) |

**Approved-crate list (VERIFIED):** the 18 crates above are the
user-approved list (approved 2026-12-01, 02:25 IST, per MEMORY).
The approved list is unchanged after Phase D (all 17 pinned
versions matched at the time; `libc` is the 18th, a transitive
dependency declared direct for the two syscalls).

### 3.2 Transitive-only notes (VERIFIED, from CRATE_REVIEW)

- `subtle` — BSD-3-Clause; `foldhash` — Zlib. Both permissive;
  no action.
- `password-hash` (re-export), `hmac`, `sha1` — transitive only
  (of argon2 / totp-lite); not direct dependencies.
- `rusqlite` bundled SQLite — public domain; no licence
  obligation beyond attribution-free use.
- Total tree: 199 packages in `rust/Cargo.lock` (VERIFIED count),
  dominated by the keyring Linux backend (`zbus`) and the bundled
  SQLite build — both justified in CRATE_REVIEW.

### 3.3 Evaluated and NOT adopted (VERIFIED)

| Candidate | Version checked | Licence | Why not adopted |
|---|---|---|---|
| jsonwebtoken | 12.0.0 | MIT | No distributed verifier in a local IPC design; opaque revocable session tokens are simpler. No JWT issued/accepted/verified anywhere. |
| tokio | 1.54.1 | MIT | Single-threaded blocking stdio loop needs no async runtime; would add a large tree for no concurrency the design needs. Revisit only if a network listener or concurrent device work is added. |
| TACACS+/RADIUS protocol crates | — | — | No maintained Rust TACACS+/RADIUS server crate found (only unmaintained experiments / client-only stubs). No protocol server implemented from scratch in this phase. |
| sqlx / diesel | — | — | Larger tree (async + pool / schema DSL) for a single-file local DB; rusqlite prepared statements suffice. |
| ring / rustls | — | — | No TLS needed: transport is local stdio, not a network socket. |
| Postgres / Redis / Keycloak / Vault Server / Temporal / Docker | — | — | Explicitly out of scope (contract + user restriction). Not adopted, not present. |

**Flag for later steps:** the "revisit tokio" and "revisit
ring/rustls" conditions may be triggered by ITSM work — a
webhook listener (D-13), outbound HTTPS to providers, or
concurrent sync workers. If any step proposes them, that is a
**new adoption decision** requiring user approval and a fresh
crate review; the Phase C non-adoption is not a ban, and not a
pre-approval either.

## 4. Licence / redistribution risk of the current tree

- **Risk: none identified.** MIT/Apache-2.0/BSD-3-Clause/Zlib/
  public-domain only. Redistribution of the Electron app +
  Rust binary is compatible with all of them; standard
  obligations are attribution/licence-text inclusion — confirm
  the packaged build ships the relevant licence texts (a
  packaging-step checklist item, D-22).
- **Watch item:** Electron's rapid major cadence — a future
  major bump is a dependency decision in its own right (test +
  approval), not a routine `npm update`.
- **Watch item:** caret ranges vs lockfile. The lockfile pins
  what ships; any release must ship from a verified lockfile,
  and lockfile changes must be reviewed (a `cargo update` /
  `npm update` is a change, not a no-op).

## 5. Proposed additions — research findings (NOT adoption decisions)

Confidence levels: **High** = licence/identity is well-established
public fact; **Medium** = likely but must be re-verified against
the registry at adoption time; **Low** = not established — do not
rely on it. Every item below still needs a per-dependency user
approval and a fresh review (crate review / lockfile check) at
the step that proposes it.

### 5.1 Kafka clients

| Option | Licence (RESEARCH) | Confidence | Notes / risk |
|---|---|---|---|
| Rust `rdkafka` (bindings to librdkafka) | MIT (crate) + librdkafka is BSD-2-Clause | Medium | Most capable Rust client; but pulls a C dependency (librdkafka) into a pure-Rust, single-binary story — a packaging and audit cost. |
| Rust pure-Rust clients (e.g. `rskafka`, `kafka` crate) | MIT/Apache-2.0 (varies by crate) | Medium | No C dependency, but smaller maintenance base; capability (transactions, exactly-once) varies — verify per crate at Step 5. |
| Node `kafkajs` (if the Electron side ever spoke Kafka) | MIT | Medium | Pure JS; maintained. But Kafka from the renderer/main process would break the "engine owns all I/O" boundary — strongly discouraged architecturally. |
| Apache Kafka server itself | Apache-2.0 | High | Permissive; the risk is operational (a broker in a local-first product), not licensing. |

**Assessment:** licensing risk **low**; architectural/operational
risk is the real question (D-09). No Kafka client is adopted.

### 5.2 ONNX Runtime (for local ML inference)

| Item | Licence (RESEARCH) | Confidence | Notes / risk |
|---|---|---|---|
| ONNX Runtime (Microsoft) | MIT | High | Permissive; the standard local-inference runtime. |
| Rust binding `ort` | MIT OR Apache-2.0 (verify at adoption) | Medium | The binding's exact licence text and maintenance state must be re-checked at Step 9/10; bindings lag the runtime. |
| ONNX model files (per model) | Varies per model — each model carries its own licence/terms | Low (per-model) | **A model is a dependency too.** Every model needs its own licence check before download/use; "the runtime is MIT" says nothing about the model. |
| Python ML packages (if a Python path is ever used: scikit-learn, torch, transformers) | BSD-3-Clause (scikit-learn, torch); Apache-2.0 (transformers) | Medium | Permissive, but a Python ML path would re-open the PyO3/stdlib-only decisions and add a large install footprint — a separate approval. |

**Assessment:** licensing risk **low for the runtime, unknown
per model**. No ONNX dependency is adopted; no model has been
downloaded (and none may be until approval).

### 5.3 Elasticsearch

| Item | Licence (RESEARCH) | Confidence | Notes / risk |
|---|---|---|---|
| Elasticsearch server (8.x) | Elastic Licence 2.0 (default) — source-available, **not OSI open source**; Elastic added AGPLv3 as a licensing option in 2024 for newer versions | High (licence family); Medium (exact version terms) | **This is the highest licence risk in the proposal set.** Elastic Licence 2.0 restricts offering Elasticsearch as a hosted/managed service and has redistribution conditions that differ from MIT/Apache. Self-hosting for internal use is generally permitted, but the exact terms must be read for the version adopted, and the AGPLv3 option (if chosen) carries copyleft obligations. |
| Elasticsearch clients (`elasticsearch-rs`, `@elastic/elasticsearch`) | Apache-2.0 | High | Permissive; the client is not the risk — the server is. |
| OpenSearch (alternative) | Apache-2.0 | High | Permissive fork; a like-for-like alternative if the Elastic Licence is unacceptable. Switching is a technical decision (API compatibility), not assumed here. |

**Assessment:** licensing risk **medium-high**; the only
proposed addition that would change the project's licensing
posture. **Recommendation:** Step 11 must present (a) the exact
Elasticsearch version + licence text, (b) the AGPLv3-option
analysis if applicable, and (c) an OpenSearch comparison, before
any adoption decision. Elasticsearch is optional in the roadmap
for exactly this reason (plus operational burden). No ES
dependency is adopted; nothing has been installed.

### 5.4 Laya and its learning packages

Identity established by the sibling Step 1 dossier
(`MOLECULE_LAYA_COMPATIBILITY_AND_INTEGRATION_DOSSIER.md`,
sources crawled 2026-11-30 21:46 UTC, PyPI 0.5.3 page read;
confidence levels below are that dossier's):

| Item | Licence / identity | Confidence | Notes |
|---|---|---|---|
| `laya` package + weights (convaiinnovations; github.com/NandhaKishorM/laya; PyPI `laya`, 0.5.8 per third-party tracker — Low, not verified on PyPI directly) | **Apache 2.0** (repo `LICENSE`, licence badge) | High | Two engines, one name: classic encoder checkpoints (ModernBERT-large 421M / mmBERT-base 322M + typed decision head; Rust SDK covers these only) and the Vega engine (default since 0.5.0; frozen LLM reader, default Qwen3.5-0.8B up to 27B, 73,728 tokens, multimodal). Any design saying "integrate Laya" must state *which engine*. |
| `laya-rust` / `laya-onnx` (Rust SDK, added v0.4.11, PR #672) | Apache 2.0 (same repo) — verify per release | High (existence) | ONNX Runtime port of the **classic checkpoints only**; no evidence it supports Vega. Was not on crates.io as of 2026-11-04 (third-party tracker, unverified as of 2026-12-01) — budget for a **git dependency with a pinned commit**, which needs the dependency-approval process. Requires a one-time ONNX export via bundled `tools/export_onnx.py` (needs Python/PyTorch at export time, not at runtime). |
| Core Python deps | `torch` 2.14, `transformers` 5.x, `huggingface_hub` 1.x; Python ≥ 3.10 | High | Large install footprint; first-run Hugging Face download unless checkpoints are vendored. The Python path is the only path exposing Vega, learning, and the HTTP server — and it re-opens the no-mandatory-Python constraint. |
| **Learning packages: `vegaml-learn` (`laya.Learner`, `laya.Escalator`, `laya.vllm_teacher`)** | **PolyForm Noncommercial 1.0.0 — noncommercial only; commercial use needs a paid licence** (embedding.in/licence) | High (per dossier) | **Licence trap.** The learning packages do NOT share the main package's Apache 2.0 licence. Any continuous-learning / human-correction feedback loop that uses `Learner`/`Escalator` is noncommercial-licensed until a paid licence is obtained. This directly affects the Test Strategy §5 "human correction feeds evaluation" idea: corrections may be *stored* freely, but *learning from them via vegaml-learn* is licence-gated. |
| Checkpoint weights (per checkpoint) | Apache 2.0 per the dossier (package + weights) | High (per dossier) | Still verify per checkpoint at adoption; third-party ONNX mirrors (e.g. `mariojcr/laya-onnx`, `codenamev/laya-onnx` on Hugging Face) are community conversions, **not** upstream artifacts — do not treat them as upstream releases. |
| Optional extras (`laya[serve]`, `[mcp]`, `[onnx]`, `[fast]`, `[structured]`, `[vision]`, `[audio]`, `[langchain]`, …) | Varies per extra | Medium | Each extra pulls its own dependency tree (e.g. `laya[serve]` is an HTTP server; since 0.5.6 it warns when listening beyond loopback with no `LAYA_API_KEY`). Any extra adopted needs its own review. |

**Assessment:** licensing risk **low for the core `laya`
package (Apache 2.0), HIGH for the learning path
(PolyForm Noncommercial)**. **Recommendation:** Step 9/10 must
decide explicitly: (a) classic-engine-only via `laya-onnx`
(Rust, no Python at runtime) vs Python path (Vega, learning,
HTTP server); (b) whether any learning use is in scope at all,
and if so, the commercial-licence position on `vegaml-learn`
must be resolved *before* design, not after. No Laya package,
model, or learning package is adopted or downloaded by this
audit; none may be until approved.

### 5.5 Other foreseeable additions (for the Step 1 list)

| Item | Licence (RESEARCH) | Confidence | Notes |
|---|---|---|---|
| HTTP client for the engine (e.g. `reqwest`, `ureq`) if outbound HTTPS is needed | MIT OR Apache-2.0 | High | Permissive; `reqwest` pulls tokio (see §3.3 revisit note) while `ureq` is sync — a real architectural fork for Step 7. |
| TLS (`rustls`) if outbound HTTPS is needed | MIT OR Apache-2.0 / ISC (verify per crate) | Medium | Permissive; previously not adopted only because no TLS was needed. |
| FTS5 | Part of SQLite (public domain) | High | No new dependency — FTS5 ships with the bundled SQLite already in use. |
| Provider SDKs (ServiceNow/BMC/Jira etc.) | Varies; most are REST (no SDK needed) | Medium | Preference is plain HTTPS + serde (no SDK) unless a provider requires one; any SDK is a separate approval. |

## 6. Rules going forward (RECOMMENDATION)

1. **One approval per dependency.** A step's approval does not
   cover its dependencies; each new crate/package/model is
   approved individually, with licence + maintenance + actual-use
   justification, in the style of `docs/CRATE_REVIEW.md`.
2. **Verify at adoption time.** Re-run `cargo metadata` /
   lockfile licence checks for the exact resolved version;
   licences change between versions (Elasticsearch is the
   cautionary example).
3. **Lockfile discipline.** Ship from a verified lockfile;
   review lockfile diffs on every update.
4. **Models are dependencies.** Every ML model gets the same
   licence + provenance review as a crate before download.
5. **No download before approval.** No crate, package, model,
   or server is fetched until its approval lands — this audit
   fetched nothing.
