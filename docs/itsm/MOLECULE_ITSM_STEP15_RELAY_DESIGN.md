# Molecule ITSM — Step 15 Relay Design

**Status: DESIGN ONLY — NOT IMPLEMENTED. 2026-12-02.**
No code, no migration, no dependency, no worker, no install is
authorized by this document. It is the design Step 16 will build
from, once the user approves the open items it records (notably
the per-package approvals P3/P4, the gateway shape R1, where Core
runs R2, credential delivery R4, and PKI R6).

**Decisions already made (recorded here, not re-asked):**

- **P1 — Python is a required runtime for automation features
  ONLY.** AAA, ITSM, events and search work without it. When
  Python (or the Relay) is absent, automation reports
  `relay-runtime-not-installed` honestly; it never pretends a job
  ran.
- **A2 — Renderers live in Python.** `plan.render` runs under
  sandboxed Jinja2; Core validates renderer output against a
  strict whitelist schema (§12) and stores the plan. This doc
  designs the render capability and the whitelist schema; no
  renderer code exists.
- **W2 — Delegated execution authorization.** An eligible human
  executor (`itsm.change:execute` + `aaa.apply:request`)
  authorizes the execution phase per change; the workflow acts as
  their agent for that change only; fail closed if the delegation
  expires or the executor is suspended/revoked.
- **W1 — Workflows trigger from the outbox via a local workflow
  consumer; Kafka mirrors events outward, never on a workflow's
  critical path.**

**Step 16 scope — LAB-ONLY (user decision, 2026-12-02).**
Step 16's Nornir worker is a separate LOCAL/LAB-ONLY
execution mode: it runs jobs against lab targets only (a
Linux SSH host, the Drones virtual routers, an IOS-XE lab
device). Production device execution remains AWX-exclusive
per the standing architecture constraint (AWX + Ansible is
the exclusive network-device execution layer) — Step 16
must not create a parallel production device-access engine,
and production devices are out of scope for Step 16, never
a target. The Vault-backed / AWX half of user decision 6
(Vault-backed credentials for server-side AWX execution) is
out of scope for Step 16 and needs a future
AWX-backed-collection design; it is not built here.

**Ground truth this design builds on (verified against the
tree at commit `39e8a00`, 2026-12-02; RE-BASELINED
2026-12-02 to commit `deaec11`, the Kafka expansion at
migration v17 — re-checked at `deaec11`: `relay.job.submit`
still refuses `RELAY_NOT_IMPLEMENTED`; no device, endpoint,
or Relay tables exist; 358 JSON-RPC methods; the event
mandate is unchanged by the expansion):**

- Step 14 (`rust/src/workflow.rs`, migration v16, 15
  `workflow.*` methods, 358 total): `system:workflow` identity
  with a NEVER list (never approve, never verify its own
  execution, never read secrets, never write AAA objects);
  delegation validated at `relay.job.submit` dispatch time
  (`validate_delegation` in `rust/src/workflow.rs`, ~line 783);
  `relay.job.submit` currently refuses `RELAY_NOT_IMPLEMENTED`
  and writes NO execution evidence; ECA action `workflow.start`;
  `molecule.workflow.*` events + Kafka topic
  `molecule.workflow.events.v1`; 9 seed workflows.
  Source: `docs/itsm/MOLECULE_ITSM_STEP14_WORKFLOW.md` §§4–7.
- Change management: lifecycle `draft → pending-approval →
  approved → scheduled → in-execution → executed → verified →
  closed`; approval/execution/verification are separate fields
  (`itsm_changes.lifecycle_state`, `approval_state`,
  `execution_state`, `verification_state`,
  `rollback_state` in `rust/src/migrations.rs`); execution gate
  at run time; SoD R1 requester≠approver, R2 approver≠executor
  (high-risk), R3 executor≠verifier; six failure kinds
  (connectivity / protocol-response / authentication /
  authorization / command-acceptance / resulting-state);
  interfaces `startPrecheck`, `completePrecheck`, `dryRun`,
  `recordBackup`, `execute`, `recordExecution` (only the
  executor who started may record), `rollback`, `verify`.
  Source: `docs/itsm/MOLECULE_ITSM_CHANGE_MANAGEMENT.md` §§4–6;
  `rust/src/itsm.rs` (`PERM_CHANGE_EXECUTE` =
  `itsm.change:execute`, executor must also hold
  `aaa.apply:request`).
- CMDB: typed CIs (`itsm_cmdb_cis`, `itsm_cmdb_classes`,
  `itsm_cmdb_rels` in `rust/src/migrations.rs`); relationships
  `depends-on`/`hosted-on`/`connected-to`/`member-of` (+ `runs`,
  `located-in`, `managed-by`, `provides`, `uses`,
  `redundant-with` in the model doc); exact-rule duplicate
  detection; reconciliation never auto-merges; `verified`
  confidence needs a human; discovery source + confidence
  fields. Source: `docs/itsm/MOLECULE_ITSM_CMDB_MODEL.md`.
- Secrets: keyring + AES-256-GCM, zeroize; values never shown
  after save; rotation engine-generated. Source:
  `docs/itsm/MOLECULE_ITSM_SECURITY_AND_THREAT_MODEL.md` §1.
- Network posture: Core has NO network listener; Docker web
  path is loopback-only via a Node proxy; no inbound webhook
  listener; HTTP client is `ureq` + `rustls` (client side only).
  No async runtime (`tokio` evaluated, not adopted; std threads
  throughout).
- Event mandate: every mutating method emits a registered,
  secret-scanned event in the same transaction (domain row +
  audit row + event row); outbox with at-least-once delivery,
  per-aggregate ordering, backoff + jitter, DLQ; payloads carry
  ids/states/codes/hashes only — no configs, command text,
  device output, credentials or free text.
  Source: `docs/itsm/MOLECULE_ITSM_EVENT_DRIVEN_ARCHITECTURE.md`.
- Python SDK exists (`python-sdk/`, stdlib only, zero runtime
  deps) — a JSON-RPC-over-stdio client; it is NOT the Relay
  worker. The Relay worker is a separate Python program designed
  here.

**What "Relay" means in this document.** The Relay is the first
real executor/verifier behind the change interfaces that today
only record reports. Until it exists, change states stay honestly
`not-executed` / `not-supported` — nothing in this design
changes that, and Step 16 must not claim execution works until a
real job has run against a real (or lab) device and its evidence
has been evaluated by Core.

## 1. One agent contract, two deployments

There is exactly ONE worker contract: the Python worker defined
in §2–§5. It is deployed in two shapes, in sequence. Local first;
remote later. The worker code does not change between them — only
its supervisor and its transport do.

### 1.1 Local Relay (Step 16 — first)

- The Python worker runs as a **child process of
  `molecule-engine`**, spawned the same way the Electron main
  spawns the engine today: a sidecar with a 5 s startup budget,
  stdio NDJSON, one automatic restart, then an honest down state
  (the engine's existing sidecar discipline, per the Event
  Architecture doc §1).
- Transport is **stdio NDJSON only** — the same framing as the
  engine's own JSON-RPC. No socket, no HTTP, no listener on
  either side. The worker reads jobs on stdin, writes progress
  and results on stdout, logs (redacted, §8) on stderr.
- **Envelope integrity: HMAC-SHA256 with a per-launch key.**
  Core generates a fresh 256-bit key at worker launch, passes it
  to the worker over an inherited pipe/file descriptor (never as
  a command-line argument — argv is visible in `ps` — and never
  in an environment variable the shell would inherit), and signs
  every job envelope with it (§3). The worker verifies the HMAC
  before parsing any job field, and signs every result it
  returns. The key lives only in the two processes' memory, is
  zeroized on worker exit, and is never persisted, logged, or
  reused across launches. A worker that receives a job with a
  bad signature refuses it (`rejected`, §6) without touching a
  device.
- The worker runs as the **same OS user as the engine**, with
  the engine's data directory as its only writable location
  (evidence buffer, §4.5). It needs no privilege beyond network
  egress to the management endpoints named in its jobs.
- Failure of the worker process is a Core-side event, not a
  silent gap: Core's heartbeat/watchdog (Step 13: 30 s ping,
  5 s timeout, one auto-restart then honest down state) applies
  to the worker child as it does to the engine child. While the
  worker is down, `relay.job.submit` refuses with
  `relay-runtime-not-installed` / `relay-unavailable` — never
  with a queued job that looks dispatched.

### 1.1a Docker-first topology (Step 16 — decided 2026-12-02)

User decision 5: the Docker web container is the FIRST
execution environment for Step 16; the Electron
bundled-interpreter path is deferred, not dropped. The
topology in the Docker-first shape is:

```
browser → Node proxy (scripts/web-server.mjs) → engine as a
stdio child of web-server.mjs → worker as a stdio child of
the engine
```

- No new container, no new port, no new network surface.
  The worker runs inside the same container as the engine
  and the Node proxy; the container stays loopback-only (the
  existing posture).
- **Supervision gap — RESOLVED in Step 16 (not just in this
  doc):** the Step 13 one-auto-restart watchdog lives in the
  Electron main (`src/main/bridge.ts:114–121`);
  `scripts/web-server.mjs` has NO restart logic — if the
  engine crashes in Docker, `/health` just reports down. In
  the Docker-first shape the ENGINE itself must supervise
  and restart the worker (heartbeat + one auto-restart, then
  an honest down state, the same discipline as §1.1). That
  supervision is part of Step 16 deliverable D4; the doc
  does not leave it as a note.
- **Sequencing:** Docker image first (pinned Python runtime
  + locked dependencies baked into `Dockerfile.web`, per the
  Packaging doc §5). The Electron bundled-interpreter path
  (interpreter as an `extraResources` artifact + OPEN-D22-1
  bridge change) is deferred to a later packaging step, not
  dropped — it is the same Option B mechanism applied
  second. No duplicate execution environments are maintained
  in Step 16: one worker path (Docker), one lockfile.
- **Electron remains the desktop UI; in the Docker shape the
  UI is the browser.** The UI is the same React app either
  way (`src/renderer`, served by the Electron window on the
  desktop or by the Node proxy in the container). Electron
  main does not spawn Python and does not manage the venv;
  the engine owns the worker child process in both shapes.

### 1.2 Remote Relay (later — design only here)

- The **same Python worker** runs on a remote host (a site
  gateway host, a jump host, a branch office box), supervised
  by a **small Rust supervisor** on that host. The supervisor is
  a new, small binary: it spawns/restarts the worker, holds the
  worker's stdio, and is the only process that talks to the
  network. The worker itself still never opens a socket.
- Supervisor ↔ gateway transport is **outbound mTLS only**:
  the supervisor initiates a TLS connection to the gateway with
  a client certificate; the gateway never initiates a connection
  to a Relay. A Relay behind NAT or a firewall that blocks
  inbound connections still works, because nothing inbound is
  ever needed. Mutual authentication is mandatory — server-only
  TLS is not acceptable, because the gateway must know *which*
  Relay is connecting before it hands it a job.
- The **gateway is a separate `molecule-gateway` binary** that
  keeps Core listener-free. Core's "no network listener" posture
  is a security property of the product, not an accident of the
  current build: Core never gains a socket because a remote
  Relay exists. The gateway is the component that listens; it
  speaks to Core over the same stdio NDJSON JSON-RPC the
  Electron main uses today (one more local client of the engine,
  no new engine transport), and to Relays over mTLS. If the
  gateway is compromised, the attacker still has no direct path
  to Core's database — every job the gateway forwards must still
  pass Core's own validation (§3, §6) before it is dispatched,
  and every result must still pass Core's evaluation before it
  becomes evidence.
