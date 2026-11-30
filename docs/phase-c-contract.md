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

## ITSM Step 2 — native incident management (additive, apiVersion "1")

Engine implementation in `rust/src/itsm.rs`, schema migration v2
(`rust/src/migrations.rs`). Incidents only — changes, problems,
requests, and CMDB are later steps and have no methods yet. No
contract bump: all 32 methods below are additive under v1, and the
error-code union gains one additive value, `CONFLICT` (optimistic-
concurrency version mismatch).

- **Permissions (D-01 minimal additive set):** `itsm.incident:read`,
  `itsm.incident:write`, `itsm.custom-fields:manage`,
  `itsm.record:delete`. Roles: Admin holds all 17 permissions;
  Network Engineer-Operator holds `itsm.incident:read/write`;
  Read-Only holds `itsm.incident:read`; Approver holds **no** ITSM
  permission in Step 2 (D-01 grants Approver `itsm.change:approve`
  only, and changes are Step 3 — so an Approver cannot read or write
  incidents yet). Existing databases pick the new built-in grants up
  automatically at startup (idempotent `INSERT OR IGNORE` seeding in
  `Engine::open`). Custom roles may hold any of the four new
  permissions (validated against the permission list).
- **State machine (domain model §1.2):** `new → triaged →
  in-progress → pending → in-progress → resolved → closed`;
  `cancelled` from any non-terminal state; reopen from `resolved` (→
  `in-progress`) and from `closed` (→ `new`, with `reopenCount`).
  The closed-reopen follows the Step 2 commission, not the domain
  model's recommendation (new incident linked to the old one); the
  reopen is audited and SLA history is preserved in audit +
  activities, never rewritten. Illegal transitions are refused with
  `VALIDATION_FAILED` naming the current state and the legal next
  states. Triage requires an assignee or assignment group; pending
  requires a pending reason (`awaiting-change` is refused — no change
  records exist in Step 2); resolving requires a resolution code +
  notes (`duplicate` requires `duplicateOfId`; `known-error` and
  `fixed-by-change` are refused — no problems/changes exist yet);
  resolving straight from `new`/`triaged` allows only
  `duplicate`/`not-an-incident`/`resolved-by-requester`; closing and
  cancelling require a reason.
- **Priority** is engine-derived from impact × urgency (§1.4 matrix),
  never caller-supplied; override only via `priorityOverride` +
  `priorityOverrideReason` (audited). Escalation
  (`itsm.incident.escalate`) raises priority via an audited override
  and optionally reassigns; it does **not** change lifecycle state
  (domain model §5.1).
- **Five states stay separate:** `approvalState` is always
  `not-required`; `executionState` and `verificationState` are always
  `not-applicable` in Step 2 — no method advances them, and
  caller-supplied values for them are refused. Step 2 has no
  execution.
- **Numbering:** `INC-000001`, sequential per type from a settings
  sequence, never reused.
- **Optimistic concurrency:** every incident carries `version`
  (starts at 1, +1 per mutation). Update/transition/assign/escalate/
  resolve/close/reopen/cancel/major/delete calls must pass the
  version read or receive `CONFLICT`.
- **Provenance (S-01):** every record carries `source`, `externalId`,
  `originSystem`, `originInstance`, `ownership`. All Step 2 records
  are Molecule-owned; an external-owned mirror is read-only for every
  role including Admin (refusal names the owner system + instance).
- **Attachments (S-05):** metadata only — `fileName`, `sizeBytes`,
  `contentHash` (SHA-256 hex), `externalRef` (https URL or opaque
  external reference). Never file contents; never in outbox payloads.
- **SLA (Step 4 owns evaluation):** `slaPolicyId` must be null in
  Step 2 (no SLA policies exist; non-null is refused, not dangling);
  `responseDueAt`/`resolutionDueAt`/breach flags/`slaPaused` are
  stored as data only. `configurationItemId` must be null (no CMDB
  until Step 4); `linkedProblemId` is always null (problems are
  Step 4).
- **Custom fields (D-06):** types `text`/`number`/`date`/`enum`/
  `boolean` only; definitions are Admin-only (`itsm.custom-fields:
  manage`), versioned, key/type immutable; deprecation preserves
  values and refuses new ones; `itsm.customField.migrateValues`
  re-validates stored values against the current definition and
  reports (never rewrites, deletes, or coerces). Required fields are
  enforced at create and on resolve/close transitions.
