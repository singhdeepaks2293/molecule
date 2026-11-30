# Phase C — Engine ↔ Electron contract (frozen for the Phase C build)

This document is the shared contract between the Rust engine agent (owns
`rust/`) and the Electron integration agent (owns `src/`). Neither agent
may change this contract unilaterally; changes need the coordinator.

## Transport

- Engine binary: `molecule-engine`, a Rust binary built with
  `cargo build --release` from `rust/`. Electron copies it to
  `dist/engine/molecule-engine` at build time (Electron agent owns the
  copy step in `package.json` scripts); in dev it may run from
  `rust/target/release/molecule-engine`.
- Electron main process spawns the engine as a sidecar child process with
  `MOLECULE_DATA_DIR=<app userData path>` in its environment and speaks
  to it over **stdio, one JSON-RPC 2.0 request per line (NDJSON)**.
  Responses are one JSON object per line, matched by `id`.
- Engine must start within 5 s, answer `app.ping`, and shut down cleanly
  on stdin EOF / SIGTERM. If the engine exits unexpectedly, main reports
  `AUTH_SERVICE_UNAVAILABLE` and offers a restart; it never fakes a
  successful auth.
- All engine requests/responses carry `apiVersion: "1"` inside the
  `ApiResult` envelope defined in `src/shared/ipc.ts`. Do not break the
  existing v1 renderer contract; extend it only additively.

## Auth model (decisions)

- **No JWT for local IPC.** `jsonwebtoken` was evaluated (C0) and is NOT
  adopted: there is no distributed verifier, and opaque session tokens
  stored hashed in the engine DB are simpler and instantly revocable.
  Sessions are opaque 256-bit random tokens; only a SHA-256 hash is
  stored. Access sessions: 8 h absolute lifetime, 30 min idle timeout
  (configurable via auth policy). Revocation on logout, password change,
  role change, and explicit revoke.
- **Login flow (fixes the Phase A/B MFA gap):**
  `auth.login` → on success returns `{ pendingSessionId, mfaRequired,
  username, displayName, roles, permissions }` when MFA is required, or
  `{ sessionId, ... }` when it is not. `auth.mfaChallenge` takes the
  `pendingSessionId` (never `""`) and returns the completed session.
  The renderer keeps the session id in memory only.
- **Permissions (granular, engine-enforced):** `aaa.intent:read`,
  `aaa.intent:write`, `aaa.apply:request`, `change:approve`,
  `device:backup:read`, `audit:read`, `user:admin`, `role:admin`,
  `secret:reference:read`, `secret:reference:manage`,
  `session:revoke`, `policy:admin`, `service:admin`.
  Roles: Admin (all), Network Engineer/Operator (intent read/write,
  apply:request, backup:read; no user/role admin, no self-approval),
  Read-Only (read-only permissions), Approver (change:approve, read;
  **cannot approve own requests** — engine enforces, not the UI).
- **Passwords:** Argon2id (OWASP params, m=19 MiB, t=2, p=1). No default
  admin, no hardcoded credentials. First admin is created only via
  `auth.setupFirstAdmin`, once, when the DB has no users.
- **Lockout:** 5 failed logins → 15 min lockout (configurable). Failed
  attempts are counted per account and audited. No account-enumeration
  leak: unknown username returns the same generic error as a wrong
  password (after a dummy Argon2 verify to keep timing similar).
- **MFA:** TOTP (RFC 6238, 6 digits, 30 s, SHA-1) + single-use recovery
  codes (10 codes, hashed like passwords, shown once at creation /
  regeneration, never again). Admins and Approvers must have MFA per
  default policy.
- **Audit:** append-only SQLite table, hash-chained (each row stores
  `SHA-256(prev_hash || canonical_row)`), no secrets in any record.
  Audit integrity verifiable via `audit.verifyChain`.