- **Identity and enrolment (PROPOSED, see R6):** each Relay has
  a unique identity (a Relay id + a client certificate issued
  by a Molecule-internal CA or by an operator-supplied CA).
  Enrolment is a human-approved operation (an Admin enrols a
  Relay, the way a Relay group is created — see the Step 14
  seed `wf-relay-enrollment-approval`, which waits on an
  `enrollment-approved` signal). A Relay that is not enrolled
  gets no jobs, no credentials, and no acknowledgement of its
  existence beyond a refused connection. Certificate rotation
  and revocation are R6 and are NOT designed here beyond the
  requirement that revocation must take effect without a Core
  restart and must be auditable.
- **What the gateway does NOT do:** it does not decide whether
  a job may run (Core decides, §6); it does not hold device
  credentials (they travel per-job, §3, delivered by Core
  through the gateway as an opaque, encrypted-to-the-Relay
  blob — see R4); it does not store evidence (evidence flows
  Relay → gateway → Core, and Core stores it, §4.5 and the
  Evidence Design doc); it does not render plans (rendering is
  a worker capability, §4, validated by Core, §12).

### 1.3 What is shared, what differs

| Concern | Local Relay | Remote Relay |
|---|---|---|
| Worker program | Same Python worker, same capabilities | Same |
| Job envelope | Same shape (§3) | Same shape |
| Transport worker↔parent | stdio NDJSON, HMAC per-launch key | stdio NDJSON to the local supervisor, HMAC per-launch key (supervisor holds the key) |
| Transport to Core | None — worker is Core's child | Supervisor → gateway over outbound mTLS; gateway → Core over local stdio |
| Credential delivery | Pipe-only, per job, from Core's secret store (§3, R4) | Same credential, encrypted to the Relay; gateway cannot read it (R4) |
| Offline behaviour | N/A (same host) | §7 |
| Identity | Process identity (child of Core) | Unique Relay id + client certificate (R6) |

## 2. Worker protocol: NDJSON over stdio

### 2.1 Framing

- One JSON object per line on stdin (job in) and stdout
  (progress/result out). No length prefix, no binary frames.
  This is the framing the engine already uses for its own
  JSON-RPC, so the same parsers, the same line discipline, and
  the same "a malformed line is an error, not a crash" rule
  apply.
- Every job-scoped message carries `protocol:
  "molecule.relay/1"`, `jobId`, and `seq` (a per-job monotonic
  integer starting at 1, so a duplicated or reordered line is
  detectable). Heartbeats carry no `jobId`/`seq`: they are
  worker-scoped, not job-scoped (G5 correction — the earlier
  draft claimed every message carries all three).
- Per-attempt correlation (issue #16): every dispatch mints a
  fresh `dispatchId` (UUID v4) inside the signed envelope; the
  worker echoes it into every result for that dispatch, so Core
  accepts a result only when its `dispatchId` equals the dispatch
  currently awaited. A well-formed but unexpected id — a stale,
  duplicate, conflicting, or late result, or one naming another
  job — is ignored + audited and Core keeps reading for the real
  answer; a missing or malformed id fails the job closed with
  `MALFORMED_RESULT`. On ack-timeout re-dispatch Core mints a
  FRESH `dispatchId` (rebuild + re-sign, awaited id moves with
  it): the re-dispatched line is a new dispatch, not a retry of
  the old one — so a nonce-replay rejection for the replayed line
  is distinguishable from the first dispatch's answer.
- Messages are UTF-8 JSON. No message may contain a credential
  value, a config body, or raw device output except inside the
  designated, size-bounded, evidence-referenced fields (§4.5).
- The worker MUST NOT print anything to stdout except protocol
  messages. All diagnostics go to stderr, redacted (§8), and
  stderr is drained by the parent (supervisor/Core) into a
  rotated log, never into the job result.

### 2.2 Message shapes

**Job (Core → worker, stdin, one line):**

```jsonc
{
  "protocol": "molecule.relay/1",
  "kind": "job",
  "seq": 1,
  "envelope": { /* §3 — the signed job envelope */ },
  "credential": { /* §3.5 — pipe-only, job-scoped; NOT logged, NOT in any event */ }
}
```

The envelope and the credential are separate objects on
purpose: the envelope is signable, auditable (by reference),
and forwardable through the gateway; the credential is a
per-job secret that exists only on the Core→worker pipe (local)
or inside the Relay-encrypted blob (remote, R4). The gateway
never sees a plaintext credential.

**Progress (worker → Core, stdout):**

```jsonc
{
  "protocol": "molecule.relay/1",
  "kind": "progress",
  "jobId": "…",
  "seq": 2,
  "phase": "connecting | running | uploading-evidence",
  "detail": "host 1 of 2",          // short, enumerated or id-only text
  "at": "2026-12-02T…Z"
}
```

Progress is advisory: Core records the latest phase for the
job's status display and nothing else. A job that sends no
progress is not failed for silence; a job that sends progress
forever without a result still hits the result timeout (§2.3).

**Result (worker → Core, stdout, exactly one per job):**

```jsonc
{
  "protocol": "molecule.relay/1",
  "kind": "result",
  "jobId": "…",
  "seq": 3,
  "dispatchId": "…",          // echoes the dispatch's id (§2.1) — required
  "status": "completed | failed | rejected",
  "failureKind": null | "connectivity | protocol-response | authentication | authorization | command-acceptance | resulting-state",
  "capabilityResults": [ /* one per target, §4.4 */ ],
  "evidenceRefs": [ /* §4.5 — content hashes + storage refs */ ],
  "reason": "…",               // rejected only: one of the eight §9.1 reason keys
  "details": { /* rejected only: missingField and/or platform, ≤ 4 KiB */ },
  "startedAt": "…",
  "finishedAt": "…",
  "sig": "…"   // HMAC-SHA256 over the canonical result, per-launch key
}
```

`rejected` is the worker's pre-evaluation decision (issue
#16): the envelope failed one of the six §3.4 checks (or the
capability is unsupported for the platform) BEFORE any device
contact, so the result carries no `capabilityResults` and no
evidence. It is a *result* status, not a stored job state —
Core evaluates it into a stored `failed` with the mapped
failure code (§9.1) and the job-level `rejection` object
(`{reasonKey, stage, checkId, failureCode, offendingField,
message}` — engine-composed, never worker text), then
`evaluated` → `closed` (§6). A rejected result that fails
Core's validation (unknown reason, oversized or
out-of-contract details, prohibited content) fails the job
closed with `MALFORMED_RESULT` instead.

**Heartbeat (both directions, when idle):** `{"kind":
"heartbeat", "at": "…"}` every 30 s while the worker is alive
with no job in flight (matching the Step 13 watchdog rhythm).
A missing heartbeat for 2 consecutive intervals is a worker
health signal, not a job failure: Core marks the worker
`degraded` and does not dispatch new jobs until a heartbeat
returns or the worker is restarted.

