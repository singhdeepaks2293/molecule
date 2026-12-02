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

## ITSM Step 3 — native change management (additive, apiVersion "1")

Engine implementation in `rust/src/itsm.rs` (Step 3 section),
schema migration v3 (`rust/src/migrations.rs`). Changes only —
problems, requests, and CMDB are Step 4 and have no methods yet.
No contract bump: all 36 methods below are additive under v1; no
new error codes (existing `CONFLICT`, `VALIDATION_FAILED`,
`PERMISSION_DENIED`, `NOT_FOUND` cover Step 3). No new crates.

- **Permissions (D-01 minimal additive set, extended):**
  `itsm.change:read`, `itsm.change:write`, `itsm.change:approve`,
  `itsm.change:execute`, `itsm.change:verify`. Roles: Admin holds
  all 22 permissions; Network Engineer-Operator holds
  `itsm.change:read/write/execute/verify` (NOT approve); Approver
  holds `itsm.change:approve` AND `itsm.change:read` (companion
  read — D-01 literal "approve only" would blind the approver;
  implemented as a minimal change, recorded in the permission
  matrix as a Step 3 decision, **needs the user's confirmation**);
  Read-Only holds `itsm.change:read`. `change:approve` (existing
  AAA) and `itsm.change:approve` are DISTINCT permissions (matrix
  OPEN-6 recommendation, implemented; AAA approval store
  untouched; needs user confirmation). Approver does NOT get
  `itsm.incident:read` in Step 3 (matrix OPEN-8, open item).
  Existing databases pick the new built-in grants up automatically
  at startup (idempotent `INSERT OR IGNORE` seeding in
  `Engine::open`). Custom roles may hold any of the five new
  permissions (validated against the permission list).
- **State machine (Change Management §4):** lifecycle `draft →
  pending-approval → approved → scheduled → in-execution →
  executed → verified → closed`; `rejected` (terminal, via the
  approval service only); `cancelled` from any non-terminal state
  (reason required; cancelling an approved/scheduled change revokes
  the approval instance and sets `approvalState` to `revoked` —
  verification fix, 2026-12-01); `failed` (execution failed, never
  auto-closed/retried; `failed → draft` re-plan resets approval
  to `not-required` and marks the old instance `superseded`);
  `executed → in-execution` rework with reason. Approval,
  execution, and verification are SEPARATE fields, each advanced
  only by its own operation. Approval ≠ execution readiness;
  `executed` means "steps ran", not "it worked".
- **Numbering:** `CHG-000001`, sequential from a settings
  sequence, never reused.
- **Optimistic concurrency:** every change carries `version`
  (starts at 1, +1 per mutation). Update/transition/
  requestApproval/schedule/close/cancel/delete calls must pass the
  version read or receive `CONFLICT`. The other mutating methods
  (precheck, backup, dry-run, execute, recordExecution, rollback,
  verify, comments, links, attachments, custom fields, revoke)
  do not check `version`.
- **Types:** Standard / Normal / Emergency. Standard REQUIRES an
  existing active template + version; template fields (steps,
  verification/backout plans) are copied in; a conforming
  standard instance records a `pre-approved-template` approval
  instance referencing template + version + template creator, so
  no instance is indistinguishable from a bypass. Deviation (CI
  outside `allowedCiScope`, window outside `allowedWindows`,
  extra/different steps, risk above the template ceiling) voids
  pre-approval and routes the instance as Normal (approval
  instance revoked, `deviationFromTemplate` recorded). Emergency:
  reduced required-field set at creation; missing fields must be
  completed before closure; retrospective approval only where the
  policy explicitly allows it (`allowsRetrospective: true`,
  default false); executing first auto-creates a pending
  retrospective approval instance (default expiry 24 h); a
  retrospective rejection leaves the lifecycle `executed` with
  `verificationState: verification-failed` (not terminal
  `rejected`). Executing without any approval and without a
  covering policy proceeds but records `policyViolation:
  {kind: "executed-without-approval"}` and is audited — never
  pretended approved.
- **Approval service (shared, Domain Model §7):** policies are
  supplied inline at request time — `{type: single|sequential|
  parallel, deciders|steps, expiryMinutes (1–43200, default
  1440), allowsRetrospective, materialFields}`. `quorum` is
  refused with `VALIDATION_FAILED` + explanation (SoD R7
  deferred). One instance per gating point; a pending instance
  is returned, not duplicated. First request also emits
  `assessment_completed`. Expiry is lazy (checked at the start
  of approval-gated operations): an expired instance returns the
  change to `draft` with a note, NOT rejected, and emits
  `itsm.change.approval_expired`. Delegation is carried on
  `decideApproval` as optional `delegateTo` (no dedicated method
  in the Step 3 list): it records the delegation and decides
  nothing; the delegate must be active, hold
  `itsm.change:approve`, and not be the requester (R5).
  Material fields (default: `configurationItemIds`,
  `scheduledStart`, `scheduledEnd`, `implementationPlan`,
  `riskLevel`, `changeType`): a material edit after approval
  sets instance + change to `revalidation-required` and the
  execution gate refuses until re-approval; a material edit
  while `pending-approval` is refused (revoke first).
  Non-material edits do not void approval.
- **SoD (engine-enforced, denials audited with the rule named):**
  R1 requester ≠ approver always; R2 approver ≠ executor for
  high-risk changes only — high-risk is `riskLevel` high or
  critical (recorded choice; the stricter R4 reading — approver
  ≠ executor for ANY change — is deliberately not implemented
  and needs a user decision, SoD note OPEN-1/OPEN-2); R3 executor
  ≠ verifier always (if no eligible verifier exists,
  verification stays `not-verified`, honestly
  "executed-but-unverified", never auto-verified); R5 delegation
  never defeats SoD (checked at delegation time, with a
  decision-time backstop); R6 revocation/revalidation audited.
  Zero-eligible-approver check at request time (empty eligible
  set → `VALIDATION_FAILED`, record stays pre-approval) and
  zero-eligible-executor check at execution time (no user holding
  `itsm.change:execute` distinct from the approvers →
  `VALIDATION_FAILED`, checked before the caller-approver
  denial so it is reachable).
- **Execution gate (evaluated at execution time, not approval
  time):** approval still valid (not revoked/expired/
  revalidation-required), window open (standard on-demand
  `unscheduled` excepted), conflict re-check passed, dry-run
  passed where applicable (required when any step declares
  dry-run support; `notSupported` with reason is accepted),
  backup taken where applicable, precheck not failed/in-progress,
  executor holds `itsm.change:execute` + `aaa.apply:request`, SoD
  R2 satisfied. Gate failure is a refusal; the change stays
  approved/scheduled. Execution/verification are INTERFACES
  only: `dryRun`, `execute`, `recordExecution` (only the
  executor who started the execution may record), `rollback`,
  `verify` record results from real reports only; where no
  executor exists, state is honestly `not-executed` /
  `not-supported`. Never simulate successful execution; never
  promise rollback the target cannot support (`rollbackState`
  `not-supported` where declared; rollback refused with
  `VALIDATION_FAILED` when `not-supported`). Failure kinds are
  separate codes: `connectivity`, `protocol-response`,
  `authentication`, `authorization`, `command-acceptance`,
  `resulting-state`; a failed step requires `failureKind`.
- **Conflicts and calendar:** `itsm.change.checkConflicts`
  detects overlapping windows on shared CIs, maintenance/
  blackout/freeze overlap (scope empty = all CIs), and approval
  deadlines expiring before the window start; it stores
  `conflictCheckedAt` and bumps `version`. CI-dependency
  conflicts cannot be computed without a CMDB — Step 4
  dependency, never faked. Freeze/blackout overlap is a hard
  refusal at scheduling and at the gate (emergency freeze
  override is an unresolved decision). CI/maintenance/
  approval-deadline conflicts block scheduling/execution unless
  overridden with `overrideConflicts=true` + `overrideReason`
  (audited). `itsm.change.listCalendar` (day/week/month range
  via `from`/`to`, defaults now → +30 days) returns changes by
  state, maintenance windows, blackout/freeze periods, and open
  conflicts — data only. `itsm.change.addCalendarEntry` (additive
  extra method, beyond the 33 contracted names) creates
  maintenance/blackout/freeze entries.
- **Creation paths:** `itsm.change.create` (origin `standalone`),
  `itsm.change.createFromIncident` (validates the incident
  exists, pre-fills title/description/link/CI context, origin
  `incident`; the `fixed-by-change` link is provenance and cannot
  be removed via `removeLink`), problem-driven via `problemId` /
  `linkedProblemIds` (problems do NOT exist yet: the reference is
  format-validated `PRB-000001` or UUID, stored, never resolved
  to a real record — Step 4 dependency). Same honest-reference
  rule for requests (`REQ-000001` or UUID). CI ids are opaque
  strings — no CMDB until Step 4, so the engine cannot resolve
  them to real CIs. Origin is immutable.
- **Incident ↔ change linking (Step 3 verification, 2026-12-01):**
  `itsm.incident.transition` / `itsm.incident.resolve` accept
  `changeId` / `changeNumber`. `pendingReason awaiting-change`
  requires an existing non-terminal change; `resolutionCode
  fixed-by-change` requires an existing executed/verified/closed
  change. The link is recorded on the change side
  (`fixed-by-change` / `relates-to`) with the denormalised id list
  kept in sync — the same shape as `createFromIncident` /
  `addChangeLink`. `itsm.change.listAttachments` (36th method) lists
  change attachment references; attachments stay metadata-only.
- **Provenance (S-01):** every record carries `source`,
  `externalId`, `originSystem`, `originInstance`, `ownership`.
  All Step 3 records are Molecule-owned. `windowTimezone` is
  shape-validated (IANA/UTC); no chrono-tz in the approved crate
  set, so no DST math is performed.
- **Attachments (S-05):** metadata only — `fileName`, `sizeBytes`
  (≤25 MiB), `contentHash` (SHA-256 hex), `externalRef`. Never
  file contents; never in outbox payloads.
- **Custom fields (D-06):** definitions now accept recordType
  `incident` or `change` (Step 3 change — other record types
  still refused); values on changes reuse the Step 2 engine
  (`entity_type: change`).
- **Outbox:** every mutation inserts its event in the SAME SQLite
  transaction (SAVEPOINT) as the domain row and the audit row —
  if any part fails, all roll back. Events emitted:
  `itsm.change.created/updated/assessment_completed/
  approval_requested/approved/rejected/approval_revoked/
  approval_expired/scheduled/precheck_started/
  precheck_completed/execution_started/execution_completed/
  execution_failed/rollback_started/rollback_completed/
  verification_passed/verification_failed/closed/cancelled/
  deleted`. `itsm.change.imported` is NOT emitted — no adapter
  writes changes in Step 3. Payloads carry ids, states, and
  codes only — no free text, no secrets.
- **Audit:** every ITSM mutation writes the existing hash-chained
  append-only audit (`itsm.change.*`, `itsm.customfield.*`);
  no second audit framework.
- **Soft delete (D-21):** `itsm.change.delete` (Admin-only,
  `itsm.record:delete`, reason required) sets
  `deletedAt`/`deletedBy`; deleted changes are excluded from
  lists/gets unless `includeDeleted` is set. No hard delete.
- **Honest limits in Step 3:** no CMDB (CI ids opaque, no
  CI-dependency conflicts); no problems/requests (references
  stored, never resolved); no live-device execution (execution
  is an interface recording real reports only); no Kafka (Step
  5); no Elasticsearch (Step 6); no Laya/ML (Steps 9–10); no
  mTLS / region scoping (out of scope); `windowTimezone` has no
  DST math. Unresolved decisions (open items, not guessed):
  emergency freeze override; retrospective-approval deadline
  default (24 h); ECAB expiry; Approver `itsm.change:read`
  companion grant; high-risk definition (high/critical vs any
  change); `change:approve` vs `itsm.change:approve` distinct.

Methods (all take `{ sessionId, ... }`):

- `itsm.change.list` (`itsm.change:read`; filters:
  `lifecycleState`, `changeType`, `riskLevel`, `origin`,
  `includeDeleted`, `limit`/`offset`) →
  `{ changes, total, limit, offset }`
- `itsm.change.get` (`itsm.change:read`; `id` or `number`) →
  `Change` (includes `steps`, `checks`, `links`, `customFields`,
  `approval` — the latest approval instance)
- `itsm.change.create` (`itsm.change:write`) → `Change`
- `itsm.change.createFromIncident` (`itsm.change:write`;
  `incidentId` or `incidentNumber`) → `Change`
- `itsm.change.update` (`itsm.change:write`; `version` required)
  → `Change`
- `itsm.change.transition` (`itsm.change:write`; `toState`,
  `version` required) → `Change` (draft → pending-approval only
  if a pending approval instance exists; approved → scheduled;
  executed → in-execution rework; failed → draft re-plan;
  verified → closed; * → cancelled; all other moves refused)
- `itsm.change.requestApproval` (`itsm.change:write`; `version`
  required; inline `policy`) → `Change`
- `itsm.change.decideApproval` (`itsm.change:approve`;
  `decision: approve|reject`, `reason` required, optional
  `delegateTo`) → `Change`
- `itsm.change.revokeApproval` (`itsm.change:approve`; `reason`
  required; optional `returnTo: draft|pending-approval`) →
  `Change`
- `itsm.change.schedule` (`itsm.change:write`; `version`
  required) → `Change`
- `itsm.change.checkConflicts` (`itsm.change:read`) →
  `{ conflicts, conflictCheckedAt }` (also bumps `version`)
- `itsm.change.startPrecheck` / `.completePrecheck`
  (`itsm.change:execute`) → `Change`
- `itsm.change.recordBackup` (`itsm.change:execute`;
  `backupRef`) → `Change`
- `itsm.change.dryRun` (`itsm.change:execute`;
  `passed: boolean`, optional `reason`) → `Change`
- `itsm.change.execute` (`itsm.change:execute` +
  `aaa.apply:request`) → `Change`
- `itsm.change.recordExecution` (`itsm.change:execute`; per-step
  outcomes with `outcome: success|failed|skipped-with-reason`,
  failed steps require `failureKind`) → `Change`
- `itsm.change.rollback` (`itsm.change:execute`; `reason`
  required) → `Change`
- `itsm.change.verify` (`itsm.change:verify`; checks with
  `result: passed|failed|not-applicable`) → `Change`
- `itsm.change.close` / `.cancel` (`itsm.change:write`;
  `version` + `reason` required) → `Change`
- `itsm.change.addComment` (`itsm.change:write`) →
  `ChangeActivity` (visibility `internal` |
  `requester-visible`)
- `itsm.change.addWorkNote` (`itsm.change:write`) →
  `ChangeActivity` (visibility forced `internal`)
- `itsm.change.addLink` / `.removeLink`
  (`itsm.change:write`; link types `relates-to` |
  `fixed-by-change` | `caused-by` | `blocks` | `depends-on`;
  targets incident (must exist), problem/request
  (format-validated references), ci (opaque))
- `itsm.change.addAttachment` (`itsm.change:write`) →
  `ChangeAttachment` (metadata only)
- `itsm.change.setCustomFieldValue` (`itsm.change:write`) →
  `Change`
- `itsm.change.listActivities` (`itsm.change:read`)
- `itsm.change.listCalendar` (`itsm.change:read`; `from`/`to`)
  → `{ changes, entries, conflicts }`
- `itsm.change.addCalendarEntry` (`itsm.change:write`;
  maintenance/blackout/freeze entry)
- `itsm.change.createTemplate` / `.listTemplates` /
  `.getTemplate` / `.deactivateTemplate`
  (`itsm.change:write`) → `ChangeTemplate`
- `itsm.change.delete` (`itsm.record:delete`; `version` +
  `reason` required) → `{ id, number, deleted: true }`

TypeScript types for all of the above live in `src/shared/ipc.ts`
(`Change`, `ChangeTemplate`, `ChangeApproval`,
`ChangeApprovalPolicy`, `ChangeStep`, `ChangeCheck`,
`ChangeActivity`, `ChangeLink`, `ChangeAttachment`,
`ChangeCalendarEntry`, …); the preload bridge
(`src/preload/preload.ts`) exposes them as pass-throughs. Renderer
wrappers in `src/renderer/lib/api.ts` were added by the Step 3 UI
track, with ITSM pages under `src/renderer/pages/` (`Changes.tsx`,
`ChangeDetail.tsx`, `ChangeTemplates.tsx`, `ChangeCalendar.tsx`,
`PendingApprovals.tsx`) and shared rules in
`src/renderer/lib/itsm.ts`.

## ITSM Step 4 — problems, service requests, catalog, CMDB, SLA, knowledge, generic approvals (additive, apiVersion "1")

Engine implementation in `rust/src/itsm_step4.rs` (plus Step 4
edits to `rust/src/itsm.rs`: custom-field types, problem/request
reference resolution, CI-dependency conflicts, incident CI/SLA
assignment), schema migrations v4–v6 (`rust/src/migrations.rs`).
102 new methods, all additive under v1; no new error codes
(existing `CONFLICT`, `VALIDATION_FAILED`, `PERMISSION_DENIED`,
`NOT_FOUND` cover Step 4). No new crates. Method count grows
from 132 to 234. Migration v5 (2026-12-01, Track B probe fix)
adds the `updated_by` column to the two v4 SLA tables; migration
v6 (2026-12-01, type-reconciliation fix) adds `skipped_reason`
to the fulfilment-task table — see the fix bullets below.

- **Permissions (D-01 minimal additive set, extended):** 13 new
  engine-enforced permissions — `itsm.problem:read/write`,
  `itsm.request:read/write`, `itsm.cmdb:read/write`,
  `itsm.catalog:read/write`, `itsm.sla:read`,
  `itsm.sla:manage`, `itsm.knowledge:read/write`,
  `itsm.approval:decide`. Roles: Admin holds all 35
  permissions; Network Engineer-Operator holds 20 (gains
  `itsm.problem:write`, `itsm.request:write`,
  `itsm.cmdb:write`, `itsm.knowledge:write` plus the `:read`s,
  plus `itsm.catalog:read` and `itsm.sla:read`;
  `itsm.catalog:write` and `itsm.sla:manage` stay Admin-only);
  Approver holds 9 (gains `itsm.approval:decide` plus
  `itsm.request:read` and `itsm.knowledge:read` as companions —
  the same logic as the Step 3 `itsm.change:read` companion);
  Read-Only holds 11 (all Step 4 `:read`s). **All three Step 4
  grants are the permission matrix's recommendations (OPEN-2
  option (a), OPEN-3) implemented as Step 4 decisions —
  recorded in the matrix, NEEDS THE USER'S CONFIRMATION.**
  Approver still holds NO `itsm.incident:read` (matrix OPEN-8,
  still open). Existing databases pick the new built-in grants
  up automatically at startup (idempotent `INSERT OR IGNORE`
  seeding in `Engine::open`).
