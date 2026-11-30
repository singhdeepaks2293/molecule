# Molecule Phase C — Crate Review (C0)

Date: 2026-12-01. Toolchain: rustc/cargo 1.100.0 stable. All versions below are
the versions actually resolved by Cargo on 2026-12-01 (see `rust/Cargo.lock`)
and all licences were verified with `cargo metadata` on that date.
Review method: a probe crate fetched each candidate from crates.io; licences
below are the `license` field from that metadata. No crate was adopted on the
basis of a README claim alone.

Principles applied: smallest justified set; reuse a maintained crate for every
security-sensitive primitive (never implement crypto from scratch); no
Postgres / Redis / Keycloak / Vault Server / Temporal / Docker; everything
must fit a local-first Electron sidecar (small binary, no daemon, no network
listener, offline operation).

## Adopted crates

| Crate | Resolved | Licence (verified) | What it does here |
|---|---|---|---|
| argon2 | 0.6.0 | MIT OR Apache-2.0 | Argon2id password + recovery-code hashing |
| totp-lite | 2.0.1 | MIT | TOTP (RFC 6238, SHA-1, 6 digits, 30 s) generate/verify |
| rusqlite | 0.43.0 | MIT | SQLite access (`bundled` feature: builds its own libsqlite3, no system SQLite needed) |
| serde | 1.0.229 | MIT OR Apache-2.0 | Serialisation derives for JSON-RPC / DB rows |
| serde_json | 1.0.154 | MIT OR Apache-2.0 | NDJSON parsing / serialisation |
| keyring | 4.2.0 | MIT OR Apache-2.0 | OS credential store for the data-encryption key |
| aes-gcm | 0.10.3 | Apache-2.0 OR MIT | AES-256-GCM encryption of secret values |
| rand | 0.10.4 | MIT OR Apache-2.0 | CSPRNG: session tokens, recovery codes, nonces, DEK |
| sha2 | 0.11.3 | MIT OR Apache-2.0 | SHA-256: session-token hashes, audit hash chain |
| uuid | 1.29.3 | Apache-2.0 OR MIT | v4 UUIDs for row / session / instance ids |
| chrono | 0.4.45 | MIT OR Apache-2.0 | UTC timestamps, lockout / session expiry arithmetic |
| thiserror | 2.0.21 | MIT OR Apache-2.0 | Typed engine error enum |
| tracing | 0.1.44 | MIT | Structured logging (stderr only — stdout is NDJSON) |
| tracing-subscriber | 0.3.23 | MIT | Logging subscriber, `env-filter` |
| base32 | 0.5.1 | MIT OR Apache-2.0 | Base32 encoding of TOTP secrets (authenticator enrolment) |
| zeroize | 1.9.2 | Apache-2.0 OR MIT | Zeroing the in-memory data-encryption key on drop |
| data-encoding | 2.11.1 | MIT | Hex/base64 encoding of hashes, nonces, ciphertext blobs |

### Per-crate notes

- **argon2 0.6.0** (RustCrypto/password-hashes, actively maintained).
  OWASP Argon2id parameters m=19 MiB, t=2, p=1, as the contract requires.
  PHC string format stores salt+params with the hash, so verification needs
  no separate salt column. Footprint: small, pure Rust + `blake2`. Security:
  memory-hard; the engine additionally does a dummy verify against a fixed
  dummy hash for unknown usernames so a wrong-user login costs the same as
  a wrong-password login. Verdict: **adopt**.
- **totp-lite 2.0.1** (fosskers/totp-lite, MIT, small single-purpose crate,
  stable API). Implements RFC 6238 with configurable algorithm/digits/skew/
  step; the engine uses SHA-1, 6 digits, 30 s, skew ±1 step. It does not do
  secret provisioning, QR codes or recovery codes — those are engine code
  on top (base32 secret, Argon2-hashed recovery codes). No maintained
  alternative offers more for this use; `oath`/`libreauth` are older and no
  better maintained. Verdict: **adopt**.
- **rusqlite 0.43.0** (rusqlite/rusqlite, actively maintained). Synchronous
  API matches the engine's single-threaded stdio loop; `bundled` avoids a
  system libsqlite3 dependency on the user's Fedora host. Prepared
  statements only; WAL mode; single file `molecule.db`. Verdict: **adopt**.
- **serde 1.0.229 + serde_json 1.0.154** (serde-rs, the standard). All
  JSON-RPC and DB-row (de)serialisation. Verdict: **adopt**.
- **keyring 4.2.0** (open-source-cooperative/keyring-rs, actively
  maintained; v4 uses platform stores: Secret Service on Linux via
  `secret-service`/`zbus`, Keychain on macOS, Credential Manager on
  Windows). Holds only the 32-byte data-encryption key, never secret
  values. **Sandbox finding: this Linux host has no libsecret/dbus secret
  service** (`pkg-config libsecret-1` not found, no `secret-tool`), so the
  keyring backend errors here and the engine falls back, exactly as the
  contract requires, to a key file under the data dir with `0600`
  permissions and health reporting secret storage as `degraded` (never
  `running` while the fallback is in use). The fallback is honest and
  documented, not a silent downgrade. Verdict: **adopt, with fallback**.
- **aes-gcm 0.10.3** (RustCrypto/AEADs, actively maintained). AES-256-GCM,
  random 96-bit nonce per value, nonce prepended to the stored blob.
  Used for secret values and TOTP secrets at rest. Verdict: **adopt**.
- **rand 0.10.4** (rust-random, actively maintained). `OsRng`-backed
  `rand::rng()` for tokens, codes, nonces, DEK generation. Verdict: **adopt**.
