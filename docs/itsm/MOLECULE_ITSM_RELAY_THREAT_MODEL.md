# Molecule ITSM — Relay Threat Model

**Status: DESIGN ONLY — NOT IMPLEMENTED. 2026-12-02.**
Companion to `MOLECULE_ITSM_STEP15_RELAY_DESIGN.md` (the design)
and `MOLECULE_ITSM_SECURITY_AND_THREAT_MODEL.md` (the ITSM-wide
threat model, Track G). This document covers only the Relay as a
remote operational execution boundary. It does not re-decide the
ITSM-wide controls; where it relies on one, it names it.

**What the Relay is, for threat purposes.** The Relay is the
first component in Molecule that takes an instruction from the
system and carries it out on a production device. Every other
component so far only records, approves, or notifies. That makes
the Relay the highest-value target in the ITSM surface: a
compromised Relay can change device configuration, and a
compromised Relay's output can corrupt the record of what
happened. The design's answer is layered: the Relay is
capability-restricted (it can only do what an envelope says),
authorization lives in Core (not in the Relay), secrets are
short-lived and job-scoped, and every step is evidenced and
auditable. No single layer is trusted alone.

**Trust boundaries (new, Relay-specific).** The ITSM-wide
boundaries B1–B10 (Security doc §3.2) still apply. The Relay
adds:

| # | Boundary | Crossing |
|---|---|---|
| R-B1 | Core ↔ local worker (stdio, same host) | Signed job envelopes (HMAC per-launch key), pipe-only credentials |
| R-B2 | Supervisor ↔ gateway (network, remote) | Outbound mTLS, client certificates, per-Relay identity |
| R-B3 | Gateway ↔ Core (local stdio) | Same JSON-RPC as the Electron main; gateway is one more local client, not a privileged channel |
| R-B4 | Worker ↔ device (SSH / NETCONF / API) | Per-job credential, driver session, capability-restricted commands only |
| R-B5 | Renderer output ↔ Core (plan storage) | Whitelist schema validation (§12 of the Relay Design doc) |
| R-B6 | Worker process ↔ host OS | Same OS user as the engine (local); supervisor user (remote); no privilege escalation |

## 1. MUST-NOT list

The Relay MUST NOT be, become, or be usable as any of the
following. If a design change would make it one of these, the
change is refused, not adapted.

1. **A shell.** No free-form command execution, no ad-hoc CLI
   input, no "run this command" capability. Capabilities are
   enumerated (§4 of the Relay Design doc) and take validated
   envelopes + stored plans only.
2. **A tunnel.** The Relay does not forward arbitrary network
   traffic, does not proxy connections for other purposes, and
   does not expose a port. Remote Relays initiate outbound
   mTLS only; nothing inbound is ever accepted.
3. **A credential collector.** The Relay holds one credential
   per job, in memory, for the duration of that job. It does
   not store credentials, does not cache them between jobs,
   does not export them, and does not retain them after the
   job ends.
4. **A backdoor.** There is no maintenance access, no debug
   mode that bypasses authorization, no hard-coded credential,
   no "break-glass" path around the delegation and the
   execution gate. Emergency changes go through the ECAB /
   retrospective-approval path (Change doc §3.1), not through
   a Relay shortcut.
5. **An unrestricted executor.** The Relay executes only what
   an envelope authorizes: one capability, one target list,
   one change, one delegation, one expiry. It cannot invent
   targets, expand scope, or run a second capability.
6. **A path around change approval.** The Relay never approves,
   never verifies its own execution (SoD R3), never executes a
   change it approved (SoD R2 — structural, Step 14 §4), and
   never executes without a live delegation (W2) and a passed
   execution gate (Change doc §6.1). A workflow step that asks
   it to is refused and audited.

## 2. Threats

For each threat: what the design does, what it does not do,
and what remains open. Ratings are qualitative (likelihood ×
impact before mitigation), in the style of the ITSM-wide
threat model.

