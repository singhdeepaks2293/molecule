# Molecule updater sidecar (#35 Phase 2, plan D1–D6)

Node stdlib only, no dependencies. Entry: `sidecar.mjs`.
Tests: `node --test 'tests/*.test.mjs'` (from this directory).

## Layout

| File | Role |
|---|---|
| `sidecar.mjs` | Entry, startup reconciliation, internal HTTP endpoints |
| `lib/canonical.mjs` | Canonical JSON, SHA-256, fsync/atomic-write helpers, strict object parsing |
| `lib/journal.mjs` | Append-only hash-chained journal, intent/outcome, dangling-intent detection |
| `lib/attestation.mjs` | Attestation v1 exact fields/sign/verify, two-phase gate set/clear, gate reconciliation incl. v1.0 durable-outcome rule |
| `lib/keybundle.mjs` | Ed25519 + snapshot keys, scrypt/AES-GCM key bundle (exact v1 params), generated passphrase, snapshot encryption |
| `lib/envfile.mjs` | `.env` managed-key CAS protocol (D3) |
| `lib/docker.mjs` | Docker socket HTTP API client; helper one-off audit (exact helper ID, network none, RO rootfs, cap_drop ALL, no socket/keys/journal/control mounts) |
| `lib/compose.mjs` | Pinned Compose argv driver, encrypted definition snapshot, drift check, candidate build via bundled docker CLI |
| `lib/provenance.mjs` | Fresh clone from hard-coded canonical URL; test override env refused when `MOLECULE_PRODUCTION=1` |
| `lib/engine-rpc.mjs` | Internal Unix-socket RPC, signed maintenance envelope, per-operation persisted sequence |
| `peercred.py` | SO_PEERCRED verification helper (Node stdlib has none): sidecar spawns it per RPC; it connects, requires peer UID == expected engine UID, forwards one JSON line |
| `lib/approval.mjs` | Sidecar-witnessed approval: `auth.me` (nonce-bound) + verifying-state check, signed journal record, 30 min, single-use |
| `lib/retention.mjs` | Alias table, retention tags/deadlines, external-deletion consequences, deadline-only pruning |
| `lib/reconcile.mjs` | D6 reconciliation transition table + recovery-by-stage (pure decisions) |
| `lib/backup.mjs` | Sidecar's own sqlite3 verification (integrity + FK + hash) |
| `lib/orchestrator.mjs` | Full D4 sequence, journal intent/outcome around every external action |
| `lib/adoption.mjs` | Adoption/rotation/bundle-recovery/key-replacement primitives for the D10 flow |
| `restore.mjs` | Atomic DB restore, run inside the trusted helper one-off |
| `lib/config.mjs` | Environment configuration (mounts per D1) |

## Interfaces other components must match

**Control volume** (sidecar RW, app RO): `adoption-marker.json`,
`update-gate.json`, `startup-attestation.json`,
`update-public-key.hex` (raw 32-byte Ed25519 public key, lowercase
hex + newline; fingerprint = SHA-256 of raw key).

**Journal volume** (sidecar only): `journal.jsonl` (hash chain,
`molecule-journal-v1`), `adoption.json`, `rpc-sequences.json`,
`compose-snapshot-<operationId>.json` (encrypted envelope).

**Keys volume** (sidecar only): `ed25519-private.pem` (0600),
`snapshot-key.hex` (0600).

**Engine internal RPC** (Unix socket, JSON lines
`{id, method, params}` → `{id, result|error}`): allowlist
`auth.me` (params `{sessionId, nonce}`, response must echo `nonce`),
`app.ping`, `update.*` with `params.maintenanceAuth =
{alg:"ed25519", operationId, method, sequence, expectedState,
expiresAt, payloadHash, signature}`; `payloadHash` = SHA-256 of
canonical JSON of params excluding `maintenanceAuth`; signature
covers `method\noperationId\nsequence\nexpectedState\nexpiresAt\npayloadHash`;
expiry ≤ 120 s; sequence monotonic per operation.
`update.reconstruct` is the one signed reconstruction RPC (engine
owns the single transaction; params `{operationId, journalRangeHash,
restoredBackupHash, records}`).

