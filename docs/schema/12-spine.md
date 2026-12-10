# 12 — Changeset spine (#83 T2, schema v43)

The one governed path every later driver (config-push,
ansible-local, awx-remote) runs through. T2 ships the spine plus a
**noop driver only — it touches no device**. 3/3 reviewer agree v2.

## Lifecycle

`draft → planned → pending_approval → approved → running →
completed|partial|failed|unknown`, plus `rejected`, `stale`,
`cancelled`. Unknown/running can never be cancelled away.

- **Plan** freezes an immutable manifest: driver, templateRef
  (git pin), vars + varsHash, secret **refs only** (never values),
  frozen SoT snapshot id/hash, whole-SoT baseline hash, targets
  with per-device baseline + payload hashes, maxFailPercent.
  Manifest hash = canonical JSON SHA-256 (same policy as SoT
  snapshots). The snapshot row is stored immutably in
  `sot_snapshots`.
- **Approval** binds to the exact manifest hash; approver must
  differ from creator (self-approval refused, even Admin);
  `spine:approve` is never token-grantable and has **no REST
  route** — approval is a session act.
- **Baseline invalidation:** any semantic SoT change after plan
  makes the changeset `stale`; submit/approve/run refuse with
  `STALE_BASELINE` (HTTP 409) until replan + re-approve.
  Conservative whole-SoT hash, not per-field.
- **Run** executes serial waves (ascending, seq order inside a
  wave). After each wave, `failed*100 > maxFailPercent*total`
  aborts remaining waves as `skipped` (`MAX_FAIL_ABORT`).
- **Leases + fencing:** per-device lease acquired before the
  driver call with a monotonic fencing token (`spine_fencing`).
  A live lease refuses dependent writes (`LEASE_CONFLICT`).
  Outcome/release writes are fencing-checked; a stale holder is
  rejected (`STALE_FENCE_REJECTED`), never applied over a newer
  holder. Admin force-release must name the current token.
- **Write-ahead journal:** `spine_journal` hash-chained per
  changeset; `intent` is committed **before** the driver call,
  `outcome` after. Interrupted/expired-lease outcomes become
  **unknown**, lease retained, dependent writes blocked until a
  human `spine.run.reconcile` verdict
  (`succeeded|failed|unknown`; unknown verdict keeps everything
  unknown). Never blind retry, never blind rollback.
- **Recovery sweep:** `spine.reconcile` marks expired-lease
  running/unknown targets unknown; `force:true` (spine:admin)
  expires immediately for drills. No auto-resume of writes.
- **Idempotency:** create replay by (actor, key) with request-hash
  check (reuse with different request refused); run replay by
  (changeset, key). REST run-start requires Idempotency-Key.

## Permissions

`spine:read|write|approve|admin` (76 total). Admin all, Operator
read+write, Approver read+approve, Read-Only read. Token scopes:
`spine:read`, `spine:write` only.

## RPC (18)

`spine.changeset.create|list|get|plan|submit|approve|reject|cancel`,
`spine.target.list`, `spine.run.start|list|get|reconcile`,
`spine.lease.list|release`, `spine.journal.list`,
`spine.reconcile`, `spine.driver.list`. Unknown fields refused;
secret-shaped vars/payloads refused by secret scan; optimistic
`expectedVersion` on plan/transitions (`VERSION_CONFLICT`).

Noop target payload `{"simulate":"ok|fail|unknown|crash-after-intent"}`
is explicit test input, labelled in evidence; other drivers are
refused until their #83 slices land.

## REST

`GET|POST /api/v1/spine/changesets`, `GET .../changesets/{id}`,
`POST .../changesets/{id}/plan|submit|cancel|runs`,
`GET /api/v1/spine/runs`, `GET .../runs/{id}`,
`POST .../runs/{id}/reconcile`, `GET /api/v1/spine/leases`.
Stale/conflict 409, version 412, scope 403. No approve/reject route.

## GUI

`/app/spine` Changesets: list/detail, manifest/baseline, targets,
plan/submit/approve/reject/run/cancel by permission, run targets
with unknown reconcile verdicts, journal, device leases.

## Events

`spine.changeset.created|planned|submitted|approved|rejected|
cancelled|stale`, `spine.run.started|finished|reconciled|unknown`
— ids/state/driver/hash only, never payloads.

## Gaps (honest)

No real driver yet (noop only); baseline is whole-SoT
(conservative); runs execute synchronously in dispatch (no
background executor/heartbeat yet — lease TTL + sweep cover
interruption); no search mapping for changesets; approval expiry
and second-approver are later slices.