- **Secrets:** values encrypted with AES-256-GCM (`aes-gcm` crate).
  Data-encryption key is stored in the OS credential store via the
  `keyring` crate where supported. **This Linux sandbox has no
  libsecret/dbus keyring**, so the engine MUST implement an honestly
  documented fallback: a key file under the data dir with `0600`
  permissions, and health must report secret storage as `degraded`
  with that detail (never `running` when the fallback is in use).
  Secret values are never returned by any method except recovery codes
  at creation, and never appear in logs.
- **Storage:** single SQLite file `molecule.db` in `MOLECULE_DATA_DIR`,
  WAL mode, prepared statements only, file `0600`, directory `0700`.

## JSON-RPC methods (v1)

Existing methods keep their names and shapes (`app.getStatus`,
`auth.login`, `auth.mfaChallenge`, `auth.setupFirstAdmin`, `auth.logout`,
`users.list`, `sessions.list`, `health.list`, `audit.list`).
Additive extensions (all take `{ sessionId, ... }` unless noted):

- `auth.changePassword`, `auth.setupMfa`, `auth.verifyMfaSetup`,
  `auth.regenerateRecoveryCodes`
- `users.create`, `users.update`, `users.suspend`, `users.reactivate`,
  `users.revokeSessions` (all `user:admin`)
- `roles.list`, `roles.create`, `roles.update`, `roles.delete`
  (built-in roles cannot be deleted — engine enforces)
- `sessions.revoke`, `sessions.revokeAll` (`session:revoke`)
- `audit.list` (filters: actor, action, from, to), `audit.verifyChain`
- `policies.getAuth`, `policies.setAuth` (password/lockout/MFA/session
  policy; `policy:admin`)
- `aaa.policies.list`, `aaa.policies.create`, `aaa.policies.update`
  (vendor-neutral intent policies; no vendor renderers in this phase)
- `aaa.approvals.list`, `aaa.approvals.request`,
  `aaa.approvals.approve`, `aaa.approvals.reject`
  (approve/reject require a reason; self-approval refused by engine)
- `aaa.tacacs.getConfig`, `aaa.tacacs.setConfig`,
  `aaa.tacacs.listClients`, `aaa.tacacs.addClient`,
  `aaa.tacacs.updateClient`, `aaa.tacacs.disableClient`,
  `aaa.tacacs.rotateClientSecret`, `aaa.tacacs.listAccounting`
- `aaa.radius.getConfig`, `aaa.radius.setConfig`,
  `aaa.radius.listClients`, `aaa.radius.addClient`,
  `aaa.radius.updateClient`, `aaa.radius.disableClient`,
  `aaa.radius.rotateClientSecret`, `aaa.radius.listAccounting`
- `aaa.groups.list`, `aaa.groups.create`, `aaa.groups.update`,
  `aaa.groups.delete`
- `aaa.accounting.list`, `aaa.accessDecisions.list`,
  `aaa.securityEvents.list`
- `aaa.secrets.list` (metadata only), `aaa.secrets.create`,
  `aaa.secrets.rotate`, `aaa.secrets.delete`
- `settings.get`, `settings.set`

## TACACS+/RADIUS scope (C3, honest)

Service management in this phase is **configuration + client registry +
server groups + health + accounting records only**. No TACACS+/RADIUS
protocol server is implemented: there is no suitable maintained Rust
protocol crate to reuse (to be confirmed in C0), and implementing a
protocol server from scratch is out of scope for Phase C. The UI must
show protocol-server capability as **not-implemented** (disabled with
explanation), never as running. Do not simulate protocol operation.

## Coordination protocol

- Engine agent writes `rust/ENGINE_READY.md` (with the exact
  `cargo test` / `cargo build --release` results) only when the engine
  builds, its tests pass, and it answers `app.ping` over stdio.
- Electron and Python SDK agents may do all other work first, and must
  wait for `rust/ENGINE_READY.md` to exist before their final
  end-to-end verification against the real engine.
- File ownership: engine agent owns `rust/` and `docs/CRATE_REVIEW.md`;
  Electron agent owns `src/`, `scripts/`, `package.json`, `README.md`;
  Python SDK agent owns `python-sdk/` only. No agent touches another
  agent's trees. All three may read anything.