- **Numbering:** `PRB-000001`, `REQ-000001`, `KB-000001`,
  CI numbers `CI-…`, sequential per type, never reused.
- **Optimistic concurrency:** every Step 4 record carries
  `version` (starts at 1, +1 per mutation). Update/transition/
  resolve/close/reopen/cancel (and `setCustomFieldValue`) must
  pass the version read or receive `CONFLICT`. Catalog items
  are versioned by `(id, version)` instead: an update creates a
  new version; in-flight requests keep the version they were
  ordered at.
- **Generic approval service** (`itsm.approval.*`): a separate
  implementation from the change approval service (change
  tables are change-bound; D-02 keeps ITSM/AAA approval lists
  separate). Policy types: single / sequential / parallel /
  quorum (quorum takes `quorumThreshold`; a threshold that is
  mathematically impossible to reach is refused). Default
  policy when none is supplied: single step, deciders roles
  `["Approver"]`. Expiry default 4320 minutes (3 days); an
  expired instance is refused, never auto-decided. SoD:
  requester can never approve (enforced, denials audited with
  the rule named); one decision per decider per step;
  delegation records the delegation, it does not decide;
  `decideApproval` takes `stepIndex` (default 0) — for parallel
  / quorum policies the caller must name the step it decides.
  One pending instance per record. Outcome mirrors onto the
  record lifecycle (request `approved` / `rejected`).
- **Problems:** lifecycle `new → investigating →
  root-cause-identified → known-error → fix-in-progress →
  resolved → closed`; `cancelled` from any non-terminal state;
  reopen from resolved/closed → `investigating`
  (`reopenCount` +1). `recordRootCause` itself moves the
  problem to `root-cause-identified` — there is no legal
  transition call after it. Gates: `new → investigating`
  requires an owner and ≥1 linked incident or
  `proactiveTrigger: true`; root-cause-identified requires root
  cause + category (categories: hardware / software-bug /
  configuration / capacity / process / vendor / environmental /
  unknown — `unknown` requires `unknownExplanation`);
  known-error requires a workaround; fix-in-progress requires
  `fixChangeId`; resolved → closed is a separate step; resolve
  requires `verifiedBy` ≠ resolver. Known-error creation can
  feed knowledge: `itsm.problem.createKnowledgeDraft` builds a
  pre-filled draft from root cause + workaround and links
  article ↔ problem; nothing auto-publishes. Creation paths:
  manual, `createFromIncidents`, trend/monitoring (record
  `source`). Recurrence: `itsm.problem.recurrence` returns the
  linked-incident count + list. Evidence is references only
  (never a file blob). `itsm.problem.linkChange` resolves the
  change and links both ways.
- **Service requests:** lifecycle `submitted → triaged →
  awaiting-approval → approved → in-fulfilment → fulfilled →
  closed`; `rejected` / `cancelled` terminal. NO generic
  `update` method (deliberate — transitions and the named
  actions cover it). Requests have NO priority field (the
  domain model does not define one); SLA evaluation for
  requests uses P3 as the documented default. `triage` takes
  `uncatalogued` as a STRING description, not a boolean (a
  JSON boolean is ignored by the engine's string-param parser
  — a wart, recorded here, not a feature). Fulfilment tasks
  have states pending / in-progress / done / blocked /
  skipped; dependency order is enforced via `dependsOn`;
  `skipped` needs a reason, `done` needs evidence; `fulfil`
  refuses with blocked/unfinished tasks and requires
  fulfilment evidence. `itsm.request.createChange` creates the
  change through the normal change-create path (normal
  approval path, never bypassed) and links request ↔ change
  both ways; allowed from `approved` / `in-fulfilment`.
  Attachments are metadata only (fileName, sizeBytes ≤ 25 MiB,
  SHA-256 contentHash, externalRef).
- **Catalog:** 10 network items seeded in migration v4 (VLAN
  creation, firewall rule, VPN access, DNS/DHCP change, port
  activation, IP allocation, wireless access, circuit
  provisioning, device onboarding, network maintenance).
  `itsm.catalog.order` creates a REQ through the normal
  request path and links both ways. Visibility is role-gated:
  an item whose `visibleToRoles` does not include the caller's
  role cannot be ordered by guessing its id. Form fields are
  validated through the custom-field engine (synthetic
  definitions). `cat-firewall-rule` requires approval (single
  step, deciders roles `["Approver"]`, 4 fulfilment tasks);
  `cat-vlan` has 3 fulfilment tasks, no approval.
- **CMDB:** 24 classes seeded (see the CMDB scope note §2.2
  for the exact list); abstract classes (`configuration-item`,
  `hardware`, `network-device`, `logical`, `network`) cannot be
  instantiated. CI fields: ownership, support group, lifecycle
  state, criticality, typed attributes (validated against the
  inherited class schema, parent chain max depth 32), discovery
  source, confidence. New CIs start `unknown` status —
  `operational` is refused without confirmation. Hard
  duplicates are refused with `CONFLICT`: same serial+class,
  same assetTag globally, same managementIp+class. Stored
  relationship types are exactly depends-on, hosted-on,
  connected-to, member-of; `runs` is a derived inverse view of
  hosted-on, never stored; `located-in`, `managed-by`,
  `provides`, `uses`, `redundant-with` are deferred (scope
  note §5.3, with reasons). `connected-to` is stored once in
  canonical sorted order. Cycle check for depends-on/hosted-on
  returns `VALIDATION_FAILED`. `itsm.cmdb.topology` (BFS,
  direction upstream/downstream/both, depth default 3, max 10)
  and `itsm.cmdb.blastRadius` (transitive downstream
  depends-on/hosted-on only, depth default 10) report
  `partial: true` only when a frontier node has a followable
  relationship to a node NOT included. Duplicate detection is
  exact rules only (serial+class, asset-tag, management-ip+class,
  name+site+class — NO fuzzy matching). `mergeCis` moves
  relationships and ITSM links (problems/requests `ci_ids_json`,
  incidents' single-CI column, changes'
  `configuration_item_ids_json`); the loser → superseded, history
  preserved. Reconciliation: match order externalId,
  serial+class, asset-tag, management-ip+class,
  name+site+class (the last requires a site); no match → create
  a single-source CI; a match raises confidence one step per
  agreeing source along `single-source → multi-source` —
  `verified` requires a human/operator confirmation,
  reconciliation alone never grants it; disagreements/missing
  attributes become open recon conflicts, NEVER silently
  overwritten; resolving a conflict with `chosenSource:
  incoming` applies the value as a human decision.
  `itsm.cmdb.setCustomFieldValue` is the generic custom-field
  setter for problem/request/ci/catalog/knowledge (incident and
  change keep their own methods); it returns
  `{recordType, recordId, key, value}` (normalised value) and
  bumps the record version — pass the fresh version.
- **SLA:** policies (response / resolution / fulfilment
  targets per priority, scope by record type + categories /
  catalog items, first matching active policy wins; a record's
  own `slaPolicyId` wins; no matching policy → `slaPolicyId:
  null`, no deadlines, honest "no SLA applies"), calendars
  (working hours, holidays, time zone), pause/resume (paused
  time excluded from elapsed; resume shifts due dates by the
  pause duration). `itsm.sla.evaluate` computes due dates from
  policy + calendar, stores them on the record and in
  evaluations, and emits `itsm.sla.warning` /
  `itsm.sla.breached` / `itsm.sla.met` on the outbox on
  transition into the state; `asOf` (RFC 3339) defaults to now
  for testability. A calendar change never silently rewrites
  existing deadlines. **Pause accounting (observed,
  smoke-verified 2026-12-01):** resume computes the pause in
  WHOLE minutes, truncated per target — a 65 s pause shifts
  each target's due date by 60 s. The record's
  `totalPausedMinutes` sums the per-target minutes, so one
  pause counts once per target (a 65 s pause on a record with
  response + resolution targets adds 2). The schema stores
  minutes, so this is granularity, not a clock error — but
  whether the record total should be wall-clock minutes is a
  semantics decision, recorded as an open item, not changed
  silently. **DST decision (honest, no chrono-tz):**
  no new crate was added — chrono-tz is NOT in the approved
  crate set and adding it silently is forbidden. A calendar
  carries a fixed UTC offset plus an explicit admin-supplied
  `dstTransitions` list (`{at, offsetMinutesAfter}`). When
  transitions are supplied, business-hours arithmetic is
  DST-correct across them; when none are supplied the calendar
  is honestly fixed-offset and reports `dst: "fixed-offset"`.
  Working hours are assumed to sit outside the 00:00–04:00
  local window where spring-forward gaps and fall-back repeats
  live; a transition inside working hours is handled by
  wall-minute counting (the repeated hour counts twice, the
  skipped hour never occurs). The chrono-tz need is recorded as
  an open item (below) — if the user approves it, calendars can
  take an IANA zone name instead of a fixed offset.