### T1 — Compromised Relay (remote host taken over)

| | |
|---|---|
| Scenario | An attacker gains control of a remote Relay host (or its supervisor). They control the worker process, its memory, and its network egress. |
| What the design does | The Relay's authority is bounded by design: it can only run jobs Core dispatches, only against the targets in an envelope, only with the capability named, only until expiry, only while the delegation is live. It holds no standing credential (per-job only, dropped after the job), no Core database access (the gateway is not a DB channel), and no ability to mint jobs (envelopes are signed by Core; the gateway cannot forge one). The damage a compromised Relay can do is bounded to: running legitimately-dispatched jobs maliciously (e.g. applying a plan wrongly — detectable, because Core evaluates config hashes and evidence against the plan), and refusing or delaying jobs (detectable via heartbeat loss and job expiry). Revocation is a Core-side act (suspend/revoke the Relay; its certificate is revoked, its queued jobs are cancelled, its group is marked `degraded`). |
| What it does not do | It does not prevent a compromised Relay from mis-executing a job it was legitimately given. A Relay that applies a plan with one line altered, or that reports success while doing nothing, is caught only by Core's evaluation (config hashes, evidence, verification) — and only if the verification actually reads the device back. A Relay that exfiltrates the per-job credential it legitimately held during a job cannot be prevented by the design (see T5). |
| Open | R6 (PKI/rotation/revocation mechanics); the exact revocation propagation time (how fast a revoked Relay stops receiving jobs — PROPOSED: on next gateway connection, plus a gateway-side revocation list refresh interval to be set in Step 16); whether a compromised-Relay detection signal (e.g. evidence hash mismatches, repeated `resulting-state` failures) should auto-suspend a Relay or only alert (OPEN-15-T1). |
| Residual | Medium. The blast radius is bounded to one Relay Group's targets and to jobs Core dispatched, but a malicious execution inside those bounds is real. |

### T2 — Compromised worker process (local)

| | |
|---|---|
| Scenario | The Python worker process is compromised (malicious package in the venv, a renderer-output injection that escapes the sandbox, a memory-corruption bug in a native dependency). The attacker controls the worker but not Core. |
| What the design does | Same bounds as T1, plus: the worker is a child of Core with no DB access, no secret-store access, and no network access except to the management endpoints in its jobs (enforced by the absence of any other credential or channel, not by a firewall rule — see "does not do"). Its output is validated by Core twice over: the result is re-mapped through Core's failure table (§9 of the Relay Design doc — the worker's claimed failure kind is ignored), and its evidence is hash-verified and secret-scanned on receipt (§8). A worker that emits a malformed result gets its job failed, not its claim believed. The secret-canary test (§8.3) is the tripwire for a worker that leaks secrets. |
| What it does not do | It does not sandbox the worker process at the OS level (no seccomp, no AppArmor profile, no network namespace). A compromised worker running as the engine's OS user can read what that user can read — which includes the engine's data directory permissions as configured (data dir `0700`, DB `0600`, owned by the same user). The design accepts this because the worker is Core's child on a single-user local-first product; OS-level sandboxing is a hardening step for a later phase, not a Step 15 design commitment. |
| Open | Whether to add OS-level confinement for the local worker (OPEN-15-T2 — a Step 16/17 hardening decision, not a blocker for the local Relay); the venv supply-chain controls (hash-pinned lockfile, see the Dependency Review doc §6). |
| Residual | Medium (local). The worker is the most privileged Python the product will ever run, and its compromise is bounded by Core's validation, not prevented. |

### T3 — Stolen envelope / replay

