# Molecule — Relay, Inventory Facts, and Checks (Step 17)

> **Scope and provenance — read first.** This file documents the Molecule
> repository at committed HEAD **`6c2953c`** (schema v28; W11 refresh
> 2026-12-07 — relay/facts/checks surface unchanged by Phase 2 W1–W10:
> 38 relay methods, 3 platforms ios-xe/eos/fortios, 9 TextFSM templates,
> 2 check packs), as part of GitHub issue **#14** (schema documentation).
> Every field below was derived from the committed code. Nothing was invented: where a shape could
> not be determined from the code it is listed under [Not documented](#not-documented).
>
> **Repo tree read-only for the first draft; refreshed at this HEAD.**
> The first draft was written against HEAD `8bc434a` with the #13 facts
> fix in flight as uncommitted working-tree changes. Those changes are
> now committed (`da99717`, issue #13), as are the #17 FortiOS platform
> (`53ecca9`) and the #21 local-worker row (`3675af7`). The tree is clean
> at this HEAD. Sections that described the #13 contract as "specified,
> not yet implemented" now describe the implemented contract; the
> working-tree draft section (§B.4 in the first draft) is replaced by
> §B.4 "as implemented".
>
> **Sources read at HEAD:** `rust/src/relay.rs`,
> `rust/src/checks.rs`, `rust/src/migrations.rs` (v18–v21),
> `rust/src/handlers.rs` (dispatch table),
> `relay/molecule_relay/{protocol,envelope,worker,__main__,drivers,evidence,hostkey,failures,canonical,redaction,inventory,textfsm_parse,capabilities}.py`,
> `rust/tests/fake_relay_worker.py`,
> `docs/itsm/MOLECULE_ITSM_STEP17_CHECKS_DESIGN.md`,
> `docs/itsm/MOLECULE_ITSM_STEP15_RELAY_DESIGN.md` (§4.4, updated by #13).

---

## A. Relay RPC + worker protocol

### A.1 Method inventory — 38 `relay.*` JSON-RPC methods

Dispatched in `rust/src/handlers.rs:963–1010`, implemented in
`rust/src/relay.rs`. Permissions (migration v18 grants): Admin holds
`relay:read`, `relay:manage`, `relay:submit`, `relay:hostkey_trust`,
`relay:evidence_read`; Network Engineer-Operator and Read-Only hold
`relay:read` only.

| Group | Methods | Permission |
|---|---|---|
| Health | `relay.health` | `relay:read` |
| Jobs | `relay.job.submit`, `relay.job.get`, `relay.job.list`, `relay.job.cancel` | submit/cancel `relay:submit`; get/list `relay:read` |
| Groups | `relay.group.create`, `relay.group.list`, `relay.group.get`, `relay.group.addMember`, `relay.group.removeMember`, `relay.group.suspend`, `relay.group.revoke` | create/add/remove/suspend/revoke `relay:manage`; list/get `relay:read` |
| Nodes | `relay.node.register`, `relay.node.list`, `relay.node.get`, `relay.node.suspend`, `relay.node.revoke` | register/suspend/revoke `relay:manage`; list/get `relay:read` |
| Host keys | `relay.hostkey.trust`, `relay.hostkey.list`, `relay.hostkey.rotate`, `relay.hostkey.revoke` | trust/rotate/revoke `relay:hostkey_trust`; list `relay:read` |
| Evidence | `relay.evidence.list`, `relay.evidence.get`, `relay.evidence.getChunk`, `relay.evidence.delete` | all `relay:evidence_read` |
| Endpoints | `relay.endpoint.create`, `relay.endpoint.list`, `relay.endpoint.get`, `relay.endpoint.update`, `relay.endpoint.retire` | create/update/retire `relay:manage`; list/get `relay:read` |
| Devices | `relay.device.setPlatformFacts`, `relay.device.getPlatformFacts`, `relay.device.setCredential`, `relay.device.listCredentials`, `relay.device.revokeCredential`, `relay.device.rotateCredential`, `relay.device.compareBaseline` | set*/setCredential/revoke/rotate `relay:manage`; get*/list/compare `relay:read` |
| Platform | `relay.platform.listCapabilities`, `relay.platform.setCapability` | list `relay:read`; set `relay:manage` |

`relay.job.submit` with a `changeId` additionally requires
`itsm.change:execute` (W2 delegated-execution authorisation, fail-closed).
`relay.job.submit` with a `workflowInstanceId` requires that instance to
exist and be `waiting` right now, else the submit is refused (the result
is delivered only as a `relay-job-result` signal to a waiting instance).

### A.2 Limits (engine constants, `rust/src/relay.rs:95–121`)

| Constant | Value |
|---|---|
| `MAX_TARGETS_PER_JOB` | 20 |
| `MAX_EVIDENCE_BYTES_PER_JOB` (engine) | 5 MiB |
| `CONNECT_TIMEOUT_SECS` | 15 s |
| `PER_COMMAND_READ_SECS` | 60 s |
| `JOB_WALL_CLOCK_SECS` | 600 s (10 min) |
| `ACK_TIMEOUT_SECS` | 20 s |
| `WORKER_STARTUP_SECS` | 5 s (first heartbeat must arrive) |
| `WORKER_HEARTBEAT_SECS` | 30 s |
| `MAX_CONCURRENT_JOBS_PER_GROUP` | 5 in-flight jobs per group |
| `AUTH_FAILURE_SUSPEND_THRESHOLD` | 3 consecutive auth failures → credential `suspended` |
| `MAX_STDIO_LINE_BYTES` | 1 MiB |
| `EVIDENCE_INLINE_MAX_BYTES` / `EVIDENCE_CHUNK_MAX_BYTES` | 512 KiB each |
| `ORPHAN_SWEEP_AGE_SECS` | 24 h |

Worker-side limits (`relay/molecule_relay/protocol.py`) agree on the
1 MiB line, 10 min wall-clock, 30 s heartbeat and 15/60 s timeouts, but
differ in two places — see Discrepancy D-5: worker evidence caps are
10 MiB per body / 50 MiB per job (engine: 5 MiB per job), and the worker
evidence-ack grace is 60 s (engine `ACK_TIMEOUT_SECS` is 20 s).

### A.3 Capabilities — what the engine will dispatch, what the worker can run

Engine gate (`submit_job_inner`, `relay.rs:3140+`): Step 17 dispatches
**only** the read-only set

```text
READ_ONLY_CAPABILITIES = ["inventory.collect", "config.fetch", "config.backup", "precheck.run"]
```

`config.diff` is refused `UNSUPPORTED_CAPABILITY` at submit ("out of scope
for Step 17 — it needs a plan, Step 18; use `relay.device.compareBaseline`
instead"). `config.apply`, `config.rollback`, `config.dryrun`,
`plan.render`, `verify.run`, `interface.status` are likewise refused as
not dispatched / not built in Step 17. (The worker still *implements*
`config.diff` — `_finish_diff` in `capabilities.py` — and the worker
capability tables list it; the engine never sends it. See D-6.)

Worker capability tables (`capabilities.py:67–88`) — the same read-only
lab set on all three platforms:

```text
CAPABILITIES_BY_PLATFORM = {
  "ios-xe":  {"inventory.collect", "config.fetch", "config.backup", "config.diff", "precheck.run"},
  "eos":     {"inventory.collect", "config.fetch", "config.backup", "config.diff", "precheck.run"},
  "fortios": {"inventory.collect", "config.fetch", "config.backup", "config.diff", "precheck.run"},
}
COMMANDS = {
  "ios-xe" / "eos": {
    "inventory.collect": ["show version", "show inventory", "show ip interface brief"],
    "config.fetch":      ["show running-config", "show startup-config"],
    "config.backup":     ["show running-config", "show startup-config"],
    "config.diff":       ["show running-config"],
  },
  "fortios": {
    "inventory.collect": ["get system status", "get system interface"],
    "config.fetch":      ["show full-configuration"],
    "config.backup":     ["execute backup config flash molecule-backup.conf", "show full-configuration"],
    "config.diff":       ["show full-configuration"],
  },
}
```

FortiOS has no `show inventory` and no `show startup-config`:
inventory facts come from `get system status` + `get system interface`
(see §B.5), and there is no startup-config evidence (the
`startupSha256` detail stays `null`). `execute backup config flash`
**requires** the filename argument (bare command is a parse error on the
device); the fixed filename is `molecule-backup.conf`. The backup
command writes to device flash — it is the one review-approved
exception to the "no configuration-changing commands" boundary
(issue #17 approval record). `config.fetch`/`config.backup` on fortios
use `show full-configuration` as the running-config equivalent.
`fortios` is **EXPERIMENTAL** (`EXPERIMENTAL_PLATFORMS = {"fortios"}`,
`capabilities.py:83`; capabilities-row notes carry the marking, see
§A.14): verified against the Drones DRN-FGT emulator only, never
claimed as production support — lifting needs a physical FortiGate test
against a recorded FortiOS version (Relay Design §4.6, eight lifting
criteria).

`precheck.run` does **not** use the fixed `COMMANDS` table: its commands
come from each check's `collect` value (see §C.3). No capability takes
free-form/arbitrary CLI text; every command sent is a fixed string from
these tables (or from the `collect` mapping). An unsupported
capability/platform returns per-target status `not-supported` with
`details: {"reason": "unsupported-capability"}` — never simulated.

Netmiko device types (`drivers.py`): `ios-xe` → `cisco_ios`,
`eos` → `arista_eos`, `fortios` → `fortinet`. One driver per job, no fallback. Known live
limitation recorded in `drivers.py`: netmiko's `arista_eos`
session preparation sends `terminal width 511` and waits for
`Width set to`; the Drones EOS build answers `% Invalid input` (it
implements `terminal length` only), so a live EOS connect raises
`ReadTimeout` before any command runs. FortiOS session preparation
was validated against DRN-FGT before any fortios command or template
was written (#17 condition 1); config apply on FortiOS must use
`send_config_set`, not `send_command` (plain `send_command("config …")`
times out on the prompt change) — recorded as a design note only, since
no config-apply path exists at this HEAD.

### A.4 Transport: stdio NDJSON, signing, supervisor

- Protocol string: `"molecule.relay/1"` (`PROTOCOL`, both sides).
- One JSON object per line on stdin/stdout; stderr is redacted logs only.
- The engine spawns the worker as `python worker.py` (`try_spawn`,
  `relay.rs:957+`); the 32-byte per-launch HMAC key is passed on **fd 3**
  via a `pipe2(O_CLOEXEC)` + `dup2(read_fd, 3)` — never argv, never env.
  The worker (`__main__.py` → `worker.main()`) exits 2 if fd 3 is absent
  or short; the key is zeroized (best effort) on exit. The worker reads
  its relay group from env `MOLECULE_RELAY_GROUP` (default `"rg-lab"`).
- Signing: HMAC-SHA256 over canonical JSON (keys sorted, no whitespace,
  `ensure_ascii=False` on the Python side; serde `Value` compact
  serialisation on the Rust side — same canonicalisation as the audit
  hash chain). The envelope is signed without its `sig` field; the
  result is signed without its `sig` field. Engine implements HMAC
  directly over `sha2` (RFC 2104, no hmac crate approved).
- Supervisor: first heartbeat must arrive within 5 s of spawn
  (`WORKER_STARTUP_SECS`); the worker emits its first heartbeat
  immediately on start, then every 30 s while idle. A heartbeat stale
  over 30 s marks the worker `unresponsive` and no new jobs are
  dispatched until restart. One auto-restart is budgeted; dying twice
  during startup refuses new jobs until the engine restarts
  (`relay-unavailable`). Restart budget is earned back after 60 s healthy
  (`RESTART_BUDGET_RESET_SECS`).
- Worker is single-job-at-a-time, in order; per-job `seq` restarts at 1
  (the job line is seq 1; worker messages start at 2). A protocol line
  over 1 MiB is dropped by the worker (logged, no result) and refused
  by the engine.

### A.5 Engine → worker: the job message

Built by `build_job_message` (`relay.rs:2341+`). Two parts: the signed
**envelope** and the **job message** top level.

Envelope fields (all required — `ENVELOPE_REQUIRED_FIELDS` in
`envelope.py:56–68`):

```json
{
  "protocol": "molecule.relay/1",
  "jobId": "<job id>",
  "idempotencyKey": "<idempotency key>",
  "relayGroup": "<worker group, MOLECULE_RELAY_GROUP, default rg-lab>",
  "capability": "inventory.collect | config.fetch | config.backup | precheck.run",
  "target": {"ciId": "<ci id>", "managementEndpointRef": "<endpoint id>"},
  "planRef": null,
  "stepRef": "<step ref or null>",
  "correlation": {"workflowInstanceId": "<id|null>", "changeId": "<id|null>", "eventId": null},
  "authorizedBy": "<username>",
  "expiresAt": "<RFC 3339>",
  "nonce": "<opaque nonce>",
  "connectTimeoutSeconds": 15,
  "perCommandReadSeconds": 60,
  "sig": "<HMAC-SHA256 hex over canonical envelope sans sig>"
}
```

`planRef` is `null` for Step 16 read-only capabilities. For
`precheck.run` it is the **pack version id** (non-null — see §C.3).

Job-message top level (`JOB_MESSAGE_REQUIRED_FIELDS`: `envelope`,
`credential`, `endpoint`, `expectedHostKey`, `allowedTargets`,
`evidenceDir`):

```json
{
  "protocol": "molecule.relay/1",
  "kind": "job",
  "seq": 1,
  "envelope": { "...": "as above" },
  "credential": {"username": "<user>", "kind": "<credential kind>", "password": "<cleartext value, pipe-only>"},
  "endpoint": {"address": "<ip/host>", "port": 22, "kind": "<endpoint kind>", "transport": "ssh", "platform": "ios-xe|eos|fortios"},
  "expectedHostKey": {"algorithm": "ssh-ed25519|...", "fingerprint": "<SHA256:<b64> or MD5 colon-hex>"},
  "expectedHostKeys": [{"algorithm": "...", "fingerprint": "..."}],
  "allowedTargets": ["<ci id>", "..."],
  "limits": {"connectTimeoutS": 15, "perCommandReadTimeoutS": 60, "maxTargets": 20},
  "evidenceDir": "<data-dir>/evidence-buffer/<job-id>",
  "checks": [ "..." ],
  "templates": [ "..." ],
  "parameters": { "..." }
}
```

`checks` / `templates` / `parameters` are present only for
`precheck.run` (see §C.3). `previousBackup` (for `config.diff`) is read
by the worker as `msg.get("previousBackup")` but is never sent by the
Step 17 engine (config.diff is not dispatched). The credential travels
as `credential.password` — **not** `value`; the fake worker exits 2 with
`FAKE-WORKER-VALIDATION-FAILED` if `password` is absent.

### A.6 Worker validation — the six envelope checks (§3.4), in order

`EnvelopeValidator.validate` (`envelope.py:94–156`), run **before any
device contact**; any failure produces a `rejected` result with a reason
code, no inventory build, no credential use:

1. `sig` — HMAC-SHA256 over the canonical envelope sans `sig`. Fail →
   `bad-signature`.
2. `expiresAt` — against the worker clock (backstop; Core's expiry is
   authoritative). Unparseable or past → `expired`.
3. `nonce` — against the in-memory per-process seen set. Replay of an
   **accepted** job → `nonce-replay`. The nonce is recorded as seen only
   **after all six checks pass**, so a job rejected at checks 4–6 was
   never accepted and Core's one re-dispatch of an unaccepted job does
   not trip replay protection. Missing/empty nonce →
   `malformed-envelope` (`missingField: "nonce"`).
4. `relayGroup` — must equal this worker's group. Fail →
   `wrong-relay-group`.
5. `capability` — must be in this worker's capability set for the
   target's platform. Fail → `unsupported-capability` (notes carry
   `{"platform": ...}`).
6. Plan re-validation — Step 16: `planRef` must be `null`, else
   `plan-unexpected`; success records notes `{"plan": "no plan"}`.
   Step 17 `precheck.run` inverts this: `planRef` must be non-null,
   else `plan-required`; success records `{"plan": <pack version id>}`.

Missing envelope field → `malformed-envelope` with
`{"missingField": <field>}`. Non-dict envelope → `malformed-envelope`.

Job-message validation (`validate_job_message`, `envelope.py:158–236`)
runs **before** the envelope checks in `handle_job` (step 0): missing
`envelope`/`credential`/`endpoint`/`expectedHostKey`/`allowedTargets`/
`evidenceDir`, missing `endpoint.address|port|transport|platform`,
missing `credential.username|password`, missing
`expectedHostKey.algorithm|fingerprint`, empty `allowedTargets`, target
`ciId` not in `allowedTargets` (`target-not-allowed`), non-positive or
over-20 `maxTargets` (`over-limit`), or missing `evidenceDir` → a
**failed** (not rejected) result, `failureKind: "protocol-response"`,
`failureCode: "WORKER_ERROR"`, `summary: "job rejected: <reason>"`,
`details: {"missingField": ...}` or `{"ciId": ...}` / `{"limit": ...}`.
Limits default when omitted: `connectTimeoutS` 15, `perCommandReadTimeoutS`
60, `maxTargets` 20. For `precheck.run` additionally: `checks` must be a
list, `templates` must be a list, each check must have non-empty string
`name` and `collect`, each template must have `command`, `templateId`,
`templateVersion`, `templateSha256`, `body` — else `missing-field`.

### A.7 Worker → engine: message kinds, result shape, per-target entries

Worker output kinds (`worker.py: handle_line`): `job` (inbound),
`evidence-ack` (inbound), `cancel` (inbound), `heartbeat` (inbound,
ignored); outbound: `progress`, `result`, `heartbeat`. Unknown kinds
and wrong-`protocol` lines are dropped with a stderr warning.

Progress: `{"protocol", "kind": "progress", "jobId", "seq", "phase",
"detail", "at"}`. Phases (`PROGRESS_PHASES`): `connecting`, `running`,
`uploading-evidence`. Heartbeat: `{"protocol", "kind": "heartbeat",
"at"}` (+ `state: "idle"` in the fake worker only).

Result (`_new_result` / `_emit_result`, `worker.py:174–188`):

```json
{
  "protocol": "molecule.relay/1",
  "kind": "result",
  "jobId": "<id>",
  "seq": "<assigned at emit time>",
  "dispatchId": "<echoes the dispatch's id — required, issue #16>",
  "status": "completed | failed | rejected",
  "failureKind": "<one of the six kinds, or null>",
  "failureCode": "<worker code, or null>",
  "capabilityResults": [ "<one per-target entry, see below>" ],
  "evidenceRefs": [ "<evidence ref, see A.10>" ],
  "redactionLog": [ {"artifact": "<evidenceId|result>", "pattern": "<pattern name>", "at": "<ISO-8601>"} ],
  "startedAt": "<ISO-8601>",
  "finishedAt": "<ISO-8601>",
  "reason": "<rejection reason code — rejected results only>",
  "details": { "<notes — rejected results only; or per-capability details, see below>" },
  "summary": "<short summary — failed results only>",
  "sig": "<HMAC-SHA256 hex over canonical result sans sig>"
}
```

Per-target capability result (`_base_result`, `capabilities.py:373–385`):

```json
{
  "ciId": "<ci id>",
  "status": "completed | failed | not-supported",
  "failureKind": "<six kinds, or null>",
  "failureCode": "<worker code, or null>",
  "evidenceRefs": [ "<same refs as result level — duplicated at both levels>" ],
  "configHashes": {"before": null, "after": null},
  "timing": {"connectMs": "<int|null>", "runMs": "<int>"},
  "summary": "<short text>",
  "details": { "<capability-specific — see below>" }
}
```

Per-capability `details`:

| Capability | `details` at HEAD (real worker) |
|---|---|
| `inventory.collect` | `{"facts": {<three-layer facts, §B.1>}}` — **top-level on the per-target entry** (the pre-#13 shape, `details.facts` only, is no longer emitted; the engine keeps a `details.facts` fallback for old workers only). For fortios with VDOM configuration enabled, `details` additionally carries `{"per_vdom_collection": "unsupported"}` — the collection completes for the global context, never silently partial. |
| `config.fetch` | `{"runningSha256", "startupSha256" (null if no startup), "isBackup": false}` — for fortios, `startupSha256` is null (no startup-config) and the running config is `show full-configuration` |
| `config.backup` | as fetch plus `"backupSha256": "<running sha>"`, `"isBackup": true`; for fortios plus `"deviceBackupFile": "molecule-backup.conf"` and the device confirmation |
| `config.diff` | `{"differs": true/false/null, "added", "removed", "changed", "backupSha256"}`; no previous backup → `{"differs": null, "note": "no-baseline"}`; backup content unavailable → `{"differs": null, "note": "baseline-content-unavailable", "backupSha256"}`; backup > 256 KiB inline → status `not-supported`, `details: {"reason": "backup-too-large", "backupSha256"}` |
| `precheck.run` | `{"collections": [<per-(check, command) record>], "checkCount": <n>, "statusCounts": {"collected": n, ...}}` — see §C.3 |
| failure (any) | `{"failureDetail": "<short code-only detail>"}` or `{"reason": "cancelled"}` / `{"reason": "unsupported-capability"}` / `{"reason": "evidence-too-large"}` / `{"limit": "per-target-structured-result-64KiB", "sizeBytes": <n>}` |

`configHashes.before/after` are always `null` at HEAD (they belong to
`config.apply`/`config.rollback`, which do not exist). Per-target
structured results are capped at 64 KiB (`MAX_STRUCTURED_RESULT_BYTES`);
over the cap the target fails with `failureKind: "protocol-response"`,
`failureCode: "WORKER_ERROR"`, `summary: "per-target structured result
exceeded 64 KiB"` instead of truncating. A result line over 1 MiB is
replaced by a minimal failed result (`summary: "result exceeded the
1 MiB protocol line limit"`).

**The facts-location defect (#13) — FIXED at this HEAD (commit `da99717`).**
Before #13 the real worker put inventory facts **only** at
`capabilityResults[0].details.facts` and the engine read facts **only**
at top level, so every real-worker `inventory.collect` stored
`"facts": null` and `compareBaseline` refused every real inventory job.
#13 fixed both sides: the worker now emits the three-layer facts object
top-level on the per-target entry (`result["facts"] = facts`,
`capabilities.py:1010+`), and the engine normalises what it receives
(`normalize_inventory_facts`, `relay.rs:2864+`) — a valid v1 three-layer
object is validated as-is; a legacy flat object (top-level or under
`details.facts`) is normalised into the three-layer shape on ingest and
on read, so v19/v20 baselines stay eligible with no stored rows
rewritten. A facts object without identity (model + serial_number) is
refused fail-closed. The fake worker's modes are now
`FAKE_WORKER_FACTS_SHAPE=three-layer` (default), `details-only`,
`none`, `malformed` (`fake_relay_worker.py:908`). See §B.1–§B.4.

### A.8 Job lifecycle (engine `relay_jobs.status`)

Stored statuses, in flow order (`submit_job_inner` + `evaluate_result` /
`finish_job` / `terminate_without_result`, `relay.rs`):

```text
created → validated → dispatched → acknowledged → running → completed|failed
        → evaluated → closed
created/… → expired | timed_out | cancelled   (no result)
```

- `created`: row inserted + `molecule.relay.job.created` event. Refusals
  create **no** job row (audited only).
- `validated`: change-state / target / group / expiry checks passed;
  `molecule.relay.job.validated` + credential-lease-issued event
  (`molecule.relay.job.credential_lease_issued`).
- `dispatched`: job message written to the worker stdin;
  `molecule.relay.job.dispatched`.
- `acknowledged` / `running`: transitions driven by worker lines while
  `submit_job_inner` waits synchronously (up to the 10 min wall-clock)
  for the result. `started_at` is set on transition to `running`.
- `completed` / `failed`: outcome from `evaluate_result`, then
  `evaluated`, then `closed` (all three transitions in one transaction
  in `finish_job`; `finished_at` set on `closed`). Lease revocation
  (`molecule.relay.job.credential_lease_revoked`) is emitted on close,
  and a waiting workflow instance receives the `relay-job-result`
  signal. A top-level worker `rejected` result is preserved per
  target by the dispatch loop in the combined doc's `rejections` map
  (`{ciId: {result, redispatched}}`) and evaluated by
  `evaluate_result`'s rejected branch (§A.9 step 2) — the job fails
  with the mapped code and the job-level `rejection` object (issue
  #16; the stale submit-path comment claiming otherwise was
  corrected).
- `expired`: expiry passed before dispatch/result; `timed_out`: wall-clock
  exceeded (`failureCode: "JOB_TIMEOUT"`); `cancelled`: cancel requested
  (see below). All three go through `terminate_without_result`: terminal
  status + event + lease revocation + workflow signal, **no evaluation**.
- Terminal statuses (`TERMINAL_JOB_STATUSES`): `completed`, `failed`,
  `rejected`, `expired`, `timed_out`, `cancelled`, `closed`. Note
  `evaluated` is **not** in the terminal list, and `rejected` is listed
  although it is never a stored `relay_jobs.status`: `rejected` is a
  worker *result* status (issue #16) — a rejected job is stored
  `failed` (then `closed`) with the mapped failure code and the
  `rejection` object. The UI's "rejected" filter is a computed
  pseudo-state over the rejection-code set, not a stored state.

`relay.job.submit` request params: `capability` (required),
`targetCiId` and/or `targetCiIds[]`, `endpointId?`, `groupId?`,
`changeId?`, `workflowInstanceId?`, `stepRef?`, `idempotencyKey?`
(generated when omitted — the exact generation was not traced in this
pass, see Not documented), `expiresAt?` (RFC 3339; default now +
10 min; a past value is refused). Response: the `RelayJob` public shape
(`job_public_json`, `relay.rs:3810+`): `jobId, idempotencyKey,
capability, ciId, targetCiIds[], groupId, relayId, changeId,
workflowInstanceId, stepRef, status, phase, failureKind, failureCode,
rejection` (the §A.11 job-level rejection object, null unless the job
failed via rejection),
`results[]` (stored result-doc `targets`), `evidenceIds[]`,
`backupEvidenceId` (null unless `config.backup`), `credentialId`,
`authorizedBy, createdBy, createdAt, updatedAt, startedAt, finishedAt,
expiresAt`. The `nonce` is never returned. `phase` is stored but its
values at HEAD were not enumerated in this pass (see Not documented).

`relay.job.get` (`{job, targets[], events[]}`): targets come from the
stored result document when finished — each `{ciId, status,
failureKind, failureCode, evidenceRefs[]` (evidence **ids**, not refs),
`timing: {startedAt, completedAt, durationMs: null}`, `summary}` — else
one pending target per target CI synthesised with the job's current
status. Events come from the outbox (`itsm_outbox`, entity
`relay_job`), each `{eventType, createdAt, detail}`.
`relay.job.list` (`{jobs, total}`): filters `groupId`, `ciId`,
`state` (alias `status`); `total` counts all matches ignoring
limit/offset.
`relay.job.cancel`: params `jobId` (alias `id`), `reason` (required).
Best-effort cancel line (`{"kind": "cancel", "jobId"}`) to a live
worker; the worker records the job id in `_cancelled_jobs` and aborts
between commands, reporting `failed / protocol-response / WORKER_ERROR /
"job cancelled by Core"`. Cancelling a terminal job returns the job
unchanged. Engine emits `molecule.relay.job.cancel_requested` then
`molecule.relay.job.cancelled`.

`submit_job_inner` validation order (fail-closed, no row on refusal):
(1) capability in `READ_ONLY_CAPABILITIES`; (2) 1–20 targets,
de-duplicated, order preserved; (3) every target CI exists, is not
decommissioned, belongs to a Relay Group, that group is `lab_only=1`
(`NOT_LAB_GROUP` otherwise — Step 16/17 is lab-only; production devices
are out of scope), rollout stage is `canary|site|region`, all targets
share **one** group, an explicit `groupId` must match, group state must
be `active`; (4) at most 5 in-flight jobs per group
(`GROUP_CONCURRENCY_LIMIT`); (5) change state when `changeId` is given;
(6) expiry (default now + 600 s; past `expiresAt` refused).

### A.9 `evaluate_result` — how a worker result becomes stored state

(`relay.rs:2564–2984`, signature-verified result only.)

1. **Secret-leak scan.** If any target's credential value (≥ 4 chars)
   appears in the result JSON, a `security_events` row
   (`relay.worker_secret_leak`, severity `high`) + audit row are written
   and the job fails `protocol-response / WORKER_SECRET_LEAK` with no
   evidence stored.
2. **Per-target matching.** `capabilityResults[]` entries are matched to
   targets by `ciId`. A target in the combined doc's `rejections` map
   is evaluated by the **rejected branch first** (issue #16): the
   rejection is validated (`validate_rejection` — the worker's reason
   key maps through the fixed §9.1 table to check id, failure code and
   an engine-composed safe message; the worker's raw details are never
   trusted), the target outcome is `{ciId, status: "rejected",
   failureKind: "protocol-response", failureCode: <mapped code>,
   summary: <safe message>, evidenceIds: [], details: {stage,
   checkId, reasonKey, offendingField}}`, the job fails, and the
   first failing target's rejection becomes the job-level `rejection`
   object in the stored result doc (`{reasonKey, stage:
   "envelope_validation", checkId, failureCode, offendingField,
   message}`, + `redispatched: true` when the accepted rejection
   answered an ack-timeout re-dispatch). A rejected result that fails
   validation fails the job closed with `MALFORMED_RESULT` instead.
   A target with **neither** a `capabilityResults` entry **nor** a
   `rejections` entry → outcome
   `{ciId, status: "failed", failureKind: "protocol-response",
   failureCode: "MISSING_TARGET_RESULT", summary: null, evidenceIds: []}`
   and the job fails. `MISSING_TARGET_RESULT` is reserved for a
   genuinely absent result for a specific dispatched target — a
   rejected target is never `MISSING_TARGET_RESULT`. Worker status
   `completed` → completed;
   `not-supported` → failed `protocol-response /
   CAPABILITY_NOT_SUPPORTED`; any other status → failed, re-mapped from
   the code (see A.11); a failed target with an empty code →
   `protocol-response / MISSING_FAILURE_CODE`. The worker's
   `failureKind` is **ignored**; Core re-maps from `failureCode` (+
   `phase` for timeouts, see A.11).
3. **Evidence.** Refs are collected from **both** result level and
   per-target level (the worker emits the same ref at both levels) and
   de-duplicated by `(filename, sha256)` before storing. For
   `precheck.run` no file refs are stored (snapshots are inline in
   `details.collections`; the checks module stores its own evidence).
   Each ref is resolved as `buffer_dir.join(filename)`; refs with an
   empty filename, `/`, `\` or `..` are skipped; a missing file is
   skipped; a hash mismatch **fails the target**
   (`protocol-response / EVIDENCE_HASH_MISMATCH`); total evidence over
   5 MiB fails the job (`EVIDENCE_TOO_LARGE`). Stored via
   `store_evidence` (see A.10). For `config.backup`, the first stored
   `kind: "backup"` ref becomes `backupEvidenceId` in the result doc.
4. **Facts (inventory.collect only, completed targets only).** See §A.7 /
   §B.1 — the entry's facts are normalised by `normalize_inventory_facts`
   (`relay.rs:2864+`): a valid v1 three-layer object is validated as-is
   (identity gate: `schema_version` 1 + non-empty `vendor` + `platform` +
   `common.model` + `common.serial_number`); a legacy flat object
   (top-level or under `details.facts`) is normalised into the three-layer
   shape. When present and valid it upserts `device_platform_facts` with
   `source: "inventory.collect"`, `confidence: "single-source"`, and emits
   `itsm.cmdb.device_platform_facts_updated`. It reads the normalised
   `common` fields — `platform` (envelope), `os_version`,
   `model`, `serial_number`. A facts object without identity is refused
   fail-closed (`FACTS_NOT_COLLECTED` / `FACTS_INVALID` via
   `describe_facts_defect`); a completed collection never stores null
   facts, and an incomplete/failed collection never replaces the last
   known-good `device_platform_facts`.
5. **Credential suspension.** A target whose re-mapped failure kind is
   `authentication` increments `device_credentials.auth_failures`; at ≥ 3
   the credential is set `state: "suspended"` + event
   `itsm.cmdb.device_credential_suspended` + audit
   `relay.credential.suspended`. A completed target resets
   `auth_failures` to 0 and stamps `last_used_at`.
6. **Host-key mismatch.** `failureCode: "HOST_KEY_MISMATCH"` emits
   `molecule.relay.host_key_mismatch` against the endpoint.
7. **Stored outcome.** `result_json` becomes
   `{"targets": [<outcome per target>], "backupEvidenceId"?: "<id>"}` where
   each outcome is `{ciId, status, failureKind, failureCode, summary,
   evidenceIds[], facts}` — `facts` is the normalised three-layer facts
   object or `null`; for `precheck.run` the outcome additionally carries
   `details` = the worker's `details` with `rawText` stripped for
   `show running-config` / `show startup-config` records
   (`sanitize_precheck_details`, defence in depth). Since #17, `config.fetch`
   / `config.backup` outcomes also carry `details` (previously dropped
   twice by the engine — `evaluate_result` stored `details` only for
   `precheck.run`, and `rpc_job_get` rebuilt targets without `details`
   at all — so `deviceBackupFile` / `runningSha256` were never visible
   via any API; fixed in #17). `finish_job` then
   transitions `completed|failed → evaluated → closed`, revokes the
   lease, signals a waiting workflow instance.

### A.10 Evidence

**Worker side** (`evidence.py`): one per-job buffer directory under the
engine data dir (`<data-dir>/evidence-buffer/<job-id>`, mode 0700; the
engine passes the dir in the job message and the worker does **not**
append a job-id subdirectory — the dir *is* the buffer). One file per
artifact, mode 0600, SHA-256 of the **stored (post-scan)** bytes.
Filename: `ev_<job>_<nn>_<safe_name>` where `<nn>` is a zero-padded
counter and `<safe_name>` is the display name sanitised to
`[A-Za-z0-9._-]` (max 80 chars). Ref fields:

```json
{"evidenceId": "ev_<job>_<nn>", "sha256": "<hex>", "kind": "<kind>", "name": "<display name>", "filename": "<ev_... file on disk>", "size": "<bytes>"}
```

`filename` is load-bearing: the engine resolves refs by that literal
filename in the buffer dir. Every artifact is secret-scanned before
writing; a hit replaces the span with `[REDACTED]` in the stored copy
and is recorded in `redactionLog` (refs carry ids + hashes only, never
content). Limits: one body 10 MiB, total per job 50 MiB; over the limit
raises `evidence-too-large` (a failed job with a named reason, not a
truncated success). Lifecycle: the worker deletes its buffer copy after
Core confirms receipt (`evidence-ack` message, `{"kind":
"evidence-ack", "jobId"}`); no ack within 60 s after job end retains it
until the job's expiry, then the retention sweep deletes it.

Evidence kinds emitted at HEAD: `output` (inventory/config raw outputs,
filenames `show_version.txt`, `show_inventory.txt`,
`show_ip_interface_brief.txt`, `running-config.txt` for diff),
`config` (config.fetch running/startup), `backup` (config.backup),
`diff` (`running-vs-backup.diff`). The design doc's §4.4 kind list also
names `dry-run-report`, which no HEAD capability emits.

**Engine side** (`relay.rs:1495–1900`, table `device_evidence`,
migration v18): `store_evidence` secret-scans + redacts (see A.12),
hashes the post-redaction bytes, writes the file (0600, dirs 0700,
fsync) at content-addressed path `evidence/<first-2-hex-of-sha256>/<sha256>`
(`storage_ref: "evidence/xx/<sha256>"`), and inserts a row
`{id, sha256, kind, record_type, record_id, job_id, storage_ref,
size_bytes, retention_class (default "standard"), sensitivity
("internal", or "restricted" when redacted), redacted (0/1),
redaction_log (JSON), created_by, created_at, deleted_at, deleted_by}`,
`UNIQUE (sha256, kind, record_id)` — the same bytes for the same
(record, kind) map to one row. On read, a hash mismatch is an integrity
failure (`relay.evidence.integrity_failed` event + error). Orphan files
older than 24 h with no row are swept on startup.

RPCs: `relay.evidence.list` (filters `recordType`, `recordId`,
`jobId`; list shape `{id, sha256, kind, recordType, recordId, jobId,
storageRef, sizeBytes, redacted, createdAt}` — field names per
`evidence_list_json`; see Not documented for the exact list envelope),
`relay.evidence.get` (`evidenceId` alias `id`; returns the list shape
plus inline `content` (lossy UTF-8 string) and `requiresChunked: false`
only when **not** redacted and `size_bytes ≤ 512 KiB`),
`relay.evidence.getChunk` (`evidenceId`, `offset` default 0,
`length` default/clamped to 512 KiB; returns base64 chunk; the caller
advances by the returned `length`; **refused for redacted artifacts**),
`relay.evidence.delete` (soft delete: sets `deleted_at`/`deleted_by`;
requires `relay:evidence_read`).

### A.11 Failure codes and kinds

Six engine failure kinds (`protocol.py: FAILURE_KINDS`, `relay.rs:
failure_kind_for_code` — Core's table is authoritative; the worker's
`failureKind` is advisory and ignored):

| Kind | Meaning |
|---|---|
| `connectivity` | transport / SSH / host-key failure |
| `protocol-response` | driver/protocol failure, worker bug, unmapped error, unknown code |
| `authentication` | wrong/expired credential, AAA rejection |
| `authorization` | (kind exists; no HEAD worker code maps to it — see Not documented) |
| `command-acceptance` | device rejects a command |
| `resulting-state` | enable-mode failure / post-apply read-back differs |

Worker failure codes — exactly seven (`failures.py: CODES`):

| Code | Core kind (by code) | Source |
|---|---|---|
| `NETMIKO_TIMEOUT` | phase-aware: `connect` phase → `connectivity`; mid-command / no phase → `protocol-response` | `NetmikoTimeoutException` / `ReadTimeout` / `ReadException` |
| `NETMIKO_AUTH_FAILED` | `authentication` | `NetmikoAuthenticationException`, `AuthenticationException` (paramiko) |
| `NETMIKO_SSH_FAILED` | `connectivity` | `SSHException`, `ConnectionException`, connect-phase `OSError` |
| `HOST_KEY_MISMATCH` | `connectivity` (+ `molecule.relay.host_key_mismatch` event) | `BadHostKeyException`, worker `HostKeyMismatch` |
| `COMMAND_REJECTED` | `command-acceptance` | `ConfigInvalidException`; inline `% Invalid input` / `% Unknown command` / `% Incomplete command` / `% Ambiguous command` / `% Invalid command` in output |
| `STATE_MISMATCH` | `resulting-state` | `enable()` plain `ValueError("Failed to enter enable mode…")` (message-detected; no exception class exists in netmiko 4.8.0) |
| `WORKER_ERROR` | `protocol-response` | unmapped exception, `NetmikoParsingException`, `NetmikoBaseException`, driver unavailable, over-limit results |

Mapping is by exception class **name** walked up the MRO (never by
importing netmiko at load). An unmatched exception maps to
`WORKER_ERROR / protocol-response` — never silently to `connectivity`,
never to success. The detail is the class name only, never the driver
message verbatim. Engine-side codes not from the worker:
`MISSING_TARGET_RESULT`, `MISSING_FAILURE_CODE`,
`CAPABILITY_NOT_SUPPORTED`, `EVIDENCE_HASH_MISMATCH`,
`EVIDENCE_TOO_LARGE`, `WORKER_SECRET_LEAK`, `JOB_TIMEOUT`,
`TEMPLATE_HASH_MISMATCH` (Step 17), `plan-required` (fake-worker
job-level code). Worker rejection reasons (§A.6):
`bad-signature`, `expired`, `nonce-replay`, `wrong-relay-group`,
`unsupported-capability`, `plan-unexpected`, `plan-required`,
`malformed-envelope`; job-message failures: `malformed-job`,
`missing-field`, `target-not-allowed`, `over-limit`.

Rejection failure codes (issue #16 — engine-constructed from the
worker's reason key through the fixed table in Relay Design §9.1;
all `protocol-response`, none in the workflow retryable set):

| Code | Check | Worker reason |
|---|---|---|
| `ENVELOPE_BAD_SIGNATURE` | `envelope_check_1` | `bad-signature` |
| `ENVELOPE_EXPIRED` | `envelope_check_2` | `expired` |
| `ENVELOPE_NONCE_REPLAY` | `envelope_check_3` | `nonce-replay` |
| `ENVELOPE_WRONG_GROUP` | `envelope_check_4` | `wrong-relay-group` |
| `CAPABILITY_NOT_SUPPORTED` | `envelope_check_5` | `unsupported-capability` |
| `ENVELOPE_PLAN_UNEXPECTED` | `envelope_check_6` | `plan-unexpected` |
| `ENVELOPE_PLAN_REQUIRED` | `envelope_check_6` | `plan-required` |
| `ENVELOPE_MALFORMED` | `envelope_check_0` | `malformed-envelope` |

`result_json.rejection` (the job-level rejection object, stored
only when the job failed via rejection): `{reasonKey, stage:
"envelope_validation", checkId, failureCode, offendingField,
message}` (+ `redispatched: true` when the accepted rejection
answered an ack-timeout re-dispatch). Exposed verbatim by
`job_public_json` as `rejection` (null otherwise); the
`relay.job.failed` audit reason names it
(`relay job <id> -> failed (rejected: <reason> check: <check>)`).
`relay.health` exposes `staleResultsIgnored` — the count of
stale/duplicate/conflicting/late results ignored by dispatchId
matching (§A.8). Per-attempt correlation: every dispatch mints a
fresh `dispatchId` (UUID v4) inside the signed envelope; the worker
echoes it into every result; a result is accepted only when its
`dispatchId` equals the dispatch currently awaited (missing or
malformed → `MALFORMED_RESULT`; well-formed but unexpected →
ignored + audited as `relay.protocol.stale_result`, and the
supervisor keeps reading).

Design-doc §9 class names were explicitly **not verified** and three
were wrong (no `NetmikoReadTimeoutException` — it is `ReadTimeout`; no
enable-failure exception class; no Netmiko-specific SSH exception).
`failures.py` is the verified record (against netmiko 4.8.0 sdist,
2026-12-02).

### A.12 Redaction and secret handling

(`redaction.py`, Relay Design §8; engine `scan_and_redact`,
`relay.rs:1533+`.)

- Library loggers silenced at worker startup: `nornir`, `netmiko`,
  `paramiko`, `ntc_templates`, `textfsm`, `scp`, `napalm`, `ncclient`
  (set to CRITICAL). All worker logging goes through one handler that
  scrubs each record against the secret patterns + an exact match
  against the current job's credential value before writing to stderr.
  Nothing is ever logged to stdout.
- Secret patterns (`SECRET_PATTERNS`, first match reported per span,
  every match scrubbed, replacement `[REDACTED]`): `pem-private-key`
  (`-----BEGIN … PRIVATE KEY-----` blocks), `enable-secret`
  (`enable secret|password [<n>] <value>`), `username-password`
  (`username <name> password|secret [<n>] <value>`),
  `snmp-community`, `password-assignment`
  (`(password|passwd|pwd)[\s=:]+[<n>] <value>` — separator required so
  bare words such as the template id `passwords` or the keyword
  `password-encryption` survive), `secret-assignment`
  (`(secret|api-key|apikey|token|auth-token)[\s=:]+…` — same separator
  rule, so the check name `all-secrets-type-6-or-9` survives),
  `key-assignment` (`private-key|secret-key …`). Exact-match scanning
  uses the job's credential **password** value only (username is not a
  secret; values < 4 chars are not registered, to avoid false
  positives).
- The result JSON is secret-scanned before emitting (`_scan_result`,
  walking the result structure, never the serialised JSON); hits are
  appended to `redactionLog` as `{"artifact": "result", "pattern",
  "at"}`. Evidence artifacts are scanned before writing (see A.10).
- Engine-side `scan_and_redact` additionally redacts credential-
  assignment lines to end-of-line; a redacted artifact gets
  `sensitivity: "restricted"`. A credential value found in a worker
  result fails the whole job (`WORKER_SECRET_LEAK`, §A.9 step 1).
- Inventory credentials are dropped after the job
  (`drop_inventory_credentials` clears host passwords, best-effort —
  Python strings are immutable, residual risk T5 in the Threat Model);
  the Netmiko driver also deletes the per-job known-hosts file and
  clears its credential dict on close.

### A.13 Host-key trust model

(`hostkey.py`, `relay.rs:4805–5135`; Relay Design §3.5.)

- Netmiko's default (`AutoAddPolicy`) is never acceptable. The worker
  pre-checks the presented host key **before auth** with a bare paramiko
  `Transport` (`start_client()` — handshake/key-exchange only, no auth):
  `get_remote_server_key()` must match ANY entry of the job message's
  `expectedHostKeys` (all trusted keys for the endpoint;
  `expectedHostKey` is the newest, kept for compatibility). Each entry
  is `{algorithm, fingerprint}` and both must match that entry.
  Algorithm must equal the
  presented key's type (`ssh-rsa`, `ssh-ed25519`,
  `ecdsa-sha2-nistp256`, …). Fingerprint formats accepted: MD5 hex
  colon-separated (`aa:bb:…`, paramiko `get_fingerprint()`), or
  `SHA256:<base64>` (OpenSSH default, over the key blob, padding
  stripped). Mismatch → `HostKeyMismatch` → job fails per-target
  `HOST_KEY_MISMATCH / connectivity`, never reaches auth. Paramiko
  missing / transport error → `HostKeyUnavailable` →
  `NETMIKO_SSH_FAILED / connectivity`.
- The **verified** key (from the Transport, never from job input) is
  written to a per-job known-hosts file (0600, in the per-job work dir,
  deleted with the job; `[host]:port` form for non-22 ports) and passed
  to Netmiko via `ssh_strict=True` + `alt_host_keys=True` +
  `alt_key_file=<file>` (+ `system_host_keys: False`,
  `conn_timeout`, `use_keys: False`, `allow_agent: False`). Netmiko's
  `RejectPolicy` then accepts the verified key and rejects any other.
- Engine side: `relay.hostkey.trust` (`host` required, `fingerprint`
  required, `algorithm` default `ssh-ed25519`, optional `endpointId`;
  fingerprint must be `SHA256:<base64>` or hex, optionally
  colon-separated, no whitespace; resolves the host to an endpoint and
  inserts a `relay_host_keys` row `{id, endpoint_id, fingerprint,
  algorithm, state: "trusted", created_by, created_at, revoked_at,
  revoked_by}` — duplicate trusted (endpoint, fingerprint) is
  idempotent, exact behaviour not traced, see Not documented).
  `relay.hostkey.list` (filters `host`, `endpointId`; trusted rows only,
  `{id, endpointId, fingerprint, algorithm, createdBy, createdAt,
  address}` — field names inferred from the select, see Not documented
  for the exact JSON builder). `relay.hostkey.rotate` (`fingerprint`
  required, `algorithm` default `ssh-ed25519`, `id` alias `hostKeyId`;
  revokes the old key and trusts the new one — exact rotation semantics
  not traced in this pass, see Not documented).
  `relay.hostkey.revoke` (`id` alias `hostKeyId`) revokes one trusted
  key (row kept, audited; idempotent); revoked keys never match.
  The trust GUI offers an algorithm selector (default
  `ecdsa-sha2-nistp256`) and per-key Revoke. eAPI endpoints carry
  `tlsVerify` (default true; GUI checkbox, lab self-signed opt-out
  only, engine refuses `false` for non-eAPI transports).
  A submit is refused `NO_TRUSTED_HOST_KEY` when the target endpoint
  has no trusted host key ("trust one with `relay.hostkey.trust` first;
  the worker refuses jobs without an expected host key").

### A.14 Relay groups, nodes, endpoints, platform capabilities

- **Groups** (`relay_groups`): `{id (grp_…), name (≤ 128 chars),
  site?, description, rolloutStage: "canary"|"site"|"region" (default
  "canary"), labOnly (bool, default false), state (default "active"),
  createdBy/At, updatedBy/At}`. Members (`relay_group_members`):
  `(group_id, ci_id)`, `UNIQUE(ci_id)` — **one group per device**; a CI
  already in another group is refused, never silently moved. Adding a
  member to a `revoked` group is refused. `relay.group.suspend` /
  `relay.group.revoke` change state (exact state machine not traced,
  see Not documented). `relay.group.list` returns a **bare array**
  (filter `state?`); `relay.group.get` takes `groupId` (alias `id`).
  The worker's relay group is **not** a `grp_…` group: it is the env
  value `MOLECULE_RELAY_GROUP` (default `rg-lab`), carried in the
  envelope as `relayGroup` and matched by the worker (§A.6 check 4).
- **Nodes / relays** (`relays`): `{id (node_…), group_id, display_name
  (≤ 128 chars, param `displayName` alias `name`), identity_ref,
  state (default "enrolled"), last_heartbeat_at, version, created_by,
  created_at, updated_by, updated_at}` plus the v21 column
  `capabilities_json` (nullable; the worker's advertised capability
  set, see below). `relay.node.register` requires
  `groupId` + `displayName`; `relay.node.list` filters `groupId?`,
  `state?`; `relay.node.suspend` / `relay.node.revoke` change state.
  **Local worker row (issue #21, commit `3675af7`).** The local stdio
  worker **is** a row now: id `"local"` (`LOCAL_RELAY_NODE_ID` — it can
  never collide with a registered `node_<uuid>` id), `group_id` the
  envelope group (`worker_relay_group()`, default `"rg-lab"`),
  `display_name` `"Local Relay Worker"`, created/updated by
  `system:relay`. Per-launch identity: `RelayChild.launch_id` (a fresh
  UUID per spawn) is stored as the row's `identity_ref`; `version` and
  `capabilities_json` come from the **current** launch's validated
  advertisement only. Lifecycle: the row is upserted in `ensure_ready`
  on successful spawn (and idempotently refreshed on the healthy path)
  and **deleted** in `stop_child` on every stop path (crash,
  unresponsive, dispatch timeout) — the row's existence is what means
  "live". A leftover from a dead engine process is pruned at engine
  startup (`Engine::new`, next to the orphan sweep, best-effort), and
  the read path (`load_node`, `rpc_node_list`) refuses to show the row
  when the worker child is not currently alive (`try_wait`), so a
  worker that died between submits never looks live. `set_node_state`
  refuses suspend/revoke of id `"local"` (supervisor-managed; an admin
  action would otherwise be silently undone at the next spawn).
  Upsert/delete are best-effort — a DB failure is audited
  (`relay.local_node.upsert_failed` / `delete_failed`) and never fails
  the spawn or submit. `relay.node.get` returns the local worker's
  flattened capabilities from `capabilities_json` (see below); the
  launch nonce (`identity_ref`) is **not** in the public `RelayNode`
  JSON (no `identityRef` field in the contract) — restart-replacement
  is verifiable via the DB, not via the API. How a *registered* (remote)
  node relates to dispatch (which node runs a job) is still not defined
  in the code read — see Not documented.
- **Capability advertisement (#17, plan §5).** The worker advertises
  its `CAPABILITIES_BY_PLATFORM` set on its heartbeat
  (`workerVersion` + `capabilities`); the supervisor stores it in
  `relays.capabilities_json` (v21). The engine validates the payload
  itself before storing: known-platform / known-capability vocabulary,
  4 KiB cap, malformed → keep last good + `advertisementError` (never
  cleared silently). The advertisement is scoped to the worker launch
  (the per-launch identity), so a downgraded/restarted worker cannot
  inherit the previous build's capabilities. `relay.job.submit`
  validates (platform, capability) against the advertised set and
  refuses unsupported ones **before creating a job row**
  (`UNSUPPORTED_CAPABILITY`, fail-closed); the worker's envelope check
  5 (§A.6) stays as defence-in-depth. `relay.health` surfaces
  `workerVersion` / `capabilities` / `advertisementError` (previously
  the supervisor had the advertisement but `rpc_health` rebuilt the
  response without it — fixed in #17). `relay.node.get` flattens the
  stored JSON into the node's capability list; for the local worker
  the row above is the source.
- **Endpoints** (`device_endpoints`): `{id (ep_…), ci_id, kind,
  address, port (default 22, 1–65535), transport (default "ssh"),
  is_primary, state (default "active"), last_reachable_at, created_by,
  created_at, updated_by, updated_at}`. `relay.endpoint.create`
  requires `ciId`, `kind`, `address`. `relay.endpoint.update` requires
  at least one of `address, port, transport, kind, isPrimary, state`.
  `relay.endpoint.retire` retires. Submit resolves the CI's active
  primary management endpoint (`NO_ENDPOINT` refusal otherwise).
- **Platform capabilities** (`device_platform_capabilities`, one row per
  platform): columns `dry_run, commit_confirm, config_replace, rollback,
  candidate_config, netconf`, each `supported | not-supported |
  via-backup-only`, plus `notes, source, verified_at, updated_by,
  updated_at`. Seeded rows: `ios-xe` (v18) and `eos` (v19, `verified_at`
  NULL — declared from vendor documentation, not lab-verified) and
  `fortios` (v21, `verified_at` NULL — **EXPERIMENTAL**, see §A.3).
  `ios-xe`: `dry_run: not-supported, commit_confirm: supported,
  config_replace: supported, rollback: via-backup-only,
  candidate_config: not-supported, netconf: supported`.
  `eos`: `dry_run: not-supported, commit_confirm: supported,
  config_replace: supported, rollback: supported, candidate_config:
  supported, netconf: supported`.
  `fortios`: `dry_run: not-supported, commit_confirm: not-supported,
  config_replace: not-supported, rollback: not-supported,
  candidate_config: not-supported, netconf: supported` — netconf here
  records **device** capability only (FortiOS 6.2+ exposes a NETCONF
  server; Relay v0 has no NETCONF client). Notes carry the EXPERIMENTAL
  marking: "Drones emulator only (DRN-FGT v7.4.1,build2463); NOT verified
  against a physical FortiGate; production support requires real-device
  verification".
  `relay.platform.listCapabilities` (filter `platform?`) returns one
  object per (platform, capability):
  `{platform, capability, supported: <bool>, updatedAt}` — note
  `supported` is a boolean (`value == "supported"`), so
  `via-backup-only` reads as `supported: false`. `relay.platform.setCapability`
  requires `platform`, `capability` (one of the six columns), and
  `value` (`supported | not-supported | via-backup-only`) or `supported`
  (boolean).
- **Events.** Relay lifecycle events are emitted to the outbox as
  `molecule.relay.job.*` (`created, validated, dispatched,
  acknowledged, started, completed, failed, expired, timed_out,
  cancelled, cancel_requested, evaluated, closed, credential_lease_issued,
  credential_lease_revoked`), `molecule.relay.evidence_stored`,
  `molecule.relay.node.{enrolled,revoked}`,
  `molecule.relay.group_{created,updated}`,
  `molecule.relay.group_member_{added,removed}`,
  `molecule.relay.worker_{started,stopped,crashed,restarted,unresponsive}`,
  `molecule.relay.runtime_{unavailable,recovered}`,
  `molecule.relay.capability_changed`, `molecule.relay.suspended`,
  `molecule.relay.endpoint_changed`,
  `molecule.relay.credential_{ref_changed,rotated}`,
  `molecule.relay.host_key_{trusted,rotated,mismatch}`,
  plus CMDB events `itsm.cmdb.{endpoint_created,endpoint_updated,
  endpoint_retired,device_platform_facts_updated,
  device_credential_created,device_credential_revoked,
  device_credential_suspended}`. Event-schema rows for these are
  registered in migration v18 (58 Relay additions). `relay.health`
  returns `{worker: {state: "running"|"stopped"|"degraded"|
  "not-installed", pid, workerVersion?, capabilities?, advertisementError?},
  runtime: {state, pythonPath?, venvReady?},
  jobs: {active, total}}` where `active` counts jobs in
  `created|validated|dispatched|acknowledged|running|evaluated`.
  `workerVersion` is the advertised worker version (null when the worker
  never advertised); `capabilities` is the platform→capability-list map
  from the validated advertisement; `advertisementError` is the last
  malformed-payload reason (null when the last advertisement was valid).
  Note: `worker.state` still reports `"running"` after the worker dies
  until the next submit notices the death (the supervisor only learns of
  death via `ensure_ready`) — `relay.node.get` is the path that reflects
  liveness immediately (see above).

### A.15 Credential rotation and pinning

(`relay.rs:5845–6352`; migration v20 — "Step 17 release: explicit
credential rotation".)

- `device_credentials` row: `{id (cred_…), ci_id, endpoint_id?,
  secret_ref, kind (default "password"), privilege (default
  "read-only"), username, state (default "active"), expires_at?,
  last_used_at?, auth_failures (default 0), created_by, created_at,
  updated_by, updated_at}` plus v20 columns `superseded_by?,
  revoked_at?, superseded_at?`. States observed: `active`,
  `suspended`, `revoked`, `superseded`.
- `relay.device.setCredential`: params `ciId` (required), `endpointId?`,
  `kind?`, `privilege?`, `username?`, and **either** `secretRef` (an
  existing secret id) **or** `value` (stored as a new encrypted secret)
  — both is refused, neither is refused. The secret value is stored
  encrypted in `secrets` (`kind: "device-credential"`, name
  `relay-credential-<id>`); only the reference is kept on the
  credential row.
- **Pinning.** `relay_jobs.credential_id` (added by migration v20 as a
  nullable column, no backfill) pins the credential resolved at submit
  time. Jobs submitted before a rotation keep the old credential id; a
  job submitted after carries the new one. Multi-target jobs pin only
  the primary target's credential in `relay_jobs.credential_id` — each
  target's own credential still travels in its dispatch envelope and is
  resolved per target at submit. At submit, credentials resolve
  newest-active-wins (exact resolution query not traced — see Not
  documented).
- `relay.device.rotateCredential`: params `credentialId` (required),
  optional `endpointId?` (defaults to the old credential's endpoint),
  `kind?` / `privilege?` / `username?` (default to the old values),
  `secretRef?` / `value?` (either, not both; one required),
  `policy?` — the policy values were not fully traced in this pass
  (the code branches on `policy == "revoke"` vs the default; see Not
  documented). Only `active` or `suspended` credentials can be rotated;
  `revoked` / `superseded` are refused. In one transaction: a new secret
  is stored if `value` was given, a new `cred_…` row is inserted
  `state: "active"`, and the old row moves to its terminal state —
  `revoked` (+ `revoked_at`) when policy is `revoke`, otherwise
  `superseded` (+ `superseded_by: <new id>`, `superseded_at`). Emits
  `molecule.relay.credential_rotated` with
  `{ciId, oldCredentialId, newCredentialId, credentialId: <new>,
  endpointId, kind, state: <old terminal state>}` and returns the new
  credential's public JSON. No new permission: `relay:manage` covers it.
- `relay.device.revokeCredential` (`credentialId` alias `id`): terminal
  for the reference — jobs resolve to active credentials only (the
  secret itself is not deleted by this call, per the code comment).
  `relay.device.listCredentials` (`ciId`): bare array of public
  credential JSON, ordered by `created_at` (fields: id, ci_id,
  endpoint_id, secret_ref, kind, privilege, state, created_at,
  revoked_at, superseded_at, superseded_by — the public JSON builder
  `credential_public_json` was not fully traced, see Not documented).
- `relay.device.setPlatformFacts` / `getPlatformFacts`: manual facts
  write/read of `device_platform_facts`. Set params: `ciId`, `platform`
  (required), `platformVersion?`, `model?`, `serial?` (alias
  `serialFromDevice`), `source?` (default `"manual"`), `confidence?`
  (default `"unverified"`, must be one of `unverified | single-source |
  multi-source | verified`). Stored columns: `ci_id (PK), platform,
  platform_version, model, serial_from_device, source, collected_at,
  confidence, updated_by, updated_at`. Note: a manual edit after
  collection shows up in `compareBaseline` as drift — by design.

### A.16 `relay.device.compareBaseline` and `baseline_eligibility`

(`relay.rs:6353–6681`. There is **no stored baseline table** in Step 16/17;
the baseline is a prior eligible `inventory.collect` job.)

Request: `ciId` (required), `baselineId?` (a job id). Response:

```json
{"ciId": "<ci>", "baselineId": "<job id>", "eligible": true, "matches": true,
 "comparedAt": "<now>", "differences": [{"field": "<field>", "expected": "<baseline value>", "actual": "<stored value>"}]}
```

Compared fields, in order: `platform`, `platformVersion`, `model`,
`serial`. `expected` is the baseline job's facts value, `actual` is the
current `device_platform_facts` value (missing → `""`). `matches` is
true only when every compared field agrees. **Vendor-specific fields**
are compared in addition, and only when the baseline snapshot and the
current snapshot (the newest eligible `inventory.collect` job's stored
facts) share vendor, platform and `schema_version` — `deep_diff_vendor`
over `vendor_specific.<vendor>.<platform>`, with difference fields
prefixed `vendor_specific.<vendor>.<platform>.…`. When they do not
match, or there is no current snapshot at all, vendor-specific
comparison is skipped (never assumed) and the response carries
`"vendorSpecificCompared": false` with no vendor differences. The
response is:

```json
{"ciId": "<ci>", "baselineId": "<job id>", "eligible": true, "matches": true,
 "comparedAt": "<now>", "vendorSpecificCompared": true|false,
 "differences": [{"field": "<field>", "expected": "<baseline value>", "actual": "<stored value>"}]}
```

Eligibility (`baseline_eligibility`, fail-closed): the job must exist,
have `capability == "inventory.collect"` and `status == "closed"`; its
stored target entry for the CI must have `status == "completed"` with
empty `failureKind`/`failureCode`; the entry's facts must normalise to
a valid v1 three-layer object with non-empty `platform`, `model`,
`serial` (a legacy flat facts object normalises on ingest and on read,
so v19/v20 baselines stay eligible); and every evidence id in the entry
must resolve to a non-deleted `device_evidence` row whose file exists
on disk and whose hash matches its recorded sha256.
Any failure returns `(false, <reason>)`. Default lookup walks the CI's
closed `inventory.collect` jobs newest-first and takes the **first
eligible** one — a failed/incomplete inventory never qualifies and the
previous valid baseline is kept. An explicit ineligible `baselineId`
is refused with its reason; with no eligible job at all the call fails
`VALIDATION_FAILED` naming the latest job's ineligibility reason.
The pre-#13 behaviour — "this always fails for real-worker inventories,
because the stored facts are `null`" — is **fixed**: at this HEAD the
stored facts are the normalised three-layer object and real-worker
inventories are eligible (verified live in #13 and #17: eligible=true,
matches=true, vendorSpecificCompared=true).

---

## B. Inventory facts schemas

### B.1 The implemented three-layer facts shape (issue #13, commit `da99717`)

Produced by `build_inventory_facts` (`capabilities.py:764+`) and emitted
**top-level** on the per-target entry by `_finish_inventory`
(`capabilities.py:1010+`): `result["facts"] = facts`. The pre-#13
`details.facts`-only shape is **not** emitted by this worker (the
engine keeps a `details.facts` fallback for old workers only — see
§B.3). `FACTS_SCHEMA_VERSION = 1`;
`VENDOR_BY_PLATFORM = {"ios-xe": "cisco", "eos": "arista", "fortios": "fortinet"}`.
The producer runs three stages — **collection → parse → normalise** —
and the engine validates/normalises on ingest (`normalize_inventory_facts`,
`relay.rs:2864+`).

**Envelope.** Every facts object carries:

```json
{"schema_version": 1, "vendor": "<vendor>", "platform": "<platform>"}
```

`schema_version: 1` is the contract version. `vendor` / `platform`
identify the source platform.

**Layer 1 — `common`: normalised facts with genuinely cross-vendor
semantics.** A field the device did not report is **absent** (partial
collection), never invented and never forced into an artificial common
field:

| Key | How it is produced |
|---|---|
| `model` | `show version` Drones line / ntc `hardware`, then `show inventory` `Model Number:` / `PID:` (trailing comma stripped) |
| `serial_number` | `show version` `Processor board ID` / `Serial number:`, then overwritten by `show inventory` `SN:` when present |
| `os_version` | `show version`: IOS-XE `Cisco IOS XE Software, Version <v>` (fallback `Version <v>`, else ntc row `version`); EOS `Software image version: … <last token>` (regex only — the ntc `arista_eos` show-version template raises `TextFSMError` on the Drones first line and is never used for EOS version) |
| `hostname` | ntc show-version row only — absent on Drones output (partial collection, not invented) |
| `interfaces[]` | `{name, ip_address, status, protocol}` (snake_case) — ntc `show ip interface brief` rows when the library/template is present, else regex (EOS regex over `Interface IP Address Status Protocol MTU [Owner]`; MTU/Owner matched but **dropped**; `ipAddress` is the raw device token, `unassigned` or CIDR such as `10.0.0.1/24`) |
| `management_addresses` | derived from the interface brief: reported address tokens excluding `"unassigned"` and `"0.0.0.0"`, CIDR kept as reported, sorted, de-duplicated |
| `hardware_inventory[]` | `{name?, model?, serial_number?, hardware_revision?, description?}` from ntc inventory rows, falling back to one entry from the flat facts |
| `software_inventory[]` | `[{"name": <platform>, "version": <os_version>}]` when a version exists |

**Layer 2 — `vendor_specific`: nested by vendor, then platform.**
`{<vendor>: {<platform>: {show_version?: {…leftover parser fields},
show_inventory?: […]}}}` — e.g. `{"cisco": {"ios-xe": …}}`. This is the
authoritative notation decision (see Discrepancy D-9): the brief's
dotted `cisco.ios_xe` key is **not** used. Parser fields not consumed
into `common` are preserved verbatim here, not dropped. Namespace
isolation: a field under one vendor/platform namespace is never read
as if it belonged to another.

**Layer 3 — `source`: raw collected data retained, including
unrecognised fields.**

```json
{"collection_method": "ssh", "commands": ["show version", "show inventory", "show ip interface brief"],
 "raw_inventory": {"show_version": {"regex_facts": {...}, "ntc_rows": [...]},
                   "show_inventory": {"regex_facts": {...}, "ntc_rows": [...]},
                   "show_ip_interface_brief": "<interfaces>"}}
```

Raw command **text** stays in evidence, never in facts. The producer
is the same code for ios-xe and eos; fortios has its own producer
(§B.5).

**Engine validation / normalisation on ingest**
(`normalize_inventory_facts`, `relay.rs:2864+`):

- A v1 three-layer object is **validated as-is** and returned
  unchanged: identity gate `schema_version` 1 + non-empty `vendor` +
  `platform` + `common.model` + `common.serial_number`. Anything
  failing the gate is refused (`None` → `FACTS_NOT_COLLECTED` /
  `FACTS_INVALID`, with `describe_facts_defect` naming the missing
  field in the old vocabulary).
- A **legacy flat object** (top-level or under `details.facts`) is
  normalised into the three-layer shape: vendor derived from platform
  (`ios-xe`→`cisco`, `eos`→`arista`, else the platform string itself);
  `model` + `serial_number` required (flat `serial`); version from
  `platformVersion` or `version`; interfaces normalised to snake_case;
  `management_addresses` derived excluding `"unassigned"`. A flat
  object without model+serial is refused. No stored rows are rewritten
  — normalisation happens on ingest and on read, so v19/v20 baselines
  stay eligible.

**Not in the facts object:** `platformVersion` (the worker emits
`os_version`; the engine reads `os_version` — the old `platformVersion`
name survives only in the legacy-flat normaliser and in the fake
worker), `hostname` is present only when the ntc row reports it,
`interfaces` entries carry no MTU, no owner, no MAC, no up/down counts
(the summary string `"<n> interfaces up, <m> down[; version <v>][; serial
present]"` carries the counts, not the facts). Which parser produced a
value is not recorded as a field; it is recoverable from `source`.
Unparsed/raw output is evidence only (`show_version.txt` etc., kind
`output`).

Parser precedence: regex first for `version`/`serial`/`model` (the
deterministic source), ntc-templates fills gaps (`model` from
`hardware`, `version`, `serial` — the ntc row's `serial` may be a
one-element list, unwrapped to its first element). `_try_ntc_parse`
imports `ntc_templates.parse.parse_output`; a missing library or
missing template or parse error returns `None` and the caller falls
back to regex silently.

**`precheck.run` reachability facts.** The only other place facts are
produced: in `_run_precheck`, a `reachability` check's record carries
`auth: true` (the driver was built, i.e. connect + auth succeeded) and
`facts: parse_show_version(raw, device_type)` — the same flat
`{version?, serial?, model?}` dict, **without** `platform` and without
`interfaces`. It appears only on reachability records (and on
`collection_failed` reachability records only `auth: true`, no facts).

**Fake worker facts (for contrast — test double, not a device).**
`rust/tests/fake_relay_worker.py:908`, `FAKE_WORKER_FACTS_SHAPE` modes:
`three-layer` (default), `details-only`, `none`, `malformed`. The
three-layer mode emits the same shape as the real worker; the other
modes exist to exercise the engine's fallback and fail-closed paths
(the details-only mode feeds the legacy fallback; none/malformed
exercise `FACTS_NOT_COLLECTED` / `FACTS_INVALID`).

**Stored facts (engine).** `device_platform_facts` (see §A.15):
`platform`, `platform_version` (from the normalised `common.os_version`
— previously from `facts.platformVersion`, which was always `NULL` for
real-worker jobs before #13), `model`, `serial_from_device`,
`source` (`"inventory.collect"` for job-written rows, `"manual"` for
`setPlatformFacts`), `collected_at`, `confidence` (`"single-source"`
for job-written rows).

### B.2 What the parsers consume (commands → facts)

| Command | IOS-XE facts | EOS facts | FortiOS facts |
|---|---|---|---|
| `show version` / `get system status` | `os_version`, `serial_number` (board ID), `model` (Drones line / ntc `hardware`) | `os_version`, `serial_number`, `model` (regex only) | `os_version` (remainder after the first token), `serial_number` (`Serial-Number:` only), `model` (first token) |
| `show inventory` / `get system interface` | `serial_number` (`SN:`), `model` (`Model Number:` / `PID:`) | same vendor-neutral regexes | `interfaces[]` (name, IP, status; `protocol` is `""` — no protocol concept) |
| `show ip interface brief` | `interfaces[]` | `interfaces[]` | — (no such command) |

All three commands run for every `inventory.collect` on ios-xe/eos
(`COMMANDS`, §A.3); fortios runs its two commands. There is no
per-command failure handling inside `_finish_inventory`: if a command's
output is missing, the parsers run on `""` and produce whatever they
can (possibly nothing); the job still completes — but a facts object
without identity is then refused by the engine's normaliser (§B.1),
so the job completes with no usable facts rather than with invented
ones. (Contrast the Drones truth recorded in the fake worker: real
Drones routers reject `show inventory` with `COMMAND_REJECTED` — at
HEAD the real worker would fail the whole `inventory.collect` on that
rejection, because `run_capability` raises on any command failure
before reaching `_finish_inventory`. Whether that is the intended
behaviour is not stated in the code — see Not documented.)

### B.3 The three-layer contract — IMPLEMENTED at this HEAD (issue #13)

This section is the contract **specified for issue #13** and now
**implemented** at this HEAD (commit `da99717`; the Relay Design doc
§4.4 carries the exact per-target `facts` wire shape). The wire shape
is §B.1; this section records the contract requirements and where the
implementation stands against each.

**Envelope.** Every facts object carries:

```json
{"schema_version": 1, "vendor": "<vendor>", "platform": "<platform>"}
```

`schema_version: 1` is the contract version. `vendor` / `platform`
identify the source platform.

**Layer 1 — `common`: normalized facts with genuinely cross-vendor
semantics.** Fields: identity, hostname, vendor, platform, OS version,
serial, model, interfaces + state, management addresses, HW/SW
inventory. A field the device did not report is **absent** (partial
collection), never invented and never forced into an artificial common
field. Exact wire keys are §B.1 (`serial_number`, `os_version`,
snake_case interfaces).

**Layer 2 — `vendor_specific`: namespaced by vendor+platform.**
Namespaces: `cisco` / `ios-xe`, `arista` / `eos`, `fortinet` /
`fortios` (nested `{vendor: {platform: …}}` — the authoritative
notation, see D-9; the brief's dotted `cisco.ios_xe` key is **not**
used). Future namespaces (`juniper.junos`, `nokia.srlinux`) follow the
same nesting. Vendor-only fields live here, never forced into
artificial common fields. Namespace isolation: a field under one
vendor/platform namespace is never read as if it belonged to another.

**Layer 3 — `source`: raw collected data retained, including
unrecognized fields.** The original collected data is kept (per-command
parser outputs), so nothing is lost when new platforms or parser
capabilities arrive. Raw command **text** stays in evidence, never in
facts (see D-9 on the exact boundary).

**Requirements (implemented status):**

1. **Extensible schema** — implemented: new platforms / fields are
   added under new `vendor_specific` namespaces without reshaping the
   contract (fortios added in #17 this way).
2. **Namespace isolation** — implemented (§B.1).
3. **Versioning + migration/compat for old stored facts** —
   implemented: stored facts carry `schema_version`; old stored facts
   are handled by **compatibility on ingest and on read**
   (`normalize_inventory_facts`), not by silently reinterpreting them
   and not by rewriting stored rows — the flat shape normalises, a
   `facts: null` row stays ineligible.
4. **Unknown-field preservation** — implemented: parser fields not
   consumed into `common` are preserved verbatim under
   `vendor_specific`, not dropped.
5. **Parser independence** — implemented: collection, parsing, and
   normalisation are separate stages (collect outputs → parse per
   command → normalise into `common` → namespace leftovers → retain
   `source`).
6. **Baseline compat** — implemented: `compareBaseline` compares
   `common` where semantics match; `vendor_specific` is compared only
   when vendor/platform/schema are compatible (§A.16).
7. **Evidence traceability / provenance** — implemented: a facts object
   is traceable to the collection that produced it via `source`
   (commands, method) and the evidence holding the raw output
   (evidence ids on the target entry).
8. **Partial-collection states** — **partially implemented**: a field
   the device did not report is absent (partial collection, never
   invented), and the fortios VDOM case is stated explicitly
   (`details.per_vdom_collection: "unsupported"`); but there is no
   per-field `missing` / `unsupported` / `failed` / `collected` state
   vocabulary — absence is the only signal. Carried forward as an open
   refinement (see Discrepancies, D-9 note).

**Guardrails (implemented, binding):**

- The **producer + persistence** were fixed first; the consumer was
  not weakened (the engine's `details.facts` fallback exists for old
  workers, but the new worker never emits it).
- `compareBaseline` **never accepts null/missing facts** — incomplete
  collection, parse failure, or absent facts → the baseline is
  unevaluated/ineligible, never a valid baseline.
- **Incomplete/failed collection never replaces the last known-good
  baseline** (the eligibility walk in §A.16 keeps the previous valid
  baseline; a completed collection never stores null facts, and an
  incomplete/failed collection never replaces the last known-good
  `device_platform_facts`).
- **Fail closed** throughout: a facts object without identity is
  refused; an unparseable or incomplete result is an ineligible
  baseline, not a match.

### B.4 As implemented — differences from the working-tree draft

The #13 fix was committed as `da99717`. The implementation matches
the working-tree draft described in the first draft of this file in
all key choices (`common` keys `serial_number` / `os_version`,
snake_case interfaces, `management_addresses` derivation,
`hardware_inventory` / `software_inventory` shapes, `hostname` from
the ntc row only, nested `vendor_specific`, `source` shape) — with
two differences:

1. **The worker does NOT emit `details.facts`.** The draft kept
   `result["details"]["facts"] == facts` so existing `details.facts`
   readers would not break. The committed implementation emits facts
   **top-level only** (`result["facts"] = facts`, with an explicit
   code comment: "The pre-fix shape (details.facts) is NOT emitted —
   the engine's details fallback exists for old workers, not for this
   one"). The engine's `details.facts` fallback therefore only ever
   fires for a worker older than #13. The draft's test asserting
   `details.facts` equality was not carried into the committed tests
   (the committed tests are T1–T6, cargo 317/0 at the #13 commit).
2. **FortiOS was added as a third producer** in #17
   (`_build_inventory_facts_fortios`, §B.5) — the draft covered only
   ios-xe/eos.

The Step 15 design-doc note now reads (committed): per-target facts
**must** be top-level for `inventory.collect`; `details.facts` is
tolerated as a fallback only. The fake worker's modes are now four
(`three-layer` default, `details-only`, `none`, `malformed` — §B.1),
not just `details-only`.

### B.5 FortiOS facts (`_build_inventory_facts_fortios`, `capabilities.py:889+`)

The fortios producer builds the same three-layer envelope
(`vendor: "fortinet"`, `platform: "fortios"`, `schema_version: 1`) from
different commands:

- **Identity** comes from `get system status` only: `model` is the
  **first token** of the status output, `os_version` is the remainder,
  `serial_number` comes from the `Serial-Number:` line only. There is
  no `show inventory` and no ntc-templates parsing for fortios
  (`ntc_rows: null` in `source`).
- **Interfaces** come from `get system interface`:
  `common.interfaces[]` entries carry `{name, ip_address, status,
  protocol}` with `protocol` always `""` (FortiOS has no protocol
  concept for an interface). `role`, `mode`, `type`, `mtu`, `speed`,
  `allowaccess` live in `vendor_specific.fortinet.fortios`, not in
  `common`.
- **`source.vdom_scope`** records `root/global-only` on every
  collection (fortios v0 is root/global VDOM only, plan §3.3). If the
  device reports VDOM configuration ENABLED, the global-context
  collection still completes but the limitation is stated on the result
  (`details.per_vdom_collection: "unsupported"`); per-VDOM collection
  is not-supported in v0.
- **No startup-config evidence**: the `startupSha256` detail stays
  `null` for fortios (there is no `show startup-config`); the running
  config is `show full-configuration`.

---

## C. Checks / TextFSM (Step 17)

### C.1 Method inventory — 19 `checks.*` / `textfsm.*` methods

Dispatched in `rust/src/checks.rs:5174–5199` (`pub fn dispatch`).
Permissions (`checks.rs:83–85`; migration v19 grants): Admin holds
`checks:read`, `checks:manage`, `checks:publish`; Operator holds
`checks:read`, `checks:manage`; Read-Only holds `checks:read`; Approver
holds none. (OPEN-C-4 questions the Operator `checks:manage` grant —
see §C.6.)

| Group | Methods |
|---|---|
| Packs | `checks.pack.create`, `checks.pack.get`, `checks.pack.list`, `checks.pack.update`, `checks.pack.publish`, `checks.pack.retire`, `checks.pack.test` |
| Runs | `checks.precheck.run`, `checks.run.get`, `checks.run.list` |
| Templates | `textfsm.template.create`, `textfsm.template.get`, `textfsm.template.list`, `textfsm.template.update`, `textfsm.template.publish`, `textfsm.template.retire`, `textfsm.template.validate`, `textfsm.template.testParse`, `textfsm.coverage` |

Response-shape contract (fixed by the Checks UI contract, 2026-12-03,
`checks.rs` header): the three list methods return **bare arrays**;
`checks.pack.get` embeds the current version object inline (plus
`versions[]`); `textfsm.template.get` returns the current version's
`body` plus `values`; `checks.precheck.run` returns exactly
`{runId, verdict, results: [{checkName, status, reason?, expected,
observed, evidenceIds}]}`; `textfsm.coverage` returns
`{platform, commands: [{command, device/group/global/builtin:
{templateId?, name?, version?}, hasTemplate, checks: [{packId,
packName?, checkName}]}]}`.

### C.2 Check pack schema (versioned packs)

Tables (migration v19): `check_packs`, `check_pack_versions`,
`check_runs`, `check_results`, `check_snapshots`, `textfsm_templates`,
`textfsm_template_versions`, `check_command_allowlist`; plus
`itsm_changes` columns `check_pack_id`, `check_pack_version`,
`check_parameters_json` (default `{}`), `check_baseline_snapshot_id`,
`check_pre_verdict`, `check_pre_run_id`.

**Pack** (`check_packs`): `{id, name, change_type, platform,
current_version (int, starts 1, incremented on every publish),
created_by, created_at}`, `UNIQUE (name, platform)`. Status lives on
the **version**, not the pack: `draft | published | retired`
(design §2.1). A published version is immutable — checks, parameters
and expectations can never be edited in place; a new version is a new
row and the old version stays addressable forever (already-approved
changes run the version they were approved with).

**Pack version** (`check_pack_versions`): `{id, pack_id, version,
parameters_json, pre_json, post_json, source_yaml, created_by,
created_at, status (default "draft")}`, `UNIQUE (pack_id, version)`.
`parameters_json` is a list of parameter declarations
`{name, type, required}`; parameter types named in the design doc are
`ip | number | cidr | string | enum | boolean` (the engine's
`validate_parameters` was not exhaustively traced in this pass — the
exact accepted type set and `enum` value handling are in Not
documented). `pre_json` / `post_json` are ordered lists of check specs.
`source_yaml` is the pack's source text (the seeded pack stores its
full YAML there).

**Check spec** (one element of `pre`/`post`): `{name, description?,
collect, parse?, assert, on_fail, on_missing?, wait_up_to?,
timeout?}`. Rules from the design doc (§2.1) as implemented in
`validate_pack_version` / `validate_assert` (`checks.rs:1478–1719`):
`name` matches `[a-z][a-z0-9_]{1,63}`; `collect` must be one of the
supported collects (below); `parse` is `raw` | `textfsm:<name>` | a bare
template name | absent; `assert` is one assertion (string DSL or JSON
test object, §C.4); `on_fail` is `block | warn | halt` and is **never
implicit** — a pack declaring no `on_fail` on a check is invalid at
publish; `on_missing` defaults to following `on_fail`, and
`on_missing: skip` is allowed only for informational (`warn`) checks —
a `block` check with `on_missing: skip` is a publish-time validation
error; `wait_up_to` is soak-only (timing open, OPEN-C-2); `timeout`
is a per-check wall-clock (no values proposed, OPEN-C-8).

**Severity** (`on_fail`, §2.3): `block` — failure (or unevaluated,
§C.5) fails the phase; pre-check `block` stops the apply; no override
except a fresh approval. `warn` — recorded, never blocks. `halt` —
post-checks only; a failure halts the change in `verification failed`
(§5, Step 18 — not built in Step 17). Defaults per the design doc:
pre-checks default `block`, post-checks default `halt`, purely
informational checks may be `warn` — but the engine refuses a missing
`on_fail` at publish, so the defaults are doc-level, not code defaults
(see D-7).

**Supported `collect` values** (`SUPPORTED_COLLECTS`,
`checks.rs:106–111`): `config.running`, `reachability`, `inventory`,
`config.backup`. `interface.status` is **not** supported — it has no
worker implementation and is refused at publish (design §2.4 lists it
as provided by Step 16 — D-8). Command mapping
(`commands_for_collect`, `checks.rs:1409–1419`; worker
`_precheck_commands_for_collect`): `config.running` →
`["show running-config"]`; `config.backup` →
`["show running-config"]`; `inventory` → `["show version",
"show inventory", "show ip interface brief"]`; `reachability` → `[]`
(no command — the driver being built *is* the probe; the worker runs
`show version` as the probe command per the worker comment, while the
engine's `commands_for_collect` returns `[]` for reachability — the
two sides describe the same probe differently, see D-10).

**Check-command allowlist** (`check_command_allowlist`, v19 seeds,
both platforms): `show version`, `show inventory`,
`show ip interface brief`, `show running-config`,
`show startup-config` — 5 commands × 2 platforms = 10 rows.

### C.3 `checks.precheck.run` — request, Relay dispatch, response

**Request** (`precheck_run`, `checks.rs:4155+`; requires
`checks:manage`): `packId` (required), `packVersion?` (defaults to the
pack's `current_version`), `targetCiId` and/or `targetCiIds[]`
(required, 1–20 targets — `run_pack_phase` refuses 0 or > 20),
`parameters?` (default `{}`), `changeId?` (a run against a change
re-runs and updates the change's `check_pre_verdict` /
`check_pre_run_id`). The pack version must be `published`;
a draft is refused ("use `checks.pack.test` for drafts").
Each target must have a recorded platform
(`device_platform_facts` — "inventory.collect has never run for it"
otherwise) and that platform must equal the pack's platform.

**Engine → Relay** (`run_pack_phase`, `checks.rs:3111+`): the phase's
checks are taken from the version (`pre` for phase `pre`/`test`,
`post` for `post`); parameters are validated and substituted by the
engine (`{{ name }}` simple references only — anything else is a
publish-time validation error; no Jinja2). Per-target specs are built
(`build_run_specs`) and templates resolved per target
(`templates_envelope_for_target`); targets are grouped by their
resolved `templates[]` payload and **one Relay job is dispatched per
distinct payload** via `submit_job_inner` with
`capability: "precheck.run"`, `stepRef: <phase>`,
`planRef: <pack version id>`, and a `precheck` payload
`{checks: [{name, collect, assert (substituted), on_fail, on_missing,
parse?}], templates: [...], parameters: {}}`. The Relay envelope
carries `planRef` = the pack version id (non-null) and `stepRef` = the
phase (`pre` / `post` / `test`); the job-message top level carries
`checks[]` and `templates[]` (one entry per distinct (command, parse
name) needing a parse: `{command, templateId (= the parse NAME — the
worker matches (command, templateId == parse name)), templateVersion,
templateSha256, body, sensitive}`) and `parameters: {}` (accepted,
unused). The worker rejects a null `planRef` with `plan-required`
(§A.6 check 6).

**Worker side** (`capabilities._run_precheck`, `envelope.
validate_job_message`): each distinct command is run once and shared
across checks. A rejected read command (`% Invalid input`) is a
per-record `collection_failed` — the **job stays completed**
(evaluation is engine-side). A connect/auth/transport failure fails
the job with the mapped kind. A template hash mismatch raises
`TemplateHashMismatch` and refuses the **whole job** fail-closed
(`protocol-response / TEMPLATE_HASH_MISMATCH`, no partial collections).
No evidence files are written: the collections *are* the result.

Per-(check, command) collection record (`_precheck_record`):

```json
{"checkName": "<name>", "command": "<command>", "status": "collected | collection_failed | no_template | parse_failed | parser_runtime_missing",
 "rawSha256": "<sha256 of raw output, always>",
 "rawText": "<raw output — OMITTED (key absent) when the command is sensitive>",
 "rows": [ {"<VALUE>": "<string>", "...": "..."} ],
 "templateId": "<parse name>", "templateVersion": "<v>", "templateSha256": "<hex>",
 "errorKind": "<mapped kind>", "errorCode": "<worker code>",
 "auth": true, "facts": {"<flat show-version facts — reachability only>"}}
```

`status` values: `collected`, `collection_failed` (unknown `collect`
→ `errorKind: "protocol-response"`, `errorCode: "unknown-collect"`;
rejected command → `errorKind`/`errorCode` from the mapped failure),
`no_template` (no template entry for (command, parse name)),
`parse_failed` (`errorCode: "parse-failed"`), `parser_runtime_missing`
(`errorKind: "protocol-response"`, `errorCode:
"parser-runtime-not-installed"` — the `textfsm` library is not
importable in the worker). `rows` are present only when parsed
(values always strings; an unmatched Value yields `""`).
`rawText` is omitted — never an empty string — when the command is
sensitive: `show running-config` always, or any template entry with
`sensitive: true` (`_is_sensitive_command`). `auth`/`facts` appear
only on reachability records. `parse` spelling: `textfsm:<name>` or a
bare template name — both accepted (the worker strips a `textfsm:`
prefix); `parse: "raw"` (or absent/empty) means no parse. The
per-target `details` for `precheck.run` is
`{collections: [...], checkCount: <n>, statusCounts: {<status>: <n>}}`
and the summary is
`"precheck: <n> checks, <m> collection records (<status>=<n>, …)"`.

**Engine evaluation** (`evaluate_check_on_records`,
`evaluate_check`, `checks.rs:2192–2400, 3549–3675`): records are
grouped per check across targets; a failed record on the parse-target
command dominates; otherwise the check is judged by the collected
records. A check passes only if it passes on **all** targets, fails if
it fails on any, and is unevaluated if unevaluated on any (and not
failed). Line matchers judge the joined `rawText` of collected
records; row assertions judge the parse-target record's rows (falling
back to any collected record's rows). Raw text withheld by policy
(sensitive command) is distinguished from empty output: a collected
record for a non-sensitive command always carries `rawText`, so its
absence means withheld.

**Response** (`precheck_run` returns exactly):

```json
{"runId": "<chk_run_…>", "verdict": "pass | fail | unevaluated",
 "results": [{"checkName": "<name>", "status": "pass | fail | skip | unevaluated",
              "reason": "<unevaluated reason — when unevaluated>",
              "expected": "<assert>", "observed": "<observed value>", "evidenceIds": ["<ev id>", "..."]}]}
```

Run verdict follows severity (§3.4 as amended 2026-12-03): a `fail`
from a `block`/`halt` check makes the verdict `fail`; a `fail` from a
`warn` check does not fail the run; an `unevaluated` from a
`block`/`halt` check makes the verdict `unevaluated`; an `unevaluated`
from a `warn` check only warns (the seeded pack's `warn`
`encryption-service-on` line matcher is unevaluated `no_raw_text` by
design and the pack still passes). A check with no records at all and
`on_missing: skip` is `skip`, not unevaluated. On dispatch failure the
run row is marked `state: "failed", verdict: "unevaluated"` and a
template-hash-mismatch additionally emits
`molecule.textfsm.hash_mismatch`. A passing run sets the change's
`execution_state` to `precheck-passed`; otherwise `precheck-failed`
(`failure_kind: "pre-check"`); the execution gate refuses
`precheck-failed`. Snapshots are stored per collected record
(`check_snapshots`: `{id, run_id, device, command, template_id,
template_version, template_sha256, raw_sha256, raw_text (null for
sensitive commands), rows_json, captured_at}`); non-sensitive
snapshots are also stored as content-addressed evidence
(`store_check_evidence`, kind `check_output`, record type
`check_snapshot`). `checks.run.get` returns `{id, runId, changeId,
packId, packVersion, phase, state, verdict, startedAt, finishedAt,
results[]}`; `check_runs.state` values observed: `running`,
`completed`, `failed`; `check_results.status` is constrained by the
table to `pass | fail | skip | unevaluated`.

**`checks.pack.test`**: runs the **pre** phase as a trial against a lab
CI (draft packs allowed — the counterpart of `precheck.run`'s
published-only rule). Its exact request/response shape was not traced
in this pass (see Not documented).

### C.4 Assert language

**String asserts** (`parse_string_assert`, `evaluate_string_assert`):
fact assertions over parsed rows — `no record.type in [0]`,
`every record.type in [6, 9]`, `record[username == "{{ username }}"].type
== 9`, `auth == true` (reachability) — and line matchers over raw text
— `no line matches "…"`, `line "…" present`, `line "…" absent`,
`count(lines matching "…") …`. A row assertion requires a parse
template (`parse: "raw"` + row assertion is a publish-time error).
`{{ name }}` parameter references are substituted by the engine before
dispatch.

**Object asserts** (`validate_assert` / `evaluate_object_assert`):
`{"test": <test>, "where"?, "expect"?, "op"?, "value"?, "min"?, "max"?}`
with single-snapshot tests `row_exists | no_rows | all_rows | count |
field_range`. Compare tests `no_rows_removed | no_rows_added |
unchanged | delta` are **Step 18 (`verify.run`)** and are refused at
publish in Step 17, not silently built. Operators:
`equals, not_equals, contains, not_contains, matches, in, not_in, gt,
gte, lt, lte, exists, empty`. `where` filters are field → regex. Values
compare as typed values where the parser provides types, otherwise as
strings; a type mismatch is a check failure, not a silent coercion.
Evaluation is deterministic and pure: same snapshot + same pack version
= same verdict; evaluation never touches a device and never reads the
clock except for the declared `wait_up_to` (soak).

**Unevaluated reasons** (§3.4 as amended): `no_template`,
`parse_failed`, `collection_failed`, `template_hash_mismatch`,
`no_raw_text` (a line matcher whose raw text was withheld by policy
because its command is sensitive — replaces the misleading
`collection_failed` for that case; `collection_failed` stays for a line
matcher with no raw text for any other cause). `unevaluated` is never a
pass; it follows the check's severity by default (block blocks, warn
warns, halt halts), unless `on_missing: skip` was declared (warn
checks only).

**Publish-time guardrail (Step 17 amendment, 2026-12-03):** a pack is
**refused** at publish when a `block`/`halt` check uses a line matcher
over a sensitive command (`show running-config` / `show startup-config`,
or any command the pack marks `sensitive: true`) — it could never be
judged. `warn` line matchers over sensitive commands are allowed and
come back unevaluated (`no_raw_text`) by design.

### C.5 Template schema (TextFSM)

Tables: `textfsm_templates` `{id, name, platform, command, scope,
scope_id, current_version, created_by, created_at}`,
`UNIQUE (platform, name, scope, scope_id)`; `textfsm_template_versions`
`{id, template_id, version, platform, command, scope, scope_id, body,
body_sha256, source, base_builtin_version?, stale_flag (0/1), status
(default "draft"), created_by, created_at}`, `UNIQUE (template_id,
version)`, plus a partial unique index enforcing **one published winner**
per `(platform, command, scope, scope_id)`. Scopes in resolution order
(`SCOPES`): `device`, `group`, `global`, `builtin`. Template Value-name
denylist (§7.4 rule 1, case-insensitive): `password, passwd, secret,
key, community, hash, token, credential, private` — a template may not
capture a secret value as a Value (the `passwords` template captures
only `USERNAME` + `TYPE`; the secret value is matched `\S+` but never
stored).

Worker-side parsing (`textfsm_parse.py`): the template body's SHA-256
is verified against the envelope hash **before** parsing; a mismatch
(including a missing expected hash) raises `TemplateHashMismatch` and
refuses the job fail-closed (`TEMPLATE_HASH_MISMATCH`,
`protocol-response`). Compiled templates are cached by the triple
`(template_id, template_version, template_sha256)` — never by name
alone — and `Reset()` is called before each `ParseText` (a cached FSM
otherwise accumulates rows across calls). If `textfsm` is not
importable, parsing reports `parser-runtime-not-installed` instead of
crashing. `parse_with_template` returns `{headers: [...], rows:
[{col: str, ...}]}`. `ntc-templates` is **not** used here: this module
parses with the engine-resolved template body only.
Engine-side `textfsm.template.testParse` parses with a small built-in
TextFSM-subset interpreter (`textfsm_mini` in `checks.rs`) — the Rust
engine never shells out to Python and never links real TextFSM. It
supports the constructs the seeded templates use (Value options
`List`/`Filldown`/`Required`, states, `-> Record/Continue/Clear/
Clearall/Error`/state transitions, `$$` end-of-line); a template using
a construct outside the subset returns `ok: false` naming the
construct — never wrong rows. The mini subset was checked against real
TextFSM 2.1.1 on 2026-12-03 over the seeded templates using 11 sample
outputs: 11/11 agree (8 byte-identical, 3 both raise the template's
`Error` on the same input line).

**Seeded built-in templates (migration v19 + v21, all `scope: "builtin"`,
`scope_id: "builtin"`, version 1, `status: "published"`) — 9 templates:**

| Template id | Name | Platform | Command | Values captured | body_sha256 (first 12) | Source |
|---|---|---|---|---|---|---|
| `tmpl_builtin_ios-xe_show_version` | `show_version` | ios-xe | `show version` | `SOFTWARE_IMAGE, VERSION, RELEASE, ROMMON, HOSTNAME, UPTIME, UPTIME_YEARS, UPTIME_WEEKS, UPTIME_DAYS, UPTIME_HOURS, UPTIME_MINUTES, RELOAD_REASON, RUNNING_IMAGE, List HARDWARE, List SERIAL, CONFIG_REGISTER, List MAC_ADDRESS, RESTARTED` | `00ec4a1fabf7` | ntc-templates 9.4.1 `cisco_ios` template, used for ios-xe per design §7.3 fallback (no `cisco_xe` templates ship in 9.4.1), Apache-2.0 |
| `tmpl_builtin_ios-xe_show_inventory` | `show_inventory` | ios-xe | `show inventory` | `NAME, DESCR, PID, VID, SN` | `d70fbf328a9e` | ntc-templates 9.4.1 `cisco_ios`, Apache-2.0 |
| `tmpl_builtin_ios-xe_show_ip_interface_brief` | `show_ip_interface_brief` | ios-xe | `show ip interface brief` | `INTERFACE, IP_ADDRESS, STATUS, PROTO` | `3b3d244b3cec` | ntc-templates 9.4.1 `cisco_ios`, Apache-2.0 |
| `tmpl_builtin_eos_show_version` | `show_version` | eos | `show version` | `MODEL, HW_VERSION, SERIAL_NUMBER, SYS_MAC, IMAGE, TOTAL_MEMORY, FREE_MEMORY, UPTIME` | `aad80957daf1` | ntc-templates 9.4.1 `arista_eos`, Apache-2.0 |
| `tmpl_builtin_eos_show_inventory` | `show_inventory` | eos | `show inventory` | `PORT, PID, SN, DESCR, VID` | `b9da4da6ebb3` | ntc-templates 9.4.1 `arista_eos`, Apache-2.0 |
| `tmpl_builtin_eos_show_ip_interface_brief` | `show_ip_interface_brief` | eos | `show ip interface brief` | `INTERFACE, IP_ADDRESS, STATUS, PROTOCOL, MTU` | `03d47590c835` | ntc-templates 9.4.1 `arista_eos`, Apache-2.0 |
| `tmpl_builtin_ios-xe_passwords` | `passwords` | ios-xe | `show running-config` | `USERNAME, TYPE` | `e13cdd34956b` | Molecule-written (Checks Design Appendix A), Apache-2.0 |
| `tmpl_builtin_fortios_get_system_status` | `get_system_status` | fortios | `get system status` | `MODEL, VERSION, SERIAL, HOSTNAME, OPERATION_MODE, VIRTUAL_DOMAIN, HA_MODE, HA_ROLE, RELEASE_VERSION, BIOS_VERSION, FIPS_CC_MODE` | `7f95f2fe1720` | Molecule-written for FortiOS 7.4 output, verified against Drones DRN-FGT v7.4.1,build2463 (emulator only); not ntc-templates |
| `tmpl_builtin_fortios_get_system_interface` | `get_system_interface` | fortios | `get system interface` | `NAME, MODE, IP_ADDRESS, NETMASK, STATUS, TYPE, MTU, SPEED, ALLOWACCESS, ROLE` | `c653a6f13144` | Molecule-written for FortiOS 7.4 output, verified against Drones DRN-FGT v7.4.1,build2463 (emulator only); not ntc-templates |

The `passwords` template body (verbatim, `textfsm_parse.py`
`BUILTIN_PASSWORDS_TEMPLATE` and the v19 seed):

```text
Value USERNAME (\S+)
Value TYPE ([0-9])

Start
  ^username ${USERNAME} (privilege \d+ )?(secret|password) ${TYPE} \S+ -> Record
  ^enable secret ${TYPE} \S+ -> Record
  ^\s+password ${TYPE} \S+ -> Record
```

The third rule captures bare `password <TYPE> <value>` lines indented
under `line vty` sections (`USERNAME` is empty on those rows); the
first rule's optional `(privilege \d+ )?` segment was added because the
real Cisco form `username <name> privilege <level> secret <type>
<hash>` (which Drones emits) did not match the Appendix A rule. Type 5
is banned by the pack (OPEN-C-7 undecided); the template itself is
type-agnostic.

**Seeded pack (v19, 1 pack, version 1, `published`):**
`pack_password-encryption` (`packver_password-encryption_v1`),
name `password-encryption`, `change_type: "password-change"`,
platform `ios-xe`. Parameters: `[{name: "username", type: "string",
required: false}]`. Pre checks (4): `no-plaintext-passwords`
(`collect: config.running, parse: passwords, assert: "no record.type
in [0]", on_fail: block`), `no-weak-type7` (`… "no record.type in [7]",
block`), `all-secrets-type-6-or-9` (`… "every record.type in [6, 9]",
block`), `encryption-service-on` (`collect: config.running, assert:
line "service password-encryption" present, on_fail: warn` — a line
matcher, unevaluated `no_raw_text` by design). Post checks (3):
`changed-password-is-type-9` (`parse: passwords, assert:
record[username == "{{ username }}"].type == 9, on_fail: halt`),
`still-no-plaintext` (`"no record.type in [0]", halt`),
`login-still-works` (`collect: reachability, assert: auth == true,
on_fail: halt`). Note the pack's `no-weak` check as seeded bans type 5
(the design doc writes the ban as type 5 in the doc text while the
seeded assert bans type 7 — the type-5 ban is provisional pending
OPEN-C-7; see D-11).

**Seeded pack (v21, 2nd pack, version 1, `published`):**
`pack_fortios-device-health` (`packver_fortios-device-health_v1`),
name `fortios-device-health`, `change_type: "device-health"`,
platform `fortios`. Parameters: none (`[]`). Pre checks (5):
`login-works` (`collect: reachability, assert: auth == true, on_fail:
block`), `identity-present` (`collect: inventory, parse:
get_system_status, assert: all_rows serial exists, on_fail: block`),
`operation-mode-known` (`collect: inventory, parse: get_system_status,
assert: every record.operation_mode in ["NAT", "Transparent"], on_fail:
block`), `ha-mode-known` (`collect: inventory, parse: get_system_status,
assert: every record.ha_mode in ["standalone", "a-p", "a-a"], on_fail:
block`), `interfaces-up` (`collect: inventory, parse:
get_system_interface, assert: count where status matches ^up$ >= 1,
on_fail: block`). Post checks (2): `login-still-works` (`collect:
reachability, assert: auth == true, on_fail: halt`),
`identity-still-present` (`collect: inventory, parse: get_system_status,
assert: all_rows serial exists, on_fail: halt`). Like the ios-xe pack,
it is a device-health pack (no config change), so its pre/post checks
are the same shape — reachability + identity + platform state.

**Events** (v19 registers 16: `molecule.checks.*` 10 —
`pack_created, pack_published, pack_retired, run_started,
run_completed, run_blocked, verification_failed, check_unevaluated,
rollback_offered, rollback_executed` — and `molecule.textfsm.*` 6 —
`template_created, template_published, template_overridden,
template_stale_flagged, parse_failed, hash_mismatch`). Step 18 events
(`verification_failed`, `rollback_offered`, `rollback_executed`) are
registered but **not emitted** in Step 17 (`verify.run` / rollback do
not exist yet). Search mappings (v19): `check_pack` indexes name /
description only (never `parameters_json`, `pre_json`, `post_json`,
`source_yaml`); `check_run` indexes check name / verdict only (never
`expected_json`, `observed_json`, `evidence_ids_json`);
`textfsm_template` indexes name only (never `body`).

### C.6 Design decisions still open (OPEN-C-1 – OPEN-C-8)

From the Step 17 design doc §15, verbatim in substance — **none decided**,
do not guess:

| ID | Question | Options on the table |
|---|---|---|
| OPEN-C-1 | Fail-closed on pre-checks vs a warn-only mode for low-risk changes | Fail-closed always (this doc's default) vs a per-change-type warn-only mode for low-risk changes |
| OPEN-C-2 | Soak timing | Fixed 5 minutes vs per-template `wait_up_to` |
| OPEN-C-3 | Test-before-publish | Mandatory before publish vs strongly recommended (§8.3's recommendation — mandatory for `block`/`halt`, recommended for `warn` — is the doc's suggestion, not a decision) |
| OPEN-C-4 | Who can author packs | Admin only vs Operator with template permission (the §10 table and the v19 grants assume the Operator grant) |
| OPEN-C-5 | Device-level overrides self-published vs global overrides needing Admin approval | Self-publish at device scope; Admin approval at global scope (this doc's recommendation) vs approval at every scope |
| OPEN-C-6 | Parse failure on a pre-check | Block vs warn |
| OPEN-C-7 | Type 5 (MD5) in the password banned list | Banned with 0/7 vs allowed (6-or-9 as the complete rule) |
| OPEN-C-8 | Per-check timeout values | Per-check `timeout` defaults (no values proposed; needs live-device timing data) |

Notes from the doc: OPEN-C-1 and OPEN-C-6 overlap in practice (a
warn-only pre-check mode and a warn-on-parse-failure are different knobs
for the same risk) — answer them together. Nothing in §14 (build order)
may start until the gating decisions (OPEN-C-1, OPEN-C-3, OPEN-C-4,
OPEN-C-7) are answered. OPEN-C-8 is tracked as GitHub issue **#15**
(the seed-workflow defect: two seeded relay steps pass empty params and
cannot succeed as seeded — see §05 item 5 / SCHEMA_REFERENCE C-8). The
doc's §16 also records as **not verified**: TextFSM / ntc-templates
versions and licences are not verified in the document; soak timing and
per-check timeouts have no numbers yet (no live-device timing data).

What Step 17 **does not build** (design doc + `checks.rs` header):
`verify.run`, compare tests (`no_rows_removed`, `no_rows_added`,
`unchanged`, `delta`), soak re-runs, Jinja2 (parameters are simple
`{{ name }}` references only), the VireoNet `checks.yaml` import (§12.4
gap 6, recorded as an open gap), and a worker-side line-match verdict
channel (a design question left for the user — a worker judging a line
matcher itself and returning a verdict instead of raw text would make
line matchers over sensitive commands judgeable; not implemented, and
no such channel was invented). Also not built: `config.diff` is
**advertised** as a capability on all three platforms but is **never
dispatched** by the engine — `relay.job.submit` has no dispatch path
for it (issue #17 finding (o); needs a Step 18 plan).

---

## Discrepancies

**D-1 — HEAD facts location: worker vs engine — RESOLVED in #13
(commit `da99717`).** Before the fix the real worker put facts only at
`capabilityResults[].details.facts` while the engine read only top-level
`capabilityResults[].facts`, so every real-worker `inventory.collect`
stored `"facts": null` and `compareBaseline` refused every real
inventory job. #13 fixed both sides: the worker emits the three-layer
facts top-level (`result["facts"]`), and the engine normalises
top-level or `details.facts` (legacy fallback for old workers). Live
verified: #13 E2E 48/0 and #17 live 48/0, both flavours eligible and
matching.

**D-2 — HEAD facts field name: `version` vs `platformVersion` —
RESOLVED in #13.** The wire key is now `os_version` in
`common` (§B.1); the engine reads `common.os_version` when writing
`device_platform_facts.platform_version`, and `compareBaseline`
compares `platformVersion` from the same source. The old
`platformVersion` name survives only in the legacy-flat normaliser
(flat `platformVersion` or `version` → `os_version`) and in the fake
worker. The design doc §4.4 was updated to the three-layer contract.

**D-3 — Design doc §4.4 (Step 15) vs code — RESOLVED in #13.** The
committed design doc's §4.4 was updated by #13 to the three-layer
contract (per-target facts top-level and mandatory for
`inventory.collect`); the worker, the engine, and the doc now agree.

**D-4 — `config.diff` exists in the worker, is refused by the engine —
OPEN, now tracked as issue #17 finding (o).** `capabilities.py` fully
implements `config.diff` (`_finish_diff`, `COMMANDS` entry,
`CAPABILITIES_BY_PLATFORM` entry) and the fake worker refuses it
(`fail_validation`), while `submit_job_inner` refuses it
`UNSUPPORTED_CAPABILITY` ("needs a plan — Step 18"). The worker
capability set is therefore broader than what the engine will ever
dispatch at Step 17. Same pattern for `interface.status`: the Step 17
design doc §2.4 claims Step 16 already provides it, but no worker
capability, no engine dispatch, and no `SUPPORTED_COLLECTS` entry
exists for it (it is refused at submit and at publish).

**D-5 — Limit mismatches, engine vs worker.** Engine
`MAX_EVIDENCE_BYTES_PER_JOB` is 5 MiB; worker caps are 10 MiB per body
/ 50 MiB per job — a job the worker accepts on evidence size can still
fail in `evaluate_result` (`EVIDENCE_TOO_LARGE`). Engine
`ACK_TIMEOUT_SECS` is 20 s; the worker's evidence-ack grace is 60 s.
Engine `WORKER_STARTUP_SECS` is 5 s; the real worker heartbeats
immediately (fixed for the Drones live test) but the fake worker
heartbeats every 5 s — a fake-worker first heartbeat at the 5 s
boundary is at the supervisor's limit.

**D-6 — Worker `acknowledged` / progress kinds.** The fake worker emits
`{"kind": "acknowledged"}` and progress phase `"collecting"`; the real
worker's `handle_line` emits only `progress` (phases `connecting |
running | uploading-evidence`), `result`, and `heartbeat` — it never
emits an `acknowledged` line or a `collecting` phase. The engine's
submit path transitions jobs through `acknowledged`, so the exact wire
event that drives that transition at HEAD was not established in this
pass (see Not documented).

**D-7 — Check severity defaults: doc vs code.** Design §2.3 says
pre-checks default to `block` and post-checks to `halt`, but
`validate_pack_version` refuses a check with no `on_fail` at publish —
severity is never implicit in the code. The doc defaults are therefore
not implemented as defaults; a pack author must state `on_fail` on
every check.

**D-8 — Design §2.4 vs code on `interface.status`.** See D-4. The doc
also lists `precheck.run` and `verify.run` as "Step 17/18 check
capabilities"; only `precheck.run` exists at HEAD (`verify.run` is
Step 18, refused at submit).

**D-9 — Three-layer contract notation — RESOLVED as an authoritative
decision in #13; one refinement remains open.** The brief named the
vendor namespaces dotted (`cisco.ios_xe`, `arista.eos`) and the common
fields semantically (`serial`, `os version`); the implementation nests
them (`{cisco: {ios-xe: …}}`) and uses snake_case keys
(`serial_number`, `os_version`, `ip_address`). The nested notation is
now authoritative (§B.1, §B.3) and `compareBaseline` reads it. The
brief's "raw collected data incl. unrecognized fields" boundary is
settled the same way: parsed rows + regex facts in
`source.raw_inventory`, raw command **text** in evidence only.
**Open refinement:** requirement 8's per-field state vocabulary
(`missing` / `unsupported` / `failed` / `collected`) is not
implemented — absence is the only signal (see §B.3 req 8).

**D-10 — Reachability probe: engine vs worker command mapping —
OPEN.** Engine `commands_for_collect("reachability")` returns `[]` (no
command); the worker's `_precheck_commands_for_collect` returns
`["show version"]` as the probe command (and now has fortios branches:
`get system status` for fortios), and the fake worker's
`COLLECT_COMMANDS` maps `reachability` to `[]` while its `run_precheck`
special-cases reachability with no command run. All three agree that
no separate command is dispatched for reachability in the engine's
accounting, but the worker code comment says `show version` *is* the
probe command — whether the worker actually runs `show version` for a
reachability-only check at HEAD follows the worker's mapping (it does:
`_run_precheck` runs each wanted command, and `show version` is
wanted for reachability), while the engine's mapping says none. The
observable result is the same (one reachability record, `auth: true`,
`facts` from `show version`), but the two mappings describe it
differently.

**D-11 — Seeded pack type-5 ban vs its own assert.** The design doc
and the v19 seed comment say the pack bans type 5 (provisional pending
OPEN-C-7); the seeded pre-check asserts are `no record.type in [0]`
and `no record.type in [7]` plus `every record.type in [6, 9]` — the
`[6, 9]` assertion is what actually bans type 5 (and every other type
except 6/9), while no assert names type 5 explicitly. The doc's
"no-weak check bans type 5" is true only via the `every … in [6, 9]`
rule, not via a type-5 assertion.

**D-12 — `relay.platform.listCapabilities` loses `via-backup-only`.**
The RPC returns `supported: <bool>` (`value == "supported"`), so a
capability stored as `via-backup-only` (e.g. `ios-xe` `rollback`) reads
as `supported: false` — indistinguishable from `not-supported` in the
RPC response, although the stored value distinguishes them.

**D-13 — Design doc §9/§10/§11 marked PROPOSED, but v19 implements
them.** The Step 17 design doc labels §9 (events), §10 (permissions)
and §11 (data model) "PROPOSED — not registered / proposal only", yet
migration v19 registers the 16 event schemas, grants the
`checks:*` permissions, and creates the tables. The doc's "proposed"
labels are stale relative to the implemented migration; the amendment
note at the end of the doc (which governs where it differs) does not
update those labels.

**D-14 — EOS `show version` template vs EOS facts parser.** The seeded
`tmpl_builtin_eos_show_version` is the ntc-templates 9.4.1 `arista_eos`
template, but `capabilities.py` records that this template raises
`TextFSMError` on the real Drones EOS output (first line `Drones
DRN-7050X`) and EOS facts come from regex alone. The seeded template
therefore cannot parse the device output the facts path actually sees;
whether it parses real Arista EOS output (as opposed to Drones EOS
output) was not verified in this pass.

**D-15 — Evidence `kind` list in the design doc vs emitted kinds.**
Step 15 design §4.4 lists evidence kinds `config | diff | output |
dry-run-report | backup`; no HEAD capability emits `dry-run-report`
(there is no dry-run capability at Step 17).

## Not documented

- **Exact `RelayJob` `phase` values.** `relay_jobs.phase` is stored and
  returned in `job_json`, but the values written at HEAD were not
  enumerated in this pass (the submit/evaluate code read sets `status`,
  not `phase`, in the paths traced).
- **Idempotency-key generation.** `relay.job.submit` accepts an
  optional `idempotencyKey`; how a key is generated when omitted, and
  the exact replay behaviour when a key is re-submitted (which stored
  job is returned, which statuses are replayable), were not traced.
- **`relay.hostkey.trust` duplicate handling and `relay.hostkey.rotate`
  exact semantics.** The trust path's behaviour when an identical
  trusted (endpoint, fingerprint) row already exists, and the rotate
  path's old-key revocation vs new-key insertion order, were not fully
  traced.
- **`relay.group.suspend` / `revoke` and `relay.node.suspend` /
  `revoke` state machines.** The allowed transitions and their effects
  on in-flight jobs were not traced.
- **How a registered relay node relates to dispatch.** At HEAD the
  local stdio worker is a row (`id: "local"`, issue #21) and the
  `relays` table enrols nodes, but no code read in this pass selects a
  registered node to run a job. Remote-node dispatch (if any) is not
  documented here.
- **`relay.job` `rejected` stored status — ESTABLISHED (issue #16).**
  `rejected` is in `TERMINAL_JOB_STATUSES` but is never a stored
  `relay_jobs.status`: it is a worker *result* status. A rejected
  job is stored `failed` (then `closed`) with the mapped failure
  code and the `rejection` object in `result_json` (see §A.9 step
  2). The UI's "rejected" filter is a computed pseudo-state over
  the rejection-code set.
- **Exact JSON of `relay.evidence.list` envelope and of
  `group_public_json` / `node_public_json` / `hostkey_public_json` /
  `credential_public_json` / `endpoint_public_json`.** The row columns
  and select lists were read, but the JSON builder functions were not
  fully traced, so field names for those responses are given from the
  selects where stated and otherwise omitted.
- **`relay.device.rotateCredential` `policy` values.** The code branches
  on `policy == "revoke"` vs the default (supersede); the full accepted
  value set and the behaviour for any other value were not traced.
- **Credential resolution at submit ("newest-active-wins").** The
  per-target credential resolution in `resolve_target` (which row wins
  when several active credentials exist for a CI/endpoint) was not
  fully traced.
- **Parameter declaration types for check packs.** The design doc names
  `ip | number | cidr | string | enum | boolean`; the engine's
  `validate_parameters` / `validate_parameter_value` were not
  exhaustively traced, so the exact accepted set, `enum` value
  handling, and required/optional semantics are not documented here.
- **`checks.pack.test` request/response shape.** Known: it runs the
  `pre` phase as a trial against a lab CI and allows draft packs; its
  exact params and return shape were not traced.
- **`checks.pack.*` / `textfsm.template.*` CRUD request/response
  shapes beyond §C.1/C.5.** The dispatch table and table schemas were
  read; each method's exact params, validation errors, and response
  JSON were not exhaustively traced.
- **Step 17 design §6.3 failure-kind mapping for checks.** The design
  doc's §6 execution section was skimmed for the open decisions and the
  amendment; its §6.3 table (if any) was not cross-checked against the
  worker/engine failure tables in §A.11.
- **Whether `show inventory` rejection on Drones routers should fail
  `inventory.collect`.** At HEAD the real worker fails the whole
  capability when any fixed command is rejected (including `show
  inventory`, which Drones routers reject — recorded in the fake
  worker's comments). No code or doc read states whether partial facts
  (version + interfaces, no inventory) should instead complete; this is
  a behaviour question for #13 / the Drones side, not a documented rule.
- **The `authorization` failure kind.** It exists in the six-kind set on
  both sides, but no HEAD worker or engine path observed in this pass
  maps a failure to it; which (if any) driver condition produces it is
  not documented here.
- **Live verification.** The shapes in this file are from committed code
  at HEAD 3675af7. Live verification now exists for the facts contract
  and the fortios platform: the #13 E2E (48/0, both Drones flavours) and
  the #17 live test (48/0, Drones FortiGate) proved the three-layer facts,
  `compareBaseline` eligibility/matching, and the fortios commands
  against real running devices; the #21 live check (34/0) proved the
  local-worker row lifecycle. The EOS `terminal width 511` connect
  failure and the `show inventory` rejection on Drones routers remain as
  recorded in code comments, not re-proven here.

> Verify-loop amendment (2026-12-07, issue #1): compare tests
> (`no_rows_removed`, `no_rows_added`, `unchanged`, `delta`) are
> post-only and judged engine-side against pinned pre-run
> snapshots; parsed diff authoritative, raw diff advisory and
> safe-outputs-only (otherwise `sensitive-output-protection`
> unavailable, never a pass); missing baseline is `unevaluated`
> reason `no_baseline`. Check spec gains `dimension`
> (configuration|operational), `wait_up_to` (per-check soak,
> seconds or Ns/Nm/Nh or true=5m), `auto_rollback_on: [lockout]`
> (eligibility only). Compare assert fields: `key`,
> `ignore_fields`, `tolerances {field:{pct|abs}}`, `fields`,
> `where`, `aggregate count|sum`, `field`, `max_pct`, `max_abs`,
> `raw_ignore`. Dimension states: `pass` / `fail` /
> `not_applicable` (explicit persisted) / `unevaluated`. Final
> verdict = immediate + required soaks, both applicable
> dimensions; structured failure reasons: `check`, `collection`,
> `parse`, `template-hash`, `baseline`, `unreachable`, `soak`.
> Rollback v1 is configuration restore only, labelled "Restore
> pre-change configuration", monolithic over all change targets,
> partial = FAILED; the Relay contract has no restore capability
> yet, so execution records authorization and refuses honestly.
> Relay admits `verify.run` like `precheck.run` (read-only,
> known worker capability, same submit gate; collections pass
> through sanitized — sensitive raw text stripped, `parseDebug`
> kept only for the Test Lab phase). `parseDebug: true` is set
> in the job message only for `checks.pack.test`; the submit
> gate refuses it for any other capability. Due soaks are swept
> periodically: at engine startup, after deferred startup
> ungates, and on every maintenance tick (`workflow.recover`,
> 60 s) / Admin on-demand recover — leased and idempotent under
> the bounded authorization contexts.
