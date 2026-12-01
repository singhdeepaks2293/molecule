# Molecule ITSM — Step 7: Inbound Webhook Listener (security design only)

**Status: DESIGN ONLY — not shipped.** Step 7 ships polling/outbound-only
(D-13). This document records the security design a future step must
satisfy before any inbound webhook listener may be built. It authorizes
no code, no endpoint, and no network exposure.

## 1. Why this document exists

The synchronization engine (Step 7) polls external systems. Several
platforms can also push events (ServiceNow business rules / webhooks,
Jira webhooks, Helix notifications). A listener would cut poll latency,
but it is the highest-risk surface in the adapter framework: an
unauthenticated, internet-reachable endpoint that writes into the ITSM
store. D-13 therefore defaults it off, and D-15 (unsigned inbound
events never mutate) governs it. Nothing in this design weakens either.

## 2. Non-goals (explicit)

- No listener ships in v1. No port is opened, no route is registered,
  no inbound path exists in the Step 7 engine.
- No auto-apply of inbound events, ever — not even from a trusted
  platform, not even for "harmless" fields. Inbound events may only
  ever *propose* work that the existing ownership/conflict/review
  machinery (S-01/S-02/S-04) then disposes of.
- No relay sync: an inbound event from instance A never triggers an
  outbound write to instance B.
- No new secret kinds: webhook secrets are engine secrets
  (AES-256-GCM, reference-only, once-only display), like every other
  credential in Step 7.

## 3. Threat model (summary — see the security & threat model doc)

| Threat | Design answer |
|---|---|
| Forged event (attacker guesses the URL) | HMAC-SHA256 signature over the raw body, per-instance secret, constant-time comparison; unsigned or mis-signed events are dropped before any parsing that can mutate. No signature scheme weaker than the platform's documented one is accepted; platforms with no signing support get no listener. |
| Replay (valid event re-sent) | Timestamp + nonce (or platform event id) dedup window; events outside the skew window are rejected; event ids are recorded so a replay is a no-op, never a second mutation. |
| Amplification / DoS | Per-instance rate limit + global listener budget; oversized bodies refused (same 5 MiB discipline as the OpenAPI importer); slow-loris / connection limits at the listener; a flooded instance is quarantined, not retried. |
| SSRF via event payloads | Inbound payloads never cause outbound fetches. Attachment URLs are references (S-05); fetching one is an explicit, permission-gated, on-demand action, never a side effect of receiving an event. |
| Malicious field values | The normalizer is the same as the poller's: unknown fields quarantined, never-inbound fields (S-03) refused, writes into unowned fields refused (S-01). A webhook event is normalized exactly like a polled record — there is no second, weaker path. |
| Confused deputy (event for instance A applied to B) | The signature secret is per-instance; an event verifies against exactly one instance's secret and is routed only to that instance's correlation space. |
| Privilege escalation via review | A webhook event can never resolve a review item, approve a mapping, or opt an instance into trusted auto-import. Those remain human, permission-gated (`itsm.sync:manage` / `integration:admin`) operations. |
| Log/event leakage | Inbound bodies are Layer-3 data: they are snapshotted (Admin-only read) and never put in events/outbox payloads (ids/states/codes only) or logs. Secrets in headers are never logged. |

## 4. Required shape (what a future build must implement)

1. **Opt-in per instance, Admin-only** (`integration:admin`), recorded
   in the audit trail. Default off. Enabling requires a generated
   per-instance webhook secret (engine secret) and an explicit
   acknowledgement of the endpoint URL.
2. **Signature verification first**, before JSON parsing for effect,
   before any DB write, before any event emission. Verification
   failure → drop + audit a `webhook.rejected` count (no body stored).
3. **Normalization through the poller's mapper** — same mapping
   version, same quarantine, same ownership checks. An inbound event
   that fails normalization lands in the manual-review queue (or is
   discarded with a recorded reason), never in the store.
4. **Idempotency**: platform event id (or body hash) recorded at
   ingest; duplicates are acknowledged and dropped.
5. **Rate limiting and circuit breaking** per instance (429 semantics
   mirrored from the poller's backoff); a misbehaving source is
   disabled by the engine, not by the operator noticing.
6. **Loop prevention**: an inbound event that echoes a Molecule
   outbound write is skipped (same echo detection as the poller,
   §6.3 of the sync doc).
7. **Audit + outbox**: receipt (never the body), verification outcome,
   normalization outcome, and disposition are audited and emitted as
   `itsm.webhook.*` events (already registered in the v7 schema
   registry as placeholders; the listener build must define their
   payloads under the same allow-list discipline).
8. **No listener without a test harness**: a loopback stub that signs
   events (valid, forged, replayed, oversized) must exist before the
   listener is enabled, mirroring the Step 7 poller tests. No live
   tenant is used for verification.

## 5. Decisions deferred to the build step (do not decide here)

- Transport: local-only loopback listener vs. a reverse-proxy /
  gateway in front of it (the Electron app has no public listener;
  a deployed Molecule host would need one — that is a deployment
  decision, not a Step 7 one).
- Per-platform signature schemes (each platform adapter in Step 8
  declares its scheme; the generic adapter declares none and gets no
  listener until a scheme is configured).
- Whether receipt acknowledgement (HTTP 200) happens before or after
  normalization (recommendation: acknowledge receipt, process
  asynchronously through the outbox — never block the sender on a
  sync decision).

## 6. Relationship to D-13 / D-15

D-13 (polling/outbound-only default) and D-15 (unsigned inbound
events never mutate) are unchanged by this design. This document is
the bar a future listener must clear; it does not relax either
decision. Any build that cannot meet §4 in full must not ship the
listener.
