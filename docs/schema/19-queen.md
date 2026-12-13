# Queen — notification-only typed event distribution (#83 T9)

Migration **v50**, permissions `queen:read|write|admin`
(94 → 97; only `queen:read` token-grantable), events
`queen.subscription.created|enabled_changed`,
`queen.event.published`, `queen.delivery.dead|requeued`,
`queen.replay.requested`, `queen.killswitch.changed`.
GUI: Config → Queen tab. REST read-only:
`GET /api/v1/queen/{events,deliveries,dlq,status}`.

## Invariants

- **Notification-only**: Queen distributes facts ("X
  happened") to named in-process subscribers. It never
  orchestrates, approves, leases devices, holds secrets, or
  executes anything. Event types must be registered typed
  events (`event_schemas` v1); untyped and `queen.*` types
  are refused. Payloads are bounded objects (≤16 KiB, ≤64
  keys, depth ≤6) scanned for secrets and refused if they
  carry imperative/secret-shaped keys (`command`, `action`,
  `script`, `webhook`, `url`, `password`, `token`, …).
- **Durable outbox + dedupe**: `queen_events` is append-only
  with a monotonic `seq` and a unique `dedupeKey`. Same key
  + same type/payload returns the existing event
  (`deduplicated:true`); same key, different content is a
  conflict. In-process producers (discovery/writeback
  `emit()`) publish best-effort with a content-derived
  dedupe key; manual publish is `queen.event.publish`
  (`queen:write`).
- **Subscriptions**: explicit registered event types only
  (1–32, no wildcard), `maxAttempts` 1–5, enable/disable.
  Fan-out creates one delivery per (subscription, event).
- **Claim leases + fencing**: delivery is pull-based.
  `queen.delivery.claim` (≤100, lease 5–300s) bumps the
  delivery's fencing token every claim. Ack/nack require
  claimed state, the exact current fencing token, the lease
  owner, and a live lease — a zombie worker with a stale
  token or expired lease is refused. Expired leases are
  reclaimable.
- **Bounded attempts → DLQ**: nack returns the delivery to
  `pending`; once attempts reach `maxAttempts` it goes
  `dead` (DLQ, `queen.dlq.list`). `queen.dlq.requeue`
  (admin, `confirm:true`) resets attempts and bumps
  generation + fencing token. Deliveries whose event aged
  out of the 7-day window are dead-lettered on claim sweep,
  never delivered stale.
- **Bounded 7-day replay**: `queen.replay` (`confirm:true`,
  ≤100) re-queues events at/after `fromSequence` inside the
  7-day window for the subscription's types: missing
  deliveries are created, acked/dead are reset
  (generation+1, fencing+1), pending/claimed are skipped.
  Older events never replay; truncation is reported.
- **Kill switch**: `queen.killSwitch.set` (admin,
  `confirm:true`) stops manual publish, claims, replay, and
  DLQ requeue. In-process producers still append to the
  outbox so notifications are not lost; nothing is
  delivered while engaged. In-flight ack/nack still work.

## Honest scope

Delivery is in-process pull via RPC only — there is no
webhook, Kafka, or HTTP transport in v1, and no background
dispatcher thread: a subscriber that never claims simply
accumulates pending deliveries (visible in status counts).
Queen is event distribution only; workflow orchestration,
approval, and execution stay with the spine/drivers.