| | |
|---|---|
| Scenario | An attacker captures a signed job envelope (from a log, a gateway trace, a compromised supervisor's memory) and replays it to get a job executed twice, or to get a job executed after it was cancelled. |
| What the design does | Nonce (128-bit, one per job, recorded by Core, rejected on second sight), expiry (`expiresAt`, enforced by Core and backstopped by the worker), signature (any alteration breaks it), and idempotency key (`chg:<id>:execute:<n>` — a replay returns the existing job, never a second execution). A cancelled job's nonce is marked consumed, so replaying it after cancellation is a rejection, not a re-execution. |
| What it does not do | It does not hide the envelope's contents: a stolen envelope discloses the target CI id, the capability, and the change id (non-secret references, but still operational information). It does not protect against an attacker who steals the envelope AND the per-job credential together from a compromised worker's memory during the job window — that is T5, not T3. |
| Open | Nonce retention window (tied to the job retention class — see the Evidence Design doc); whether the gateway should also maintain a seen-nonce set (defense in depth) or rely on Core + worker (OPEN-15-T3). |
| Residual | Low. Replay without the credential cannot execute anything (the credential is not in the envelope); replay with a live credential is bounded by the job window and the nonce. |

### T4 — Malicious or buggy renderer output

| | |
|---|---|
| Scenario | A Jinja2 template (or its inputs) produces a config that does something the change did not intend: a credential assignment, a management-access change, a destructive command, a line outside the platform grammar — whether by a malicious template author, a compromised template record, or a bug. |
| What the design does | Three layers: (1) the Jinja2 sandbox (`SandboxedEnvironment`, no filesystem/network/process access, no arbitrary includes — Relay Design §12.1); (2) Core's whitelist-schema validation of the rendered output, which refuses credential lines, management-access changes without a declared `lockoutRisk`, local-recovery removals, destructive stems, over-long lines, and unknown command stems, naming the line and the rule (Relay Design §12.2); (3) the dry-run + diff + review step before apply, and the post-apply verification read-back (Relay Design §11) — a plan that passes the whitelist but is still wrong is caught by the dry-run or the verification, not by the whitelist alone. Templates are versioned, authored, and approved records (Change doc §8 discipline), not free text anyone can inject. |
| What it does not do | It does not prove a plan correct. The whitelist is a shape check, not a semantic check: it cannot tell whether `ip address 10.0.0.1 255.255.255.0` is the right address, only that it is an allowed shape. A wrong-but-well-formed plan is caught by human review, dry-run, and verification — and if all three fail, it is caught by rollback (§6.5 of the Change doc). |
| Open | OPEN-15-2 (NETCONF/YANG allow-list mechanism); the per-platform command-stem allow-lists themselves (seeded from vendor docs in Step 16/17 — the lists are data, and wrong data here is a vulnerability, so they need the same review discipline as code). |
| Residual | Medium-Low. The whitelist bounds the damage to well-formed config changes, which is exactly the damage a legitimate change can do anyway — and legitimate changes are gated, reviewed, and verified. |

### T5 — Credential exposure via Python memory (ACCEPTED RESIDUAL RISK)

| | |
|---|---|
| Scenario | The per-job credential lives in the worker's memory (as a Python `str`) while the job runs. An attacker who can read the worker's memory (compromised host, a core dump, `/proc/<pid>/mem`, a malicious native dependency) extracts it. |
| What the design does | Short-lived workers + short-lived credentials + pipe-only delivery + no core dumps + no retention: the credential exists in memory only for the duration of one job (seconds to minutes), is overwritten best-effort when the job ends (Python `str` immutability means true zeroization is not guaranteed — see below), is never written to disk, never logged, never put in an event, and is delivered over a pipe, never a file or an environment variable. Core dumps are disabled for the worker process (supervisor sets the core-dump limit to 0 and the worker's data dir is `0700`). The credential is job-scoped and target-scoped, so a stolen one unlocks one device, not the estate — and its lifetime is bounded by the job window. |
| What it does not do | It does NOT eliminate the risk. Python strings are immutable and interned; overwriting a reference does not reliably overwrite the bytes, and the interpreter may have copied the string (into a driver object, a traceback, a log record) in ways the worker cannot enumerate. There is no `zeroize` equivalent for a Python `str` that the design can rely on. A memory reader during the job window WILL find the credential. This is an accepted residual risk, recorded here explicitly because the v4 plan's §7.8 named it and the P1 decision (Python as a required runtime for automation) accepted the Python memory model as a cost. |
| Open | Whether to shorten the exposure window further by using per-target sub-processes (one short-lived worker per target, so a credential lives only for one device session — OPEN-15-T5; a Step 16 performance/cost decision); whether the OS-level confinement in OPEN-15-T2 changes the calculus. |
| Residual | **Accepted, Medium.** Bounded in time (one job), scope (one target), and value (one device credential) — but real, and not fixable inside Python. The user should know this before approving P1's implementation (this doc is the place that says it plainly). |

### T6 — Log leakage

| | |
|---|---|
| Scenario | A credential, a config body, or device output lands in a log line — from a library's debug logging (Netmiko/Paramiko are verbose by default), from a traceback that includes a command string, from a worker stderr line, or from an engine log line that echoes a result. |
| What the design does | Layered (§8 of the Relay Design doc): library loggers set to `CRITICAL` at worker startup; ALL Python logging routed through one scrubbing handler; the secret scan on every result and evidence artifact before it leaves the worker; Core's re-scan on receipt; the secret-canary test that asserts canary strings appear nowhere in any log. Log lines carry ids/codes/latency only — never bodies. |
| What it does not do | It does not make log leakage impossible. A new library version can add a new logger or a new debug statement; a traceback can include a variable the scrubber's patterns do not recognise (e.g. a credential in an unusual encoding). The scrubber is pattern-based, and patterns miss things. The canary test catches regressions in the paths it exercises, not every path. |
| Open | The exact secret-pattern list (to be built in Step 16 from the existing emission-time scan + the per-job credential exact-match check); log-retention for worker stderr (follows D-20, the engine-log retention decision). |
| Residual | Low-Medium. A known error class (Security doc R4), bounded by tests + field allowlists, not eliminated. |

### T7 — Job expiry / cancellation races

| | |
|---|---|
| Scenario | A job's delegation expires (or the job is cancelled) while the worker is mid-apply. The worker finishes the apply and reports success; Core has already marked the job cancelled. Or: Core marks a job `expired` on timeout while the worker is still running, and the worker later reports a result for a job Core considers dead. |
| What the design does | Every transition is an event + audit row (§6 of the Relay Design doc), so the race is visible, not silent. The rule is: **the result stands if it was sent before the cancel/expiry was decided; the cancel stands if it was decided first.** Concretely: Core records the decision time of the cancel/expiry; a result arriving after that time is accepted as evidence (what the worker did is a fact — it cannot be un-done by a timestamp) but does NOT change the change's `execution_state` to `executed` — instead the workflow step goes to `state-check` and `workflow.checkStep` decides (Step 14 §8: never a blind re-execute). A `cancel` message is sent to the worker, which aborts cleanly and reports partial work as evidence. The worker checks expiry before EACH target (not just at job start), so a job with 20 targets stops at the boundary, not at the end. |
| What it does not do | It does not make the race impossible. There is a window (cancel decided, message in flight, worker mid-command) in which the device state is genuinely uncertain. The design does not pretend otherwise: uncertainty is recorded as `state-check`, and a human (or a checkStep decision) resolves it by reading the device back. |
| Open | The exact cancel-propagation latency budget (how long Core waits for a worker's acknowledgement of a cancel before declaring the job `expired` — PROPOSED: one acknowledgement timeout, 20 s, §2.3; confirm in Step 16). |
| Residual | Low. The race is bounded to one job, one change, and its outcome is always "uncertain, check the device" — never "assumed success". |

### T8 — Clock skew (expiry)

| | |
|---|---|
| Scenario | The Relay host's clock is minutes (or hours) behind Core's. A job Core considers expired looks live to the worker, or a job the worker considers live is already expired at Core. An attacker who can move a host's clock can extend a delegation window. |
| What the design does | Core's clock is authoritative for expiry: dispatch, expiry, and cancellation are decided on Core's clock, and the worker's expiry check is a backstop, not the authority. The supervisor reports its clock offset to Core on every connection (part of the heartbeat); a skew beyond the tolerance (PROPOSED: 5 minutes, Relay Design §7) marks the Relay `degraded` and blocks execution jobs until the clocks agree. NTP is a deployment requirement for remote Relays (documented in the Step 16 runbook, not enforced in code — Core cannot fix a host's clock, only refuse to trust it). |
| What it does not do | It does not prevent a compromised supervisor from lying about its clock. A supervisor that reports a correct offset while running a skewed worker clock defeats the backstop — but not Core's authority: Core still refuses dispatch past its own expiry, and still cancels on its own timeout. The skew attack can only extend the worker's *local* view, never Core's authorization. |
| Open | The 5-minute tolerance (PROPOSED — confirm in Step 16); whether the gateway should enforce skew checks itself or defer to Core (OPEN-15-T8). |
| Residual | Low. |

### T9 — Multi-relay failover abuse

| | |
|---|---|
| Scenario | Two Relays in a group both claim a job; or a Relay that was suspended keeps receiving jobs because the gateway's view is stale; or an operator enrols a rogue Relay into a group and it starts receiving execution jobs. |
| What the design does | One job is dispatched to exactly one Relay (the envelope names one `relayGroup`, and within the group Core picks one Relay — PROPOSED: the least-loaded healthy Relay, recorded in the job row). At-least-once dispatch re-sends to the SAME Relay, never to a second one, until the job is expired or cancelled (§6). Enrolment is human-approved (Step 14 seed `wf-relay-enrollment-approval`); a Relay that is not enrolled gets nothing. Suspension/revocation is Core-side and takes effect on the next gateway connection AND on the next dispatch decision (Core never dispatches to a suspended Relay, even if the gateway has not yet heard). The job row records which Relay ran it, so a failover is auditable. |
| What it does not do | It does not provide automatic failover of an in-flight job. If a Relay dies mid-apply, the job expires, the step goes to `state-check`, and a human (or a new job with a new idempotency key, after the full gate re-validation — Relay Design §7) decides. Automatic re-dispatch of a half-applied job to another Relay would risk a double-apply, and the design refuses that risk. |
| Open | The Relay-selection policy within a group (least-loaded vs. round-robin vs. sticky — OPEN-15-T9); the revocation-propagation interval (see T1). |
| Residual | Low-Medium. The failure mode is "job does not run" (safe) rather than "job runs twice" (unsafe), by construction. |

### T10 — Gateway compromise

| | |
|---|---|
| Scenario | The `molecule-gateway` binary (the only listener in the remote design) is compromised. The attacker controls what Relays see and what Core receives from Relays. |
| What the design does | The gateway is a forwarder, not an authority: it cannot forge a job envelope (signed by Core, key it does not hold), cannot read a credential (encrypted to the Relay, R4), cannot mint an approval or a delegation, and cannot make Core believe a result it did not receive (results are HMAC-signed by the worker with the per-launch/per-group key; Core verifies). The worst a compromised gateway can do is: drop jobs (detectable — heartbeat loss, job expiry), delay jobs (detectable — timeouts), or forward a worker's result with alterations (detectable — signature verification fails, job marked `failed` / `protocol-response`). Core never trusts the gateway's word about a job's outcome; it trusts the worker's signed result and its own evaluation. |
| What it does not do | It does not make the gateway uninteresting to attack. Dropping all jobs for a site is a denial of service against that site's automation, and the design's answer is detection + alerting, not prevention. The gateway also sees metadata (which Relay, which job id, which CI id) — the envelope's non-secret references — so a compromised gateway learns the shape of the estate's automation traffic. |
| Open | R1 (gateway shape — single binary vs. split); R2 (where Core runs relative to the gateway); R3 (async stance for the gateway — the gateway will need concurrent connections, which is the one place an async runtime or a thread-per-connection model must be decided, and `tokio` was declined once for the engine); the gateway's own audit trail (it logs forwarding decisions, but its logs are not part of Core's hash-chained audit — is that acceptable? OPEN-15-T10). |
| Residual | Medium. The gateway is a new privileged network component, and its compromise is bounded but not harmless. |

### T11 — Device-side threats (credential scope, device as attacker)

| | |
|---|---|
| Scenario | The device credential the Relay holds is over-privileged (it can do more than the job needs); or a compromised device returns crafted output designed to inject into the worker (e.g. a config line that looks like a credential, a hostname that contains a log-injection newline, output that triggers a parser bug). |
| What the design does | Least privilege at the device level is a deployment rule, not a code property: device credentials issued for Molecule should be scoped to the operations Molecule performs (the Device Model doc §5 records the credential's privilege level as data, so an over-privileged credential is visible). Device output is treated as untrusted input throughout: it is stored as evidence (not executed), parsed only by the driver's structured parsers, and never interpolated into a command, a log line, or an event without the secret scan (§8). The worker never executes output it received from a device. |
| What it does not do | It does not enforce device-side privilege (Molecule cannot make a device's AAA server grant less than the credential holds), and it does not validate the semantic truth of device output (a device that lies about its state defeats verification — verification reads the device back, but a lying device lies twice). |
| Open | Whether the Device Model should record a per-credential privilege ceiling and refuse jobs whose capability exceeds it (OPEN-15-T11 — recommended, but a Step 16 decision). |
| Residual | Medium. Device-side privilege is an operator discipline the design can surface but not enforce. |

## 3. Residual risks (summary)

| # | Risk | Why it remains |
|---|---|---|
| R-T1 | Compromised Relay mis-executes a legitimately-dispatched job | Core's evaluation (hashes, evidence, verification) detects it after the fact; it cannot prevent it in the moment. |
| R-T2 | Compromised worker reads what the engine's OS user can read | No OS-level sandboxing for the local worker in this design (OPEN-15-T2). |
| R-T5 | Credential in Python memory is extractable during the job window | Python strings cannot be reliably zeroized; accepted explicitly (§T5). |
| R-T6 | Log-redaction miss leaks a secret | Pattern-based scrubbing; mitigated by the canary test, not eliminated. |
| R-T10 | Compromised gateway denies service to a site / learns automation metadata | Forwarder, not authority — damage is bounded to availability + metadata. |
| R-T11 | Over-privileged device credential / lying device | Operator discipline; the design surfaces it, does not enforce it. |

## 4. What this document does not decide

R1 (gateway shape), R2 (where Core runs), R3 (async stance for
the gateway), R4 (credential delivery to remote Relays), R6
(PKI / rotation / revocation), R7 (Windows / gNMI / Redfish
scope), and the P2 packaging decision are all recorded as OPEN
in `MOLECULE_ITSM_OPEN_DECISIONS.md` (Part C, Step 15 items).
Nothing here is an implementation authorization.

## 5. Open items from this document

- **OPEN-15-T1** — Auto-suspend a Relay on evidence of
  mis-execution, or alert only?
- **OPEN-15-T2** — OS-level confinement for the local worker
  (seccomp / AppArmor / network namespace)?
- **OPEN-15-T3** — Gateway-side seen-nonce set, or Core +
  worker only?
- **OPEN-15-T5** — Per-target sub-processes to shorten the
  credential's memory lifetime?
- **OPEN-15-T8** — Gateway-side clock-skew enforcement, or
  Core only?
- **OPEN-15-T9** — Relay-selection policy within a group
  (least-loaded / round-robin / sticky)?
- **OPEN-15-T10** — Is the gateway's forwarding log outside
  Core's hash-chained audit acceptable, or must gateway
  decisions be mirrored into Core's audit?
- **OPEN-15-T11** — Per-credential privilege ceiling in the
  Device Model, with jobs refused when the capability exceeds
  it?
