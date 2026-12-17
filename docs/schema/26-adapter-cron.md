# Adapter sync cron tasks (#102)

Scheduled adapter sync, in its own GUI tab **Cron Tasks**
(`/app/cron-tasks`, nav next to Adapters). "Sync now" on the
Adapters page stays manual; a cron task runs that same
`adapter.sync` path (NetBox / netsot SoT sync, itsm-bridge
ticket sync) automatically at each scheduled time.

## Table (migration v61)

`adapter_sync_crons`: `id`, `adapter_id` FK → `adapters`,
`name`, `cron_expr` (5-field, normalized), `enabled`,
`last_run_at`, `last_status`
(`never|running|completed|failed`), `last_error`,
`next_run_at` (NULL while disabled), `claim_expires_at`
(claim lease), `created_by/at`, `updated_by/at`. Indexes on
`(enabled, next_run_at)` (due scan) and `(adapter_id, enabled)`.
Deleting an adapter deletes its cron tasks first. Events
(v61 registry): `adapter.cron.created/updated/deleted/run`.

## Cron expression

Standard 5 fields, **UTC**: `minute hour day-of-month month
day-of-week`. Each field: `*`, numbers, lists (`1,15`), ranges
(`9-17`), steps (`*/15`, `9-17/2`, `5/20` = 5..max step 20).
Day-of-week 0–7 (0 and 7 = Sunday). Names (`jan`, `mon`) are
not supported and are refused loudly, as are out-of-range
values, zero steps, reversed ranges, wrong field counts, and
expressions that never run within 5 years (e.g. Feb 30).
When both day-of-month and day-of-week are restricted, a day
matches if either matches (standard cron OR rule). Next run
is minute-aligned and strictly after "now".

Presets in the GUI: every 5/15/30 minutes, hourly, daily
02:30 UTC; the expression stays editable.

## RPC (5 methods)

| Method | Permission | Notes |
|---|---|---|
| `adapter.cron.list` | `adapter:read` | optional `adapterId`, `limit`; rows carry adapter slug/name/type + `timezone:"UTC"` |
| `adapter.cron.create` | `adapter:admin` | `{adapterId, name, cronExpr, enabled?}`; adapter must be sync-supported (netbox/netsot/itsm), else loud refusal |
| `adapter.cron.update` | `adapter:admin` | partial `{id, adapterId?, name?, cronExpr?, enabled?}`; refused while running; rename does not move next run; disable clears `nextRunAt`, enable recomputes |
| `adapter.cron.delete` | `adapter:admin` | refused while running |
| `adapter.cron.runNow` | `adapter:admin` | runs sync inline (600 s web-proxy budget, like `adapter.sync`); returns the row + `syncCounts`; refused if already running |

Unknown fields are refused. Docker self-update gate:
`adapter.cron.list` is a read; create/update/delete/runNow
are writes and fail closed while gated.

## Scheduler

Engine main loop checks every 15 s (single-threaded, no
second thread; a due sync blocks exactly like a manual sync).
Skipped while the self-update gate is set. A due task is
claimed by one conditional UPDATE that stamps
`last_status='running'`, `last_run_at`, a 30-minute claim
lease, and the **next** run (computed from now — missed
windows coalesce into one run, no catch-up burst) before sync
starts; a second tick or a racing Run now loses the claim and
does not run it. If the engine dies mid-sync, the expired
lease lets a later tick reclaim the task instead of leaving
it `running` forever. At most 50 due tasks per tick.

Runs execute as the least-privilege `system:cron` identity
(`adapter:write` + `sot:write` — exactly what `adapter.sync`
checks), manual Run now included; the admin who created /
pressed Run now is recorded in audit + `adapter.cron.run`
event. A sync that returns `failed` (or errors) records
`last_status='failed'` + `last_error`; it never blocks the
next scheduled run.

## GUI

Cron Tasks tab: task table (name + adapter, schedule, next
run / paused, last run + status badge + error, enable
checkbox, Run now / Edit / Delete) and an add/edit form
(adapter select — sync-supported only, name, preset buttons,
cron expression with plain-language hint, enabled checkbox).
Simple language throughout; times labelled UTC. Non-admins
see the list read-only (`adapter:admin` to change).

## Honest limits

- UTC only; no per-task timezone yet.
- One task = one adapter sync; no workflow/script cron here
  (ITSM auto-trigger wirings are #101, separate).
- A long sync blocks the single-threaded engine, same as a
  manual Sync now; schedule heavy mirrors off-peak.
- Not live-verified until deployed via GUI Update and a task
  is seen firing in the GUI (parent deploy step).