**Capability advertisement (issue #17, migration v21).** The
worker advertises what it can do, and Core validates jobs
against the advertisement before dispatch — the worker's word
about its own build, checked, not assumed. Each heartbeat
carries `workerVersion` (the worker build string, e.g.
`0.1.0-step17-fortios`) and `capabilities`, an object mapping
each platform the worker serves to its sorted capability list
(e.g. `{"fortios": ["config.backup", "config.diff",
"config.fetch", "inventory.collect", "precheck.run"], "eos":
[…], "ios-xe": […]}`). The advertisement is validated by Core
on receipt: the platform must be a known Relay platform, every
capability must be a known worker capability, and the
serialized capabilities object is capped at 4 KiB. A malformed
payload never clears the last good advertisement silently — it
is kept, the error is recorded, and `relay.health` surfaces it
as `advertisementError`. The advertisement is scoped to the
worker launch: it lives on the supervisor's per-launch child
record (the per-launch identity already exists as the child's
HMAC key) and dies with the child, so a downgraded or
restarted worker cannot inherit the previous build's
capabilities. `relay.job.submit` validates the (platform,
capability) of every resolved target against the advertisement
for THIS launch, BEFORE any job row is created: no
advertisement at all (an older worker build that never
advertises) fails closed, and an unadvertised (platform,
capability) is refused with `UNSUPPORTED_CAPABILITY` naming
the platform, the capability and the worker version. The
worker-side envelope check 5 stays authoritative per job
(defense in depth). For enrolled (remote) relay nodes the
advertisement is stored in `relays.capabilities_json` (v21,
nullable; nothing writes it in v0 — it is the Step 19 remote
surface) and `relay.node.get` flattens it to the sorted unique
capability list the `RelayNode` contract carries (null /
unparseable → `[]`, never invented). The local worker's row is
auto-created on spawn (issue #21): id `"local"`, group the
worker's envelope group ("rg-lab" by default), `identity_ref`
the per-launch nonce, state 'enrolled' while alive. A restart
replaces the row (new nonce, new version, new advertisement),
never inherits the previous launch's capabilities; the row is
deleted when the worker stops, any leftover from a dead engine
process is pruned at engine startup, and `relay.node.get` /
`list` refuse to show it when the worker is not currently
alive — so the row describes a LIVE worker only. The
advertisement is also surfaced via `relay.health`
(`worker.workerVersion`, `worker.capabilities` as the platform
→ list map — the map preserves per-platform attribution, unlike
the flat node list — and `worker.advertisementError`). The local
node is supervisor-managed: admin suspend/revoke of id "local"
is refused rather than silently undone at the next spawn. Group
rule: a relay group served by several workers aggregates by
INTERSECTION (fail-closed); union would re-create the
misleading-job symptom the advertisement exists to prevent, via
envelope check 5. (Implemented 2026-12-04; verified by the
fortios engine tests and the §14.3 live test. Local row:
issue #21, implemented 2026-12-04.)

### 2.3 Timeouts — PROPOSED numbers (justify or revise in Step 16)

These numbers are proposals, not measurements. They are
justified against the device-operation reality (SSH connect +
CLI round-trips are seconds, not milliseconds; a config apply
across a site is minutes, not hours) and must be confirmed
against real device timings in Step 16 verification. Every
timeout is a Core-side enforcement: the worker may also enforce
its own, shorter internal timeouts, but Core never trusts the
worker's clock for a deadline — Core measures from dispatch.

| Timeout | Proposed | Justification |
|---|---|---|
| Worker startup (spawn → first heartbeat) | 5 s | Same as the engine sidecar startup budget (Event Architecture §1); a Python interpreter + imports should be warm well inside this on the target host class. If the venv is cold (first-run install, Packaging doc §1 Option A / §3), startup is measured separately and reported as `relay-startup`, not counted against jobs. |
| Job acknowledgement (dispatch → worker `acknowledged`) | 20 s | Covers process spawn if the worker is cold-started per job (it is not — the worker is long-lived) plus envelope HMAC verification and inventory build (§5). A worker that cannot acknowledge in 20 s is wedged, not slow. |
| Per-target connect | 30 s | SSH connect + banner + auth against a reachable device is normally < 5 s; 30 s absorbs slow auth (RADIUS-backed device login) without letting a hung socket stall a job. |
| Per-target command | 60 s | A single `show` or config-set round-trip; long-running device commands (e.g. a software copy) are NOT single commands in this contract — they are jobs of their own with their own envelope. |
| Whole job (dispatch → result) | 15 min | Upper bound for a multi-target apply + verify across one Relay Group. Longer work must be split into more jobs by the workflow, not by stretching this timeout. |
| Evidence upload (result → evidence stored) | 5 min | Evidence bodies are bounded (§2.4); 5 min covers a slow local disk, not a network transfer (local) or a slow mTLS link (remote). |
| Delegation validity window | per delegation `expiresAt` | Set by the authorizing executor; Core refuses dispatch past it (W2, `validate_delegation`). No default is set here — the UI/Step 16 must propose one (OPEN-15-1). |

Timeout expiry is a Core decision, not a worker claim: on
expiry Core marks the job `expired` (§6), audits it, and — for
a job that may have partially executed — marks the workflow
step `state-check` (Step 14 restart-recovery semantics: never
a blind re-execute; `workflow.checkStep` decides). The worker,
on learning its job expired (a `cancel` message, §6), aborts
cleanly and reports what it had done up to the abort as
evidence, never as a success.

### 2.4 Body limits — PROPOSED numbers (justify or revise in Step 16)

| Limit | Proposed | Justification |
|---|---|---|
| One protocol line (job, progress, result) | 1 MiB | A job envelope is ids + refs (kilobytes). A result is structured outcomes + hashes (kilobytes). Anything bigger is evidence, and evidence travels by reference (§4.5), never inline. 1 MiB leaves headroom for a multi-target result while still bounding a runaway worker's output. |
| One evidence body (raw config, device output, diff, dry-run report) | 10 MiB | A full running-config for a large device is typically < 1 MiB of text; 10 MiB covers the largest realistic single-device artifact with an order of magnitude to spare. Larger artifacts are refused with `evidence-too-large` (a failed job with a named reason, not a truncated success). |
| Total evidence per job | 50 MiB | Bounds one job's storage footprint; a job that needs more is split by the workflow into more jobs. |
| Per-target structured result | 64 KiB | Structured outcomes are small by construction (§4.4); this cap catches a driver returning a megabyte of "structured" data. |

All limits are enforced by Core on receipt (a line over 1 MiB
is dropped and the job marked `failed` with
`failureKind: protocol-response` — the worker violated the
contract) and by the worker on send (it refuses to emit an
over-limit result and instead sends a `failed` result naming
the limit). Limits are configuration, not code constants: they
live in a Relay configuration record so an operator can raise
them with an audited change, but they may never be set to
"unlimited".

## 3. Job envelope

The envelope is the unit of authorization. It is signed by
Core, verified by the worker, and — for remote Relays —
forwarded through the gateway without the gateway being able
to alter it (any alteration breaks the signature; the worker
refuses the job). It contains **references only**: no
credential values, no config bodies, no command text. The
rendered plan it points at is stored in Core (§12) and fetched
by the worker by reference, never embedded in the envelope.

```jsonc
{
  "protocol": "molecule.relay/1",
  "jobId": "job_…",                       // Core-assigned UUID; the job's identity everywhere
  "idempotencyKey": "chg:<changeId>:execute:<n>",  // §3.1
  "relayGroup": "rg-site-b",               // which Relay (group) may run this job
  "capability": "config.apply",            // §4 — exactly one capability per job
  "target": {
    "ciId": "CI-…",                        // the CMDB CI (see Device Model doc)
    "managementEndpointRef": "ep_…"        // reference to the stored endpoint record — never an address in the envelope
  },
  "planRef": "plan_…",                     // stored plan (rendered, whitelist-validated, §12); null for read-only capabilities
  "stepRef": "chg:<changeId>:step:<n>",    // which change step this job executes
  "correlation": {
    "workflowInstanceId": "…",
    "changeId": "chg_…",
    "eventId": "evt_…"                      // the outbox event that caused the dispatch
  },
  "authorizedBy": "deepak",                // the delegating executor (W2); a username, never a session
  "expiresAt": "2026-12-02T…Z",            // delegation + job expiry; Core refuses dispatch past this
  "nonce": "…",                            // 128-bit random, one per job; replay protection (§3.2)
  "sig": "…"                               // HMAC-SHA256 (local) or gateway-forwarded Core signature (remote) over the canonical envelope
}
```

### 3.1 Idempotency

`idempotencyKey` is `chg:<changeId>:execute:<n>` where `<n>`
is the execution attempt number for that change (1 for the
first execution, incremented on rework/re-execution after a
failed verification). Core enforces uniqueness of
`(idempotencyKey)` in its job table: a redelivered dispatch
with the same key returns the existing job instead of creating
a second one, and a worker that receives the same key twice
returns the stored result instead of re-executing. This is the
same idempotency discipline as the workflow instance's
`(definition_id, trigger_event_id)` UNIQUE pair (Step 14 §2)
and the outbox's `event_id` uniqueness (Event Architecture
§4). Re-execution after a genuine failure is a NEW job with a
new `<n>` — never a replay of the old key — so that "we tried
twice" is visible in the record.

### 3.2 Replay protection

- `nonce`: 128-bit CSPRNG per job. Core records every nonce it
  has issued; the worker (and the gateway) reject a job whose
  nonce it has already seen. Nonces are retained for the
  retention window of the job record (see the Evidence Design
  doc), then purged with the job.
- `expiresAt`: a job dispatched after its expiry is refused by
  the worker before any device contact; a job that expires
  mid-flight is cancelled by Core (§6) and its partial work is
  reported as evidence, never as success.
- `sig`: HMAC-SHA256 over the canonical JSON of the envelope
  (keys sorted, no whitespace — the same canonicalization the
  audit hash chain uses, so the construction is already in the
  codebase's vocabulary). Local: the per-launch key (§1.1).
  Remote: the signature is computed by Core with a
  per-Relay-group key established at enrolment (R6); the
  gateway forwards the envelope untouched and cannot forge a
  new one, because it does not hold the key.
- **Stolen envelope:** an attacker who captures a signed
  envelope learns the target CI id, the capability, and the
  change id — all non-secret references — and nothing else. They
  cannot re-execute it (nonce seen + expiry), cannot alter it
  (signature), and cannot extract a credential from it (there
  is none in it). The residual risk is information disclosure of
  the target list; that is accepted and recorded in the Threat
  Model doc.

### 3.3 What is NOT in the envelope

- No credential values, no passwords, no keys, no tokens.
  Ever. (Event mandate §2.6; Security doc §2 rule 4.)
- No config bodies, no command text, no device output. The
  plan is referenced by `planRef` and fetched by the worker
  from Core through the same authenticated channel that carried
  the envelope (local: a second stdio request; remote: the
  supervisor requests it from the gateway, which requests it
  from Core — the plan travels the same protected path as the
  envelope, and is itself validated against the whitelist
  schema on receipt, §12).
- No free text. Every human-readable string in the envelope is
  an id, a code, or an enumerated value. Free text lives in the
  change record and the audit row, not in the job.

### 3.4 Envelope validation (worker side, before any device contact)

1. Verify `sig` (fail → `rejected`, no device contact, audit
   via Core on the next heartbeat — a rejected job is reported
   to Core as a result with `status: rejected` and the reason).
2. Check `expiresAt` against the worker's clock (fail → `rejected`;
   clock skew is handled per §7 of the Threat Model doc — the
   worker's clock is not trusted for authorization; Core's
   expiry is authoritative and the worker's check is a
   backstop).
3. Check `nonce` against the seen-nonce set (fail → `rejected`).
4. Check `relayGroup` matches this worker's group (fail →
   `rejected` — a job for another group must never run here,
   even if it arrived).
5. Check `capability` is in this worker's capability set for
   the target's platform (§4, Device Model doc) (fail →
   `rejected` with `unsupported-capability`).
6. Fetch the plan by `planRef` (if any) and validate it against
   the whitelist schema (§12) a second time, worker-side
   (defense in depth — Core already validated it at render
   time; the worker re-validates because the plan crossed a
   trust boundary). Fail → `rejected`.

Only after all six checks pass does the worker build its
inventory (§5) and contact a device.

### 3.5 Credential delivery (pipe-only)

- The credential for a job is delivered separately from the
  envelope, on the same pipe (local) or inside a blob encrypted
  to the Relay (remote — R4, exact construction undecided).
- It is **job-scoped**: one credential, one job, one target.
  It is injected into the in-memory inventory (§5) and dropped
  when the job ends — the worker process holds no credential
  between jobs. A long-lived worker that has run a job holds
  nothing an attacker can steal from its memory after the fact
  (see the residual-risk note in the Threat Model doc).
- The credential is a **reference resolution, not a value in
  Core's database row**: Core resolves the endpoint's
  `credentialRef` (Device Model doc §5) through the existing
  secrets path (keyring + AES-256-GCM, the `secrets` table in
  `rust/src/migrations.rs`) at dispatch time, decrypts it in
  Core memory, and hands the plaintext to the worker over the
  pipe. The plaintext never touches disk on either side, never
  appears in an event, an audit row, a log line, or a result.
- The worker uses the credential only through the driver
  (Netmiko/Paramiko/ncclient session objects); it never prints
  it, never includes it in a result, never writes it to the
  evidence buffer. The secret scan (§8) is the backstop that
  catches a driver that echoes it.

**Credential rotation (Step 17 release, migration v20).**
Resolution is newest-active-wins: when several active
credentials match a target, Core dispatches with the most
recently created one (endpoint-scoped first, then CI-wide;
`ORDER BY (endpoint_id IS NOT NULL) DESC, created_at DESC,
rowid DESC` — rowid, not id, breaks same-second `created_at`
ties, because ids are random UUIDs and `id DESC` would pick a
random winner instead of the newest). The explicit operation is
`relay.device.rotateCredential` (Admin-only, `relay:manage`):
in one transaction it inserts the new credential (state
`active`) and moves the old one to `superseded` (or `revoked`
with `policy: "revoke"`), stamping `superseded_by` /
`superseded_at` (or `revoked_at`), and emits
`molecule.relay.credential_rotated` plus the existing
`molecule.relay.credential_ref_changed`. `relay.device.
setCredential` accepts an optional `supersedeExisting`
(default false) that supersedes same-scope active credentials
in the same transaction. Every job pins the credential it was
submitted with (`relay_jobs.credential_id`, primary target
only for multi-target jobs): a job submitted before a
rotation keeps the old credential; a job submitted after
carries the new one. Before v20, resolution picked the
OLDEST active credential, so rotating via `setCredential`
silently never took effect — that is the bug this fix
removes; no design doc ever stated oldest-wins as intended
semantics, it was only in the query.

**What makes the pipe "authenticated" (Step 15 review,
2026-12-02).** The pipe is authenticated by three facts
together: (1) the envelope is HMAC-signed with the
per-launch key (§1.1, §3.2) and carries a nonce Core
records — the worker verifies the signature and the nonce
before any device contact (§3.4); (2) the worker's stdin
pipe is inherited from Core at spawn, and only the parent
process holds the write end — no other process can write a
job or a credential into it (pipe inheritance by a
parent-only writer); (3) the credential is delivered in the
same write sequence as its envelope, on the same pipe, for
the same `jobId`. **The credential object is NOT separately
HMAC-bound to the envelope in Step 16: its authenticity
rests on pipe inheritance alone.** That is a deliberate
decision, not an omission: binding it would mean putting a
hash of the credential value into the signed envelope, and
that hash would be an offline-guessing oracle for a weak
device password to anyone who captures an envelope (§3.2).
The envelope's nonce ties the job to the credential
delivery; the pipe's parent-only write end ties the
delivery to Core. If a future step needs a stronger
binding, it must solve the oracle problem first — it is not
assumed away here.

## 4. Capability + task contract

One Nornir task function per capability. The worker's job is to
run exactly one capability against exactly the targets in its
envelope, and to return a structured result. It never invents
work, never expands its target list, never runs a second
capability "while it is there".

### 4.1 The capability table