- **sha2 0.11.3** (RustCrypto/hashes, actively maintained). SHA-256 for
  session-token hashes (only the hash is stored) and the audit hash chain
  (`SHA-256(prev_hash || canonical_row)`). Verdict: **adopt**.
- **uuid 1.29.3** (uuid-rs, actively maintained). v4 ids only; no v1/v5
  (no MAC/time leakage). Verdict: **adopt**.
- **chrono 0.4.45** (chronotope/chrono, actively maintained). UTC
  timestamps (`DateTime<Utc>`, RFC 3339) and expiry arithmetic. The
  `clock` feature only; no `oldtime`/`serde` extras beyond what is needed.
  Verdict: **adopt**.
- **thiserror 2.0.21** (dtolnay, actively maintained). One `EngineError`
  enum; error strings surfaced to the renderer are user-safe (no secrets,
  tokens, or stack traces). Verdict: **adopt**.
- **tracing 0.1.44 + tracing-subscriber 0.3.23** (tokio-rs, actively
  maintained). Structured logs to **stderr only** — stdout is the NDJSON
  channel and must never carry log lines. Logs carry method names and ids,
  never passwords, tokens, TOTP codes, recovery codes, or secret values.
  Verdict: **adopt**.
- **base32 0.5.1** (andreasots/base32, MIT OR Apache-2.0, tiny, stable,
  unchanged for years because the encoding is finished). RFC 4648 base32
  for TOTP secrets shown at enrolment. Verdict: **adopt**.
- **zeroize 1.9.2** (RustCrypto/utils). The DEK is held in a `Zeroizing`
  wrapper and wiped on drop / process exit path. Verdict: **adopt**.
- **data-encoding 2.11.1** (ia0, MIT). Hex and base64 encodings for hashes,
  nonces and ciphertext blobs stored in SQLite TEXT columns. Verdict: **adopt**.
- **libc 0.2** (rust-lang/libc, MIT OR Apache-2.0 — already a transitive
  dependency of the tree). Used for exactly two syscalls: `poll(2)` on stdin
  so the engine notices SIGTERM promptly, and `signal(2)` to install a
  handler that sets a shutdown flag (the engine then exits 0 after
  flushing stdout). No other libc API is used. Verdict: **adopt**.

## Evaluated, NOT adopted

- **jsonwebtoken 12.0.0** (MIT, Keats/jsonwebtoken — verified via probe
  crate metadata). **Not adopted, per the frozen contract**: there is no
  distributed verifier in a local IPC design, and opaque 256-bit session
  tokens stored hashed in the engine DB are simpler and instantly
  revocable. No JWT is issued, accepted, or verified anywhere in the engine.
- **tokio 1.54.1** (MIT, tokio-rs — verified via probe crate metadata).
  **Not adopted.** The engine is a single-threaded, blocking stdio loop
  (one JSON-RPC request per line, one response per line); an async runtime
  would add a large dependency tree (tokio + mio + socket2 + …) for no
  concurrency the design needs. If a future phase adds a network listener
  or concurrent device work, revisit. The `tracing` crate adopted above
  does not require tokio.
- **TACACS+/RADIUS protocol crates.** Searched crates.io for maintained
  Rust TACACS+ and RADIUS server crates: none suitable was found (only
  unmaintained experiments / client-only stubs). **Not adopted** — and no
  protocol server is implemented from scratch in this phase, per the
  contract. Phase C implements config + client registry + server groups +
  health + accounting records only; health reports the protocol server as
  `not-implemented`.
- **sqlx / diesel.** Evaluated against rusqlite: both pull a larger tree
  (sqlx wants async + a connection pool; diesel wants a schema DSL) for a
  single-file local DB with a handful of tables. rusqlite's prepared
  statements are sufficient. **Not adopted.**
- **ring / rustls.** No TLS is needed: transport is local stdio spawned by
  Electron, not a network socket. **Not adopted.**
- **argon2's `password-hash` re-export, `hmac`, `sha1`.** Present only as
  transitive dependencies (of argon2 / totp-lite); not direct dependencies.
- **Postgres / Redis / Keycloak / Vault Server / Temporal / Docker.**
  Explicitly out of scope for this phase (contract + user restriction).
  **Not adopted, not present.**

## Final crate list (for user approval)

Direct dependencies, exactly as in `rust/Cargo.toml` (caret ranges;
resolved versions pinned by `rust/Cargo.lock`): argon2 0.6, totp-lite 2.0,
rusqlite 0.43 (bundled), serde 1.0 (derive), serde_json 1.0, keyring 4.2,
aes-gcm 0.10, rand 0.10, sha2 0.11, uuid 1.18 (v4), chrono 0.4 (clock),
thiserror 2.0, tracing 0.1, tracing-subscriber 0.3 (fmt, env-filter),
base32 0.5, zeroize 1.8, data-encoding 2.9, libc 0.2.

Resolved on 2026-12-01: argon2 0.6.0, totp-lite 2.0.1, rusqlite 0.43.0,
serde 1.0.229, serde_json 1.0.154, keyring 4.2.0, aes-gcm 0.10.3,
rand 0.10.4, sha2 0.11.3, uuid 1.29.3, chrono 0.4.45, thiserror 2.0.21,
tracing 0.1.44, tracing-subscriber 0.3.23, base32 0.5.1, zeroize 1.9.2,
data-encoding 2.11.1.

All licences are permissive (MIT and/or Apache-2.0, plus `subtle`
BSD-3-Clause and `foldhash` Zlib as transitive dependencies). No
copyleft, no proprietary, no network-service dependency. Footprint:
release binary is a single static-ish executable (see
`rust/ENGINE_READY.md` for the measured size); the dependency tree is
dominated by the keyring Linux backend (`zbus`) and the bundled SQLite
build, both justified above.
