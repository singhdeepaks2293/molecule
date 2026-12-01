# Molecule ITSM — Kafka Client Evaluation (Step 5)

**Status: EVALUATION NOTE ONLY — NOT IMPLEMENTED, NOT DECIDED.
No crate is added by this note. The recommendation in §6 is a proposal
that needs the user's explicit approval before any `Cargo.toml` change
(see §9, OPEN-13). Until approval, the engine ships the `NoopProducer`
(§8) and reports Kafka honestly as not configured.**

- **Date:** 2026-12-01
- **Step:** Step 5 (shared events), Track B — design note
- **Decides:** nothing. Records the crate evaluation the S-10
  decision record requires ("Client-crate pick (rdkafka vs pure-Rust)
  at the Step 5 evaluation note, judged on cross-platform build cost
  and dependency weight").
- **Governing sources:** `MOLECULE_ITSM_OPEN_DECISIONS.md` (S-10,
  S-11, D-09 + the 2026-12-01 Kafka/Laya/ES decision update),
  `MOLECULE_ITSM_EVENT_DRIVEN_ARCHITECTURE.md` (§§2, 5, 6, 11),
  `MOLECULE_ITSM_EVENT_CATALOGUE.md` (§11),
  `MOLECULE_ITSM_DEPENDENCY_AND_LICENCE_AUDIT.md` (approved-crate
  policy), `rust/Cargo.toml` (current dependency set, verified
  2026-12-01), `docs/phase-c-contract.md` (Step 2 outbox contract).
- **Legend:** **[VERIFIED]** checked against a live source on the
  date shown. **[UNVERIFIED]** could not be confirmed in this pass;
  do not treat as fact. **[RECOMMENDATION]** this note's proposal.

## 1. What this note answers

Kafka is adopted as a transport (S-10/D-09, decided 2026-12-01,
amended by the Kafka mandate: event emission is mandatory for every
module; Kafka carries the event stream to other instances and
external consumers when a broker is connected; Kafka is never the
workflow engine and never storage of record; SQLite stays
authoritative). The producer lives in-engine behind a trait, so
local builds can compile it out entirely (feature flag), keeping
the default binary Kafka-free and lightweight.

Three questions were open (Architecture doc §11 items 2–3; S-10
deliverable):

1. Which Rust Kafka client crate?
2. In-engine vs. sidecar producer? — **Answered by decision:**
   in-engine behind a trait (S-10 decision record). Not re-opened here.
3. Broker pick (self-hosted vs. managed)? — **Deferred to first
   connect** (S-10 decision update). Not answered here (§8.2).

This note answers question 1 only.

## 2. Requirements the crate must meet

Derived from the governing sources above (all **[VERIFIED]** against
the cited docs):

| # | Requirement | Source |
|---|---|---|
| R1 | Producer only. Molecule does not consume from Kafka in Step 5; consumers are a later concern. | Architecture §6; Catalogue §11 |
| R2 | Publish by (topic, key, payload); key = aggregate ID (per-aggregate order within a partition); topics `molecule.itsm.*.v1`, `molecule.network.events.v1`, `molecule.security.events.v1` | Catalogue §11 |
| R3 | TLS in transit (required); SASL/ACLs — SASL PLAIN and SCRAM at minimum, because the broker's auth mechanism is the operator's choice and Molecule must not dictate it | Architecture §6; Catalogue §11; S-10 |
| R4 | Usable with **no async runtime**. `tokio` was evaluated and NOT adopted in Phase C; re-adoption needs explicit approval. Any option that needs `tokio` must say so, and counts heavily against it | Architecture §1, §3.1, §11.1 |
| R5 | Feature-flagged out of the default build. The default binary stays Kafka-free and lightweight; the crate is `optional = true` | S-10; Architecture §6 |
| R6 | No new dependency without user approval (project policy) | Dependency & Licence Audit doc; see §9 |
| R7 | Cross-platform build must stay practical (Linux desktop is the primary target; the build must not require a toolchain the project does not already assume) | S-10 deliverable ("judged on cross-platform build cost and dependency weight") |
| R8 | Licence compatible with the existing set (MIT/Apache-2.0/BSD family; the current `Cargo.toml` is MIT-licensed, dependencies MIT/Apache-2.0/BSD-2-Clause — see the audit doc) | Dependency & Licence Audit doc |
| R9 | Maintained: recent releases, responsive to Kafka protocol/security updates. A producer that cannot speak to a current broker is a dead end | S-10 deliverable (implicit); this note's judgement |
| R10 | Failure must never fail the domain transaction or block local consumers; publish failures keep the event `pending` in the outbox for retry | Architecture §§2, 5.3, 6 |

## 3. Candidates evaluated

Three candidates, as commissioned, plus two newer pure-Rust clients
surfaced during verification (§5). All version/licence/maintenance
claims below were checked live on 2026-12-01 against crates.io /
lib.rs / docs.rs / GitHub as cited; nothing is asserted from memory.

### 3.1 `rdkafka` — safe Rust wrapper over librdkafka (C)

| Fact | Value | Source (checked 2026-12-01) |
|---|---|---|
| Latest version | **0.39.0** (25 Jan 2026); 51 releases | lib.rs/crates/rdkafka |
| Downloads / adoption | ~1.9M/month; used in 351 crates (279 directly) | lib.rs/crates/rdkafka |
| Underlying C library | librdkafka **2.12.1** via `rdkafka-sys` 4.10.0+2.12.1 | lib.rs/crates/rdkafka-sys; krafka migration guide (rdkafka 0.39.0 builds rdkafka-sys 4.10.0 / librdkafka 2.12.1) |
| Licence | `rdkafka` crate: **MIT**; `rdkafka-sys`: **MIT**; librdkafka itself: **BSD-2-Clause** | lib.rs (both crates); librdkafka README via docs.rs |
| Async runtime | **Tokio NOT required.** "rust-rdkafka can be used without Tokio." Tokio integration is on by default but can be disabled with `default-features = false`; low-level `BaseProducer` / `ThreadedProducer` need no runtime. Other runtimes possible via an `AsyncRuntime` shim | lib.rs/crates/rdkafka ("Asynchronous runtimes") |
| SASL / TLS | librdkafka supports SSL and SASL (GSSAPI/Kerberos/SSPI, PLAIN, SCRAM, OAUTHBEARER). Enabled via `rdkafka-sys` features: `ssl` (system OpenSSL, or `ssl-vendored` for a statically linked bundled OpenSSL), `gssapi` (system libsasl2, or `gssapi-vendored`) | docs.rs rdkafka-sys (features list); librdkafka README; Confluent librdkafka configuration docs (`builtin.features` includes `ssl, sasl, sasl_plain, sasl_scram, sasl_oauthbearer`) |
| Build cost | Compiles librdkafka from source (bundled submodule) and statically links by default. Needs: GNU toolchain, GNU `make`, pthreads; `zlib` (default, `libz`); `cmake` optional (`cmake-build` feature, encouraged); `libssl-dev` / `libsasl2-dev` / `libzstd-dev` only if the matching features are enabled. `dynamic-linking` feature links a system librdkafka instead | lib.rs/crates/rdkafka ("Installation") |
| MSRV | 1.70.0 | lib.rs/crates/rdkafka |
| Producer fit | `BaseProducer` (caller polls delivery callbacks) and `ThreadedProducer` (dedicated polling thread) — the latter maps directly onto the engine's std-thread architecture with no async runtime | lib.rs/crates/rdkafka ("Client types") |
| Maturity | The de-facto Rust Kafka client; full producer/consumer/admin; EOS/idempotent + transactional producers; supports all Kafka versions since 0.8.x | lib.rs/crates/rdkafka |

**Against the requirements:** meets R1, R2, R3 (full SASL incl. SCRAM),
R4 (tokio optional — the only candidate that is both fully-featured
and tokio-free), R5 (optional dep), R8 (MIT/BSD-2-Clause), R9 (release
Jan 2026, actively maintained), R10 (producer errors are ordinary
`Result`s; the dispatcher keeps the outbox row pending). **Costs:**
R7 — a C dependency: a C toolchain + `make` at build time, a large
native build (librdkafka ~157K SLoC per lib.rs), and OpenSSL/libsasl2
system libraries unless the `-vendored` features are used. This is
the single substantive cost, and it is a build-time cost, not a
runtime cost: the default local build never compiles it (§7).

### 3.2 `rskafka` — pure Rust, minimal (InfluxData)

| Fact | Value | Source (checked 2026-12-01) |
|---|---|---|
| Latest version | **0.6.0** (20 Mar 2025); 7 releases total | lib.rs/crates/rskafka |
| Licence | **MIT/Apache-2.0** (dual) | docs.rs rskafka 0.3.0+ README ("Licensed under either of these: Apache-2.0 / MIT") |
| Async runtime | **Requires tokio.** "Async-First: Built on tokio for async operations" (DeepWiki summary of `Cargo.toml`); the client API is `async fn` throughout | DeepWiki influxdata/rskafka (Cargo.toml, README) |
| SASL / TLS | TLS via rustls (`transport-tls` feature). SASL: `SaslConfig` enum evidences **PLAIN only** (`SaslConfig::Plain { username, password }`, docs.rs 0.5.0). **No SCRAM variant was found in the material read** — treat SCRAM as unsupported until the 0.6.0 source is checked | docs.rs rskafka `SaslConfig`; docs.rs rskafka README (features list) |
| Maintenance | Last release Mar 2025 — ~20 months before this note. Its own README: "It was originally used by InfluxDB 3.0 but **no longer is**." Its primary user has dropped it | lib.rs/crates/rskafka; docs.rs rskafka 0.6.0 README |
| Scope | Explicitly minimal: "not a general-purpose Kafka implementation"; no offset tracking, consumer groups, transactions, buffering, linger timeouts. Producer exists and fits R1, but the crate is a write-ahead-log client, not a full client | docs.rs rskafka README |
| Build cost | Pure Rust; no C toolchain. Lightweight | (follows from pure-Rust; no native deps in its manifest as described) |

**Against the requirements:** fails R4 outright (tokio is mandatory —
adopting `rskafka` is adopting `tokio`, which Phase C declined and
which needs its own explicit approval). Fails R3 in part (SCRAM not
evidenced). Fails R9 in spirit (no release in ~20 months; primary
user gone). Meets R5, R7, R8. The pure-Rust build is genuinely
attractive, but the crate would force the project's biggest
architectural decision (an async runtime) as a side effect of a
transport choice, and it cannot do SCRAM. **Not recommended.**

### 3.3 `kafka-rust` (crate name `kafka`) — pure Rust, synchronous

| Fact | Value | Source (checked 2026-12-01) |
|---|---|---|
| Latest version | **0.10.0** (24 Sep 2023); 24 releases | lib.rs/crates/kafka |
| Downloads / adoption | ~58.7K/month; used in 33 crates | lib.rs/crates/kafka |
| Licence | **MIT/Apache-2.0** (dual) | lib.rs/crates/kafka |
| Async runtime | **None.** Synchronous/blocking API (`KafkaClient`, `Producer`). No async runtime of any kind — the best R4 fit of the three | kafka-rust README (API examples; no async surface) |
| SASL / TLS | TLS via rustls (default, recommended; `security-rustls` feature; OpenSSL backend deprecated, to be removed). SASL/PLAIN via `SecurityConfig::with_sasl_plain`. **No SCRAM support was found in the material read** — treat SCRAM as unsupported until the source is checked | kafka-rust README ("TLS Support"); DocSearch index of kafka-rust master ("provides SASL/PLAIN authentication") |
| Maintenance | Last crates.io release **Sep 2023 — over 3 years stale**. README states the project "is starting to be maintained by John Ward" (new home: github.com/kafka-rust) and is "bringing the project up to date" — but **no crates.io release since 0.10.0 was found in this pass**. Its README still claims Kafka compatibility "tested … from 0.8.2 to 3.1.0" and "not all features from Kafka 0.9 and newer are supported yet" | lib.rs/crates/kafka; kafka-rust README |
| Build cost | Pure Rust; no C toolchain. Lightweight | (follows from pure-Rust) |

**Against the requirements:** meets R4 (no runtime at all), R5, R7,
R8. Fails R3 in part (SCRAM not evidenced). Fails R9 badly (no
release in 3+ years; protocol coverage claims end at Kafka 3.1.0).
A synchronous producer is architecturally the simplest fit for the
engine, but betting the transport on an unmaintained crate whose
last release predates current broker versions is not defensible.
**Not recommended.**

## 4. Comparison matrix

| Criterion | `rdkafka` 0.39.0 | `rskafka` 0.6.0 | `kafka-rust` 0.10.0 |
|---|---|---|---|
| Latest release | Jan 2026 ✅ | Mar 2025 ⚠️ (~20 mo) | Sep 2023 ❌ (3+ yr) |
| Licence | MIT (+ BSD-2-Clause librdkafka) ✅ | MIT/Apache ✅ | MIT/Apache ✅ |
| Pure Rust (no C) | ❌ (librdkafka C) | ✅ | ✅ |
| Needs tokio | **No** (optional, disableable) ✅ | **Yes** ❌ | **No runtime at all** ✅ |
| TLS | ✅ (OpenSSL, `ssl`/`ssl-vendored`) | ✅ (rustls, `transport-tls`) | ✅ (rustls default) |
| SASL PLAIN | ✅ | ✅ | ✅ |
| SASL SCRAM | ✅ | ❌ (not evidenced) | ❌ (not evidenced) |
| SASL GSSAPI/OAUTHBEARER | ✅ | ❌ (not evidenced) | ❌ (not evidenced) |
| Producer fit (R1/R2) | ✅ (`ThreadedProducer`) | ✅ (minimal producer) | ✅ (sync producer) |
| Maturity / adoption | 1.9M dl/mo, 351 crates ✅ | 377K dl/mo* ✅/⚠️ | 58.7K dl/mo ⚠️ |
| Build cost (R7) | High (C build, cmake/make) ⚠️ | Low ✅ | Low ✅ |
| Feature-flaggable out (R5) | ✅ | ✅ | ✅ |

\* `rskafka` download figure is from lib.rs ("v0.6.0 377K"); treat
as approximate — the maintenance signal (no release in ~20 months,
primary user gone) matters more than the download count.

## 5. Newer pure-Rust options surfaced during verification (watch list, not evaluated in depth)

Two clients appeared in search results that post-date the S-10
framing. They are recorded here so the next evaluation does not
re-discover them, **not** recommended now:

- **`krafka` 0.28.0** (24 Oct 2026; lib.rs): pure-Rust, async-native
  Kafka client (producer, transactions, consumer groups, admin),
  protocol tracked against Apache Kafka 4.3, MIT/Apache. **Needs
  tokio** (`cargo add tokio --features full` in its own quickstart),
  pre-1.0 with breaking changes per minor release. Worth a look if
  the project ever adopts tokio — not before.
- **`kafrust` 0.2.8** (docs.rs; alpha): pure-Rust, Tokio-based,
  SASL PLAIN/SCRAM-SHA-256/SCRAM-SHA-512 + TLS via rustls, verified
  against Kafka 3.7.2 in its own smoke tests. **Alpha, needs tokio.**
  Interesting as the only pure-Rust option evidencing SCRAM, but
  alpha + tokio rules it out for Step 5.

Neither changes the §6 recommendation: both require tokio, which is
the decision the project has already declined once.

## 6. RECOMMENDATION — `rdkafka` 0.39.0 (proposed, NOT decided)

**Recommend `rdkafka` version `=0.39.0`, behind the `kafka` feature
flag, using `ThreadedProducer` on a dedicated std thread.**

Reasons, in order:

1. **It is the only candidate that meets R3 and R4 together.**
   Full SASL (PLAIN + SCRAM + GSSAPI + OAUTHBEARER) and TLS, with
   no async runtime required. The other pure-Rust options each fail
   one of the two: `rskafka` needs tokio, `kafka-rust` has no SCRAM
   and is unmaintained.
2. **It is maintained.** 0.39.0 (Jan 2026), 51 releases, ~1.9M
   downloads/month, 351 dependent crates. The transport will keep
   pace with broker versions and security fixes; the alternatives'
   last releases are ~20 months and 3+ years old.
3. **It fits the engine's architecture.** `ThreadedProducer` is a
   synchronous producer with its own polling thread — no async
   runtime, no dispatcher redesign, no tokio re-adoption debate.
   The dispatcher calls `publish` from its existing thread model
   (cf. Architecture §3.1 option (a), dedicated OS thread).
4. **Its cost is contained by the feature flag.** The C build
   (librdkafka compile, cmake/make, OpenSSL/libsasl2 unless
   vendored) is paid only by builds that enable `kafka`. The
   default build never sees it (§7), so the lightweight/offline-first
   mandate is untouched for every user who never configures Kafka.
5. **Licences are compatible.** MIT crate + BSD-2-Clause librdkafka
   sit inside the existing MIT/Apache/BSD family; no copyleft, no
   new licence class. (Final licence sign-off still belongs to the
   dependency audit at implementation time — see §9.)

**What would change this recommendation:** (a) the project adopts
tokio for other reasons — then `krafka`/`rskafka` deserve a fresh
evaluation; (b) `kafka-rust` ships a maintained release with SCRAM
and current broker coverage; (c) a security/licence issue in
librdkafka; (d) the build cost proves unacceptable on a target
platform — then `dynamic-linking` (system librdkafka) is the first
fallback, not a different crate.

## 7. Exact `Cargo.toml` addition (proposed — apply ONLY after approval)

```toml
# rust/Cargo.toml — PROPOSED, not applied. Do not add until OPEN-13 is approved.
# NOTE: the `kafka` feature flag already exists (Track A: `kafka = []`
# with no dependencies). Applying this snippet means editing that
# existing line to `kafka = ["dep:rdkafka"]` and adding the dependency
# below — not adding a second feature definition.

[features]
default = []
# Kafka producer (rdkafka) is opt-in: the default binary stays Kafka-free.
kafka = ["dep:rdkafka"]

[dependencies]
# Exact pin: re-verify the latest 0.39.x patch at implementation time;
# the pin is `=0.39.0` so a later 0.39.x does not slip in unreviewed.
# `default-features = false` drops the Tokio integration (Phase C declined tokio).
# `cmake-build` compiles librdkafka with CMake (encouraged by upstream);
# `ssl` + `gssapi` enable TLS and SASL incl. SCRAM (system OpenSSL / libsasl2).
# If the build host lacks those dev libraries, swap `ssl`/`gssapi` for
# `ssl-vendored`/`gssapi-vendored` — same API, statically linked bundled libs.
# Feature names per the rdkafka 0.39.0 / rdkafka-sys docs read 2026-12-01;
# confirm them against the 0.39.0 Cargo.toml before merging.
rdkafka = { version = "=0.39.0", default-features = false, features = ["cmake-build", "ssl", "gssapi", "libz", "zstd"], optional = true }
```

Notes on the shape:

- **Exact pin (`=0.39.0`)**, not a caret range: a Kafka client is
  security-sensitive transport code; patch bumps get reviewed, not
  auto-absorbed. (This matches the project's existing exact-pin
  practice for sensitive crates — cf. the `ort` 2.0.0-rc.15 pin
  recorded in S-15.)
- **`optional = true` + `kafka` feature:** `cargo build` (default)
  compiles no Kafka code at all; `cargo build --features kafka`
  enables the producer. The trait (§8) is implemented twice: once
  against `rdkafka` (feature on), once as `NoopProducer` (feature
  off or unconfigured).
- **No `tokio` anywhere in this addition.** If a future reader is
  tempted to add it for `FutureProducer`: that is a separate
  decision (Architecture §11 item 1) and needs its own approval.
- **`libz` / `zstd`:** compression support for the producer; both
  are ordinary `rdkafka-sys` features. If either proves
  troublesome at build time, dropping it is a safe narrowing —
  compression is an optimisation, not a correctness requirement.

## 8. Trait boundary (agreed interface for Track A)

**[VERIFIED 2026-12-01]** The trait exists in-tree:
`rust/src/kafka.rs` (Track A, uncommitted at the time of this note).
The signature below is quoted from that file, not proposed — if
Track A changes it, this section follows the code.

```rust
// rust/src/kafka.rs (Track A) — the Kafka producer contract.
pub trait KafkaProducer {
    /// `payload` is the already-serialised envelope JSON; `key` is the
    /// partition key (aggregate ID — per-aggregate order within a
    /// partition, Catalogue §11). Implementations must never log or
    /// return secret material; payloads are already redacted at
    /// emission time.
    fn publish(&self, topic: &str, key: &str, payload: &str) -> Result<(), KafkaError>;
    fn health(&self) -> KafkaHealth;
}

/// Terminal vs. retryable matters to the dispatcher: `NotConfigured`
/// and `Unsupported` are terminal (no retry storm); network / broker
/// errors are retryable.
pub enum KafkaError {
    NotConfigured,            // No broker is configured.
    NoClient,                 // Broker configured, no client crate compiled in.
    Unavailable(String),      // Broker unreachable / transiently rejected.
    Unsupported(String),      // Topic or payload not supported by this producer.
}

/// `Connected` is unreachable in this phase (no client crate); it
/// exists so a future real producer can report it honestly.
pub enum KafkaHealth {
    NotConfigured,            // as_str(): "not-configured"
    ConfiguredNoClient,       // as_str(): "configured-no-client"
    Connected,                // as_str(): "connected"
    Degraded,                 // as_str(): "degraded"
    Unavailable,              // as_str(): "unavailable"
}
```

**Until approval — `NoopProducer` (what ships today):**

- The engine compiles and runs with `NoopProducer` as the only
  implementation. `publish` fails closed with
  `Err(KafkaError::NoClient)` — it never pretends to publish — and
  the dispatcher treats that error as a delivery failure (retryable
  up to the DLQ bound), never as a success.
- `health()` returns `KafkaHealth::ConfiguredNoClient`
  (`"configured-no-client"`). The status method
  (`events.kafka.status`, per the `kafka.rs` module docs) reports
  `configured-no-client` when a broker is configured but no client
  exists, and `not-configured` when no broker is configured — never
  `connected`, and never `unavailable` in a way that alarms a
  local-only user (Architecture §3.2). A local-only user sees no
  Kafka alarm, no Kafka error, and no Kafka code in their binary.
- Approval of the crate (§9) does not by itself configure a broker:
  after approval, the producer still reports `not-configured` until
  an operator supplies a broker connection profile (bootstrap
  servers, security protocol, credentials via the secret store —
  never in config files or events). Configuration is a separate,
  later step; this note does not define the connection profile.
- The `kafka` Cargo feature flag **already exists** in
  `rust/Cargo.toml` (Track A: `kafka = []`) with **no dependencies
  behind it**. The §7 addition fills that flag with the `rdkafka`
  dependency once approved — it does not create the flag.
- **Topic mapping** is also already in-tree (`topic_for` in
  `kafka.rs`, per Catalogue §11) — but see the reconciliation note
  in the Consumer Contract §10: it maps `itsm.sync.*` to the
  integrations topic (not a separate sync topic) and assigns no
  topic to `itsm.notification.*`. The mapping and the catalogue
  must be reconciled before the producer ships; the trait itself is
  unaffected.

### 8.1 What the trait deliberately does NOT include

- No consumer API (R1 — Step 5 is producer-only).
- No topic administration (topics are created by the operator /
  broker ACLs, not by the engine at runtime).
- No schema-registry client (Architecture §11 item 3 is unresolved;
  the envelope carries `schema_id` and the local schema store is
  the fallback — that decision is not this note's to make).
- No credentials in the trait: broker secrets travel through the
  existing secret store (`secret:reference:*`), never as trait
  arguments, never in logs, never in events (Architecture §2.6).

### 8.2 Broker pick (self-hosted vs. managed) — deferred

Per the S-10 decision update: **deferred to first connect**. Molecule
is agnostic and supports both via a broker connection profile. This
note makes no broker recommendation, because the crate choice does
not depend on it: `rdkafka` speaks the Kafka protocol to any
conformant broker (self-hosted, Confluent Cloud, MSK, Redpanda —
no broker-specific code is involved). The first-connect decision
will need: bootstrap servers, TLS/SASL mechanism, ACLs per
Catalogue §11 (producer write-only on `molecule.*`), and topic
creation/retention per Catalogue §11 (30/90 days proposed, unresolved
— Catalogue §13 item 4).

## 9. Open items

- **OPEN-13 — Kafka client crate pick (this note's recommendation).**
  **RECOMMENDATION (not a decision):** adopt `rdkafka =0.39.0`
  behind the `kafka` feature flag, per §§6–7. Needs the user's
  explicit approval under the "no dependency without user approval"
  policy (Dependency & Licence Audit doc). Until approved: no
  `Cargo.toml` change, no `cargo add`, no lockfile change, no
  build. **Also needs at approval time:** (a) re-verify 0.39.0 is
  still current and no security advisory affects it or librdkafka
  2.12.1; (b) confirm the §7 feature names against the 0.39.0
  `Cargo.toml`; (c) confirm the build prerequisites (cmake/make/
  OpenSSL/libsasl2 or the `-vendored` swap) on the project's
  build hosts; (d) licence sign-off in the dependency audit.
- **OPEN-14 — `rskafka` SCRAM status.** No SCRAM variant was found
  in the material read (docs.rs 0.5.0 `SaslConfig` shows PLAIN
  only). If a future evaluation revisits `rskafka`, check the
  0.6.0 source directly rather than re-asserting from this note.
- **OPEN-15 — `kafka-rust` revival.** If the new maintainer ships a
  current crates.io release with SCRAM and modern broker coverage,
  the §6 recommendation should be re-opened — a synchronous
  pure-Rust producer would be the simplest architectural fit. No
  such release existed at the time of this note.
- **OPEN-16 — `krafka` / `kafrust` re-evaluation trigger.** Both
  need tokio today. If the project ever adopts an async runtime
  for other reasons, re-evaluate the pure-Rust clients before
  defaulting to `rdkafka` for new work.

## 10. What was NOT verified in this pass

- The exact default-feature set of `rdkafka` 0.39.0 (which features
  are on by default vs. opt-in) — the §7 snippet uses
  `default-features = false` plus an explicit list, so the default
  set does not affect the proposal, but the feature *names* should
  still be confirmed against the 0.39.0 `Cargo.toml` at
  implementation time.
- `rskafka` 0.6.0's `SaslConfig` (the docs.rs page read was 0.5.0;
  0.6.0 may have added mechanisms — the note assumes it did not,
  and OPEN-14 records the check).
- `kafka-rust` master-branch state (only the crates.io release and
  README were read; unreleased master may be newer — but an
  unreleased master is not a dependency Molecule can pin).
- Build-time behaviour of `rdkafka` on the project's actual build
  hosts (Windows/macOS cross-builds were not attempted; the
  evaluation is documentary, not a build test).

## 11. Sources (all checked 2026-12-01)

- lib.rs — `rdkafka` (v0.39.0, 25 Jan 2026; MIT; ~1.9M dl/mo;
  MSRV 1.70.0; "can be used without Tokio"; `ThreadedProducer`;
  build prerequisites): <https://lib.rs/crates/rdkafka>
- lib.rs — `rdkafka-sys` (4.10.0+2.12.1, 25 Jan 2026; MIT;
  `ssl`/`gssapi`/`ssl-vendored`/`gssapi-vendored`/`cmake-build`/
  `dynamic-linking` features): <https://lib.rs/crates/rdkafka-sys/>
- docs.rs — `rdkafka-sys` 2.1.0 source (feature list; librdkafka
  README: BSD-2-Clause; "SSL … SASL (GSSAPI/Kerberos/SSPI, PLAIN,
  SCRAM, OAUTHBEARER)"): <https://docs.rs/crate/rdkafka-sys/2.1.0+1.5.0/source/src/lib.rs>
- Confluent librdkafka configuration docs (`builtin.features`:
  `gzip, snappy, ssl, sasl, regex, lz4, sasl_gssapi, sasl_plain,
  sasl_scram, plugins, zstd, sasl_oauthbearer, http, oidc`):
  <https://docs.confluent.io/platform/7.7/clients/librdkafka/html/md_CONFIGURATION.html>
- lib.rs — `rskafka` (v0.6.0, 20 Mar 2025; 7 releases):
  <https://lib.rs/crates/rskafka>
- docs.rs — `rskafka` 0.6.0 README ("originally used by InfluxDB
  3.0 but no longer is"; no consumer groups/transactions;
  `transport-tls` via rustls): <https://docs.rs/crate/rskafka/latest>
- docs.rs — `rskafka::client::SaslConfig` 0.5.0 (PLAIN only):
  <https://docs.rs/rskafka/0.5.0/rskafka/client/enum.SaslConfig.html>
- DeepWiki — influxdata/rskafka ("Async-First: Built on tokio"):
  <https://deepwiki.com/influxdata/rskafka>
- lib.rs — `kafka` / kafka-rust (v0.10.0, 24 Sep 2023; MIT/Apache;
  ~58.7K dl/mo): <https://lib.rs/crates/kafka>
- kafka-rust README, master (new maintainer John Ward; rustls
  default TLS; SASL/PLAIN; tested Kafka 0.8.2–3.1.0):
  <https://raw.githubusercontent.com/kafka-rust/kafka-rust/master/README.md>
- lib.rs — `krafka` (v0.28.0, 24 Oct 2026; pure Rust on Tokio;
  Kafka 4.3): <https://lib.rs/crates/krafka>
- docs.rs — `kafrust` 0.2.8 (alpha; Tokio; SASL PLAIN/SCRAM-SHA-256/
  SCRAM-SHA-512; rustls TLS; Kafka 3.7.2 smoke):
  <https://docs.rs/crate/kafrust/0.2.8>
- In-repo: `MOLECULE_ITSM_OPEN_DECISIONS.md` (S-10, D-09, Kafka
  mandate update), `MOLECULE_ITSM_EVENT_DRIVEN_ARCHITECTURE.md`
  (§§2, 5, 6, 11), `MOLECULE_ITSM_EVENT_CATALOGUE.md` (§11),
  `MOLECULE_ITSM_DEPENDENCY_AND_LICENCE_AUDIT.md` (approved-crate
  policy), `rust/Cargo.toml` (verified: no Kafka dependency today).