| Capability | What it does | Writes to a device? | Needs a plan? |
|---|---|---|---|
| `inventory.collect` | Collects facts (platform, version, interfaces, serial) from the target and returns them structured | No | No |
| `config.fetch` | Fetches the running (and, where supported, startup) configuration as evidence | No | No |
| `config.backup` | Fetches the running configuration and stores it as the change's backup (`backupRef`) | No | No |
| `interface.status` | Returns interface state (up/down, speed, errors) for the target | No | No |
| `plan.render` | Renders a stored Jinja2 template with validated inputs into a candidate config (A2, §12) | No | Yes — template + inputs, not a device |
| `config.diff` | Computes the diff between the stored plan and the device's current config, without applying anything | No | Yes |
| `config.dryrun` | Applies the plan in the device's dry-run / candidate / check mode (where the platform supports one) and reports what would change | No (candidate only) | Yes |
| `precheck.run` | Runs the change's precheck checks (reachability, state queries named in the verification plan) and reports per-check pass/fail | No | No (checks are named in the change record) |
| `config.apply` | Applies the stored plan to the device | **Yes** | Yes |
| `config.rollback` | Applies the stored backout plan / restores the stored backup | **Yes** | Yes (backout plan or backup ref) |
| `verify.run` | Runs the change's verification checks (the `verificationPlan`) and reports per-check pass/fail with evidence refs | No | No |

**Per-platform support is data, not a promise.** Whether a
platform supports `config.dryrun`, `config.rollback`, or
candidate-config semantics is declared in the Device Model
doc's per-platform capability table (§6 there). A capability
that the platform does not support is reported as
`not-supported` with the reason — the honest value the change
record already carries (`rollbackState: not-supported`,
`dryRunSupported: 0` in `itsm_change_steps`). The worker never
simulates a dry-run by applying and rolling back, and never
reports a rollback it did not perform.

### 4.2 Input contract (what a task function receives)

A task function receives exactly two things:

1. The **validated envelope** (§3) — after the six checks in
   §3.4.
2. The **stored plan step** (for plan capabilities) — fetched
   by `planRef`, already whitelist-validated by Core (§12) and
   re-validated by the worker.

