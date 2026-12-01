# Molecule ITSM — Test Strategy

**Track G · Research and documentation only · 2026-12-01**

> Legend: **VERIFIED** = checked against the repo on 2026-12-01.
> **ASSUMPTION** = from the Track G brief (master spec §19); no spec
> text file exists in the repo. **RECOMMENDATION** = proposal.
> Nothing here is implemented. **No outbox, search, ML, or adapter
> exists yet**, so every category below is a plan for future steps,
> not a report of results.
>
> Baseline test facts (VERIFIED): engine `cargo test --release`
> 5 unit + 14 integration pass, clippy clean, `cargo fmt --check`
> clean; Python SDK 23 tests pass; Electron `npm run typecheck` +
> `npm run build` clean (renderer 358.53 kB); Phase D verified
> 2026-12-01 ~03:11 IST with 154 screenshots, 12 defects found and
> fixed. Absolute session expiry (8 h) and lockout expiry (15 min)
> could NOT be wall-clock verified in-session; loading skeletons
> were code-verified only; no real-display keyboard/screen-reader
> walkthrough; no live-device testing. The same honesty bar applies
> to ITSM testing: a test that was not run is reported as not run.

## 0. Test levels & gates

| Level | What | Gate |
|---|---|---|
| Unit (Rust) | Pure logic: state machines, SLA arithmetic, mapping functions, schema validation, redaction, hash chain | `cargo test`, clippy clean, fmt clean — same bar as Phase C/D |
| Integration (Rust, stdio JSON-RPC) | Engine methods against throwaway data dirs, as in Phase C smoke tests (65/67) and Phase D | Fresh data dir per run; no shared state between tests |
| Contract (IPC) | `src/shared/ipc.ts` shapes vs engine wire shapes (camelCase/snake_case traps found in Phase C) | Typecheck + a wire-shape test per new method |
| Electron E2E (headless, Xvfb + CDP) | Real engine + built app, as in Phase D tracks | Screenshot evidence per track; zero `console.*` in `src/`; leak greps |
| Adapter fixture tests | Recorded provider payloads (fixtures), never live credentials in CI | Fixtures versioned; deprecation fixtures per provider |
| Live-provider tests | Only with explicit credentials + authorization, only against a non-production tenant, never mutating production by default | Manual gate; results recorded, never assumed |
| Evaluation (ML) | Held-out sets, per-use-case metrics | Thresholds per use case (see §5); no release on vibes |

**Global rule:** every new engine method ships with tests before
its UI is wired (Phase C/D pattern). Every defect found gets a
regression test. Every "could not be verified" item is listed
explicitly in the step's verification notes, never silently dropped.

## 1. Native ITSM

- **State transitions:** every legal transition allowed; every
  illegal transition refused by the *engine* (not just hidden in
  the UI), including transitions attempted via direct JSON-RPC with
  a valid session of each role.
- **Required fields:** missing/invalid field → engine
  `VALIDATION_FAILED` (or the ITSM equivalent code); UI shows inline
  errors; no partial record is persisted.
- **Permissions:** each ITSM operation attempted as Admin /
  Operator / Read-Only / Approver (+ new ITSM roles if added):
  allowed operations succeed, others return `PERMISSION_DENIED`
  from the engine. Renderer hiding is presentation only.
- **Separation of duties:** requester cannot approve own change;
  approver cannot execute own approved change (if that rule is
  adopted — D-05); sole-admin hazards re-checked (cf. Phase D
  defect A-D1: no action may leave zero active Admins or zero
  eligible approvers for a pending change).
- **SLA calendars / timezones / DST:** SLA arithmetic tested with
  fixed clocks across DST transitions (spring-forward, fall-back),
  timezone changes, holidays, and business-hours vs 24×7 calendars;
  breach/at-risk boundaries tested at ±1 minute.
- **CMDB integrity:** CI create/update/delete rules; relationship
  integrity (no dangling links; deleting a CI with dependents is
  refused or cascades only where the spec says so); duplicate-CI
  detection; unique constraints enforced in the engine.
- **Change conflicts:** two overlapping changes on the same CI;
  conflicting schedules; conflict detection, surfacing, and
  resolution paths (human resolution, never silent overwrite of an
  approval — see Security doc §4).
- **Approval revocation / revalidation:** approval revoked after
  the underlying change is edited → change returns to
  awaiting-approval; approval granted against record version N is
  invalid once the record moves to N+1.
- **Relationships:** incident↔problem, incident↔change, change↔CI,
  request↔catalog item — link/unlink rules, permission checks,
  audit entries for each.
- **Custom fields:** definition, typing, validation, searchability,
  and migration when a definition changes (old values preserved or
  explicitly migrated, never silently dropped).
