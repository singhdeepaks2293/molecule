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