**Helper image** (pinned by exact ID, `MOLECULE_HELPER_IMAGE_ID`):
contains `/usr/local/bin/molecule-engine` with CLI modes
`--backup-db <src> <dst>`, `--db-schema-version <path>` (prints JSON
`{schemaVersion}`), `--rollback-decision --candidate-schema N --max-rollback-schema N
--candidate-accepted-writes BOOL --migration-failed BOOL
--verified-backup-available BOOL [--rule-version N]` (prints JSON
`{decision, ruleVersion}`), `--db-operation-evidence <path>`
(helper-readonly DB evidence), plus
`node`, `sqlite3`, and this repo's `restore.mjs` at
`/opt/updater/restore.mjs`. Sidecar image additionally bundles
`python3` (peercred), `sqlite3`, `git`, and the pinned Compose CLI
(includes docker CLI; candidate build is argv `docker build`).

**Internal HTTP** (internal network only, no published port):
`POST /approval {operationId, candidateCommit, sessionToken}`,
`POST /run {operationId}` (202, idempotent; 409 terminal),
`POST /selfswap {operationId, candidateCommit, sessionToken}` (#80:
one GUI Update pulls ff-only, rebuilds the updater with fail-closed
CLI checksums persisted to `.env`, journals intent with exact
image/container IDs, and spawns a detached helper that swaps the
updater container idempotently — health-gated on candidate image
identity + journal, rollback to the previous container/config on
failure, ambiguous state stops at operator-recovery with nothing
deleted and no prune; phase log in `/status` survives refresh;
bounded exact-ID dangling-image prune after promotion),
`GET /status`, `POST /operator/reconcile-terminal-gate
{acknowledge, operationId?, sessionToken?}` (evidence-bound:
terminalize crash-interrupted/execute-failed, finalize healthy
candidate, or terminal-gate reconcile), `POST
/operator/bootstrap-promoted {acknowledge, operationId?,
candidateCommit?, sessionToken?, reattestOnly?}`, `POST
/operator/reconcile-clear {acknowledge, operationId}` (guarded
alias delegating to reconcile-terminal-gate), `POST
/operator/acknowledge-breach {acknowledge, imageId}`, `POST
/operator/adopt`, `POST /operator/rotate-keys`, `POST
/operator/recover-bundle {bundleText, passphrase}`. The GUI
reaches reconcile/bootstrap via web-server `app.operatorRecover`
(update:admin verified, explicit acknowledgement).

**Key bundle** v1: JSON envelope, scrypt N=32768 r=8 p=1 keyLen=32
(exact; deviation refuses before KDF work), 16-byte salt,
AES-256-GCM 12-byte nonce, AAD = canonical header, 64 KiB cap.
Standalone decrypt: derive with those parameters, AAD is canonical
JSON (sorted keys, no whitespace) of the header fields
(format/version/kdf/salt/nonce/fingerprints/createdAt).

**Candidate schema expectation** (`candidateSchemaFailure`):
manifest `schemaExpectation` is `bump` (schema must advance past
the floor = max(backup schema, `maxRollbackSchema`)), `unchanged`
(must stay at floor), `data-only` (migrations-component change
declared to carry no schema bump; must stay at floor), or
`unknown`. Legacy manifests without the field are inferred: a
`migrations` component with no exact `targetSchemaVersion` must
advance (unchanged = failed migration, never promoted; only a
declared `data-only` policy or an exact target at the floor
excuses it), while conservative `migrationRequired` without a
migrations component (Unknown paths) may promote equal or bumped.
Unknown floor fails closed; conflicting
`targetSchemaVersion`/`schemaVersion` is rejected.

## Honest gaps / not yet proven

- No live Docker daemon was available in the build sandbox: Docker
  API, Compose lifecycle, build, and helper one-offs are covered by
  fakes + spec audit, not a real daemon. First live run is the
  operator-present adoption + supervised update (plan sequencing).
- `dbOperationEvidence` comes from signed `update.status`, falling
  back to the helper `--db-operation-evidence` read while the app is
  stopped; if neither is obtainable, attestation issuance fails
  closed into recovery rather than attesting unverified state.
- Stage ordering: plan D4 names `preflight` before `building`; the
  current engine state order is `verifying → building → preflight`.
  The orchestrator tolerates either order for those two stages only
  (journaled observation), strict elsewhere.
- File-level (`molecule.db` + `-wal`) backup mounts and the
  quiesced-copy WAL fallback (D4 step 7) are not implemented; the
  helper mounts the data volume RO and relies on the Backup API.
- Journal checkpointing/compaction is out of scope for v1 (plan);
  size/verification time are surfaced with a warning threshold.