- **Audit / outbox atomicity:** a record change and its audit row
  (and its outbox event, once the outbox exists) commit in one
  transaction — no record without audit, no audit without record,
  no outbox event without the record change. Crash mid-commit →
  either both or neither on restart.
- **Offline mode:** engine down mid-flow → honest down state,
  no lost input (dirty-form guard), reload on recovery (Phase D
  C-D-C2 pattern).
- **Restart recovery:** kill engine at each state-machine step;
  restart; state is exactly what the last acknowledged write says
  it was — no phantom transitions, no duplicated records.

## 2. Adapters (per platform / profile)

Applies to each of ServiceNow, BMC Helix, Jira SM, ManageEngine,
Ivanti, Freshservice, OpenText SMAX, SolarWinds, and the generic
REST/OpenAPI adapter. Test matrix per adapter:

- **Auth:** valid credentials connect; invalid → clear error, no
  retry storm; expired token → refresh path or honest re-auth
  prompt; permission-denied at provider → surfaced, not swallowed.
- **Version mismatch / schema discovery:** provider API version
  differs from the adapter's expectation → detection + honest
  "unsupported version" state, never silent mis-mapping.
- **Mapping:** field-by-field mapping tests with fixtures,
  including unknown enum values (mapped to an explicit `unknown`
  bucket, never dropped, never guessed), nulls, and multi-value
  fields.
- **Pagination:** multi-page syncs; page-size boundaries; empty
  pages; total-count drift mid-sync.
- **Incremental sync:** watermark/cursor correctness; records
  changed during a sync are picked up by the next run, not lost.
- **Rate limiting:** 429 + `Retry-After` respected; backoff tested
  with a stub server; no credential-locking retry loops.
- **Retry headers / timeouts:** timeout → bounded retry, then
  failure recorded; idempotent replays only.
- **Duplicate webhooks:** same event delivered twice → second is a
  no-op (idempotency key).
- **Invalid signatures:** bad/missing HMAC → dropped before
  parsing; audited as a security event.
- **Attachment constraints:** size/type limits enforced on both
  directions; oversized attachment → clean refusal, not a wedged
  sync.
- **Hidden / deleted records:** provider-side delete/hide →
  reflected locally per the agreed policy (tombstone vs delete),
  never a resurrected record.
- **Conflicts:** same record changed both sides → conflict flow
  (see §1), never silent last-write-wins on approval-bearing
  records.
- **Loop prevention:** echo test — a change synced from peer A
  must not be echoed back to A (origin marking).
- **Safe retry:** failed sync run retried → no duplicate local
  records, no duplicate provider records.
- **Deprecation fixtures:** when a provider deprecates an API
  version/field, a fixture pins the old behaviour so the adapter
  fails loudly instead of silently misbehaving.
- **Live tests** require explicit credentials/authorization and a
  non-production tenant; **never mutate production by default**.
  Live-test results are recorded per run; a skipped live test is
  reported as skipped.

## 3. Events (outbox / Kafka)

- **Outbox atomicity:** record change + outbox row in one
  transaction (see §1); crash between commit and publish → event
  is published on recovery, exactly once in effect.
- **Crash / restart:** kill the publisher mid-batch; restart;
  no lost events, no duplicate *effects* (consumers are
  idempotent — see below).
- **Duplicate delivery:** same event delivered twice → consumer
  applies it once (idempotency key / dedup table).
- **Consumer idempotency:** re-processing any event is a no-op
  after the first application.
- **Aggregate ordering:** events for one aggregate (one incident)
  apply in sequence order; out-of-order delivery is buffered or
  rejected, never applied out of order.
- **Schema compatibility:** old consumer + new event version and
  vice versa (compat matrix per schema version); unknown fields
  ignored, missing required fields → dead-letter, not crash.
- **Dead-letter:** poison events go to DLQ with reason; DLQ is
  inspectable, reprocessable (permission-gated, audited), and
  bounded.
- **Replay:** replay from a point in time is permission-gated,
  audited, and never re-applies effects already reflected in
  current record versions.
- **Kafka unavailable:** broker down → outbox accumulates locally,
  UI shows backlog honestly, no data loss, resume on recovery.
- **Local no-Kafka:** default deployment has no broker; all event
  behaviour works locally (in-process delivery) with identical
  semantics.
- **Payload redaction:** outbox payloads contain no secrets,
  tokens, or sensitive fields; redaction tested with adversarial
  record content.

## 4. Search

- **FTS5 indexing:** new/updated records appear in search;
  ranking is deterministic; tokenization edge cases (hyphens,
  IPs, hostnames, ticket IDs).
- **Elasticsearch unavailable:** ES down → search degrades to
  FTS5 (if that fallback is adopted — D-10) or fails honestly;
  never serves stale ES results as current.
- **Duplicate indexing:** same record indexed twice → one entry.
- **Retry / dead-letter:** failed index write retried, then
  dead-lettered with the record flagged for reconciliation.