It receives **NO free-form commands**. There is no capability
that takes arbitrary CLI text from a user, a workflow, or an
event. If a future need arises for ad-hoc commands, it is a
new capability with its own authorization, its own audit, and
its own user decision — it is not smuggled in as a parameter
to `config.apply`. This is the single most important
constraint in the whole design: the worker is a
capability-restricted executor, not a shell (see the Threat
Model doc's MUST-NOT list).

### 4.3 Driver selection

- The driver for a target is chosen from the target's stored
  platform (Device Model doc §4): IOS/IOS-XE/NX-OS/EOS/Junos
  via Netmiko (CLI) or NAPALM (getters + candidate config);
  NETCONF-capable platforms via ncclient where the capability
  needs it (`inventory.collect`, `config.fetch` on Junos/
  IOS-XE NETCONF); Scrapli is a later alternative, not a
  first-platform driver (see the Dependency Review doc — the
  `nornir-scrapli` / Scrapli 2.0 transition is unresolved).
- The worker uses **one driver per job**, chosen before
  connecting. It does not fall back from one driver to another
  mid-job: a fallback would mask a real incompatibility and
  make the result unreproducible. If the chosen driver cannot
  connect, the job fails with the mapped failure kind (§9).
- Nornir is the **task runner and inventory holder**, not the
  device driver: it provides the per-job inventory (§5), the
  threaded execution over the (small, envelope-bounded) target
  list, and the result aggregation. The device work itself is
  done by the Netmiko/NAPALM/ncclient calls inside the task
  function.

### 4.4 Output contract (what a task function returns)

Every capability returns the same structured shape, one entry
per target:

```jsonc
{
  "ciId": "CI-…",
  "status": "completed | failed | not-supported",
  "failureKind": null | "connectivity | protocol-response | authentication | authorization | command-acceptance | resulting-state",
  "failureCode": "NETMIKO_TIMEOUT",   // driver error code, if any — the class name mapping is §9 (VERIFIED in Step 16, D10)
  "evidenceRefs": [ { "evidenceId": "ev_…", "sha256": "…", "kind": "config | diff | output | dry-run-report | backup" } ],
  "facts": { "schema_version": 1, "vendor": "cisco", "platform": "ios-xe", "common": { "model": "…", "serial_number": "…" }, "vendor_specific": { "cisco": { "ios-xe": {} } }, "source": { "collection_method": "ssh", "commands": [ "…" ], "raw_inventory": {} } },  // inventory.collect only; absent elsewhere
  "configHashes": { "before": "sha256:…", "after": "sha256:…" },  // config.apply / config.rollback only; nulls elsewhere
  "timing": { "connectMs": 1234, "runMs": 5678 },
  "summary": "2 interfaces up, 1 down"   // short, structured, enumerated — never free-form device output
}
```

Rules:

- `status: completed` means the capability did what the
  envelope asked, on that target, and the evidence supports it.
  It does not mean "the change worked" — that is Core's
  evaluation (§6) and the verifier's decision, not the
  worker's.
- `failureKind` is one of the six change failure kinds, mapped
  from the driver exception per §9. A failure kind is mandatory
  whenever `status` is `failed`; a result without one is
  rejected by Core as malformed.
- **Raw device output stays in the evidence buffer, never in
  the result that becomes an event.** The result carries
  `evidenceRefs` (ids + SHA-256 hashes) and short summaries.
  The full output is stored as evidence (§4.5, Evidence Design
  doc) and is retrievable only through a permission-checked
  Core method, never through the event stream.
- `configHashes.before` / `.after` are SHA-256 hashes of the
  device's running config before and after the capability ran
  (for mutating capabilities). They are the tamper-evidence
  that lets Core — and a later auditor — confirm what changed
  without trusting the worker's word alone. For read-only
  capabilities they are null, not faked.
- **`facts` is a versioned three-layer object, mandatory for
  `inventory.collect`** (issue #13). The per-target result MUST
  carry the collected inventory facts at the top level as:
  `{"schema_version": 1, "vendor": "cisco", "platform": "ios-xe",
  "common": {...}, "vendor_specific": {...}, "source": {...}}`.
  The three layers are: (a) `common` — normalized fields with
  genuinely cross-vendor semantics (hostname, model,
  `serial_number`, `os_version`, interfaces and state, management
  addresses, hardware + software inventory); (b)
  `vendor_specific` — fields that only exist on particular
  vendors/platforms, namespaced by vendor and platform
  (`cisco.ios-xe`, `arista.eos`; future `juniper.junos`,
  `nokia.srlinux`, `fortinet.fortios`), never forced into
  artificial common fields; (c) `source` — the original collected
  data (per-command parser outputs under `raw_inventory`) plus
  provenance (`collection_method`, `commands`), so nothing is
  lost when new platforms or parser capabilities arrive. Raw
  command TEXT stays in evidence, never in facts.
  Identity gate: `schema_version` 1 + non-empty `vendor` +
  `platform` + `common.model` + `common.serial_number`. Core
  validates the shape when it stores the job outcome and updates
  `device_platform_facts`; a completed collection with no usable
  facts FAILS closed (named code `FACTS_NOT_COLLECTED` /
  `FACTS_INVALID`) — it is never stored as a successful
  collection with `facts: null`, and it can never become a
  baseline or overwrite the last known-good facts.
  `baseline_eligibility` enforces the same validation on the
  stored outcome. Legacy flat facts (`{"platform": "ios-xe",
  "model": ..., "serial": ...}`, top-level or under
  `details.facts`) are normalized into the three-layer shape on
  ingest and on read, so v19/v20 stored facts keep working and no
  stored row is rewritten; the original flat object is retained
  under `source.raw_inventory.legacy_flat`. `compareBaseline`
  normalizes both sides, always compares the common facts, and
  compares vendor-specific facts ONLY when the baseline and the
  current snapshot share vendor, platform and schema_version
  (reported as `vendorSpecificCompared`); it NEVER accepts
  null/missing facts to make a comparison pass.
  Partial collection: a field the device did not report is absent,
  not invented; collection, parsing and normalization are separate
  stages in the worker, so a new parser or platform extends the
  contract without redesigning the common model. (Facts fix,
  Step 17 release: the pre-fix real worker emitted `details.facts`
  only, so completed inventories stored `"facts": null` and every
  `compareBaseline` refused with VALIDATION_FAILED; verified live
  on Drones EOS + IOS-XE, 2026-12-03.)
- **FortiOS facts producer (issue #17, v0).** The
  `fortinet.fortios` vendor-specific namespace carries
  `get_system_status` (operation mode, current virtual domain,
  max virtual domains, virtual-domains status, VDOM
  configuration, FIPS-CC mode, HA mode + role, branch point,
  release version, BIOS version) and `get_system_interface`
  (one row per interface, including the CONFIGURED `speed` —
  see §4.6). Identity is first-token (§4.6). Common-facts
  parity, verified against the ios-xe/eos producers:
  `protocol` is `""` (canonical N/A); `management_addresses`
  are every assigned L3 address except `unassigned` and
  `0.0.0.0`; `source.vdom_scope` is `"global-only"`;
  `source.raw_inventory.get_system_status` carries the regex
  facts with `ntc_rows: null` (no ntc template exists for
  FortiOS status). A regex (facts) / TextFSM (checks) parser
  agreement test asserts both parse the same bytes, so a
  precheck cannot pass while the identity gate fails on the
  same output.
- Timing is measured by the worker and reported for
  observability (job duration percentiles, slow-device
  detection). It is never used to authorize anything.

### 4.5 Evidence handling in the worker

- The worker writes raw artifacts (configs, diffs, device
  output, dry-run reports) to a **per-job evidence buffer**: a
  directory under the engine's data dir (local) or under the
  supervisor's data dir (remote), named by `jobId`, with
  `0700` permissions, containing one file per artifact.
- Each artifact is hashed (SHA-256) as it is written; the
  result carries the hash + a reference, never the content.
- The buffer is **secret-scanned before upload** (§8): the
  scan runs on the worker before the result is emitted, and
  again on Core before the evidence is persisted. A scan hit
  quarantines the artifact (stored, flagged, never returned in
  a read without an explicit, audited override) — it does not
  silently delete evidence of what happened.
- After Core confirms receipt (the `evidence uploaded` step,
  §6), the worker deletes its local buffer copy. The worker
  never retains evidence between jobs. If Core never confirms
  (worker crash, network loss), the buffer is retained until
  the job's expiry, then deleted by the supervisor; the job is
  marked `expired` with the evidence marked `unconfirmed`, and
  the workflow step goes to `state-check`.

### 4.6 FortiOS as a Relay platform — v0 (issue #17, EXPERIMENTAL)

FortiOS is a distinct Relay platform (`fortios`, vendor
`fortinet`), not another SSH command profile. It reuses the
extension architecture (§4.1–§4.5): the same envelope, the
same capability dispatch, the same approval gates. v0 is
read-only and EXPERIMENTAL — see the lifting criteria below.
(Implemented 2026-12-04, migration v21; verified against the
Drones DRN-FGT emulator only, §14.3 live test 48/0.)

**Capability matrix (v0).** Supported: SSH connectivity,
identity, `inventory.collect`, `config.fetch`,
`config.backup`, `config.diff`, `precheck.run`, parsing.
NOT supported (reported honestly, never faked):
`config.apply` / `config.rollback` / `config.dryrun`,
commit-confirm, config replace, rollback, candidate config,
NETCONF as a Relay transport (the device capability row
records `netconf: supported` — FortiOS 6.2+ exposes a NETCONF
server on port 830 — but v0 has no NETCONF client; the row
records device capability only, same convention as the
ios-xe/eos rows), per-VDOM collection, arbitrary CLI. The
worker advertises the same read-only lab set as ios-xe/eos
(including `config.diff`, which the worker can run but the
engine never dispatches in Step 17 — a pre-existing
asymmetry, not a FortiOS invention); submit refuses
`config.apply` at step 1, before any job row.

**Commands (read-only, FortiOS 7.4.x only).**
`inventory.collect`: `get system status` + `get system
interface`. `config.fetch` / `config.diff`:
`show full-configuration` (FortiOS has no `show
startup-config`). `config.backup`: `execute backup config
flash molecule-backup.conf` (fixed filename) + `show
full-configuration`. The backup command is the ONE
device-mutating command in v0 — a review-approved exception
(it writes a file to the device's flash), not a
classification; its authorization path is the normal submit
gate (`config.backup` in the read-only capabilities, no
engine-side guard refuses `execute …` on the job path because
the engine gates capability only and never sees command
strings). Backup-command availability varies by model/storage
on real hardware — a lifting item.

**Driver (Netmiko `fortinet`, §7 validated).** Session
preparation against the live DRN-FGT sends only read
commands (`get system status | grep Virtual`, `get system
status | grep Version`, `get system console`) and
`disable_paging()` is a no-op when the output mode is
`standard` (the Drones default) — no config-mode entry, no
mutation. No driver override in v0: overriding
`disable_paging` to a no-op would break long-output commands
on `more`-mode devices (ReadTimeout). More-mode behaviour is
a documented limitation, re-validated on hardware as a
lifting item. FortiOS apply paths must use `send_config_set`,
never plain `send_command("config …")` — plain
`send_command` times out in FortiOS config mode (prompt
changes); no apply path exists in v0, so this is a design
note for any future apply work.

**Identity (§3.1, first-token model).** `get system status`
`Version: DRN-FGT v7.4.1,build2463,230830 (GA.F)` → model
`DRN-FGT` (first token), `os_version`
`v7.4.1,build2463,230830 (GA.F)` (remainder). The model is
never inferred or fabricated: a missing/unparseable Version
line yields a partial facts object that fails closed
(`FACTS_INVALID`). HA mode is parsed as a mode token
(`standalone` | `a-p` | `a-a`) plus a separate role
(`master` | `backup` | null) — the raw field carries a `,
master` / `, backup` suffix on clustered units, so the
assert domain applies to the parsed token, not the raw
field. Operation mode domain: `NAT` | `Transparent`.

**Facts producer (§4.4, plan §3.2).** `vendor_specific`
namespace `fortinet.fortios` with `get_system_status` (the
parsed status fields) and `get_system_interface` (one row
per interface: name, mode, ip, netmask, status, type, mtu,
configured `speed`, allowaccess, role). `speed` is the
CONFIGURED speed (`set speed` value; the negotiated speed is
shown by `get system interface physical`, not collected), so
link renegotiation cannot become false drift. Common-facts
rules, verified for parity with the ios-xe/eos producers:
`protocol` is `""` (the contract's canonical N/A);
`management_addresses` are every assigned L3 address except
`unassigned` and `0.0.0.0` (port3's `0.0.0.0` is excluded);
`source.vdom_scope` is `"global-only"`; `source.raw_inventory`
carries the regex facts with `ntc_rows: null` for status
(no ntc template exists for FortiOS status — regex only).
VDOM scope is root/global only in v0; per-VDOM collection is
explicitly unsupported, and a device with VDOMs enabled is
flagged in the facts (`virtual_domain_configuration:
"enable"` → details `per_vdom_collection: "unsupported"`),
not silently collected.

**Redaction (§6, review finding 1).** The FortiOS-anchored
pattern (`set <key> [ENC] <value>`, keys: password, secret,
preshared-key/psksecret, private-key, community,
auth-password/priv-password, key) runs FIRST in
`SECRET_PATTERNS`, before the generic assignment patterns —
the generic patterns match the type token (`ENC`) as the
value and leave the hash visible. Verified on the real
captured config: `set password ENC sha256$drones$…` is fully
redacted, and `set force-password-change disable` survives
the WORKER scan. (The engine's layer-4 scan,
`scan_and_redact`, still over-redacts that line to `set
force-[REDACTED]` — a pre-existing engine false positive,
all platforms, filed as its own issue; see the §14.3 live
test report.)

**Failure classification (§10).** Only verified FortiOS
shapes map to `COMMAND_REJECTED`: `command parse error
before …`, `value parse error before …`, `Command fail.
Return code -61`, `Command fail. … is not available on this
lab device.`, `Command fail. Not implemented in this build:`.
An unknown `Command fail. Return code -N` variant falls to a
generic failure, never auto-`COMMAND_REJECTED`.

**Driver-setup failures are attributed to the target.**
When driver construction fails (host-key pre-check raising
`HostKeyMismatch` before any auth, driver unavailable), the
worker emits a per-target failed entry with the mapped code
(`HOST_KEY_MISMATCH`, kind `connectivity`), no evidence, no
facts — the target still fails closed, but the diagnosis is
preserved. Before this fix the worker returned an empty
`capabilityResults` and the engine reported the misleading
`MISSING_TARGET_RESULT`. (Found by the §14.3 live test;
fixed in the worker, all platforms.)

**Config details pass through.** The worker's config-job
`details` (`runningSha256`, `startupSha256`, `isBackup`,
`backupSha256`, and for a fortios backup `deviceBackupFile`
+ `deviceBackupConfirmation`) are stored on the job outcome
and surfaced by `relay.job.get`. Before this fix Core
dropped non-precheck details in `evaluate_result` AND
`rpc_job_get` rebuilt targets without them, so no API
consumer could ever see them — for every platform, not just
fortios. (Found by the §14.3 live test.) Note:
`runningSha256` is the hash of the RAW device output as the
worker received it; the stored evidence bytes are the
post-redaction bytes, so the two hashes differ whenever a
secret is redacted — a pre-existing contract wart, all
platforms, recorded as a finding (own issue), not silently
changed here.

**EXPERIMENTAL — lifting criteria (§13).** FortiOS support
stays experimental until ALL of these pass: (1) at least one
physical FortiGate test passes against a recorded FortiOS
version (a Drones emulator test alone is NOT sufficient
evidence of production support); (2) the §7 session-prep
decision is re-validated on hardware (incl. `more`-mode
behaviour); (3) backup-command availability is verified on
real hardware (model/storage variance); (4) redaction is
verified against a real config's secret shapes; (5) HA /
operation-mode assert domains are verified against real HA
hardware (false-failure risk, not unsafe passage); (6) the
NETCONF device-capability row is verified against the
FortiOS CLI reference; (7) version coverage is recorded
(currently FortiOS 7.4.x only — templates are version-aware
and must refuse untested versions rather than parse them
wrong); (8) the per-command evidence-hash contract item is
decided (future work, out of v0 scope). Until then, no claim
of production FortiOS support may be made anywhere — not in
the UI, not in release notes, not in the capability row
(`verified_at` stays NULL).

## 5. Inventory-per-job

- Nornir inventory is built **in-memory, per job, from the
  validated envelope**. The worker constructs the inventory
  object from `target.managementEndpointRef` (resolved to
  address/port/transport/platform by Core at dispatch — the
  worker receives the resolved endpoint in the job message,
  not a lookup it performs itself) plus the plan's target list.
- The credential is **injected for that job only**, into the
  in-memory inventory object, and dropped when the job ends:
  the inventory object is discarded, the credential string is
  overwritten in memory (best-effort zeroization in Python —
  see the residual risk in the Threat Model doc), and the
  worker process holds no credential between jobs.
- **No inventory files with secrets.** There are no YAML
  inventory files, no `hosts.yaml` with passwords, no
  `defaults.yaml` with a shared password, and no
  `group_vars` file carrying a credential. Nornir's file-based
  inventory plugins are not used. If a future operator wants a
  standing inventory for discovery, that is a separate design
  with its own secret handling — it is not this worker.
- **No shared-password defaults file.** The "one password for
  all devices" pattern is explicitly forbidden: every target
  resolves its own credential reference, and a job with two
  targets carries two credential resolutions (or one
  credential reference that Core resolved per target — the
  worker never sees a shared default).
- The inventory contains only the targets in the envelope.
  **One job never expands beyond its envelope target list** —
  the worker refuses (not warns) if a plan names a CI that is
  not in the envelope's target list, and refuses if the
  envelope names a CI that the change does not cover (Core
  validates this at dispatch, §6; the worker re-checks it
  because the envelope crossed a trust boundary).

## 6. Job lifecycle

Lab-only scope (§1): every transition below runs against
lab targets only in Step 16. A job naming a production
device is refused at `created` — it never reaches dispatch.

```
created → validated(Core) → dispatched → acknowledged → validated(worker)
  → running → completed | failed | expired | cancelled
  → evidence uploaded → evaluated(Core) → closed
```

`rejected` is NOT a stored job state: it is the worker's
pre-evaluation decision, carried as a *result* status (§2.2)
when the envelope fails validation before any device contact.
Core evaluates a rejected result into a stored `failed` (with
the mapped failure code, §9.1, and the job-level `rejection`
object), then `evaluated` → `closed` — so a rejected job is
stored `closed` with `failureCode` in the rejection-code set,
never `rejected`. The UI's "rejected" filter is a computed
pseudo-state over that code set, not a stored state.

Every transition is an event (`molecule.relay.*`, §6.1) plus
an audit row, in the same transaction as the state change —
the event mandate applies to Relay jobs exactly as it applies
to every other mutating method.

| Transition | Who | What happens |
|---|---|---|
| `created` | Core (`relay.job.submit` successor) | Job row created with envelope + idempotency key; delegation re-validated (W2, `validate_delegation`); change-state re-validated (`validate_relay_change_state`); target list checked against the change's CI set; capability checked against the platform table. Any failure here is a refusal, not a job — no row is created for a refused dispatch, and the refusal is audited (`workflow.relay.refused` / `workflow.delegation.refused`, as Step 14 does today). |
| `validated(Core)` | Core | Envelope signed, nonce recorded, expiry set, credential resolved (reference → value, in memory only). |
| `dispatched` | Core → worker | Job written to the worker's stdin (local) or to the gateway for forwarding (remote). Dispatch is at-least-once: if the worker never acknowledges within the §2.3 window, Core re-dispatches once, then marks the job `expired` — it never dispatches the same job to two workers. |
| `acknowledged` | Worker | Worker confirms receipt + envelope signature + group match (the first three §3.4 checks). Acknowledgement does not mean the job will succeed; it means the worker owns it now. |
| `validated(worker)` | Worker | All six §3.4 checks pass; inventory built; plan re-validated. A failure here is a `rejected` *result*, not a stored `failed` — nothing touched a device — and Core stores it as `failed` with the mapped code + the `rejection` object (§9.1). |
| `running` | Worker | Device contact begins. Progress messages (§2.2) update the job's displayed phase. |
| `completed` / `failed` | Worker | Exactly one `result` message (§2.2). `failed` carries a `failureKind` (§9). A worker crash with no result is detected by Core's timeout and becomes `expired`, never silently `completed`. |
| `expired` | Core | Timeout (§2.3) or delegation expiry mid-flight or job `expiresAt` passed. Partial work is reported as evidence if the worker managed to send it; otherwise the workflow step goes to `state-check`. |
| `cancelled` | Core (operator or workflow) | An operator with `itsm.change:execute` (or the workflow, on compensation) cancels a job that has not completed. Core sends a `cancel` message; the worker aborts cleanly and reports what it had done as evidence. A cancel that arrives after the result was sent is a no-op (the result stands; the cancel is audited as a late cancel). |
| `rejected` (result status, not a stored state) | Worker (or gateway) | Envelope failed validation (§3.4) or the capability is unsupported for the platform, decided BEFORE any device contact. No device was touched. Core stores the job `failed` with the §9.1 mapped code + the `rejection` object; the audit reason names it (`relay job … -> failed (rejected: <reason> check: <check>)`). |
| `evidence uploaded` | Worker → Core | Evidence buffer transferred (local: moved into Core's evidence store; remote: streamed over the mTLS channel) and hash-verified against the result's `evidenceRefs`. A hash mismatch fails the job (`failed`, `failureKind: protocol-response`) — evidence that does not match its hash is not evidence. |
| `evaluated(Core)` | Core | Core evaluates the result against the change record: does the `failureKind` map to the change's `failure_kind` field? Do the config hashes show the expected change? Does the evidence support the step's `expectedOutcome` (`itsm_change_steps.expected_outcome`)? Evaluation is a Core decision, recorded in `itsm_change_execution_log` (existing table, `rust/src/migrations.rs`) and in the change's `execution_state`. The worker's `completed` is an input to evaluation, not the evaluation itself. |
| `closed` | Core | Terminal. The job row is retained per the retention policy (Evidence Design doc); the nonce is retained for the same window, then purged. |

### 6.1 Events — `molecule.relay.*` types (v1)

**Status: REWRITTEN 2026-12-02 (Step 15 review, CHANGES
REQUIRED) against the post-expansion audit.** The list below
replaces the pre-expansion draft. Every name is stated in
FULL — no bare suffixes. Canonical names follow the Kafka
expansion audit (`rust/event_catalogue.json`
`canonical_event` fields; catalogue doc §18.1). Step 16
registers exactly the events it actually emits, from this
list; §5 proposed names not listed here stay proposed and
are NOT registered.

New event types to register in `event_schemas` (additive, same
pattern as the 20 Step 14 `molecule.workflow.*` types — 34
`molecule.workflow.*` types registered at v17):

**Job family** (`molecule.relay.job.*` → topic
`molecule.relay.jobs.v1`, keyed by `job_id`):

- `molecule.relay.job.created`, `molecule.relay.job.validated`,
  `molecule.relay.job.dispatched`, `molecule.relay.job.acknowledged`,
  `molecule.relay.job.rejected`, `molecule.relay.job.started`,
  `molecule.relay.job.completed`, `molecule.relay.job.failed`,
  `molecule.relay.job.expired` (the job's `expiresAt` or its
  delegation passed), `molecule.relay.job.timed_out` (the
  wall-clock job timeout of §2.3 fired — distinct from
  `expired`: a timeout means the device's state is UNKNOWN
  and the workflow step goes to `state-check`),
  `molecule.relay.job.cancelled`,
  `molecule.relay.job.cancel_requested`,
  `molecule.relay.job.approved`, `molecule.relay.job.evaluated`
  (Core evaluated the result against the change record, §6),
  `molecule.relay.job.closed`, `molecule.relay.job.offline_buffered`,
  `molecule.relay.job.reconciled`,
  `molecule.relay.job.credential_lease_issued`,
  `molecule.relay.job.credential_lease_revoked`.

**Evidence:** `molecule.relay.evidence_stored` (NOT
`job_evidence_uploaded` — the audit did not adopt that name;
it is covered by the plan name `evidence_stored`).

**NOT registered (audit decisions, do not reintroduce):**
`molecule.relay.job.progressed` (no canonical counterpart;
the plan's volume rule — progress lines are not events, and
there is no per-progress event: phase changes are visible
via the job row and the lifecycle events);
`molecule.relay.job.result_received` (covered by
`molecule.relay.job.evaluated`);
`molecule.relay.job.result_rejected` stays PROPOSED in the
catalogue and is not registered by Step 16 — a malformed
worker result is recorded as `molecule.relay.job.failed`
with `failureKind: protocol-response`, not as a separate
event.

**Relay / node / group family** (`molecule.relay.*` →
topic `molecule.relay.events.v1`, keyed by `relay_node_id`
or `group_id`):

- Node lifecycle (dotted family, per the expansion
  proposal Table 14):
  `molecule.relay.node.enrollment_requested`,
  `molecule.relay.node.enrolled`,
  `molecule.relay.node.enrollment_rejected`,
  `molecule.relay.node.identity_rotated`,
  `molecule.relay.node.revoked`,
  `molecule.relay.node.connected`,
  `molecule.relay.node.disconnected`,
  `molecule.relay.node.heartbeat_missed`,
  `molecule.relay.node.health_changed`,
  `molecule.relay.node.version_changed`,
  `molecule.relay.node.capabilities_reported`,
  `molecule.relay.node.capability_changed`.
- Group lifecycle (plan underscore names win over the
  proposal's dotted names — proposal
  `molecule.relay.group.created` and
  `molecule.relay.group.membership_changed` NOT adopted):
  `molecule.relay.group_created`,
  `molecule.relay.group_updated`,
  `molecule.relay.group_member_added`,
  `molecule.relay.group_member_removed`.
- Worker / runtime (plan names):
  `molecule.relay.worker_started`,
  `molecule.relay.worker_stopped`,
  `molecule.relay.worker_crashed`,
  `molecule.relay.worker_restarted`,
  `molecule.relay.worker_unresponsive`,
  `molecule.relay.runtime_unavailable`,
  `molecule.relay.runtime_recovered`,
  `molecule.relay.capability_changed` (the worker's
  capability set changed — distinct from
  `molecule.relay.node.capability_changed`, which is a
  node-reported capability change; both stand with
  distinct meanings per the audit),
  `molecule.relay.suspended`, `molecule.relay.resumed`,
  `molecule.relay.endpoint_changed`,
  `molecule.relay.credential_ref_changed`,
  `molecule.relay.host_key_trusted`,
  `molecule.relay.host_key_rotated`,
  `molecule.relay.host_key_mismatch`.

**Kafka topics — TWO, not one:** `molecule.relay.events.v1`
(node + group + worker/runtime events) and
`molecule.relay.jobs.v1` (job events). Kafka mirrors these
events outward and is never on a job's critical path (W1).
No Kafka producer is built by Step 16 (OPEN-13 stands);
registration + topic mapping only.

Payloads: ids, states, codes, hashes only — no configs,
command text, device output, credentials or free text (the
event mandate). The `molecule.relay.job.failed` payload
carries `failureKind` and a driver error *code*, not the
driver's message text (driver messages can contain device
output and hostnames).

### 6.2 Methods — PROPOSED (Step 16, not this doc)

`relay.job:submit` (the Step 14 step action becomes a real
method), `relay.job.get`, `relay.job.list`, `relay.job.cancel`,
`relay.group.create/list/enroll/suspend/revoke`,
`relay.health`. Permissions PROPOSED: `relay:read` (Admin /
Operator / Read-Only), `relay:manage` (Admin),
`relay:submit` (Admin / Operator holding
`itsm.change:execute` — the method re-checks the delegation,
it does not replace it). These are proposals for the Step 16
brief to confirm; this doc does not mint them.

## 7. Offline policy (remote mode)

Remote Relays will lose connectivity. The policy is
deliberately asymmetric: reading is forgiving, executing is
not.

- **Read-only jobs** (`inventory.collect`, `config.fetch`,
  `interface.status`, `plan.render`, `config.diff`,
  `config.dryrun`, `precheck.run`, `verify.run`) **may run
  after reconnect if unexpired.** The supervisor holds a
  queued read-only job across a disconnect; on reconnect it
  re-validates the envelope (signature + expiry + nonce) with
  Core through the gateway, and only then runs it. A read-only
  job that expired while offline is dropped with a
  `job_expired` event — it is never run late.
- **Change execution NEVER auto-runs.** A `config.apply` or
  `config.rollback` job that was queued when connectivity was
  lost is NOT run on reconnect, even if unexpired. On
  reconnect the supervisor reports the queued execution job to
  Core, and **Core re-validates the full execution gate first**
  (approval still valid, window still open, conflict re-check,
  dry-run passed, backup taken, delegation still valid,
  executor still eligible — the Change Management doc §6.1
  gate, evaluated at execution time, not at approval time).
  Only if the gate passes does Core re-dispatch the job with a
  NEW idempotency key (a new attempt number, §3.1) and a new
  nonce. If the gate fails, the job is cancelled with the
  reason, and the change stays `approved`/`scheduled` — a
  refused execution is not a failed execution.
- **Expired jobs are dropped with an event.** Any job whose
  `expiresAt` passes while offline is dropped by the
  supervisor on reconnect (or at expiry if the supervisor has
  a clock), and Core records `job_expired`. Dropping is never
  silent: the event names the job, the capability, and the
  expiry.
- **The supervisor never decides alone.** The supervisor's job
  is to hold, report, and obey. It holds queued jobs, reports
  their state on reconnect, and obeys Core's re-dispatch or
  cancel. It never executes a job Core has not (re-)authorized
  for this connection, and never re-runs a job from its own
  cache without Core's say-so. A supervisor that cannot reach
  Core is a supervisor with no jobs to run — for execution,
  always; for reads, until Core re-validates.
- **Clock skew:** see the Threat Model doc §7. The short
  version: Core's clock is authoritative for expiry; the
  supervisor's clock is a backstop; a skew beyond the
  configured tolerance (PROPOSED: 5 minutes, to confirm in
  Step 16) marks the Relay `degraded` and blocks execution
  jobs until the clocks agree.

## 8. Redaction design

Secrets must not leak through the one place the design is most
likely to leak them: the worker's output. The controls are
layered, because any single layer will have a bug one day.

1. **Secret scan on every result before it leaves the worker.**
   The worker runs a scanner over the result JSON and over
   every evidence artifact before emitting anything. The
   scanner is the same shape as Core's existing emission-time
   secret scan (event payloads are refused if they look like a
   secret — Event Architecture §2.6): pattern matching for
   known secret shapes (passwords in config text, `secret`,
   `password`, `key`, `token` assignments, private-key PEM
   blocks, SNMP community strings, enable secrets) plus an
   exact-match check against the job's own credential value
   (the worker knows the credential it was given; any artifact
   containing that exact string is quarantined). A scan hit
   does not delete the artifact — it flags it `redacted` and
   replaces the matched span with `[REDACTED]` in the stored
   copy, and the redaction is itself recorded (which pattern,
   which artifact, when).
2. **Netmiko / Nornir / Paramiko logging disabled or scrubbed.**
   All three libraries log verbosely by default, and their logs
   can contain credentials (Netmiko logs the session including
   the password in debug output; Paramiko logs authentication
   details). The worker sets every library logger to
   `CRITICAL` (effectively off) at startup, and — because a
   library update could add a new logger — routes ALL Python
   logging through a single handler that scrubs each record
   against the same secret patterns before writing it. There is
   no code path in the worker that logs at DEBUG in production.
   (The Dependency Review doc records this as a per-package
   risk for Paramiko/Netmiko.)
3. **Secret-canary test (defined here, to be built in Step 16).**
   A test that MUST pass before any Relay ships: a lab device
   (or a mock driver) is configured with a known canary
   credential value (e.g. `CANARY-7f3a9…`) and a known canary
   string planted in its config (e.g. a description containing
   `CANARY-CONFIG-…`); a job runs `config.fetch` and
   `config.apply` against it; the test then asserts that the
   canary strings appear NOWHERE in: the result JSON, any
   event payload, any audit row, any log line (worker stderr,
   engine log, gateway log), the evidence store's index, or any
   Kafka message. The test runs the real secret scan, not a
   mock of it. A canary leak is a release-blocking failure.
4. **Core-side re-scan.** Core re-scans every result and every
   evidence artifact on receipt, before persisting or emitting
   an event. The worker's scan is the first line; Core's scan
   is the backstop that catches a compromised or buggy worker.
   A Core-side scan hit quarantines the artifact and marks the
   job `failed` with `failureKind: protocol-response` (the
   worker returned something it should not have) — and raises a
   security event, because a worker emitting secrets is a
   security incident, not a data-quality issue.
5. **What is never logged, anywhere:** credential values,
   session tokens, TOTP material, DEK material, private keys,
   full config bodies in log lines (configs go to the evidence
   store, not to logs), device output in log lines. Log lines
   carry method, job id, CI id, capability, outcome, latency —
   the same shape as the engine's existing structured logs.

## 9. Failure mapping: driver exceptions → the six failure kinds

**STATUS: VERIFIED (Step 16, D10).** The class names below were
verified 2026-12-02 against the real netmiko 4.8.0 source
(`netmiko/exceptions.py` + `netmiko/base_connection.py`, read from
the 4.8.0 sdist) and the nornir-netmiko 1.1.0 / paramiko 5.1.0
sdists (1.1.0's API surface relied on by the design verified
from its sdist, SHA-256
`e734cc6fa3870145eaede574cd984f20a2467905f3cd8e61f0feb79aaed368f5`). The verified record lives in code:
`relay/molecule_relay/failures.py` (worker-side code mapping) and
`rust/src/relay.rs` `failure_kind_for_code` (Core-side authoritative
mapping — Core re-maps from the worker's code and ignores the
worker's own `failureKind` field). Three corrections to the
pre-Step-16 draft of this section: (1) there is NO class named
`NetmikoReadTimeoutException` — the per-command read timeout is
`ReadTimeout`, a subclass of `ReadException`; (2) there is NO
enable/privilege-escalation exception class — `enable()` raises a
plain `ValueError("Failed to enter enable mode...")`, detected by
message; (3) there is NO Netmiko-specific SSH exception class —
SSH failures surface as paramiko's `SSHException`.

### 9.1 Worker envelope rejections (issue #16)

A `rejected` result is validated by Core (`validate_rejection`,
`rust/src/relay.rs`) against this fixed table — the worker's
reason key is the only worker-controlled input, and the check
id, failure code, and displayed message are all
engine-composed from it. The worker never sends a check id.
`details` may carry only `missingField` (the missing field's
name) and/or `platform`, each a string, ≤ 4 KiB total; any
other key, a non-string value, or prohibited content
(`failureKind`/`failureCode`/`summary`/`capabilityResults`/
`evidenceRefs`/`facts` with a value, or any key containing
`password`/`secret`/`token`/`key`/`sig` other than `sig`
itself) fails the job closed with `MALFORMED_RESULT`. The
check-5 message names the platform only when it is known
(`ios-xe` → "IOS-XE", `eos` → "EOS", `fortios` → "FortiOS");
an unknown platform (the engine dispatches
`inventory.collect` with platform `"unknown"`) keeps the
table string verbatim. Check 0 (`malformed-envelope`) is the
fixed structural id for a malformed envelope. The job-level
`rejection` object is `{reasonKey, stage:
"envelope_validation", checkId, failureCode, offendingField,
message}` (+ `redispatched: true` when the accepted rejection
answered an ack-timeout re-dispatch); `offendingField` is the
field *name* only (`missingField` value or `"platform"`).
Aggregation: the job fails if ANY target rejects; the FIRST
failing target's code is the job-level code. A rejected job
creates no facts, no evidence, and no baseline. The workflow
retryable set (`NETMIKO_TIMEOUT` / `WORKER_ERROR` /
`ACK_TIMEOUT` / `WORKER_DIED`) does not include any rejection
code, so a rejected workflow step fails without retry.

| Worker reason | Check | Failure code | Engine-composed safe message |
|---|---|---|---|
| `bad-signature` | `envelope_check_1` | `ENVELOPE_BAD_SIGNATURE` | The job was rejected because its authentication signature did not verify. |
| `expired` | `envelope_check_2` | `ENVELOPE_EXPIRED` | The job was rejected because it arrived after its expiry time. |
| `nonce-replay` | `envelope_check_3` | `ENVELOPE_NONCE_REPLAY` | The job was rejected because the worker had already accepted this job. |
| `wrong-relay-group` | `envelope_check_4` | `ENVELOPE_WRONG_GROUP` | The job was rejected because it was addressed to a different relay group. |
| `unsupported-capability` | `envelope_check_5` | `CAPABILITY_NOT_SUPPORTED` | The worker does not support this capability on this platform. (Known platform substituted: "…on IOS-XE." / "…on EOS." / "…on FortiOS.") |
| `plan-unexpected` | `envelope_check_6` | `ENVELOPE_PLAN_UNEXPECTED` | The job was rejected because it carried a check plan for a capability that takes none. |
| `plan-required` | `envelope_check_6` | `ENVELOPE_PLAN_REQUIRED` | The job was rejected because it did not carry the check plan this capability requires. |
| `malformed-envelope` | `envelope_check_0` | `ENVELOPE_MALFORMED` | The job was rejected because its envelope was malformed. |

`MISSING_TARGET_RESULT` is reserved for a genuinely absent
result for a specific dispatched target: a target with no
entry in `capabilityResults` AND no entry in the `rejections`
map. A rejected target is never `MISSING_TARGET_RESULT`.

| Driver signal (VERIFIED against netmiko 4.8.0) | Worker code | Failure kind | Notes |
|---|---|---|---|
| TCP connect refused / timeout / DNS failure / host unreachable | `NETMIKO_TIMEOUT` (connect phase) / `NETMIKO_SSH_FAILED` | `connectivity` | The device or path is down. The execution gate's reachability check (§6.4 of the Change doc) should have caught a persistently unreachable target; a failure here means it became unreachable after the gate. `NetmikoTimeoutException` (+ alias `NetMikoTimeoutException`, subclass of paramiko `SSHException`) is the connect/session timeout — phase-aware in Core: connect phase → `connectivity`, mid-command → `protocol-response`. |
| SSH negotiation failure / banner timeout | `NETMIKO_SSH_FAILED` | `connectivity` | Transport-level, not credential-level. Paramiko `SSHException` / netmiko `ConnectionException`. |
| Host-key mismatch | `HOST_KEY_MISMATCH` | `connectivity` | A host-key mismatch is a security signal: recorded as `connectivity` with the distinct code (`HOST_KEY_MISMATCH`) so it is not confused with a network outage. Paramiko `BadHostKeyException`; `RejectPolicy` raises `SSHException` ("Server … not found in known_hosts"). |
| Netmiko authentication exception: `NetmikoAuthenticationException` (+ alias `NetMikoAuthenticationException`, subclass of paramiko `AuthenticationException`) | `NETMIKO_AUTH_FAILED` | `authentication` | Wrong credential, expired credential, account locked, or AAA-side rejection. The credential reference is flagged for review (not the value — the value is never logged); repeated `authentication` failures against the same endpoint suspend the job, not the credential, and an operator reviews it. |
| Device rejects a command (invalid input, unknown command, command not permitted in this mode) | `COMMAND_REJECTED` | `command-acceptance` | `ConfigInvalidException` (raised by `send_config_set` when the device rejects a config line) or inline `% Invalid input` etc. in `send_command` output (which does NOT raise). This is a plan/render defect as often as a device defect — Core's evaluation (§6) routes it back to the plan author, not to a blind retry. |
| Privilege escalation fails (`enable()` raises plain `ValueError`, message-detected) or config applied but the resulting state does not match the plan (post-apply verification read-back differs) | `STATE_MISMATCH` | `resulting-state` | Per the D10 correction, both signals share `STATE_MISMATCH` → `resulting-state`; no worker code maps to the `authorization` kind in Step 16. The apply "succeeded" at the CLI but the device is not in the intended state: the change is `executed` but NOT `verified`, and rollback is considered (Change doc §6.5). The worker must not report `completed` when its own read-back disagrees — it reports `failed` / `resulting-state` with the hashes. |
| NAPALM `commit_config` / `discard_config` error, NETCONF `<rpc-error>` | — (Step 17) | `command-acceptance` or `resulting-state` | Mapped by the RPC error tag where the driver provides one; otherwise `command-acceptance`. The RPC error text goes to evidence, never to the event. NAPALM is Step 17, not Step 16. |
| Driver timeout mid-command: `ReadTimeout` (subclass of `ReadException`, raised when a pattern is not seen within `read_timeout`) | `NETMIKO_TIMEOUT` (command phase) | `protocol-response` | The device stopped responding mid-operation. The job is `expired`/`failed` and the workflow step goes to `state-check` — the device's state is UNKNOWN, and nothing re-runs blindly. |
| Worker-side bug (unhandled exception, inventory build failure, plan re-validation failure) | `WORKER_ERROR` | `protocol-response` | A worker bug is a Relay failure, not a device failure. It is reported as such, with the traceback to the worker's stderr log (redacted) and never to the change record's `failure_note` in full. |
| Evidence hash mismatch on upload | `WORKER_ERROR` | `protocol-response` | §6 — evidence that does not match its hash is not evidence. |

A driver exception that matches NO row maps to `WORKER_ERROR` /
`protocol-response` with the driver's error code preserved — never
silently to `connectivity`, and never to a success.

**Mapping rules that hold regardless of the class names:**

- The mapping is a table in Core, not in the worker. The
  worker reports the driver's error code + a short code; Core
  maps the code to the failure kind. A worker that reports its
  own failure kind is ignored on that field — Core re-maps
  from the code. This keeps the taxonomy under Core's control.
- A job that fails on target 1 of 2 does not automatically
  fail target 2: per-target results are independent (§4.4).
  Whether the workflow halts the remaining targets is a
  workflow decision (§10), not a Nornir default.
- `authentication` failures are rate-limited per endpoint
  (PROPOSED: 3 consecutive `authentication` failures suspend
  further jobs to that endpoint until an operator reviews —
  this bounds a credential-spray against a device, whether
  accidental or malicious).

## 10. Concurrency and bounding rules

- **Limits are set by Core, not by Nornir defaults.** Nornir's
  default runner (`threaded`, 20 workers) is a library default,
  not a Molecule policy. Core sets, per job: max concurrent
  targets (PROPOSED default: 5 per job; a job's envelope target
  list is itself bounded — PROPOSED: 20 targets per job, so a
  single job cannot become a fleet-wide blast), max concurrent
  jobs per Relay Group (PROPOSED default: 2), and max concurrent
  jobs per site (PROPOSED: 4). These are configuration in a
  Relay Group record, auditable when changed. The worker
  enforces them by building its Nornir runner with exactly
  those numbers; a worker that receives a job exceeding its
  group's limits refuses it (`rejected`, `over-limit`).
- **Halting is decided by the workflow, not by Nornir.**
  Nornir's `on_good`/`on_failed` halting is not used. The
  workflow definition states, per step, whether a target
  failure halts the remaining targets, continues, or triggers
  compensation (Step 14 compensation steps). The worker
  reports per-target results; the workflow decides what they
  mean. A workflow that does not state a halting policy gets
  the default: halt on first target failure (fail closed).
- **One job never expands beyond its envelope target list**
  (§5). There is no "run against the whole group" expansion, no
  inventory-filter surprise, and no plan-driven target
  discovery at run time. Scope resolution happens in Core
  before dispatch (Device Model doc §8): intent → CMDB →
  targets → envelope. The worker executes the envelope.
- **Per-site limits exist because a Relay Group is a blast
  radius.** A bug in a plan applied to 20 devices at once is a
  site outage. The per-job target cap (20, proposed) and the
  per-group concurrency cap (2, proposed) are the blast-radius
  controls, and they are enforced in Core at dispatch — a
  workflow cannot override them by splitting one logical change
  into many jobs without each job carrying its own delegation
  and its own gate evaluation.

## 11. Intent → render → apply: the pipeline on the existing change methods

The Relay is the first real executor/verifier behind interfaces
that today only record reports. The pipeline stages (the v4
plan's §5, as briefed) map onto the existing change methods as
follows. Until the Relay exists, every stage below the intent
stays honestly `not-executed` / `not-supported` in the change
record.

| Pipeline stage | Change method(s) | Who runs it | What the Relay does (Step 16+) |
|---|---|---|---|
| 1. Intent | `itsm.change.create` + implementation plan (text) | Operator / workflow | Nothing — intent is a human-authored plan. The Relay never invents intent. |
| 2. Render | `automation.render` (Step 17) + `plan.render` capability (§4) | Python renderer (A2) + Core whitelist validation (§12) | `plan.render` renders the Jinja2 template with validated inputs into a candidate config; Core validates the output against the whitelist schema and stores the plan. The rendered plan is data, not a command. |
| 3. Precheck | `itsm.change.startPrecheck` / `completePrecheck` | Workflow step, under the delegation (Step 14 §5) → Relay `precheck.run` | Runs reachability + the named precheck checks; results are recorded by `completePrecheck` (results from input — a static `"passed"` would be faked verification, Step 14 §3). |
| 4. Dry-run / diff | `itsm.change.dryRun` (recorded result) → Relay `config.diff` / `config.dryrun` | Relay | Computes the diff; runs the device's dry-run mode where supported; stores `dry_run_result_json` (`itsm_changes.dry_run_result_json`) with `passed`, the diff, `runAt`, `runBy`. A failed dry-run blocks the execution gate (Change doc §6.2). |
| 5. Backup | `itsm.change.recordBackup` → Relay `config.backup` | Relay | Fetches the running config, stores it as evidence, and records `backup_ref` (`itsm_changes.backup_ref`) naming the backup created for THIS change. No backup → the gate refuses (Change doc §6.3), unless the step is honestly `backup: not-supported` and the approval accepted that. |
| 6. Apply | `itsm.change.execute` → Relay `config.apply` | Relay, under the delegation (W2) | Applies the stored, whitelist-validated plan. Only the executor who started may record the execution (`recordExecution`); the Relay's result is evaluated by Core (§6) before `execution_state` becomes `executed`. |
| 7. Verify | `itsm.change.verify` → Relay `verify.run` | Relay, as verifier — only if it did not execute (SoD R3) | Runs the `verificationPlan` checks; per-check outcomes recorded in `itsm_change_checks`. A verifier that executed the change is refused by the same rule as a human self-verifier (Change doc §6.6). In practice this means verify jobs usually go to a different Relay (or a different worker run) than the execute job — the assignment is Core's decision at dispatch. |
| 8. Rollback | `itsm.change.rollback` → Relay `config.rollback` | Relay, delegation-gated (OPEN-14-4: the compensation action does not exist in Step 14 yet) | Applies the backout plan or restores the stored backup; `rollback_state` becomes `completed` only when the rollback ran AND its verification passed (Change doc §6.5). |

**Honest states until the Relay exists:** `execution_state:
not-executed`, `verification_state: not-verified`,
`rollback_state: not-required` (or `not-supported` where the
platform cannot roll back), `dryRunResult: null`,
`backupRef: null`. The UI already renders these honestly
(Step 14 UI §13). Step 16 must not change any of these to a
success value until a real job has produced real evidence and
Core has evaluated it.

## 12. Render capability + whitelist schema (A2)

### 12.1 How rendering works

- Templates are stored in Core as versioned records (template
  id + version, author, approved-by). A template is data that
  went through the same approval discipline as a change
  template (Change doc §8): it names its allowed inputs, its
  target platform(s), and its risk ceiling.
- `plan.render` takes a template reference + a validated
  input object (the inputs are validated against the
  template's declared input schema BEFORE rendering — an
  input that does not match the schema is refused, not
  rendered with defaults).
- Rendering runs in the Python worker under **sandboxed
  Jinja2** (`jinja2.sandbox.SandboxedEnvironment`): no
  attribute access to private members, no callable invocation
  outside an explicit allow-list, no `{% include %}` /
  `{% extends %}` / `{% import %}` of arbitrary files (the
  template is a single stored string, not a file tree), no
  access to the filesystem, the network, or the process
  environment. The sandbox is the first line; the whitelist
  schema (§12.2) is the backstop.
- The rendered output is a **candidate config**: a list of
  config lines (or a NETCONF XML document, for NETCONF
  platforms — the schema covers both shapes). It is returned
  to Core, validated against the whitelist schema, and stored
  as the plan (`planRef`). It is never applied directly from
  the renderer — application is a separate job
  (`config.apply`) against the stored plan, so a rendered plan
  is reviewable (diff + review, the safety lineage) before it
  ever touches a device.

### 12.2 The whitelist schema (Core-side validation, strict)

Core validates renderer output against this schema and refuses
anything that does not match. The schema is deliberately a
**whitelist**: a construct not listed here is refused, not
allowed by default. The schema is versioned (`render-schema/v1`)
and stored with the plan, so a plan rendered under v1 is
evaluated under v1 forever.

**Top-level shape (CLI platforms):**

```jsonc
{
  "schema": "render-schema/v1",
  "platform": "ios | ios-xe | nx-os | eos | junos | fortinet | paloalto",
  "lines": [
    { "text": "interface GigabitEthernet0/1", "kind": "command" }
  ],
  "forbiddenFound": []   // renderer self-report; Core re-checks independently
}
```

**Allowed:** config lines that match the platform's command
grammar as declared in the per-platform capability record
(Device Model doc §6): a line must start with a command stem
in the allow-list for that platform AND that change type
(e.g. `interface`, `ip address`, `vlan`, `router ospf` for
IOS; the allow-list is per-platform data, seeded from the
vendor documentation, and editable only by an Admin with an
audited change).

**Refused (the deny-list inside the whitelist — these are
checked even if a line otherwise matches):**

- Any line containing a credential assignment (`password`,
  `secret`, `key`, `community`, `snmp-server community`,
  `username … password`, `enable secret`, private-key material)
  — credentials are never rendered into a plan. (A plan that
  needs a credential reference uses a placeholder the worker
  resolves from the job's credential at apply time — the
  placeholder itself is allow-listed per platform, and the
  resolution happens in worker memory, never in the stored
  plan.)
- Any line that touches management access in a way the plan
  did not declare: `aaa`, `line vty`, `ip ssh`, `management`
  (unless the change's `lockoutRisk` flag is set and the
  approval accepted it — Change doc §6.4).
- Any line that removes local emergency access (`no username
  admin`, `no line console`, `no aaa … local`) — local
  recovery is preserved (Change doc §6.4).
- Any line with a shell escape, a `!` comment that smuggles a
  second command, or a line longer than the platform's limit
  (PROPOSED: 512 chars per line; a longer line is a refusal,
  not a truncation).
- Any line outside the platform's command grammar (unknown
  stem → refused, with the stem named in the refusal).
- `reload`, `write erase`, `erase`, `format`, `delete`,
  `request system reboot`, or any destructive command stem —
  these are never in a rendered plan. A change that needs one
  is a human operation, not a rendered one.
- For NETCONF platforms: the XML must validate against the
  platform's YANG-derived allow-list (operation + path); an
  `<edit-config>` targeting a path outside the allow-list is
  refused. (YANG allow-listing is OPEN-15-2: the exact
  mechanism — a stored path list vs. a YANG parse — is
  undecided.)

**Validation failure is a refusal with a named reason.**
The refusal names the offending line number and the rule
(`render.whitelist.<rule>`), is audited, and the plan is NOT
stored. A refused render never becomes a `planRef`, so it can
never be applied.

### 12.3 What the whitelist does NOT do

- It does not prove the plan is *correct* — only that it is
  *within the allowed shape*. Correctness is the dry-run, the
  diff review, and the verification (§11). A plan can pass the
  whitelist and still be wrong; that is why apply is gated and
  verified, not why the whitelist is unnecessary.
- It does not replace the renderer's sandbox. Both must hold:
  a renderer bug that emits a forbidden line is caught by the
  whitelist; a whitelist gap is bounded by the sandbox (the
  renderer cannot do anything outside rendering).

## 13. What Step 16 must build (checklist, not code)

1. Migration v18 (see the Device Model doc for the table list;
   Relay job tables live there too, so the schema lands in one
   migration, not two).
2. The Python worker (stdlib + the approved packages from the
   Dependency Review doc — nothing before P3/P4 approval), the
   local child-process supervisor in Core, the HMAC per-launch
   key exchange, and the NDJSON protocol (§2).
3. `relay.job.submit` made real: the Step 14 refusal path
   (`RELAY_NOT_IMPLEMENTED`) is replaced by dispatch, and the
   `#[cfg(test)]` simulated relay is deleted — a simulated
   success must not survive next to a real one.
4. The `molecule.relay.*` event registration + the
   `relay` outbox consumer (W1: workflows trigger from the
   outbox; the consumer is local, Kafka mirrors outward).
5. The secret scan (§8) + the secret-canary test (§8.3) —
   the canary test MUST pass before any Relay ships.
6. The failure-mapping table (§9) verified against Netmiko
   4.8.0's actual exception classes, and recorded.
7. The gateway binary + supervisor + mTLS (remote) — AFTER
   the local Relay is verified; remote is not a Day 1
   requirement and must not block the local Relay.
8. Verification, in the user's decided order (decision 4,
2026-12-02) — each stage proves something the previous one
does not, and a stage is not skipped because a later one
passed: **(a) Linux SSH host first** — proves the worker
end to end (spawn, envelope, HMAC, Nornir/Netmiko SSH
session, result, evidence) with no device CLI involved; if
no SSH server is reachable in the sandbox, the closest
honest equivalent is used and the real-host leg is recorded
UNVERIFIED, never faked. **(b) Drones virtual routers**
(IOS-XE flavour first, SSH 2223) — proves the read-only
capabilities against a real SSH server speaking the vendor
CLI. **(c) IOS-XE lab device** — proves the same against
real hardware and OS; this leg is UNVERIFIED unless the
user provides a device — it is recorded as such, never
invented. Every stage runs a real job end to end with
evidence evaluated by Core — the same honesty bar as every
step before it.

## 14. Open items from this design

- **OPEN-15-1** — No default delegation-validity window is set
  (§2.3). The UI/Step 16 must propose one (and whether the
  executor may set it per change).
- **OPEN-15-2** — NETCONF/YANG allow-list mechanism for the
  render whitelist (§12.2): stored path list vs. YANG parse.
- **OPEN-15-3** — Timeout and limit numbers in §2.3/§2.4 are
  PROPOSED, not measured. Step 16 verification must confirm or
  revise them against real device timings and record the
  evidence.
- **OPEN-15-4** — Per-job target cap (20) and per-group
  concurrency caps (§10) are PROPOSED. Confirm in Step 16.
- **OPEN-15-5** — `authentication`-failure suspension threshold
  (3 consecutive, §9) is PROPOSED. Confirm in Step 16.
- **OPEN-15-6** — The `relay` outbox consumer's delivery
  semantics for remote Relays (does the gateway poll Core, or
  does Core push to the gateway's local stdio?) is a gateway
  design detail left to R1/R2.
- **OPEN-15-7** — Whether `plan.render` results are cached per
  (template version + inputs hash) to avoid re-rendering the
  same plan. Recommended: yes, with the cache keyed and the
  cached plan re-validated on use — but undecided here.
- **OPEN-15-8** — The exact `relay.*` permission names and
  grants (§6.2) need confirmation in the Step 16 brief
  (D-01's permission process).

Standing gates unchanged: Laya production wiring needs a
second approval; ES Model B cannot ship until licence sign-off
+ OpenSearch evaluation; no adapter tested against a live
tenant; electron-builder adoption still needs the user before
any release; no dependency is approved by this doc (P3/P4).
