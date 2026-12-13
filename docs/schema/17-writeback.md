# Writeback — governed NetBox (#83 T7)

Update-only, **single object**, allowlisted `molecule_*` custom
fields only. Migration **v48**, permissions
`writeback:read|write|admin` (88 → 91; only `writeback:read` is
token-grantable), spine driver `netbox-writeback`, events
`writeback.field.registered`, `writeback.binding.confirmed|revoked`,
`writeback.proposal.created`, `writeback.attempt.sending|applied|conflict|unknown`,
`writeback.reconciled`.

## Honest transport story

An **enabled** NetBox adapter with a vault-ref credential does
real GET/PATCH through the T3 adapter SSRF policy; the
credential is resolved in memory only and never
stored/returned/logged. A **disabled** adapter is explicitly
not live: transport is **`lab-simulated`** against a seeded
lab object store (`writeback.labObject.upsert`, admin, refused on
enabled adapters) and every proposal/record/GUI row says
`simulated:true`. No live NetBox write has been verified yet —
that is the exit gate before any Nautobot expansion.

## Invariants (3/3 agree v2)

- **Registered authority**: an admin registers each writable
  field per adapter + object type (`writeback.field.register`);
  name must match `molecule_[a-z0-9_]+`, authority is always
  `molecule`, typed value (`string|integer|boolean|number`).
  Ordinary fields, unregistered/disabled fields and no-op
  changes are refused. v1 object types: `dcim.device` only.
- **Human-confirmed PK binding** (`writeback.binding.confirm`,
  `confirm:true` required): SoT device ↔ NetBox PK, unique per
  adapter both ways, revocable by admin. Never inferred from
  names/sync.
- **Immutable manifest + dry-run**: proposal creation reads the
  current object, computes the `from -> to` diff, and freezes a
  canonical manifest (binding, PK, changes, ETag + ETag state,
  transport, expiry) under `manifestHash`. It creates exactly
  one T2 changeset (single target, `maxFailPercent=0`).
- **Approval via spine, 60-minute window**: plan/submit/approve
  (approver ≠ creator) on the changeset; execution refuses if
  the proposal or the approval is older than 60 minutes.
- **ETag/If-Match CAS probe**: on real NetBox the ETag is only
  `proven` when a conditional GET (`If-None-Match`) returns 304.
  Unavailable/unproven **blocks** execution
  (`ETAG_UNPROVEN`, nothing sent) — a changelog is not CAS.
  PATCH sends `{"custom_fields": {...}}` with `If-Match`;
  412/409 = `WRITEBACK_CONFLICT`, nothing overwritten.
- **Durable outbox**: a `writeback_outbox` row is committed in
  `sending` state before the PATCH; states
  `pending|sending|sent|readback_ok|conflict|unknown|failed`.
- **Independent read-back**: after a 2xx PATCH the object is
  re-fetched and compared to the approved manifest; mismatch =
  `unknown/READBACK_MISMATCH`, lease retained.
- **Unknown reconcile** (`writeback.reconcile`): read-back
  classifies `applied | not_applied | conflict`; the spine
  target still needs the operator verdict
  (`spine.run.reconcile`). Never blind retry.
- **Compensation** (`writeback.compensate`): a new governed
  proposal reversing `to -> from` with its own dry-run,
  approval and read-back — never automatic rollback.

Out of v1: create/delete/bulk, ordinary fields, Nautobot,
GitHub/GitLab/Jira/ServiceNow/Custom writeback, auto-sync.

## RPC (14)

`writeback.status`, `writeback.field.register|list`,
`writeback.binding.confirm|list|revoke`, `writeback.probe`,
`writeback.labObject.upsert`, `writeback.proposal.create|list|get`,
`writeback.outbox.list`, `writeback.reconcile`,
`writeback.compensate`. Lab faults (`labFault:
timeout|conflict|readback-mismatch`) exist for drills/tests on
the simulated transport only.

## REST (read-only)

`GET /api/v1/writeback/proposals|outbox|status`
(`writeback:read`). All writes are session-only and governed by
spine approval; there is no REST approve/write path.

## GUI

Config → **Writeback** tab: registered fields, bindings (+ ETag
probe), proposals with diff/status, outbox states, and
register/bind/seed-lab/propose forms. Simulated rows are
labelled; unknown/conflict are never shown as success.