- **Deletion propagation:** deleted/expired record disappears
  from the index within the agreed bound; verified by test, not
  assumed.
- **Reconciliation:** drift between DB and index is detected and
  repaired by the reconciliation job; job is tested with
  deliberately corrupted indexes.
- **Rebuild:** rebuild is permission-gated, audited, reports
  progress, and never deletes the live index before the new one
  verifies.
- **Schema migration:** index schema change migrates without data
  loss; old index version is detected and rebuilt.
- **Permission filtering:** search as each role returns only
  records that role may read (tested with records the caller
  must not see — they must not appear, including in counts and
  snippets).
- **Sensitive-field exclusion:** fields on the exclusion list
  never appear in the index or in snippets (tested with
  adversarial content).
- **Stale results:** record changed after indexing → search
  revalidates against the source record before acting on a hit.
- **Source-record revalidation:** opening a hit re-checks
  permission against the live record.

## 5. Laya / ML

- **Provider unavailable / timeout / resource exhaustion:**
  provider down, slow, or OOM → feature abstains with an honest
  "unavailable" state; no cached recommendation is presented as
  fresh; no partial output is applied.
- **Invalid model / unsupported schema:** wrong model id, model
  that cannot serve the required schema → refused at config
  time and at call time, with a clear error.
- **Malformed output:** output failing schema validation →
  rejected, logged/audited, abstention (never partial apply).
- **Abstention:** low-confidence / out-of-distribution /
  unbound inputs → abstain, and abstention itself is tested
  (the model must be *able* to say no).
- **Unbound / OOD:** inputs outside the trained scope are
  detected (where the design provides a detector) or routed to
  human review.
- **Stale record version:** recommendation computed against
  version N, record now N+1 → recompute or abstain, never apply.
- **Low-confidence routing:** below-threshold confidence →
  human review queue, not auto-accept.
- **Human correction:** corrected recommendations are stored as
  corrections and fed back into evaluation; correction flow is
  audited.
- **Model rollback:** rolling back to a previous model version
  restores previous behaviour; rollback is permission-gated and
  audited.
- **Reproducibility:** same model + same input + same version →
  same output (or documented non-determinism bounds for
  sampling models); evaluation runs are reproducible from stored
  provenance.
- **Held-out evaluation:** per-use-case held-out sets, never
  evaluated on training data; false-positive rate measured per
  use case; thresholds set per use case (e.g. stricter for
  change-risk than for similar-incident suggestions).
  (RECOMMENDATION — exact thresholds UNRESOLVED, D-11.)

## 6. End-to-end network-change scenario (§19.6)

The full scenario runs against the real engine (+ fixtures or a
non-production provider where a step needs one) and covers, in
order — each step asserted, none skipped silently:

1. Incident created (native ITSM) from a network alert, with
   required fields and CMDB link.
2. Incident triaged; related CI and similar past incidents found
   via search.
3. Problem record linked/created from the incident.
4. Change request created from the problem, with plan, risk,
   rollback plan, and affected CIs.
5. Change submitted for approval; requester cannot self-approve
   (engine refusal verified).
6. Approver approves with reason; approval is audited; change
   moves to approved.
7. Change is edited after approval → approval is revoked /
   revalidation required (returns to awaiting approval).
8. Re-approval obtained; change scheduled (conflict check runs).
9. Dry-run executed; dry-run evidence attached to the change.
10. Execution attempted (real execution path or honestly-labelled
    lab path — never simulated success); execution attempt audited.
11. Verification evidence attached; verification outcome recorded.
12. Change closed (or rolled back on failed verification, with
    rollback audited).
13. Incident resolved from the change; resolution linked.
14. Sync to the external ITSM (fixture or non-prod tenant):
    incident + change exported; provider ids recorded.
15. Provider-side update imported; conflict/loop checks pass;
    no echo back.
16. Outbox events verified: every state change produced exactly
    one applied effect; duplicate delivery is a no-op.
17. Search: incident, change and CI findable; permission filter
    verified as a second role; deleted test record disappears
    from the index.
18. Audit: the full chain verifies (`audit.verifyChain` valid);
    every step above has its audit row; a tampered row is
    detected (same method as Phase D).

**Acceptance bar:** all 18 steps pass on the real engine, or the
run is reported as failed/incomplete with the failing step named.
A step that needs a live provider and has none is reported as
"not run — no provider", never as passed.

## 7. Non-functional test areas

- **Performance smoke:** list rendering with 1,000+ records
  (pagination holds; no full-table load); sync of 1,000 records
  completes within a stated bound (bound to be set per step).
- **Accessibility:** same Phase D bar — tab order, visible focus,
  Esc/Enter, ARIA names; new screens added to the headless
  ARIA audit.
- **Themes / viewports:** 1024/1280/1440/1920 px, dark + light +
  system, zero horizontal overflow.
