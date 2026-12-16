# 25 — itsm-bridge adapter contract (#100, auto-trigger #101)

Like netsot (#99) for SoT, `itsm` is the adapter type for the
standalone **itsm-bridge** canonical ITSM API (any vendor:
ServiceNow, Jira, …). Molecule never talks to the vendor ITSM
directly in this slice; itsm-bridge normalizes, Molecule decides.

## Connection

- Adapter type `itsm`, capability `ticket`, health `GET /healthz`.
- `baseUrl` = bridge origin, e.g. `http://192.168.1.18:18090`
  (private/insecure flags follow the normal adapter SSRF rules).
- `instanceId` (required, itsm only) = bridge instance, e.g.
  `pdi-servicenow`. It is part of every API path.
- Auth schemes: `none | api-key | bearer | basic | token`, vault
  reference only; GUI basic = username+password fields, others =
  token field, both stored as vault secrets. The bridge itself
  checks `X-API-Key` (`api-key` scheme) or runs dev no-key;
  bearer/basic/token are for a gateway in front of it.

## Sync (read)

`adapter.sync` fetches **all** of
`GET /v1/instances/{instanceId}/{incident,change,approval}?limit=200&offset=N`
(paginated offset walk until a short page, per-entity cap 10000 —
over cap fails, never truncates; #101) before writing anything.
All upserts + missing marking land in **one transaction** (#101;
seen ids in a HashSet). The web proxy gives `adapter.sync` a
600s budget (`LONG_RPC_TIMEOUTS_MS` in `scripts/web-server.mjs`)
so a large mirror is not masked as a 502. Any failure aborts: nothing imported,
nothing marked missing (partial-read rule, same as netsot).
Records (`{records:[…]}` canonical itsm-bridge model) upsert into
`adapter_itsm_tickets` (migration v59) keyed
`(adapter, entity_type, external_id)`; unseen active rows become
`missing`. This is an external **mirror** shown in the Adapters →
itsm-bridge tickets GUI. Native Molecule ITSM records are never
created or overwritten by sync. Counts: seen/created/updated/
missing/skipped. No `sot:write` needed (not SoT).

RPC reads: `adapter.itsm.ticket.list/get`,
`adapter.itsm.approval.list` (staged), `adapter.itsm.activity.list`.

## Staged approvals (local, SoD, audit)

`adapter.itsm.stage.request {ticketId, stage, reason?}`
(`adapter:write`) stages one pending approval per ticket:

- change: `assess | authorize | scheduled` (+ implement/review/
  closed/cancelled)
- incident: `ack` (→assigned) `| in-progress | resolve`
  (+ on-hold/closed/cancelled)

`adapter.itsm.stage.decide {approvalId, decision, reason?,
writeback?, dryRun?}` requires `adapter:write` **and**
(`spine:approve` or `adapter:admin`), and the decider must differ
from the requester (separation of duties). Request/decide are
audited and emit `adapter.itsm.stage.requested/decided`.
Default is **local-only**: external status does not change.

## Writeback (gated)

Only with explicit `writeback: true`, an enabled adapter, and a
vault credential; otherwise refused. `dryRun: true` previews via
the bridge (`dry_run`) and records `writebackState: dry-run`.

- Transition (on approved stage):
  `POST /v1/instances/{i}/{entity}/{externalId}/transition`
  `{target_status, dry_run}`. Mirror status updates only on 2xx.
- Comment: `adapter.itsm.comment {ticketId, body, visibility?,
  writeback?, dryRun?}` →
  `POST …/{entity}/{externalId}/comments`. Always recorded in
  `adapter_itsm_activities`; sent only when gated on.
- External approval decide:
  `adapter.itsm.approval.decide {ticketId, decision, comments?,
  dryRun?}` (`spine:approve`/`adapter:admin`) →
  `POST …/{subjectEntity}/{subjectExternalId}/approvals/{externalId}/decide`.
  **Not live-verified** — labelled in GUI, RPC response
  (`verificationState: approval-decide-not-live-verified`) and
  here. Use `dryRun` first. Live target after deploy:
  ServiceNow PDI via bridge `:18090` instance `pdi-servicenow`.

Writeback outcomes are recorded honestly: `sent | dry-run |
failed` (HTTP refusal) `| unknown` (transport error — may have
landed, never blind-retry) `| local-only`, with detail, and emit
`adapter.itsm.writeback`.

## Auto-trigger (#101, migration v60)

A **wiring** (`adapter_itsm_wirings`) binds an itsm adapter —
optionally one ticket, otherwise every ticket of `entityType`
(default `change`) — to a workflow definition
(`workflowDefinitionId`, validated to exist and be enabled at
create; optional `scriptName`/`input` ride in the workflow
input). RPCs: `adapter.itsm.wiring.create/list/delete`
(`adapter:write`/`adapter:read`), `adapter.itsm.trigger.list`
(`adapter:read`), `adapter.itsm.trigger.decide`,
`adapter.itsm.trigger.tick` (`adapter:write`, scheduler entry).

Evaluation runs **on every successful sync (poll)** and on
`trigger.tick`: an enabled wiring whose ticket is in
`implement` (status or stage) inside its planned window
(`planned_start <= now`, `planned_end` null or `>= now`; no
`planned_start` fires on implement; unparseable bounds fail
closed) creates **one** trigger (`adapter_itsm_triggers`)
per idempotency key `wiring:ticket:planned_start`
(whitespace/case-normalized), state `pending-approval`.
Re-evaluation never duplicates it.

Decide requires `spine:approve` or `adapter:admin` **and**
decider ≠ wiring creator (SoD). Approving starts the workflow
via `workflow::start_instance` with the **decider's session**,
`idempotencyKey` = trigger key, input = wiring input +
`ticketNumber/externalId/adapterId/ticketId/entityType/triggerId`
(+ `scriptName`). Because `workflow.start` requires
`workflow:manage` (Admin), an approver without it is refused
**before** the decision is recorded — the trigger stays
`pending-approval` for a decider who can start it. Trigger
state then tracks the instance: `approved → running →
completed/failed` (refreshed on tick/sync evaluation), with
instance id and detail recorded. Events:
`adapter.itsm.wiring.created/deleted`,
`adapter.itsm.trigger.created/decided` (v60 registry).

**Close-loop is opt-in, DEFAULT OFF** (`closeLoop` on the
wiring, labelled in the GUI): only when `close_loop=1` **and**
the workflow instance is terminal `completed` does evaluation
transition the external ticket to `closed` via the bridge +
comment (gated writeback; mirror status updates only on
`sent`; a `sent`/`unknown` close is never blind-retried, an
HTTP refusal retries on a later tick). With close-loop off
the ticket is **never** auto-closed. `commentWriteback`
(also default off) comments on the external ticket when the
workflow starts. Both outcomes are recorded in trigger
`detail` and `adapter_itsm_activities`.

GUI: Adapters → itsm-bridge → Auto-trigger wirings (workflow
definition id input, optional ticket select, close-loop
checkbox labelled DEFAULT OFF, comment-writeback checkbox,
wirings + triggers tables, Approve/Reject on pending
triggers, Tick button).

## Honest limits

- ~~First page only~~ — pagination landed in #101 (above).
- Mirror, not native-ticket import; no conflict resolution UI
  (external wins on re-sync, by design for a mirror).
- Approval-decide not live-verified (above). Transition/comment
  writeback fixture-verified; live PDI verification is the
  post-deploy step.
- Direct engine→bridge transport (lab); no Relay mediation yet.