- **Knowledge:** states draft → review → published → expired /
  archived. Every edit creates a new revision (old revisions
  retained, `itsm.knowledge.listRevisions`). Publish requires a
  reviewer ≠ author (SoD, engine-enforced); the shared approval
  service is available (`itsm.knowledge.requestApproval`) but no
  approval-policy gate was wired into publish (matrix OPEN-7,
  still open). Articles are plain-text columns (title/summary/
  body) so Step 6 FTS5 can index them later; there is NO search
  in Step 4. Visibility `internal` vs `requester-visible` is
  stored; read is gated by `itsm.knowledge:read` (audience
  enforcement for a future requester role is a documented
  limitation). Feedback is helpful/not counts only, published
  only. A published article past its review date is flagged
  `reviewOverdue`, never silently unpublished.
- **Custom fields (D-06, implemented):** the engine now ships
  20 types — `text`, `textarea`, `number`, `integer`, `decimal`,
  `date`, `datetime`, `enum`, `multi-choice`, `boolean`,
  `duration`, `url` (https-only), `email`, `ip-address`
  (rejects IPv4 leading zeros and IPv6 zone ids, canonical
  form), `subnet` (clears host bits, returns the normalised
  network), `mac-address` (lowercase colon-separated),
  `hostname` (LDH, strips a trailing dot, refuses IPs),
  `ci-reference`, `user-reference`, `record-reference`.
  Still deferred: `computed` (no formula language agreed),
  `attachment` (per-record metadata stores already exist),
  `secret-reference` (needs secret-store read integration).
  `createCustomFieldDef` accepts options for enum/multi-choice,
  maxLength for text/textarea (cap 65,536 for textarea), min/max
  for number/integer/decimal/duration/date. Record types:
  incident, change, problem, request, ci, catalog, knowledge.
- **Step 3 unblocks (verified):** a change created with a
  problem reference now resolves it against `itsm_problems` —
  a nonexistent problem is refused (`VALIDATION_FAILED`), a
  malformed reference is refused, and the stored link carries
  the problem's canonical id (the Step 3 "stored, never
  resolved" behaviour is superseded). `itsm.change.checkConflicts`
  now ALSO computes CI-dependency conflicts: overlapping
  changes on CIs in the transitive depends-on/hosted-on closure
  (both directions, depth 10) get kind
  `ci-dependency-overlap` and block. Incident `known-error`
  resolution, refused outright in Step 2, now requires a linked
  problem that exists and has `known_error=1`.