- **Leak audit:** the Phase D 32-check pattern extended to ITSM:
  no secret/token/password/recovery code in any engine response,
  stderr, toast, error, DOM, storage, outbox payload, index, or
  ML prompt/response log.
- **Log redaction:** adversarial record content (fake tokens,
  `Authorization:` headers pasted into descriptions) must not
  appear in `engine.log`.

## 8. Decision-resolution verification items (2026-12-01)

Source: user record dated 2026-12-01, "Molecule — Open Decisions
Resolution". These items are **verification requirements**, not
implementation. An item marked UNVERIFIED stays UNVERIFIED until a
test evidences it; the record approves directions only and authorizes
no implementation.

**Status: NOT VERIFIED unless a test below says otherwise. Nothing in
this section is verified by the record that created it.**

### 8.1 Tenant evidence — do not claim verified interoperability

The following must NOT be claimed as verified without tenant evidence
(each needs a test against a real tenant before the claim is made):

- ManageEngine `authtoken` acceptance.
- Jira approvals payload shape.
- Ivanti field names.
- SolarWinds pagination parameters.

A step that needs a live tenant and has none is reported as
"not run — no tenant", never as passed (same rule as §0 for live
providers).

### 8.2 Still UNVERIFIED (recorded, not re-tested by this record)

- **Kill-mid-write transaction crash test:** kill the engine
  mid-transaction; restart; no orphan state row, no orphan event,
  no half-written outbox row. UNVERIFIED.
- **Kafka retry exhaustion wall-clock test:** drive the 10-attempt
  exhaustion with real backoff timing; the DLQ must be reached by
  the wall-clock path, not only by a terminal failure shortcut.
  UNVERIFIED.

### 8.3 New verification items created by the 2026-12-01 resolution

- **SLA historical immutability:** for an evaluation instance,
  verify that the original policy identity/version, original
  calculation inputs, start timestamp, original breach target,
  calendar version/reference, timezone context, and initial
  evaluation context are all preserved after the policy is modified;
  verify that existing instances are NOT silently recalculated from
  the modified policy; verify that any correction to historical
  context is auditable (audit row with actor, reason, before/after).
- **Knowledge-publish governed approval:** verify that publishing
  requires a governed approval policy and an auditable
  revision-specific approval; verify that publishing without an
  approved instance is refused; verify that an approval for
  revision N does not authorize publishing revision N+1.
- **Search audit-sweep high-water mark:** verify that the sweep
  does NOT advance the high-water mark past failed/unprocessed
  records; failed rows wait for reconcile (regression test against
  the Step 6 behaviour where sweep failures advanced the mark).
- **Catalog conditional-field round-trip:** verify that conditional
  fields, help text, and default values survive a create → read →
  update → read cycle unchanged (regression test against the Step 4
  behaviour where the engine dropped them).
- **SLA pause precision:** verify pause accounting precision and
  record the observed granularity (whole-minute truncation is the
  known Step 4 behaviour; any change to it is a decision, not a
  silent fix).
- **Reopening semantics:** verify same-incident reopen for the same
  lifecycle, and new-linked-incident creation for a genuinely
  recurring resolved issue; verify the two paths are distinguishable
  in the record and the audit trail.
- **Emergency freeze override governance:** verify the override is
  explicitly governed, reason-required, audited, and time-limited;
  verify an expired override no longer applies.
- **ECAB approval expiry:** verify an ECAB approval carries an
  explicit expiry and that an expired ECAB approval is refused
  (never treated as approval).
- **Retrospective emergency approval default:** verify the 24-hour
  default applies where no policy states otherwise, and that a
  retrospective rejection is recorded (not silently dropped).
- **Notification-event constraints:** when the §16 notification
  events are implemented, verify they are non-authoritative (no ITSM
  outcome changes because a notification was delivered), carry no
  sensitive content (adversarial payloads), and never roll back an
  ITSM transaction on delivery failure.
- **Event permission boundaries:** when `events:replay` /
  `events:admin` are implemented, verify replay and destructive
  capabilities are NOT implicitly granted by `events:manage`, and
  that each boundary gates exactly its own operations.
- **Approver incident read (decision 1):** when implemented, verify
  an Approver can list/view the incidents relevant to its approvals
  and cannot read incidents outside that scope (permission-aware
  throughout, same bar as §4 search filtering).
- **Helix AR-JWT in-engine lifecycle (decision 7):** when
  implemented, verify login, refresh before expiry, and failure
  handling (expired token refused, refresh failure surfaced, never
  silently retried with a stale token).
- **Chrono-tz (decision 10):** when implemented, verify IANA zone
  handling in scheduling, calendars, and SLA calculations against
  a DST-boundary case (the Step 4 fixed-offset + explicit
  transitions model is the behaviour until then).