- **Outbox:** every mutation inserts its event in the SAME SQLite
  transaction (SAVEPOINT) as the domain row and the audit row — if
  any part fails, all roll back. Envelope per the event architecture
  doc §4 (`event_id`, `event_type`, `event_version: 1`,
  `occurred_at`, `producer: molecule-engine`, `source: molecule`,
  `workspace: default`, `entity`, `actor`, `correlation_id`,
  `causation_id`, `aggregate_sequence` gapless from 1 per incident,
  `payload`, `metadata.schema_id`). Events emitted:
  `itsm.incident.created/updated/assigned/priority_changed/
  status_changed/escalated/major_declared/major_cleared/resolved/
  closed/reopened/cancelled/comment_added/linked/deleted`. Payloads
  carry ids, states, codes, and reasons — never free-text bodies
  (description / comment bodies / resolution notes are fetched via an
  authorized `itsm.incident.get`) and never secrets. Local dispatcher
  (`itsm.outbox.dispatch`) marks pending events dispatched
  (`dispatched_at` + `attempts`); no Kafka (Step 5). Honesty note: no
  local consumers are registered in Step 2, so dispatch marks events
  dispatched to an empty consumer set; outbox rows are never deleted,
  so future consumers can replay from `itsm.outbox.list`.
  `health.list` gains an `itsm-outbox` entry (pending / dead-letter
  counts). No dead-letter producer exists in Step 2 (nothing can fail
  delivery with no consumers); the status exists for later steps.
- **Audit:** every ITSM mutation writes the existing hash-chained
  append-only audit (`itsm.incident.*`, `itsm.customfield.*`,
  `itsm.outbox.dispatch` actions); no second audit framework.
- **Soft delete (D-21):** `itsm.incident.delete` (Admin-only,
  `itsm.record:delete`, reason required) sets `deletedAt`/`deletedBy`;
  deleted incidents are excluded from lists/gets unless
  `includeDeleted` is set. No hard delete.

Methods (all take `{ sessionId, ... }`):

- `itsm.incident.list` (`itsm.incident:read`; filters:
  `lifecycleState`, `priority`, `category`, `assigneeId`,
  `majorIncident`, `includeDeleted`, `limit`/`offset`) →
  `{ incidents, total, limit, offset }`
- `itsm.incident.get` (`itsm.incident:read`; `id` or `number`) →
  `Incident` (includes `watchers`, `links`, `customFields`)
- `itsm.incident.create` (`itsm.incident:write`) → `Incident`
- `itsm.incident.update` (`itsm.incident:write`; `version` required)
  → `Incident`
- `itsm.incident.transition` (`itsm.incident:write`; `toState`,
  `version` required) → `Incident`
- `itsm.incident.assign` (`itsm.incident:write`) → `Incident`
  (assignee must be an existing, active user holding
  `itsm.incident:write`)
- `itsm.incident.escalate` (`itsm.incident:write`; `reason`,
  optional `toPriority` higher than current) → `Incident`
- `itsm.incident.resolve` / `.close` / `.reopen` / `.cancel`
  (`itsm.incident:write`; `version` required) → `Incident`
- `itsm.incident.declareMajor` / `.clearMajor`
  (`itsm.incident:write`; declare requires `managerId`) → `Incident`
- `itsm.incident.addComment` (`itsm.incident:write`) →
  `IncidentActivity` (visibility `internal` | `requester-visible`)
- `itsm.incident.addWorkNote` (`itsm.incident:write`) →
  `IncidentActivity` (visibility forced `internal`)
- `itsm.incident.addWatcher` / `.removeWatcher`
  (`itsm.incident:write`) → `Incident`
- `itsm.incident.addAttachment` (`itsm.incident:write`) →
  `IncidentAttachment` (metadata only)
- `itsm.incident.listActivities` / `.listAttachments`
  (`itsm.incident:read`)
- `itsm.incident.addLink` / `.removeLink`
  (`itsm.incident:write`; `duplicate-of` | `related-to`; self-links
  and duplicate cycles refused)
- `itsm.incident.setCustomFieldValue` (`itsm.incident:write`) →
  `Incident`
- `itsm.incident.delete` (`itsm.record:delete`; `reason` required)
  → `{ id, number, deleted: true }`
- `itsm.customField.listDefinitions` (`itsm.custom-fields:manage` or
  `itsm.incident:read`)
- `itsm.customField.createDefinition` /
  `.updateDefinition` / `.deprecateDefinition` /
  `.migrateValues` (`itsm.custom-fields:manage`)
- `itsm.outbox.status` / `.list` (`itsm.incident:read`),
  `itsm.outbox.dispatch` (`itsm.incident:write`)

TypeScript types for all of the above live in `src/shared/ipc.ts`
(`Incident`, `IncidentActivity`, `IncidentAttachment`,
`CustomFieldDefinition`, `OutboxEvent`, …); the preload bridge
(`src/preload/preload.ts`) exposes them as pass-throughs. Renderer
wrappers in `src/renderer/lib/api.ts` were added by the Step 2 UI
track, with ITSM pages under `src/renderer/pages/` (`Incidents.tsx`,
`IncidentDetail.tsx`, `CustomFields.tsx`, `Outbox.tsx`) and shared
rules in `src/renderer/lib/itsm.ts`.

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