- **Incident CI / SLA assignment (smoke-test fix, 2026-12-01):**
  the Step 2 guards in `itsm.incident.create` / `.update`
  refused ANY `configurationItemId` / `slaPolicyId` ("no CMDB /
  no SLA policies exist yet") even after Step 4 shipped both.
  Both now resolve against real records: a CI id or `CI-…`
  number resolves to the canonical CI id; an SLA policy id
  must exist, be an incident policy, and be active (an inactive
  or wrong-type policy is refused at write time, because
  `evaluate` would otherwise silently fall back to scope
  matching). Explicit null clears the field on update. Dangling
  references are refused with `VALIDATION_FAILED`. Covered by
  the `incident_ci_and_sla_policy_assignment` integration test.
- **SLA update fix (Track B live-probe finding, 2026-12-01):**
  `itsm.sla.updatePolicy` and `itsm.sla.updateCalendar`
  returned UNKNOWN "no such column: updated_by" on EVERY call:
  the v4 SLA tables were created without the `updated_by`
  column the UPDATE statements write. Fixed with forward-only
  migration v5 (`ALTER TABLE … ADD COLUMN updated_by`), which
  also covers databases already at v4 (verified by the
  `v4_db_upgrades_to_v5_with_sla_data_intact` migration test
  and the `sla_update_policy_and_calendar` integration test).
  No engine SQL was changed — the UPDATEs were correct, the
  DDL was the bug.
- **SLA update immutable fields (verification fix, 2026-12-01):**
  `updatePolicy` accepted `calendarId`, `pauseOnPendingRequester`,
  `recordType`, `scope` and `updateCalendar` accepted `name`,
  `timezone`, `offsetMinutes`, returned `ok`, and silently dropped
  them (a calendar name update "succeeded" and the name reverted —
  found by the Track B live probe, reproduced by the coordinator's
  own stdio smoke test). Both updates now refuse those fields with
  `VALIDATION_FAILED` ("set at creation and cannot be changed by
  update…"). Writable fields are unchanged (`updatePolicy`: name,
  minute maps, `warningPercent`; `updateCalendar`: `dstTransitions`,
  `workingHours`, `holidays`). Whether the refused fields should
  become editable after creation is an open item for the user, not
  a silent default. Covered by the
  `sla_update_refuses_immutable_fields` integration test.
- **Fulfilment-task skip reason (type-reconciliation fix,
  2026-12-01):** `itsm.request.updateTask` REQUIRED a reason
  when skipping a task, then DISCARDED it — the reason was
  validated and never stored, so no caller could ever see why
  a task was skipped. Fixed with forward-only migration v6
  (`skipped_reason` on `itsm_request_tasks`); the UPDATE stores
  it when skipping and clears it when the task leaves
  `skipped`, and the task serializer returns it
  (`fulfilment_task_skip_reason_is_retained` integration test).
  The same reconciliation pass corrected `src/shared/ipc.ts`
  types that over-claimed against the serializers: task /
  action-item / evidence / linked-incident shapes and the
  evaluation `state` union (the engine writes only "active" |
  "warning" | "breached" | "met" — there is no "on-track" or
  "paused" state in the engine).
- **Outbox (Step 4 events):** problems
  `itsm.problem.created/updated/assigned/root_cause_identified/
  known_error_created/workaround_added/resolved/closed/reopened/
  deleted`; requests `itsm.request.created/updated/
  approval_requested/approved/rejected/fulfilment_started/
  fulfilled/closed/cancelled/deleted`; CMDB
  `itsm.cmdb.ci.created/updated/retired/ci_deleted`,
  `itsm.cmdb.relationship.created/deleted`,
  `itsm.cmdb.reconciliation_completed`,
  `itsm.cmdb.ci_conflict_detected`; catalog
  `itsm.catalog.created/updated`; approval
  `itsm.approval.requested`; SLA `itsm.sla.defined/warning/
  breached/met`; knowledge `itsm.knowledge.created/updated/
  published/deleted`. Payloads carry ids/states/codes only —
  no free text, no secrets (verified by test).
- **Method list (102, with the permission each gates on):**
  - Approvals (4): `itsm.approval.list`
    (`itsm.approval:decide` — the queue is visible to deciders,
    not to every reader; see matrix §3.8), `.get`
    (`itsm.approval:decide`), `.decide`
    (`itsm.approval:decide` AND step eligibility — the caller
    must be a listed decider for the step it decides),
    `.revoke` (`itsm.approval:decide`).
  - Problems (25): `itsm.problem.list/get`
    (`itsm.problem:read`); `.create/.createFromIncidents/
    .update/.transition/.resolve/.close/.reopen/.cancel/
    .assign/.recordRootCause/.markKnownError/.addWorkaround/
    .linkIncident/.unlinkIncident/.addActionItem/
    .updateActionItem/.addEvidence/.linkChange/.addComment/
    .delete` (`itsm.problem:write`; `.delete` gates on
    `itsm.record:delete` alone, like every Step 4 soft-delete);
    `.recurrence`
    (`itsm.problem:read`); `.listActivities`
    (`itsm.problem:read`); `.createKnowledgeDraft`
    (`itsm.problem:read` + `itsm.knowledge:write`).
  - Requests (19): `itsm.request.list/get`
    (`itsm.request:read`); `.create/.transition/.triage/
    .requestApproval/.startFulfilment/.updateTask/.fulfil/
    .close/.reopen/.cancel/.addComment/.addAttachment/
    .createChange` (`itsm.request:write`; createChange
    additionally requires `itsm.change:write` for the change
    it creates); `.decideApproval`
    (`itsm.approval:decide`); `.listAttachments/
    .listActivities` (`itsm.request:read`); `.delete`
    (`itsm.record:delete` alone).
  - Catalog (8): `itsm.catalog.list/get/listCategories`
    (`itsm.catalog:read`); `.create/.update/.deactivate/
    .activate` (`itsm.catalog:write`); `.order`
    (`itsm.request:write`, visibility-gated).
  - CMDB (20): `itsm.cmdb.listClasses/getClass/listCis/getCi/
    listRelationships/topology/blastRadius/findDuplicates/
    listReconConflicts` (`itsm.cmdb:read`); `.createClass/
    .createCi/.updateCi/.transitionCi/.addRelationship/
    .removeRelationship/.mergeCis/.reconcileCandidate/
    .resolveReconConflict` (`itsm.cmdb:write`); `.deleteCi`
    (`itsm.record:delete` alone); `.setCustomFieldValue` (the
    target record's `:write` permission).
  - SLA (13): `itsm.sla.listPolicies/getPolicy/listCalendars/
    getCalendar/evaluate/listEvaluations` (`itsm.sla:read`);
    `.createPolicy/.updatePolicy/.deactivatePolicy/
    .createCalendar/.updateCalendar` (`itsm.sla:manage`);
    `.pause/.resume` (`itsm.sla:manage` — pausing stops the
    clock; the pause is recorded on the record and in
    evaluations, never silent).
  - Knowledge (13): `itsm.knowledge.list/get/listRevisions`
    (`itsm.knowledge:read`); `.create/.update/.submitForReview/
    .publish/.requestApproval/.archive/.expire/.addFeedback/
    .linkRecord` (`itsm.knowledge:write`; publish additionally
    enforces reviewer ≠ author); `.delete`
    (`itsm.record:delete` alone).
- **Open items (Step 4, not guessed):**
  - chrono-tz: if calendars should take an IANA zone name
    instead of a fixed offset + explicit transitions, approve
    adding `chrono-tz` to the crate set. Until then the
    fixed-offset + explicit-transitions model above stands.
  - Matrix OPEN-2 / OPEN-3 grants (above) — needs the user's
    confirmation.
  - Matrix OPEN-8 (Approver has no `itsm.incident:read`) —
    still open.
  - Matrix OPEN-7 — whether knowledge publish should REQUIRE
    an approval instance; the service exists, the gate does
    not.
  - Matrix OPEN-1 (`:write` vs `:manage`) — still open;
    `itsm.cmdb.createClass` currently gates on
    `itsm.cmdb:write`, so class-definition management is
    Operator-reachable.
  - `change:approve` (AAA) vs `itsm.change:approve` distinct
    (Step 3 decision, needs confirmation) — unchanged by Step 4.
  - Closed-reopen semantics (reopen reopens the same record
    vs a new linked incident) — still open from Step 2.
  - `uncatalogued`-is-a-string wart in `triage` (above) —
    changing it to accept a boolean is a contract change for
    a later step.
  - No generic request update method (deliberate) — if the UI
    needs one, it is a new method, not a silent addition.
  - Approval-expiry behaviour (expiry → refused, never
    auto-decided) is implemented but not covered by a
    wall-clock test (expiry is 3 days by default).

TypeScript types for all of the above live in `src/shared/ipc.ts`
(`Problem`, `ServiceRequest`, `CatalogItem`, `ConfigurationItem`,
`CmdbClass`, `SlaPolicy`, `SlaCalendar`, `SlaEvaluation`,
`KnowledgeArticle`, `GenericApproval`, …); the preload bridge
(`src/preload/preload.ts`) exposes them as pass-throughs. Renderer
wrappers in `src/renderer/lib/step4Api.ts` / `itsmStep4.ts` were
added by the Step 4 UI track, with ITSM pages under
`src/renderer/pages/` (`Problems.tsx`, `ProblemDetail.tsx`,
`Requests.tsx`, `RequestDetail.tsx`, `Catalog.tsx`,
`CatalogItemDetail.tsx`, `Cmdb.tsx`, `CiDetail.tsx`, `Sla.tsx`,
`Knowledge.tsx`, `KnowledgeDetail.tsx`) and shared rules in
`src/renderer/lib/itsm.ts`.

## ITSM Step 5 — shared events: envelope + registry, dispatcher + DLQ + replay, ECA rules, Kafka surface (additive, apiVersion "1")

Engine implementation in `rust/src/events.rs` (new: envelope, registry,
dispatcher/DLQ/replay, ECA engine, Kafka config surface) and
`rust/src/kafka.rs` (new: producer trait + `NoopProducer`), plus the
Step 5 edits to `rust/src/itsm.rs` (shared emitter, gap fills),
`rust/src/itsm_step4.rs` (gap fills, SLA causation threading),
`rust/src/handlers.rs` (AAA emission retrofit, health wiring) and
`rust/src/migrations.rs` (migration v7). No new crates
(`Cargo.toml` gains only `[features] kafka = []`, with no dependencies
behind it — a real client crate is a separate, separately approved
decision). One new error code: `UNSUPPORTED_CAPABILITY` (ECA
time-window/correlation conditions, see below).

**Method count correction (honest):** the Step 5 brief said "21 new
methods (234 → 255)". The brief's own list contains 20 names, of which
3 are extensions of existing methods (`itsm.outbox.status/list/dispatch`),
leaving **17 genuinely new method names** — the method total is **251,
not 255**. The 17 are: `events.list`, `events.get`,
`events.schema.list`, `events.schema.get`, `itsm.outbox.retry`,
`itsm.outbox.discard`, `itsm.outbox.replay`, `events.dlq.list`,
`events.rules.list/get/create/update/enable/disable/test`,
`events.kafka.status`, `events.kafka.configure`. Track C's UI codes
against exactly these names.

- **Envelope + schema registry (migration v7, forward-only,
  checksummed).** `itsm_outbox` gains `source` (default `'molecule'`),
  `workspace` (default `'default'`), `schema_id` (e.g.
  `itsm.incident.created/v1`); existing rows are backfilled in place
  (`schema_id = event_type || '/v' || event_version`); `event_id`,
  `aggregate_sequence` and all existing events are preserved. New table
  `event_schemas` (event_type, version, schema_id UNIQUE, compatibility,
  created_at, superseded_by), seeded with **141 event types at v1**
  (incidents 18, changes 26, problems 10, requests 13, CMDB 12, catalog
  2, SLA 6, approvals 5, knowledge 4, notification 1, integrations /
  sync / webhook 19 — seeded, not emitted in Step 5, no adapters exist —
  AAA/security 21, network 3, custom-field 3).
  `molecule.network.device_backup_completed/failed` are deliberately
  NOT seeded (reserved, never faked). Unknown/future versions are
  refused at emission (`VALIDATION_FAILED`), never silently accepted.
  **Envelope on read is the architecture doc §4 shape, with snake_case
  keys** (`event_id`, `event_type`, `event_version`, `occurred_at`,
  `producer`, `source`, `workspace`, `entity {type, id, aggregate_id}`,
  `actor`, `correlation_id`, `causation_id`, `aggregate_sequence`,
  `payload`, `metadata {schema_id, instance_id, api_version}`, plus
  `status`, `attempts`, `dispatched_at`, `last_error`) — this is the
  Step 2 wire shape, unchanged by Step 5; `schema_id` lives in
  `metadata` only, there is no top-level `schema_id` key. Every other
  Step 5 return shape is camelCase (`outbox.status`, `outbox.dispatch`,
  `events.schema.*`, `events.rules.*`, `events.dlq.list`,
  `events.kafka.*`). The TypeScript `OutboxEvent` type in
  `src/shared/ipc.ts` is camelCase (pre-existing Step 2 type); the
  renderer normalizers accept both casings (`pick(r, "eventId",
  "event_id")` in `src/renderer/lib/step5.ts`) — do not "fix" one side
  without the other. A fresh `corr_<uuid>` correlation_id is minted
  when none is supplied; `causation_id` is null except on events an
  ECA action emits, where it is the triggering event's id.
- **One shared enqueue path.** `enqueue_event_for` /
  `enqueue_event_for_actor` (`rust/src/itsm.rs`) is the single envelope
  emitter for ITSM and AAA. Payload allow-list per event family
  (family base set + `COMMON_KEYS` — `events.schema.get` returns the
  sorted union via `declared_fields`, i.e. exactly what validation
  accepts); any secret-named key (`password`/`secret`/`token`/`seed`/
  `apikey` substring, bare `key`, `*_key`, `key_id`) is refused at
  emission (fail-closed), never stripped silently. Payloads carry
  ids/states/codes only — no free text, no secrets, no Layer-3
  snapshots, attachments by reference only. 256 KiB soft cap.
- **AAA emission retrofit (the Kafka mandate).** Every AAA domain
  operation writes a versioned event in the same transaction as the
  state change, using catalogue §10 names (audit actions unchanged;
  events are in addition to audit rows). Catalogue §10 names no
  user/role/group/config/secret-create events, so Step 5 adds these
  (all seeded): `molecule.security.user_created`, `user_updated`,
  `role_created`, `role_updated`, `role_deleted`, `password_changed`,
  `mfa_changed`, `recovery_codes_regenerated`, `settings_changed`,
  `secret_created`, `secret_deleted`,
  `molecule.network.aaa_config_changed`,
  `molecule.network.server_group_changed`. Login-failure events for
  attempts with **no state change** (unknown user, disabled account,
  locked-account attempt, MFA failure) are emitted best-effort
  (`let _ =`); the audit row is authoritative. Secret events identify
  secrets by `id` + `name` only — `secretId`/`secretName` are refused
  by the secret scan, and secret values never enter any event. Per-module
  emission table:
  `docs/itsm/MOLECULE_ITSM_EMISSION_CHECKLIST.md`.
- **Dispatcher + DLQ + replay.** `itsm.outbox.dispatch` is now a real
  dispatcher: per-consumer delivery tracking table `event_deliveries`
  (event_id, consumer, status pending/dispatched/failed/dead_letter,
  attempts, next_attempt_at, last_error). Consumers: `eca` (rules
  engine), `local-sweep` (bookkeeping), `kafka` (only when a broker is
  configured — otherwise no kafka deliveries are created). Dispatch
  processes pending events in creation order (single-threaded sweep
  preserves per-aggregate sequence order). Bounded retry: exponential
  backoff with jitter, 60 s cap, max 10 attempts, then `dead_letter`
  with last error + attempt count preserved; terminal errors dead-letter
  immediately. `itsm.outbox.retry` (requeue failed/dead_letter, reason
  required), `itsm.outbox.discard` (terminal discard, reason required,
  row never deleted), `itsm.outbox.replay` (re-emit by
  aggregate/event-type/time-window, **same event_ids**, reason required,
  bounded batch 100, no replay-everything without a scope) — all three
  permission-gated (`events:manage`) and audited with the reason.
  `events.dlq.list` filters by consumer/event type. **This CLOSES the
  Step 2 "no dead-letter producer" open item.** Dispatch gating:
  `require_any([events:manage, itsm.incident:write])` — Operator keeps
  the Step 2 dispatch ability; retry/discard/replay are strictly
  `events:manage`. `outbox_list` keeps the Step 2 bare-array return
  shape; `events.list` (new) returns `{events, total, limit, offset}`
  where `total` is the filter-wide match count (added in the
  verification pass, 2026-12-01); the `module` filter maps documented
  module names to event-type prefixes (`itsm` → `itsm.%`, `security` →
  `molecule.security.%`, `network` → `molecule.network.%`, `aaa` →
  `molecule.security.%` OR `molecule.network.%`, `secrets` →
  `molecule.security.secret_%`; unknown values keep prefix-match).
- **ECA rules engine (in-engine, ITSM aggregates only).** Tables
  `eca_rules` (id, name, version, trigger_event_type, condition_json,
  actions_json, enabled, created_by, created_at, updated_at),
  `eca_rule_versions` (old versions retained on update),
  `eca_rule_runs` (id, rule_id, rule_version, triggering_event_id,
  correlation_id, condition_result, action outcomes, duration_ms,
  created_at). Condition language: field paths over event fields +
  `payload.*` (dot notation), operators `== != < <= > >= in contains
  exists`; AND/OR/NOT groups, nestable; validated at save time.
  **Time-window/correlation conditions parse but are EXPLICITLY refused
  with `UNSUPPORTED_CAPABILITY` + explanation** (later shared phase).
  `exists` treats null as not-existing. Actions (only these two):
  `sla.evaluate` (calls the Step 4 evaluator with entityType/entityId
  from the triggering event) and `notification.send` (emits an
  `itsm.notification.sent` event — notification IS an outbox event, not
  a toast; payload carries recipient type/id + subject reference, never
  secrets). Each action emits its own event with `causation_id` =
  triggering event and the same `correlation_id` — for `sla.evaluate`
  this is threaded through `evaluate_sla_internal`'s new `causation`
  parameter via `enqueue_caused` (`rust/src/itsm_step4.rs`); direct
  `itsm.sla.evaluate` calls pass `causation: None`. Loop guard: max
  chain depth 5 (enforced), and a rule never fires on an event whose
  causation chain already contains a run of the same rule. Rules
  evaluate on dispatch (consumer `eca`), not inline in the domain
  transaction. Rule-action failures are recorded in `eca_rule_runs` and
  do NOT fail the `eca` delivery. Service identity: `system:eca`
  (identity string + minimal permissions it needs — the full
  identity/authorization model is Track B's design note).
  **Seed rules (exactly 4, enabled by default):**
  (1) `itsm.sla.evaluate-on-incident-created` — WHEN
  `itsm.incident.created` → `sla.evaluate` on the incident;
  (2) `itsm.sla.breach-notify` — WHEN `itsm.sla.breached` →
  `notification.send` to the assignment group + manager refs from the
  payload (fires once per breach-transition event, never re-spams on
  re-evaluation); (3) `itsm.change.approved-reminder` — WHEN
  `itsm.change.approved` AND the change has no scheduled window
  (`payload.scheduledStart` present-but-null, so `exists:false`
  matches) → `notification.send` to the requester/owner;
  (4) `itsm.knowledge.published-notify` — WHEN
  `itsm.knowledge.published` → `notification.send` to the article
  author + linked-record owners named in the payload. No cross-module
  rules, no scheduled triggers, no multi-step orchestration, no device
  execution. Kafka is NEVER the workflow engine.
- **Kafka producer trait (feature-flagged, disabled by default, no
  client crate).** `rust/src/kafka.rs`: `trait KafkaProducer {
  publish(topic, key, payload); health() }` + `NoopProducer`
  (not-configured). Config table `kafka_config` (broker address, tls
  bool, sasl mechanism + username, password as SECRET REFERENCE only —
  never a value). Topic mapping exactly per catalogue §11 (one topic
  per family, key = aggregate ID); `itsm.notification.*` has NO topic
  in §11, so no topic is guessed — a kafka delivery for a notification
  event fails terminally (DLQ), it is never published. Methods:
  `events.kafka.status` (states `not-configured` /
  `configured-no-client` / `connected` / `degraded` / `unavailable` —
  with no client crate approved, a configured broker honestly reports
  `configured-no-client`, never `connected`; the state is derived from
  `NoopProducer.health()`), `events.kafka.configure` (Admin /
  `events:manage`, validates broker shape `host:port`, refuses a
  password value — only `passwordSecretRef` — never claims
  connectivity). Health entries: `health.list` gains
  `event-dispatcher` and `kafka-producer`; the `itsm-outbox` entry
  carries DLQ counts + oldest pending age. No broker is ever contacted
  in tests or by default. Kafka deliveries for a configured broker fail
  retryably via `NoopProducer` (up to 10 attempts, then DLQ).
- **Permissions (minimal additive set; Track B writes the matrix):**
  `events:read`, `events:manage` (37 total permissions). Admin holds
  all; Operator `events:read` (21 total); Read-Only `events:read`
  (12 total); Approver `events:read` (10 total).
- **Step 5 gap fills (found by the audit, fixed in-engine, not noted):**
  every Step 2–4 mutation now emits an event in the same transaction —
  change approval revoke, problem sub-actions (link/unlink incident,
  action items, evidence, change link, comments), catalog
  activate/deactivate, request task/comment/attachment,
  `createChangeFromRequest` request-side link, CMDB class create +
  CI merge, generic `setCustomFieldValue` (value never emitted),
  SLA policy/calendar create/update/deactivate + pause/resume,
  knowledge submit/archive/expire/feedback/link, custom-field
  definitions (`itsm.customfield.created/updated/deprecated`), change
  calendar entries + templates, `checkConflicts` write side effect.
  Defect fixed in passing: incident `setCustomFieldValue` emitted the
  old/new field VALUES into the outbox (arbitrary user data, may hold
  secrets) — it now emits only the field key and definition version.
  Behaviour changes to note: `users_update` UPDATE errors now surface
  instead of being swallowed (the old code ran each update in its own
  autocommit with `let _ =`); `evaluate_sla_internal` gained a
  `causation` parameter (see ECA above); `events.schema.get` returns
  the family ∪ `COMMON_KEYS` field union (`declared_fields`), not just
  the family slice.
- **Verification (2026-12-01, Track A + coordinator pass):** `cargo test --release` —
  117 passed (43 unit + 14 engine + 23 change + 22 step4 + 15 Step 5
  integration tests in `rust/tests/itsm_step5_tests.rs`:
  envelope + registry, per-aggregate ordering, atomicity, AAA
  checklist, lockout, all 4 seed rules, negative firing, loop guard,
  rules CRUD/validation/dry-run, Kafka honesty, DLQ/retry/discard/
  replay, plus `events_list_total_and_module_mapping` and
  `rules_get_returns_recent_runs`); `cargo clippy --release --all-targets` — zero warnings;
  `cargo fmt --check` — clean; `npm run typecheck` and `npm run build` —
  **pass** after the coordinator fixed the two Track C preview literals
  (`PREVIEW_OUTBOX_STATUS`, `dispatchOutbox` fallback in
  `src/renderer/lib/api.ts`). The Step 5 `events.*` / outbox / ECA / Kafka preload
  pass-throughs typecheck; Track C's `Step5Bridge` names were matched
  (`replayOutbox`, rule methods take `ruleId`, `updateEcaRule` does not
  rename — the engine takes `ruleId`, not `id`). Coordinator's own stdio
  smoke test (fresh throwaway dir): admin 37 permissions, schema
  registry 141 types, Kafka `not-configured`, 4 seed rules, login
  success/failure events, incident → ECA rule 1 run recorded with
  `sla.evaluate: 2 target(s)`, DLQ discard → retry → discard, audit
  chain valid, clean exit 0; fresh DB migrates to v7 with
  `event_deliveries` / `eca_rules` / `eca_rule_runs` / `kafka_config`
  present.
- **Open items / honest limits (Step 5):**
  - Chain-depth guard (max 5) is enforced in `run_eca_rules` but is NOT
    reachable with the two Step 5 action types (each rule fires at most
    once per causation chain, so chains stay short); the
    already-in-chain loop guard IS integration-tested
    (`eca_loop_guard_same_rule_fires_once_per_chain`). The Kafka
    10-attempt retry exhaustion path is not wall-clock driven in tests
    (backoff would take ~4 minutes); the DLQ is reached via
    retry+dispatch cycles instead (retry resets `next_attempt_at`, so
    each cycle adds one attempt — `dlq_retry_discard_replay`). Before
    the Kafka expansion (2026-12-02) the DLQ was reached via a
    terminal delivery failure instead (notification events had no
    Kafka topic); that path no longer exists for notifications.
  - A seeded default SLA policy (`sla-incident-default`, 15/240 min)
    wins the applicable-policy lookup (`ORDER BY name ASC`) unless the
    record pins `slaPolicyId` — the Step 5 breach test pins it.
  - `itsm.notification.sent` has a Kafka topic since the Kafka
    expansion (2026-12-02): `molecule.itsm.notifications.v1`
    (catalogue §11 / §18.2); with a broker configured but no client
    crate, notification deliveries fail retryably and dead-letter
    only after 10 attempts — see Kafka above.
  - The `OutboxEvent` TypeScript type is camelCase while the engine
    envelope is snake_case (Step 2 heritage) — see envelope bullet.
  - Step 2 "no dead-letter producer" open item: **CLOSED** by this step.
- **Verification reconciliation (2026-12-01, coordinator pass):** the
  two Track C preview literals that blocked `npm run typecheck`/`build`
  were fixed (`PREVIEW_OUTBOX_STATUS` gains `perConsumerPending: {}` +
  `deadLetterDeliveries: 0`; `dispatchOutbox` preview gains
  `deadLettered: []` + `perConsumer: {}`) — both gates now pass.
  `events.list` gained the filter-wide `total` and the module-name →
  prefix mapping above (regression tests
  `events_list_total_and_module_mapping`,
  `rules_get_returns_recent_runs` in `rust/tests/itsm_step5_tests.rs`;
  115 → 117 tests). `events.rules.get` now returns `recentRuns`
  (latest 10 from `eca_rule_runs`, newest first) as the brief specified.
  `events.rules.test` gates on `events:read`, not the brief's
  `events:manage` — the engine implements the read gate (a dry-run
  executes nothing) and the UI was aligned to it; recorded here as an
  accepted deviation. `events.rules.update` takes no `version` and
  cannot rename (engine bumps the version) — accepted deviation,
  recorded here. The ECA design note's "notification sink does not
  exist" caveat was WRONG and corrected: `notification.send` emits
  `itsm.notification.sent` into the outbox with `causation_id` (verified
  in `rust/src/events.rs` and by a live DLQ probe); rules 2–4 execute.
  Matrix OPEN-11/12/19 closed by implementation evidence (approved
  payload carries `scheduledStart`, `exists` treats null as absent;
  only `itsm.sla.breached` is emitted; `itsm.knowledge.publish` emits
  `itsm.knowledge.published`); OPEN-10 narrowed to fan-out/inbox.
  `itsm.notification.*` gained its Kafka topic in the Kafka
  expansion (2026-12-02, `molecule.itsm.notifications.v1`) — with a
  broker configured, notification deliveries fail retryably (no
  client crate) and dead-letter after 10 attempts, not terminally.
  The topic decision is closed by that expansion; the producer
  itself is still OPEN-13.

TypeScript types for all of the above live in `src/shared/ipc.ts`
(`EventSchema`, `EventsListResponse`, `DlqEntry`, `EcaRule`,
`EcaRuleTestResult`, `KafkaStatus`, `OutboxRetryResult`,
`OutboxDiscardResult`, `OutboxReplayResult`, extended `OutboxStatus` /
`OutboxDispatchResult`, `UNSUPPORTED_CAPABILITY` error code); the
preload bridge (`src/preload/preload.ts`) exposes them as pass-throughs
(`listEvents`, `getEvent`, `listEventSchemas`, `getEventSchema`,
`listDlqEntries`, `listEcaRules`, `getEcaRule`, `createEcaRule`,
`updateEcaRule`, `enableEcaRule`, `disableEcaRule`, `testEcaRule`,
`getKafkaStatus`, `configureKafka`, `retryOutboxEvent`,
`discardOutboxEvent`, `replayOutbox`, plus extended `listOutboxEvents`
/ `dispatchOutbox`). Renderer wrappers are Track C's
(`src/renderer/lib/api.ts` Step 5 section + `src/renderer/lib/step5.ts`,
pages `Events.tsx` / `Outbox.tsx`).

## ITSM Step 6 — global search: SQLite FTS5 provider + event-driven indexer (additive, apiVersion "1")

Engine implementation in `rust/src/search.rs` (FTS5 provider, event-driven
indexer as the `search-indexer` Step 5 dispatcher consumer, fail-closed
redaction, versioned per-type field mappings) and `rust/src/migrations.rs`
(migration v8: `search_documents` + standalone `search_documents_fts`
(no triggers), `search_mappings` seeded at v1, `search_schema_versions`,
`search_index_state`; `itsm.incident.sla_breached` marked superseded by
`itsm.sla.breached`, closing the Step 5 open item). `rust/src/engine.rs`
seeds `search:admin` in `ALL_PERMISSIONS`. No new crates (FTS5 comes with
rusqlite bundled); no Elasticsearch (Step 11), no Laya/ML.

**Landed state (Track A, 2026-12-01):** commits `662a43f` (engine +
migration v8 + wiring) and `97694fa` (integration tests + defects
found by them + IPC reconciliation). `mod search` is in
`rust/src/main.rs`, all six methods are dispatched in
`rust/src/handlers.rs`, and the wire shapes below are VERIFIED
against the live handlers by 11 stdio integration tests in
`rust/tests/itsm_step6_tests.rs` (plus 53 unit tests in
`rust/src/search.rs`). The renderer normalizers
(`src/renderer/lib/search.ts`) accept both snake_case and camelCase
wire shapes plus the engine's `molecule_id` / `source_id` / `status`
field names. What is verified against `rust/src/search.rs` (engine
is the authority):

- **11 record types, not 10:** `RECORD_TYPES` is incident, change,
  problem, request, cmdb, knowledge, audit, user, device, secret,
  **role** (the brief requires roles indexed from role events). The
  Track B `SearchRecordType` union gains `role` by the same additive
  change; `search.status` counts and the mappings seeds cover all 11.
- **Permissions:** there is deliberately NO `search:read` permission.
  Search is gated by each record class's existing `:read` permission
  (`read_permission` / `can_read` in search.rs; user/device/role use
  any-of gates — `user:admin` / `service:admin` / `role:admin` or
  `aaa.intent:read`). `search:admin` (Admin only) gates reindex /
  reconcile / mapping updates.
- **Elasticsearch:** the ES provider is a stub reporting
  `{state: "not-configured", note: "Elasticsearch is not configured in
  this build (Step 11). Search is served by the local SQLite FTS5
  provider; nothing is sent to an external cluster."}` (shared by
  `search.status` and health). Step 6 always serves FTS5.
- **`search.query` freshness:** bounded synchronous catch-up (cap 200
  search-consumer deliveries + audit sweep + backfill batch) before the
  FTS5 query; the response returns the remaining `lag` (pending
  search-consumer events) so staleness is always visible. `lag`
  counts outbox rows with no `dispatched` search-indexer delivery
  (deliveries are created lazily, so counting deliveries alone reads
  0 for emitted-but-undispatched events); dead-lettered events stay
  counted. Audit rows have no events and are indexed by a sweep in
  the same catch-up (a documented deviation from pure event-driven
  indexing). An empty/missing query is valid and returns empty
  results (the catch-up still runs, so lag stays fresh).
- **Query path:** provider pre-filter → engine re-fetch by Molecule ID
  → permission revalidation with the same check as a direct read.
  Candidates failing re-fetch/revalidation are dropped SILENTLY (no
  hidden-result counts — decided behaviour). Snippets are built from
  the re-fetched record's permitted fields only, never from raw index
  content; snippet length is bounded (200 chars); content is escaped.
  BM25 ranking, title weight 10.0 / body 1.0, tokenizer `unicode61
  remove_diacritics 2`, `prefix='2 3 4'`; unquoted multi-word input is
  an implicit AND, quoted input is a phrase query; max 10 query terms.
  Query words split on non-alphanumeric boundaries, mirroring FTS5
  tokenisation (`quokka-secret` → `quokka* secret*`); FTS5 operator
  words (`OR`/`AND`/`NOT`/`NEAR`) are emitted quoted so they match
  literally instead of acting as operators.
- **Redaction is fail-closed** (versioned pattern list, redaction
  failure dead-letters the event immediately, never indexes
  unredacted). No secrets in the DB or index (metadata only).

The six methods (verified live-handler shapes; engine extras are
optional fields the UI may ignore):

- `search.query` {query, recordTypes?, state?, assignee?, owner?,
  category?, dateFrom?, dateTo?, limit?, offset?} →
  {results: [{recordType, recordId, number, title, snippet, state,
  rank, updatedAt}], total, lag, provider: "fts5", degraded: false}
- `search.status` → {provider: "fts5", capabilities, elasticsearch:
  {state: "not-configured", note}, counts: {incident, change,
  problem, request, cmdb, knowledge, audit, user, device, secret,
  role}, lastIndexedEventId, pendingEvents, lag, integrity,
  schemaVersion, schemaCurrent, redactionVersion, sqliteVersion,
  mappingVersions, backfill: {done, indexed, total},
  staleMappingRows, degraded: false}
- `search.reindex` {recordType?} (`search:admin`, audited) →
  {recordType, indexed, durationMs, total, skipped, drift, status:
  "completed" | "completed-with-drift"} — in-place rebuild in v1
  (delete scope + re-insert), verified by a post-rebuild
  reconciliation. Unindexable (poison) records are skipped, counted,
  and left as remaining drift with status "completed-with-drift" —
  they never fail the whole call (coordinator verification fix,
  2026-12-01; regression test
  `poison_record_does_not_abort_reindex_or_reconcile`).
- `search.reconcile` (`search:admin`, audited) → {checked, missing,
  stale, removed, failed, drift} — `missing`/`stale`/`removed` count
  records found and repaired; `failed` counts records whose document
  could not be built at all (e.g. redaction failure) — left
  unindexed and counted in remaining `drift`; one poison record
  never aborts the run. `drift` is the *remaining* drift after repair.
- `search.mappings.list` (session-readable) → [{recordType,
  mappingVersion, textFields, filterFields, neverIndexed}]
- `search.mappings.update` {recordType, textFields?, filterFields?,
  neverIndexed?} (`search:admin`, audited; bumps the mapping
  version; rows on the old version become stale drift) → the updated
  mapping

`search.status` and `search.mappings.list` are session-readable by
any signed-in user; counts are `null` for types the caller cannot
read (no `search:read` permission exists). `search.query` is
permission-aware per record class.

TypeScript types live in `src/shared/ipc.ts` (`SearchRecordType`,
`SearchResult`, `SearchQueryRequest/Response`, `SearchStatus`,
`SearchReindexResult`, `SearchReconcileResult`, `SearchMapping`); the
preload bridge exposes them as pass-throughs (`searchQuery`,
`getSearchStatus`, `reindexSearch`, `reconcileSearch`,
`listSearchMappings`, `updateSearchMapping`). Renderer wrappers are
Track B's (`src/renderer/lib/api.ts` Step 6 section +
`src/renderer/lib/search.ts`, pages `Search.tsx` /
`SearchStatus.tsx`, header box
`src/renderer/components/GlobalSearchBox.tsx`). The UI treats the
status page as Admin-visible; the engine actually serves
`search.status` / `search.mappings.list` to any signed-in user
(counts null for unreadable types), so that gate can be loosened.
The UI never gates the search box on a `search:read` permission,
which does not exist. The brief specifies a read-only mappings view,
so the UI deliberately does not call `search.mappings.update` — the
method exists in the engine, `ipc.ts`, and preload for Admin use.

**Defects found by the Step 6 integration tests and fixed in the
engine (commit `97694fa`):** (1) `build_problem` read `known_error`
as TEXT — it is an INTEGER flag in `itsm_problems` — so no problem
was ever indexed (every problem delivery failed with `Invalid column
type Integer at index: 4, name: known_error`; the backfill stalled
with the problem unindexed). Fixed to index `root_cause` /
`workaround` text. (2) Lag counted dispatcher deliveries (created
lazily) and read 0 for emitted-but-undispatched events; it now
counts outbox rows with no `dispatched` search-indexer delivery.
(3) Backfill progress undercounted records indexed via the event
path in the same catch-up, so backfill never reported done; progress
is now measured against rows remaining. (4) The query builder
joined hyphenated words (`quokka-secret` → `quokkasecret`,
matching nothing); words now split on non-alphanumeric boundaries.
(5) Empty queries were rejected; they now return empty results.

**Open items carried from Step 6 (not decided here):** audit-sweep
failures advance the high-water mark (failed audit rows stay
unindexed until reconcile flags them); no
`molecule.security.user_deleted` event exists (no `users.delete`
method), so a deleted user leaves the index only via
reconcile/backfill; reindex is in-place, not a shadow-table swap
(future optimisation for large corpora). Full list + the versioned
allow-list mappings and redaction pattern list v1:
`docs/itsm/MOLECULE_ITSM_SEARCH_MAPPINGS_V1.md`.

## ITSM Step 7 — adapter framework: registry, connections, mapping, inbound-only sync, generic REST/OpenAPI (additive, apiVersion "1")

Engine implementation in `rust/src/itsm_step7.rs` (~4,000 lines) and
`rust/src/migrations.rs` (migration v9: 11 tables —
`integration_adapters`, `integration_instances`,
`integration_connection_tests`, `integration_capabilities`,
`integration_mappings`, `integration_correlations`,
`integration_snapshots`, `integration_sync_runs`,
`integration_review_queue`, `integration_quarantine`,
`integration_generic_definitions`; 10-platform registry seeded;
3 new event types registered). `rust/src/engine.rs` seeds
`integration:admin` (Admin only) and `itsm.sync:manage` (Admin +
Operator) in `ALL_PERMISSIONS`. No new crates: the HTTP client is
std-only (`TcpStream`, loopback only) — there is no TLS client crate
in this build, so `https:` is refused as typed
`unsupported_capability` (OPEN-7-1). No Elasticsearch, no Laya/ML,
no new mandatory infrastructure.

**Landed state (2026-12-01):** commits `412db46` (engine), `1dd4b20`
(9 stdio integration tests + defects found by them), `f0d0d34`
(IPC contract + UI). `mod itsm_step7` is in `rust/src/main.rs`, all
28 methods are dispatched in `rust/src/handlers.rs`, and the wire
shapes in `src/shared/ipc.ts` are VERIFIED against the live handlers
by 9 stdio integration tests in `rust/tests/itsm_step7_tests.rs`
(plus `scripts/step7-verify.mjs`: 36 engine checks against the built
binary + 7 headless-Electron CDP checks, 0 failures, 5 screenshots
in `docs/screenshots/step7/`).

28 methods: `integration.adapters.list`,
`integration.instance.create/list/get/update/delete/testConnection`,
`integration.capabilities.list/discover`,
`integration.mapping.create/list/get/activate/validate`,
`integration.sync.run/listRuns/getRun`,
`integration.review.list/resolve`,
`integration.correlation.list/link`, `integration.snapshot.get`,
`integration.generic.importOpenApi/listDefinitions/getDefinition/testConnection/dryRun`,
`integration.health.list`.

What is verified against `rust/src/itsm_step7.rs` (engine is the
authority):

- **Registry:** 10 adapters; only `generic-rest` is `implemented`
  (v1.0.0, floor `3.x`). The 8 platform adapters are registered
  `not-implemented` (Step 8, D-12 order); `custom-sdk` is post-v1
  (S-09). SMAX has no version floor (minApiVersion `""`).
- **Permissions:** `integration:admin` (Admin only) administers
  instances/credentials, runs connection tests, imports OpenAPI,
  opts into trusted auto-import, reads Layer-3 snapshots.
  `itsm.sync:manage` (Admin + Operator) configures mappings,
  discovers capabilities, runs sync, resolves review items, links
  records. Reads need one of the two; only
  `integration.adapters.list` is session-readable. This resolves the
  matrix's OPEN-5 marks; the split needs user confirmation
  (matrix §3.9 Step 7 decision note). Existing databases do NOT
  auto-seed the new grants on upgrade (Step 2 precedent — OPEN-7-2).
- **Connection testing:** typed report (reachable / auth / version /
  latency / typed error code), recorded, never faked. Below-floor
  API versions refused at create time (S-08). Plaintext HTTP only to
  loopback behind the explicit permission-gated setting naming the
  endpoint (D-18). Standard CA validation, no TLS pinning (D-14).
- **Mapping:** S-01 enforced at validation (writes into unowned
  fields refused); S-03 never-inbound fields (`approvalState`,
  execution/verification state, audit fields) refused with the S-03
  reason. Unknown external fields quarantined (visible, never
  silently dropped). Mapping versions stored and audited; a change is
  a versioned operation.
- **Sync (inbound-only, D-13):** poller with pagination,
  100-page/10k-record caps, dedup/echo skip, loop circuit breaker
  (3), 429 + Retry-After backoff with instance-level gate. S-02:
  manual review by default, trusted auto-import an explicit audited
  Admin opt-in, trusted list starts empty. S-04: owner-wins per
  field, global LWW forbidden, contested same-field with no
  ownership rule → manual review queue (old / incoming / current /
  ownership / proposed resolution, all five). 1:1 correlation per
  instance; no relay sync. Imported records are external-owned
  read-only mirrors; Molecule edits refused with the owner named
  (PERMISSION_DENIED). Attachments by reference only (S-05). No
  outbound send path; no webhook listener ships (security design
  only: `docs/itsm/MOLECULE_ITSM_STEP7_WEBHOOK_DESIGN.md`).
- **Error taxonomy:** typed codes (`connection_error`,
  `authentication_error`, `version_error`, `validation_error`,
  `rate_limited`, `not_found`, `conflict`,
  `unsupported_capability`, `timeout`, `unknown_error`) with
  `retryable`; connection-test reports use the wire codes
  `auth_failed` / `version_unsupported`. No numeric quota is coded
  against any platform.
- **Generic REST/OpenAPI (roadmap puts it in Step 7):** paste-only
  import, OpenAPI 3.x only, 5 MiB / 50-depth / 100k-node bounds,
  remote `$ref` refused, explicit endpoint selection (default none),
  host allowlist with no wildcards, allowWrite/allowDelete default
  false, dry-run preview including the reverse transformation. URL
  fetch not implemented (OPEN-7-5).
- **Events:** 3 new types registered in migration v9
  (`itsm.integration.connection_tested`,
  `itsm.integration.mapping_changed`,
  `itsm.integration.review_required`); all other Step 7 event types
  were already registered in migration v7. Payloads carry
  ids/states/codes/counts only — no secrets, no free text.
- **Capability states** are spec §6.2 verbatim (7 states);
  `unknown` never renders as supported and never permits a write.
  Discovery probes live (`supported_verified`) or records declared
  but unprobed (`supported_untested`).
- **Step 7 scope limit:** the poller imports incidents only; other
  aggregates' mappings can be defined and validated, but sync
  refuses non-incident aggregates with typed `unsupported`.

**Defects found by the Step 7 integration tests and fixed in the
engine (commit `1dd4b20`):** (1) S-03 refusal reported
`approvalState` as "not a canonical field" instead of the S-03
reason — NEVER_INBOUND is now checked before canonical-field
membership. (2) A successful generic connection test did not record
the instance-level test result, so the S-02 trust opt-in could never
be satisfied — it now writes the test row, instance result/health,
and emits `itsm.integration.connection_tested`. (3) Manual
correlation links seeded an empty ancestor, so every field looked
contested on first poll — links now seed `last_synced_json` from the
current Molecule record, and local priority is compared in canonical
vocabulary (P1→critical, P2→high, P3→medium, P4/P5→low). (4)
Conflict resolution wrote the new synced value but not the new
external version, so the next poll re-applied the incoming value —
resolution now also advances `last_external_version` from the review
item's snapshot (sync doc §5: resolution must not re-trigger the
same conflict). (5) Two pre-existing migration tests broke on v9:
the event-registry count moved 141→144 and the throwaway
failing-migration version moved 9→10.

**Open items from Step 7 (not decided here):** OPEN-7-1 no TLS
client crate — `https:` refused; real (non-loopback) platform
connections need an approved TLS-capable HTTP client crate (e.g.
ureq + rustls). OPEN-7-2 built-in role grants do not auto-seed on
upgrade. OPEN-7-3 outbox DLQ has no per-instance column, so health
reports DLQ as a global total with scope named. OPEN-7-4 no outbound
send path in Step 7 (inbound poller only; reverse transformation
exists as dry-run preview). OPEN-7-5 OpenAPI URL fetch not
implemented (paste-only). The review kind for held imports is
`import` (not `untrusted_import`). Step 2 open items carried
forward where still open (OPEN-8 Approver has no
`itsm.incident:read`; Approver `itsm.change:read` companion needs
confirmation; `change:approve` vs `itsm.change:approve` distinct;
high-risk for R2 = high/critical; emergency freeze override, 24h
retrospective-approval default, ECA expiry; closed-reopen semantics;
chrono-tz approval; catalog conditional fields do not round-trip;
CMDB scope note; pause accounting whole-minute truncation;
same-transaction kill-mid-write crash test not performed; Kafka
10-attempt exhaustion not wall-clock driven; OPEN-13 Kafka client
crate pick (rdkafka 0.39.0, needs approval); OPEN-9 events:manage
choice; notification Kafka topic decision).

## ITSM Step 8 — external adapters: the 8 platform adapters (additive, apiVersion "1")

Engine implementation in `rust/src/itsm_step8.rs` (~1,700 lines:
per-adapter static profiles, auth headers, list URLs, record
extraction/flattening, pagination, error mapping, capability
discovery helper, default incident mappings, profile JSON, two IPC
handlers, unit tests) on top of the Step 7 framework, plus platform
branches in `rust/src/itsm_step7.rs` (auth-method validation at
instance create, profile test path + Accept override in the
connection test, platform probe in capability discovery, platform
list/pagination/extraction/error mapping in the poller) and migration
v10 in `rust/src/migrations.rs` (UPDATEs only — flips the seven
adapters to `implemented`/`1.0.0`, updates the SMAX note with the
gate reason). No new crates; no new permissions; no new mandatory
infrastructure; no TLS client crate (OPEN-7-1 still stands, so
`https:` is still refused and real platform connections cannot work
yet).

**Landed state (2026-12-01):** engine + IPC + UI + tests + docs in
the working tree (commits to follow). `mod itsm_step8` is in
`rust/src/main.rs`, both new methods are dispatched in
`rust/src/handlers.rs`, and the wire shapes in `src/shared/ipc.ts`
are VERIFIED against the live handlers by 5 stdio integration tests
in `rust/tests/itsm_step8_tests.rs` (plus
`scripts/step8-verify.mjs`: 108 engine checks per adapter against
the built binary with a loopback stub mimicking each platform's
auth/list shapes + headless-Electron CDP checks, 0 failures, 5
screenshots in `docs/screenshots/step8/`). Full per-adapter detail:
`docs/itsm/MOLECULE_ITSM_STEP8_ADAPTERS.md`.

2 new methods (both read-only, any signed-in user — the data is
public dossier material, not tenant data):
`integration.adapter.profile` (full per-platform profile:
auth methods, list/test paths, pagination, envelope keys, Accept
override, default 429 retry, error/rate-limit notes, capability
declarations with dossier basis + limits, conditions, confidence;
SMAX returns `gated: true` with the S-08 reason and its dossier
capabilities for display only),
`integration.adapter.defaultMapping` (default incident mapping;
typed `unsupported` for SMAX and for non-incident aggregates).

Registry after v10 (D-12 order): ServiceNow `v2`, BMC Helix `26.2`,
Jira Service Management Cloud `v3`, ManageEngine `v3`, Ivanti
`odatav2`, Freshservice `v2`, SolarWinds `v2.1` — all `implemented`
`1.0.0`; OpenText SMAX `not-implemented`, gated (S-08: no version
pinnable from verified docs — the API is versioned by product
release, not by URI, and has no version endpoint; a web-research
attempt on 2026-12-01 confirmed this). Default incident mappings
are starting templates, not verified schemas (field names, choice
values, statuses per-tenant; unmapped enum values flagged, never
guessed); all fields inbound + external-owned (S-01/S-03). The
poller stays incidents-only; no webhook listener ships (D-13);
no numeric quota is coded against any platform (only the 429
backoff default when no `Retry-After`: 300 s ManageEngine, 60 s
elsewhere). Dossier "verified (docs)" maps to `supported_untested`
until a live probe against the instance promotes `incidents.read`
to `supported_verified`. Conditionals: Helix SaaS 26.2 (S-06) and
Jira Cloud-only (S-07) depend on the user's actual estate.

**Defects found by the Step 8 tests and fixed in the build:** (1)
Step 7 latent bug — `capabilities_discover` wrote `verified_at`
(NULL for unprobed capabilities) into the NOT NULL `updated_at`
column, so discovery failed with an internal error for any instance
with unprobed capabilities (the generic path never hit it: it only
ever inserted the single probed capability) — fixed to write `now`;
(2) the connection test mapped every non-2xx status through the
generic mapper, so SolarWinds 406 reported `validation_failed`
instead of `version_unsupported` — platform instances now map
through their profile first, with the health state following the
error kind; (3) Jira flatten never lifted `reporter.displayName`
(the raw record already contains a `reporter` key); (4)
`platform_auth_header` accepted methods outside the profile — now
refused; (5) the mapping dialog's canonical dropdown offered
invalid `status` and lacked `lifecycleState` — fixed to the
engine's canonical incident fields; (6) the Integrations intro
still claimed no platform adapter is implemented; (7) the registry
offered "View profile" for generic-rest/custom-sdk, which have no
Step 8 profile — the button now shows only for the eight platform
adapters.

**Open items from Step 8 (not decided here):** OPEN-8-1 Helix
AR-JWT in-engine login + refresh not built (operator-obtained token
stored as an engine secret; Simplified REST v2 / RSSO OAuth not in
v1); SMAX version pin still gated (S-08); S-06/S-07 conditionals
await a tenant test; ManageEngine Cloud `authtoken` acceptance
unverified (contradictory dossiers); Jira approvals decision
payload shape to confirm; Ivanti field names are a starting
template (confirm against `$metadata`); SolarWinds pagination
params unverified in official docs. OPEN-7-1 still open.

## ITSM Step 9 — intelligence foundation: decision-intelligence contracts, features, evaluation, governance, feedback (additive, apiVersion "1")

Engine implementation in `rust/src/itsm_step9.rs` (~3,700 lines:
feature extraction, rules provider, orchestrator, feedback,
model governance, datasets, evaluation harness, `intel` event
consumer, unit tests) on top of the Step 5 outbox and Step 6
redaction, plus migration v11 in `rust/src/migrations.rs`
(8 new tables, seeds: 3 providers, 3 use cases, 2 rule-pack
model cards) and 26 new IPC methods in `rust/src/handlers.rs`.
One new permission, `intel:admin` (Admin only; auto-seeded on
startup via the engine's idempotent built-in role seeding, the
Step 2 precedent) — decision reads and feedback reuse the
source record's own read/write permission; provider
list/health/status need only a valid session. No new crates; no
new mandatory infrastructure; no Elasticsearch (Step 11, gated);
no Laya runtime wiring (Step 10); no cloud inference path
(D-08). Full detail: `docs/itsm/MOLECULE_ITSM_STEP9_INTELLIGENCE.md`.

**Landed state (2026-12-01):** engine + IPC + UI + tests + docs
in the working tree. `mod itsm_step9` is in `rust/src/main.rs`,
all 26 methods are dispatched in `rust/src/handlers.rs`, and the
wire shapes in `src/shared/ipc.ts` are VERIFIED against the live
handlers by 9 stdio integration tests in
`rust/tests/itsm_step9_tests.rs` (plus
`scripts/step9-verify.mjs`: 48 engine checks against the built
binary + headless-Electron CDP checks, 0 failures, 4 screenshots
in `docs/screenshots/step9/`). UI: `/app/intelligence` in the new
"Intelligence & Search" nav section (D-07) — Search and Search
Index moved out of the ITSM section into it.

Providers: `rules` `implemented`/`1.0.0` (in-process deterministic
rules — no model, no network, no confidence); `laya-onnx` and
`onnx-local` honest `not-configured` stubs (`0.0.0`, disabled).
Use cases: `incident.duplicate_detection` + `incident.classification`
`active` on rules; `change.risk` `gated` (S-14) and never
produces a score. Thresholds set in Step 9 (S-14 deliverable):
duplicate minSimilarity 0.35, maxCandidates 5; evaluation
defaults minPrecision 0.70, minRecall 0.60, minF1 0.65, maxFPR
0.25, maxAbstention 0.50. Feature extraction v1 is
allow-list-only per record type, redacted fail-closed through
Step 6 `search::redact_text`, identifiers SHA-256-hashed.
Feedback never auto-applies. Datasets (S-20) are disjoint per
use case; a secret-shaped label quarantines the dataset as a
data incident (audited). Evaluation runs held-out only, with
thresholds fixed before the run; baseline is the rules provider
itself (margin 0). The `intel` consumer generates duplicate
suggestions from new-incident events, idempotent by
`trigger_event_id`. D-08: cloud inference local-only,
allow-list empty. Contracts §5.2: auto-acceptance list empty.

**Defects found by the Step 9 tests and fixed in the build:** (1)
the S-20 secret scan flagged UUID record references as
secret-shaped (the search high-entropy rule redacts any ≥20-char
mixed-class token) — the scan now neutralises label string values
that exactly equal an existing record id, and a `duplicateOf`
referencing no existing record is a validation error; (2) the
neutralised scan copy was stored as the label, so the stored
`duplicateOf` was `"RECORD_REF"` and evaluation MRR could never
match — the original label is now stored; (3) the `approve`
contract had it backwards (reason required, no `evaluationId`) —
the engine requires `evaluationId` and never reads a reason; the
typed contract and the approve dialog now take the evaluation id.

**Open items from Step 9 (not decided here):** OPEN-9-1 no
`ort`/ONNX/tokenizer crate added — Step 10 needs the exact crate
+ version approved (as the Phase C crate list was) plus the
supply-chain choice (vendored load-dynamic vs build-from-source;
default CDN download-binaries NOT acceptable); OPEN-9-2
per-use-case evaluation thresholds are Step 9 defaults, user
confirmation welcome; OPEN-9-3 model approval reuses the
approvals *pattern* via dedicated `intel.model.approve`, not the
`aaa.approvals.*` table (no resource link) — full reuse is a
possible Step 10/12 refinement. Step 9 decision recorded in the
permission matrix (§3.11): the implemented admin permission is
`intel:admin`, not the design doc's `ml:configure` (unseeded).
OPEN-7-1, OPEN-8-1, OPEN-13 still open.

## ITSM Step 10 — Laya prototype, evaluation-only (additive, apiVersion "1")

Engine implementation in `rust/src/itsm_step10.rs` (~1,200 lines:
`LayaPrototypeProvider` implementing the Step 9 `IntelProvider`
trait, checkpoint registry, prototype-run pipeline with
calibration/abstention analysis and baseline comparison,
`laya_load_checklist` + `checklist_summary`) plus migration v12
in `rust/src/migrations.rs` (2 new tables:
`intel_prototype_checkpoints`, `intel_prototype_runs`) and 7 new
IPC methods in `rust/src/handlers.rs`. No new permission
(`intel:admin` covers the admin methods; status/checkpoint reads
need only a valid session). **No new crates** — `Cargo.toml` /
`Cargo.lock` untouched; no Laya runtime wiring; no cloud
inference path (D-08). Full detail:
`docs/itsm/MOLECULE_ITSM_STEP10_LAYA_PROTOTYPE.md`.

**Landed state (2026-12-01):** engine + IPC + UI + tests + docs
in the working tree. `mod itsm_step10` is in `rust/src/main.rs`,
all 7 methods are dispatched in `rust/src/handlers.rs`, and the
wire shapes in `src/shared/ipc.ts` are VERIFIED against the live
handlers by 5 stdio integration tests in
`rust/tests/itsm_step10_tests.rs` (plus
`scripts/step10-verify.mjs`: engine checklist against the built
binary + headless-Electron CDP checks, 0 failures, 3 screenshots
in `docs/screenshots/step10/`). UI: `/app/intelligence` — a
"Laya prototype (evaluation-only)" Card after Providers, with
Prototype + Evaluation-only badges, blocked runtime + missing
crates + load checklist + production wiring, checkpoint
identities + admin register form, prototype runs + run form, and
a run-details dialog.

Prototype harness: `intel.prototype.status` (evaluation-only,
rules stays active, runtime `not-configured`, 5 ordered load
checks, production wiring blocked, cloud not allowed);
checkpoint registry (identity only — Apache 2.0 + opset 18
only, SHA-256 NULL until verified, no artifact downloaded);
prototype runs on held-out data only — `rules` runs compute
Step 9-identical metrics plus calibration (duplicate: computed,
ECE 0.1 on the twin fixture; classification: honestly
not-applicable) and abstention analysis, with a baseline margin
vs the latest Step 9 evaluation (0 by construction until a real
model runs); `laya-onnx` / `onnx-local` runs are stored as
`blocked` with NULL metrics, never faked; `change.risk` refused
(gated, S-14). Classification fixture reproduces the Step 9
baseline exactly (macroF1 0.857, abstention 1/7); duplicate
fixture precision/recall/MRR 1.0.

**Defects found by the Step 10 tests and fixed in the build:**
(1) the run-details dialog never opened — its JSX was nested
inside the dataset-quarantine dialog's children instead of
after it (caught by the verify script's dialog checks, 2/2
failing before the fix); (2) the metrics list rendered
`latencyMs` as `[object Object]` — now p50/p95 ms; (3) a blocked
run's reason dumped the whole checklist JSON — now a
human-readable `check=status` summary; (4) the 7 prototype
methods were missing from the `MoleculeApi` interface in
`src/shared/ipc.ts` (8 typecheck errors) and the preload imports
lacked the `IntelPrototype*` types.

**Open items from Step 10 (not decided here):** OPEN-9-1 still
open — the approval proposal is recorded in the Step 10 doc §8
(`ort =2.0.0-rc.15`, `laya-onnx 0.1.0` pinned git
`github.com/NandhaKishorM/laya` commit
`e799f059b37deb8ea58a9f3232d0047cbb8915a8`, `tokenizers 0.23`;
125-package closure, zero non-permissive licences; vendored
`load-dynamic` — the default download-binaries CDN fetch FAILS
in this environment, cdn.pyke.io 403, while load-dynamic builds
and runs; `laya-onnx` itself compiled and linked in a throwaway
crate in 4m 28s). The runtime binary sourcing decision
(vendored libonnxruntime 1.31.0 vs build-from-source) is still
open alongside it. Live Laya inference could NOT be verified
without the approved crate. OPEN-9-2 and OPEN-9-3 unchanged.
Production wiring still needs the SECOND explicit approval after
prototype evaluation (standing gate 2026-12-01 04:23 IST).

## ITSM Step 11 — Elasticsearch provider, Model B first (additive, apiVersion "1")

Engine implementation in `rust/src/elasticsearch.rs` (~2,000
lines: `EsClient` over `ureq 3.5.2` + `rustls` — the conditional
approval, verified FIRST in a throwaway crate: ureq 3.5.2 MIT OR
Apache-2.0, rustls 0.23.46, webpki-roots 1.0.12, ring 0.17.14,
all permissive; standard CA validation, self-signed refused, no
plaintext fallback, no TLS pinning — pinned exactly
`ureq = "=3.5.2"`, features `["rustls"]`) plus migration v13 in
`rust/src/migrations.rs` (4 new tables:
`search_elasticsearch_config`, `search_elasticsearch_state`,
`search_es_pending`, `search_es_doc_versions`; `search_schema_
versions` gains provider `elasticsearch`, schema v1) and 6 new
IPC methods in `rust/src/handlers.rs`. No new permission
(`search:admin` covers all six ES methods). FTS5 stays the
local provider of record (`active_provider()` is still FTS5 by
design — ES is selected per-query and mirrored per-write, never
a replacement). Full detail:
`docs/itsm/MOLECULE_ITSM_ELASTICSEARCH_PROVIDER_STEP11.md`,
`docs/itsm/MOLECULE_OPENSEARCH_EVALUATION.md`,
`docs/itsm/MOLECULE_ELASTICSEARCH_LICENCE_ANALYSIS.md`,
`deploy/elasticsearch/` (Model B compose pinning
`docker.elastic.co/elasticsearch/elasticsearch:9.5.7`,
single-node, loopback-only, dedicated volume, 4 GiB budget;
OpenSearch alternative pinning `3.10.1`).

**Landed state (2026-12-01):** engine + IPC + UI + tests + docs
in the working tree. `mod elasticsearch` is in
`rust/src/main.rs`, all 6 methods are dispatched in
`rust/src/handlers.rs`, and the wire shapes in
`src/shared/ipc.ts` are VERIFIED against the live handlers by
10 stdio integration tests in `rust/tests/itsm_step11_tests.rs`
(plus `scripts/step11-verify.mjs`: engine checklist against
the built binary + headless-Electron CDP checks, 0 failures, 3
screenshots in `docs/screenshots/step11/`). UI: `/app/search`
(provider label + verbatim D-10 banner when degraded),
`GlobalSearchBox` (degraded badge with the D-10 notice),
`/app/search/status` (Elasticsearch card + administration
card: Configure / Probe / ES rebuild with scope / ES reconcile
/ Disable).

Provider: ES behind the Step 6 `SearchProvider` trait —
event-driven indexing from the Step 5 outbox (idempotency by
event id, deterministic doc id `<record_type>:<molecule_id>`,
per-aggregate ordering, per-document version guard; mirror
failure never fails the FTS5 write — durable pending queue
with backoff, drained by catch-up; replay/rebuild identical,
drift 0); D-10 degradation (ES primary when configured, FTS5
fallback, verbatim notice, 30 s circuit breaker, probe reports
`degraded` while pending rows exist); mappings extend Step 6
v1 (index `molecule_itsm_v1`, `dynamic: strict`, title^10 /
body BM25); S-19 redaction fail-closed reusing Step 6
redaction (AKIA-style values never indexed or searchable; API
key only as an `Authorization: ApiKey` header, value never
stored/logged/returned); permissions enforced in Rust
(candidates re-fetched + re-validated, snippets rebuilt from
the permitted record — field/document security is a paid ES
tier). Freshness observable via `search-elasticsearch` health
entry + per-type counts + last-indexed event id. Honest parity
differences: no ES v1 prefix search (unit-test enforced);
ES fuzzy only stub-approximated; phrase/filters/snippets match.

**Defects found by the Step 11 tests and fixed in the build:**
(1) `reconcile_es` counted numbered records as missing but
never re-indexed them (stored the UUID where `build_document`
looks up by source id); (2) probe success now resets pending
rows to due immediately (recovery stalled on a backoff computed
while the cluster was down); (3) cached per-type ES counts now
recomputed from the ES version table after every successful
mirror upsert/delete (they went stale after ordinary
mirroring); (4) the mapping unit test asserted the wrong JSON
path (`mapping["dynamic"]` vs `mapping["mappings"]["dynamic"]`
— test bug); (5) clippy `type_complexity` ×2, `for_kv_map`,
dead-code helper and `while_let_loop` in the Step 11 tests;
(6) the 6 ES methods missing from the `MoleculeApi` interface
(8 typecheck errors).

**Open items from Step 11 (not decided here):** OPEN-11-1 —
licence sign-off still needs the user: (a) ship Model B with
Elasticsearch 9.5.7 under Elastic Licence 2.0, or (b) switch
Model B to OpenSearch 3.10.1 under Apache 2.0 (evaluation:
OpenSearch is licence-clean Apache 2.0 and API-compatible
with everything the provider needs — index/search/mappings/
health — so switching is a compose-file + base-URL change, not
a rewrite; recommendation is to keep ES 9.5.7 pinned). The
licence analysis records the exact pinned distribution
(default ES 9.5.7, ELv2; last Apache 2.0 is unsupported
7.10.2; free source triple-licensed ELv2/SSPL/AGPLv3) and that
a local single-node loopback-only teaching deployment is
within what ELv2 permits — analysis, not sign-off. OPEN-11-2 —
live-cluster verification is pending on the host (Docker is
not available in this sandbox; the provider was tested only
against loopback stub HTTP servers): Model B `docker compose
up`, real indexing, real degrade behaviour, and the S-18
cold-start/RSS/index-size measurements — no S-18 figure is
published as fact. OPEN-9-1 unchanged.

## ITSM Step 12 — Advanced intelligence (additive, apiVersion "1")

Engine implementation in `rust/src/itsm_step12.rs` (~1,400
lines: thresholds, feedback summary, model comparison,
calibration fitting, change-risk gate verdict) plus migration
v14 in `rust/src/migrations.rs` (3 new tables:
`intel_comparisons`, `intel_calibrations`,
`intel_gate_verdicts`; `change.risk` gains gate defaults
`minHistoryPerClass` 30, eval thresholds 0.70/0.60/0.65/
0.25/0.50, `min_data` 30) and 12 new IPC methods in
`rust/src/handlers.rs`. No new permission (existing
`intel:admin` covers all privileged Step 12 operations;
thresholds get and gate list/get need only a valid session).
Zero new crates. Full detail:
`docs/itsm/MOLECULE_ITSM_STEP12_ADVANCED_INTELLIGENCE.md`.

**Landed state (2026-12-01):** engine + IPC + UI + tests +
docs in the working tree. `mod itsm_step12` is in
`rust/src/main.rs`, all 12 methods are dispatched in
`rust/src/handlers.rs`, and the wire shapes in
`src/shared/ipc.ts` are VERIFIED against the live handlers
by 8 stdio integration tests in
`rust/tests/itsm_step12_tests.rs` (plus
`scripts/step12-verify.mjs`: 82 checks, 0 failures — 61
engine + 21 headless-Electron CDP — 4 screenshots in
`docs/screenshots/step12/`). UI: Decision Intelligence page
gains the "Advanced intelligence (Step 12)" card
(Admin-only: feedback summary, thresholds editor,
comparison runner + provider details, calibration fitter +
bins, gate verdict + evaluate button); IncidentDetail gains
the contextual intelligence panel (UI spec §4, read-only,
links to /app/intelligence).

Triage classification (`incident.classification`, S-14 second
use case) is live on the rules provider with the same
read-only, never-auto-apply, abstention-first rules as
duplicate detection; the held-out Step 9 fixture reproduces
macroF1 ≈ 0.857, abstention 1/7. `intel.feedback.summary`
reports per-use-case/per-model aggregates, new-since-
evaluation counts, and advisory recommendation text only —
it changes nothing. `intel.compare.run` runs every provider
over the same held-out dataset through the shared Step 9
harness (extracted verbatim to `run_provider_over_rows`);
rules margin 0 by construction; not-configured providers
recorded `blocked` with NULL metrics/margin (CM-000001:
rules F1 0.857, margin 0, passed, 7 rows; laya-onnx and
onnx-local blocked). `intel.calibration.fit` is temperature
scaling over a grid minimising 5-bin ECE, on
calibration-split datasets only (S-20), minimum 5 scored
rows; classification `not-applicable`; a fitted calibration
is a recorded analysis artifact only, never applied to live
decisions (CAL-000001: temperature 2, ECE 0.175 → 0.079, 6
rows). `intel.changerisk.gate` evaluates the S-14 gate
against real data (GV-000001 on a fresh DB: `refused`, all
three conditions unmet — 0 closed changes of 30 required, 0
passed evaluations, 0 fitted calibrations / 0 abstained
decisions); recording a verdict never un-gates.
`intel.usecase.thresholds.get/.set` stores thresholds on the
use-case row; `intel.evaluation.run` defaults to them; the
rules provider reads `minSimilarity`/`maxCandidates`/
`minKeywordHits` from the row (verified: `minKeywordHits` 2
makes a single-stem classification abstain; back to 1 it
proposes). The `intel` event consumer now generates BOTH use
cases per new incident (one decision per event + use case,
idempotent; abstentions store nothing) — this changes Step
9's duplicate-only consumer contract, and the Step 9 test +
`step9-verify.mjs` expectations were updated (1 → 2
decisions per twin; Part B seed 2 → 4). Model rollback is
exercised end to end (register v1.1.0 → evaluate → SoD
approve → activate → rollback to v1.0.0).

**Defects found by the Step 12 tests and fixed in the build:**
(1) `stub_reason` did not name OPEN-9-1 (calibration blocked
reason now cites it explicitly, keeping the "Step 10
prototype concern" phrase the Step 9 unit test asserts on);
(2) feedback-summary timing flake in the test (second-
precision timestamps — the test now sleeps 1.2 s past a
second boundary after the evaluation); (3) S-20 disjointness
in the new tests (fixture records reused across splits —
engine correctly refused with CONFLICT; both refusals now
use fresh incidents); (4) verify-script UI labels (the
calibration button is "Bins", not "Details") and viewport
(screenshots 02/03 now scroll to the expanded section
first); (5) DecisionIntelligence JSX insert dropped the
Evaluations closers; (6) migration splice dropped the v13
raw string's closing `"#;`; (7) harness-extraction compile
errors and clippy dead code (removed the unused Step 9
`eval_thresholds` wrapper).

**Open items from Step 12 (not decided here):** OPEN-12-1 —
un-gating is a separate future approved step (a `met`
verdict does not un-gate; the gate's evaluation condition
cannot currently be satisfied because evaluation refuses
gated use cases). OPEN-12-2 — Step 12 defaults await user
confirmation (`minHistoryPerClass` 30, eval threshold
defaults, behavioural threshold defaults), like OPEN-9-2.
OPEN-9-1, OPEN-9-2, OPEN-9-3, OPEN-11-1, OPEN-11-2
unchanged. No live Laya inference ran in Step 12.

## ITSM Step 13 — Hardening + packaging evaluation (FINAL step, additive, apiVersion "1")

Step 13 hardens the whole build (Phases A–D + Steps 2–12) per
master spec §20 and evaluates packaging (D-22). Schema migration
v15 (`users.must_change_password`;
`security_events.acknowledged_by` / `acknowledged_at`;
`event_schemas` rows for `molecule.security.user_deleted`,
`password_reset`, `mfa_reset`, `security_event_acknowledged`).
Fresh DB migrates to v15; a Step 12 DB migrates forward with user
+ security-event rows intact. Five new IPC methods, no new crates,
no new permission: `auth.me` (no permission beyond a valid
session); `auth.adminResetPassword` / `auth.adminResetMfa` /
`users.delete` (`user:admin`); `aaa.securityEvents.acknowledge`
(`audit:read` or `aaa.intent:read`, mirroring the list gate).
Full detail lives in
`docs/itsm/MOLECULE_ITSM_STEP13_HARDENING.md`; the packaging
evaluation lives in
`docs/itsm/MOLECULE_ITSM_PACKAGING_EVALUATION.md`.

`load_dek` is now fail-closed: a corrupt keyring value or a
corrupt/unreadable `dek.key` aborts startup with a clear refusal
instead of silently minting a replacement key (which destroyed
access to every encrypted secret); a fresh key is minted only when
no key material exists anywhere; a valid key file with drifted
permissions is repaired to 0600 and reported in the health detail.
DEK rotation stays deferred (D-17, user decision). `users.update`
now refuses removing the Admin role from the last active admin
(A-D1-adjacent; status changes were already guarded), and the same
guard covers suspend/disable and delete. `auth.changePassword`
gains a pending path following the MFA pattern: login with a
temporary password returns `passwordChangeRequired` with a
single-use pending session (no session, no `login_succeeded`
event); the change returns a full session or a fresh MFA pending
session; the pending token is revoked with all other sessions on
success and is 8 h bound. A flagged live session may only call
`auth.changePassword` or `auth.logout` (`require_session`
enforcement). Admin-assisted reset is the secure recovery flow
(no mail channel): `auth.adminResetPassword` (self refused,
default `mustChangePassword: true`, revokes the target's sessions,
clears lockout counters; the new password is never returned,
logged, or emitted) and `auth.adminResetMfa` (self refused, clears
TOTP secret/enabled flag/recovery codes, revokes sessions; no codes
issued to the admin — the user re-enrols via `auth.setupMfa`).
`users.create` accepts `mustChangePassword` (engine default false;
UI defaults it on). `users.delete` is a hard delete (self-delete
and last-admin delete refused; audit rows untouched).
`aaa.securityEvents.acknowledge` sets `acknowledged_by/at`;
re-acknowledge updates the marker (latest wins). The bridge drains
engine stderr through a rotating log (D-20: 10 MiB, keep 5 files;
rotation never touches the audit chain) and runs a heartbeat /
watchdog (A-D5): `app.ping` every 30 s while ready (5 s timeout,
`MOLECULE_HEARTBEAT_MS` override for tests); a missed heartbeat
kills the wedged child first, then one automatic restart, then the
honest down state. The Recovery page is rewritten as the honest
admin-assisted flow (the simulated code-based reset is removed);
a new Change Password page (`/change-password`) covers the pending
and current-session modes; the Users page gains Delete / Reset
password / Reset MFA actions and a must-change badge; the Security
Events page gains per-event Acknowledge with who/when.

**Defects found by the Step 13 work and fixed in the build:**
(1) DEK silent re-key on corrupt key material (fail-closed now);
(2) last-admin Admin-role removal unguarded in `users.update`;
(3) bridge `auth.changePassword` routing — the pending path returns
a `LoginResponse` that the old `NULL_RESULT_METHODS` entry would
have swallowed (dedicated case now: normalise `{"changed": true}`
to null, pass the `LoginResponse` through); (4) two migration-test
expectations stale at v15 (`fresh_db_migrates_to_v14…` now v15,
`event_schemas` count 144 → 148 with the 4 new Step 13 types) and
one Step 5 integration-test expectation (`envelope_and_schema_registry`
144 → 148, plus assertions that the new `user_deleted` /
`password_reset` types are registered) — test expectations, not
product behaviour.

**Verification:** `cargo test --release` 240 passed, 0 failed;
clippy / fmt / typecheck / build clean.
`node scripts/step13-verify.mjs` — 95 checks, 0 failures (Part A
engine: auth.me, role guard, users.delete + audit retention,
password-change flow incl. single-use pending + admin-reset
recovery, acknowledge incl. gate semantics, 61 s lockout-expiry
wall-clock, log-redaction adversarial, 1000-incident perf smoke,
search retention/deletion, DEK fail-closed, log rotation; Part B
headless Electron: change-password page, Users admin actions,
Security Events acknowledge, ARIA audits, read-only disabled
actions; Part B2 wedge test: fake engine, exactly one automatic
restart, no loop, app stays alive). 3 screenshots in
`docs/screenshots/step13/`, all visually checked. Step 7–12 verify
scripts re-run engine-only with 0 failures (37 + 108 + 51 + 39 +
47 + 61). `rust/tests/itsm_step13_tests.rs` — 12 tests; the same
file on the stashed Step 12 tree: 0 passed, 12 failed (regression
property verified).

**Open items from Step 13 (not decided here):** OPEN-D22-1 release
wiring (bridge `resourcesPath` change + config refinement + Fedora
host trial); OPEN-D22-2 `AppImage`/`rpm` not trial-built on Fedora;
OPEN-D22-3 signing (unsigned initially); OPEN-D22-4 builder
dependency weight (244 packages, deprecated transitives);
OPEN-D22-5 auto-update not enabled. Residual risks R-13-1–R-13-5
(audit truncation undetectability, audit-outside-transaction
pattern, no DEK rotation, no live-tenant/host verification,
OPEN-12-1 un-gating). **Packaging recommendation: adopt
electron-builder v26, Linux-first (`dir` + `AppImage`, `rpm`
secondary)** — trial `--linux dir` build succeeded (305 MB
unpacked; engine binary real +x at `resources/engine/`, answers
`app.ping`; packaged app boots and renders the login page). No
packaging dependency was added and no release was cut. The
consolidated open-items register for the end of the roadmap is in
the README ("Consolidated open-items register"). OPEN-9-1,
OPEN-9-2, OPEN-9-3, OPEN-11-1, OPEN-11-2, OPEN-12-1, OPEN-12-2,
OPEN-7-1–OPEN-7-5, OPEN-8-1, OPEN-13, OPEN-9 unchanged. No live
Laya inference ran in Step 13.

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
