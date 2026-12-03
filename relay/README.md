# Molecule Relay worker — Step 16 (local, lab-only)

The Python worker behind `relay.job.submit`: a child process of the
Molecule engine that speaks NDJSON over stdio (protocol
`molecule.relay/1`), verifies a per-launch HMAC-SHA256 job envelope
before touching any device, and runs exactly one read-only capability
per job against lab targets only.

Design sources (read first):

- `docs/itsm/MOLECULE_ITSM_STEP15_RELAY_DESIGN.md` — §2 protocol,
  §3 envelope, §4 capabilities, §5 inventory-per-job, §8 redaction,
  §9 failure mapping, §10 bounds
- `docs/itsm/MOLECULE_ITSM_DEVICE_MODEL.md` — §6 capability table
  (IOS-XE is the only seeded row)
- `docs/itsm/MOLECULE_ITSM_PYTHON_DEPENDENCY_REVIEW.md` — §2.1–2.3,
  §2.6 + LGPL checklist, §6 costs

## Step 16 scope — what this worker is and is not

- **Read-only capabilities only:** `inventory.collect`,
  `config.fetch`, `config.backup`, `config.diff`. No `config.apply`,
  no `config.rollback`, no `plan.render`, no writes of any kind.
- **IOS-XE only** (`device_type cisco_ios`). Any other platform is
  `rejected` with `unsupported-capability` at envelope validation.
- **Lab targets only.** The worker also enforces the allow-list:
  the job message carries `allowedTargets` (CI ids); a target not in
  it is refused — defense in depth behind Core's own check.
- **No free-form commands.** Every command a capability sends is a
  fixed string from the table in `molecule_relay/capabilities.py`.
  There is no capability that takes arbitrary CLI text.
- **No fake execution.** A capability that cannot run reports
  `failed` / `not-supported` with a named reason. Nothing is
  simulated.

## Layout

```
relay/
  requirements-relay.txt   four == pins (PIN HOLD: no hashes yet — see below)
  README.md                this file
  molecule_relay/
    __init__.py            version + protocol
    __main__.py            python -m molecule_relay
    canonical.py           canonical JSON + HMAC-SHA256
    protocol.py            limits (§2.4) + message shapes
    envelope.py            §3.4 six checks (in order) + job-message validation
    redaction.py           §8 secret patterns, scrubbing logging handler
    failures.py            VERIFIED netmiko 4.8.0 exception -> code table
    hostkey.py             host-key pre-check + per-job known-hosts file
    evidence.py            per-job evidence buffer (0700, SHA-256, scanned)
    drivers.py             NetmikoDriver (Nornir + nornir-netmiko) + FakeDriver
    inventory.py           in-memory per-job Nornir inventory
    capabilities.py        the four capabilities + parsers + diff
    worker.py              stdio NDJSON loop, fd-3 key, evidence-ack
  tests/
    test_protocol.py       HMAC / nonce / expiry / group / capability / malformed
    test_envelope.py       §3.4 check order + job-message validation
    test_redaction.py      patterns, exact-match, logging handler
    test_canary.py         §8.3 secret-canary test (MUST pass)
    test_failures.py       REAL netmiko 4.8.0 classes (SKIPS if not installed)
    test_mapping.py        name-based mapping fallback (stub classes, labelled)
    test_inventory.py      in-memory inventory, no files, credential dropped
    test_capabilities.py   FakeDriver capability behaviour + diff rules
    test_hostkey.py        fingerprint formats + known-hosts lines
    test_live_linux_ssh.py live stage (a) — skip unless MOLECULE_RELAY_LIVE_TESTS=1
    test_live_drones.py    live stage (b) — skip unless MOLECULE_RELAY_LIVE_TESTS=1
```

## Running

The engine spawns the worker and passes the 32-byte per-launch HMAC
key on fd 3 (inherited pipe — never argv, never env). The worker's
relay group comes from `MOLECULE_RELAY_GROUP` (default `rg-lab`).
The engine finds `worker.py` in this order (see
`rust/src/relay.rs` `resolve_worker_script`): `MOLECULE_RELAY_WORKER`
(exact script path, explicit override), then `MOLECULE_RELAY_DIR`
(directory holding the worker package — Dockerfile.web sets `/app/relay`,
resolved as `<dir>/molecule_relay/worker.py`, or a flat `<dir>/worker.py`
for single-file deployments), then `<data-dir>/relay/worker.py`, then
`<exe-dir>/relay/worker.py`.
A set variable that does not resolve is a misconfiguration and the
engine fails fast instead of silently using another worker. The
worker must emit its first heartbeat immediately on startup: the
supervisor allows only 5 s for it (the 30 s interval is for idle
heartbeats after the first).

```sh
# inside the venv (see PIN HOLD below):
python -m molecule_relay
# equivalent direct-script entry (what the supervisor runs):
python molecule_relay/worker.py
```

Exit code 2 if fd 3 is absent or the key is short. The worker exits
0 when stdin closes. A heartbeat is emitted every 30 s while idle.

## Job message shape

```jsonc
{
  "protocol": "molecule.relay/1",
  "kind": "job",
  "seq": 1,
  "envelope": { /* §3: jobId, idempotencyKey, relayGroup, capability,
                   target {ciId, managementEndpointRef}, planRef (null),
                   stepRef, correlation, authorizedBy, expiresAt,
                   nonce, sig */ },
  "credential": {"username": "...", "password": "..."},  // pipe-only, job-scoped
  "endpoint": {"address": "...", "port": 22, "transport": "ssh",
               "platform": "ios-xe", "ciId": "CI-100"},
  "expectedHostKey": {"algorithm": "ssh-ed25519", "fingerprint": "SHA256:..."},
  "allowedTargets": ["CI-100"],
  "limits": {"connectTimeoutS": 15, "perCommandReadTimeoutS": 60, "maxTargets": 20},
  "evidenceDir": "/path/to/engine/data/evidence",
  "previousBackup": null  // or {"backupSha256": "...", "backupContent": "..."} (<= 256 KiB)
}
```

Missing fields fail the job with `failureKind: protocol-response` —
the worker never guesses a value.

## Envelope validation (§3.4, in order)

1. `sig` — HMAC-SHA256 over the canonical envelope (sans `sig`).
2. `expiresAt` — against the worker clock (backstop; Core is
   authoritative).
3. `nonce` — in-memory per-process seen-set. Recorded as seen only
   AFTER all six checks pass, so Core's one re-dispatch of a
   never-accepted job does not trip replay protection; a replay of
   an accepted job is rejected.
4. `relayGroup` — must match this worker's group.
5. `capability` — must be in the worker's set for the target platform.
6. Plan re-validation — Step 16 has no plans: `planRef` must be
   null; a non-null value is rejected (`plan-unexpected`), a null
   value records the note `"no plan"`.

A failed check → result `status: rejected` with the reason, no device
contact, no inventory build, no credential use.

## Host keys — never AutoAdd

Netmiko 4.8.0 defaults to `AutoAddPolicy` (accept any host key)
unless `ssh_strict=True` (`base_connection.py:457-461`). The worker
never takes that default:

1. Before auth, a bare paramiko `Transport` (`start_client()` —
   handshake only, no auth) fetches the presented key; its algorithm
   and fingerprint must match the job's `expectedHostKey`. A mismatch
   fails the job with code `HOST_KEY_MISMATCH` and NEVER reaches auth.
2. The verified key is written to a per-job known-hosts file (0600,
   deleted with the job) and passed to Netmiko via `ssh_strict=True`
   + `alt_host_keys=True` + `alt_key_file=<file>`, so Netmiko's
   `RejectPolicy` accepts the verified key (it IS in known hosts)
   and rejects any other key — defense in depth inside Netmiko's own
   connection path.

Accepted fingerprint formats: MD5 colon-separated hex
(`aa:bb:cc:...`, as printed by `ssh-keygen -l -E md5`) or
`SHA256:<base64>` (OpenSSH default).

## D10 — verified Netmiko 4.8.0 exception → code table

Verified 2026-12-02 against the real netmiko 4.8.0 sdist
(`netmiko/exceptions.py`, `netmiko/base_connection.py`,
`netmiko/ssh_dispatcher.py`; sdist SHA-256
`6264cf8afcbd9c10efb832bacabb9a89370452d522f6c20532d2ad0fefcbdd69`).
The same table lives in code in `molecule_relay/failures.py`
(`EXCEPTION_CODE_MAP`); the two must agree.

| Verified class (4.8.0) | Where | Code | Core kind |
|---|---|---|---|
| `NetmikoAuthenticationException` (alias `NetMikoAuthenticationException`; subclass of paramiko `AuthenticationException`) | `exceptions.py` | `NETMIKO_AUTH_FAILED` | `authentication` |
| `NetmikoTimeoutException` (alias `NetMikoTimeoutException`; subclass of paramiko `SSHException`) — connect/session timeout | `exceptions.py`; raised at `base_connection.py:543, 1175, 1198, 1206, 1264` | `NETMIKO_TIMEOUT` | `connectivity` in the connect phase, `protocol-response` mid-command (phase-aware) |
| `ReadTimeout` (subclass of `ReadException` ⊂ `NetmikoBaseException`) — pattern not seen within `read_timeout` | `exceptions.py`; raised at `base_connection.py:764, 841, 1846` | `NETMIKO_TIMEOUT` | `protocol-response` |
| `ConfigInvalidException` (subclass of `NetmikoBaseException`) — `send_config_set` rejects a line | `exceptions.py`; raised at `base_connection.py:2350, 2378` | `COMMAND_REJECTED` | `command-acceptance` |
| `ConnectionException` (subclass of `NetmikoBaseException`) — generic connection failure | `exceptions.py` | `NETMIKO_SSH_FAILED` | `connectivity` |
| `SSHException` (paramiko; netmiko has NO Netmiko-specific SSH exception class — `NetmikoTimeoutException` subclasses it; `RejectPolicy` raises it) | `paramiko/client.py:825-840` | `NETMIKO_SSH_FAILED` | `connectivity` |
| `BadHostKeyException` (paramiko) | paramiko | `HOST_KEY_MISMATCH` | `connectivity` |
| *(no class)* — `enable()` privilege-escalation failure is a plain `ValueError("Failed to enter enable mode...")` | `base_connection.py` `enable()` (~2063–2097) | `STATE_MISMATCH` | `resulting-state` |
| *(no exception)* — `send_command()` does NOT raise on a rejected command; the rejection is inline (`% Invalid input`, `% Unknown command`, `% Incomplete command`, `% Ambiguous command`) | device output | `COMMAND_REJECTED` | `command-acceptance` |
| Unmapped driver exception | — | `WORKER_ERROR` | `protocol-response` |

Corrections to the design doc's §9 table (which was explicitly NOT
VERIFIED):

- There is **NO class named `NetmikoReadTimeoutException`** in 4.8.0.
  The per-command read timeout raises `ReadTimeout`.
- There is **NO dedicated exception class for config-mode /
  privilege-escalation failure**. `enable()` raises a plain
  `ValueError`; `STATE_MISMATCH` is detected by that message.
- There is **NO Netmiko-specific SSH exception class**; the SSH
  failure signal is paramiko's `SSHException`.
- `NetmikoTimeoutException` is the **connect/session** timeout, not
  the per-command read timeout — the two are different classes with
  different kinds by phase.

The worker reports `failureCode` + a short detail; Core maps code →
failure kind authoritatively. The worker also includes its own
best-effort `failureKind` in the per-target result; Core re-maps
from the code. Exactly seven codes are emitted:
`NETMIKO_TIMEOUT`, `NETMIKO_AUTH_FAILED`, `NETMIKO_SSH_FAILED`,
`HOST_KEY_MISMATCH`, `COMMAND_REJECTED`, `STATE_MISMATCH`,
`WORKER_ERROR`.

Driver notes (verified from the 1.1.0 / 3.6.1 / 5.1.0 sdists):

- `nornir-netmiko` 1.1.0: connection plugin passes inventory
  `extras` straight to `ConnectHandler` (so `ssh_strict`,
  `alt_host_keys`, `conn_timeout`, `use_keys`, `allow_agent` reach
  Netmiko); task `netmiko_send_command(task, command_string,
  use_timing=False, enable=False, **kwargs)` returns
  `Result(result=output)`; kwargs reach `send_command` (so
  `read_timeout` is per-command). Platform map: `ios` →
  `cisco_ios`; `cisco_ios` passes through unmodified.
- `nornir` 3.6.1: `Nornir(inventory, runner=ThreadedRunner(num_workers=N))`,
  `nr.run(task, ...)`, `Host(name, hostname, port, username, password,
  platform, connection_options={"netmiko": ConnectionOptions(extras={...})})`.
  The runner is built with `num_workers=1` per job in Step 16
  (one target per job; Core sets the limits, never Nornir's
  default of 20).
- Netmiko 4.8.0 deprecates `delay_factor` in favour of `read_timeout`
  (removal slated for Netmiko 5). The worker uses `read_timeout`
  only. `conn_timeout` (default 10) is set from the job limits
  (default 15 s).

## Capabilities

| Capability | Commands (IOS-XE) | Notes |
|---|---|---|
| `inventory.collect` | `show version`, `show inventory`, `show ip interface brief` | Facts: platform, version, interfaces, serial. ntc-templates/textfsm where a template exists, else structured regex; raw output is evidence. |
| `config.fetch` | `show running-config`, `show startup-config` | Evidence kind `config`. |
| `config.backup` | same as fetch | Evidence kind `backup`; `backupSha256` in details. |
| `config.diff` | `show running-config` | Compares against `previousBackup` from the job message. Counts added/removed/changed lines + full diff as evidence. No previous backup → `completed`, `differs=null`, note `no-baseline`. A baseline is NEVER invented. Previous backup > 256 KiB inline → `not-supported`, reason `backup-too-large`. |

Diff counts: `added`/`removed` count added/removed lines;
`changed` counts replaced line-pairs (a `replace` opcode block
contributes `min(len(old), len(new))` pairs).

`configHashes.before`/`after` are null for all Step 16 capabilities
(read-only — Relay Design §4.4). `details.runningSha256` is the hash
of the config AS FETCHED from the device; the evidence ref hash is
the hash AS STORED (post-redaction). They differ exactly when the
secret scan redacted the artifact, and the redaction is recorded in
`redactionLog`.

## Redaction (§8)

- Library loggers (`nornir`, `netmiko`, `paramiko`,
  `ntc-templates`, `textfsm`, `scp`, `napalm`, `ncclient`) set to
  `CRITICAL` at startup.
- ALL Python logging goes through one scrubbing handler, stderr
  only, never stdout. No DEBUG logging in the worker.
- Patterns: password/secret/key/token assignments, PEM private-key
  blocks, SNMP communities, enable secrets, `username … password`
  assignments — plus an exact match against the job's credential
  value.
- Every result and every evidence artifact is secret-scanned before
  it leaves the worker; a hit replaces the span with `[REDACTED]`
  and is recorded in `redactionLog` (pattern + artifact + time).
  Redaction is conservative: a credential echoed inside a larger
  assignment is caught by the exact match first, then by the
  assignment patterns.
- The credential canary test (`tests/test_canary.py`, §8.3) runs the
  REAL scan + result path with a fake driver: the credential canary
  must appear NOWHERE (not even in evidence bodies); the config
  canary must appear ONLY in the raw evidence body, nowhere in the
  result JSON, event payloads, stderr logs, or the evidence index.

## Evidence (§4.5)

Per-job dir under the engine data dir (`evidenceDir` from the job
message), mode 0700, one file per artifact (0600), SHA-256 as
written. The result carries refs (id + SHA-256 + kind + name +
size) — never content. Limits: one body 10 MiB, total per job
50 MiB; over-limit → failed with `evidence-too-large` (a failed job
with a named reason, not a truncated success).

After the result, the buffer is pending-ack: the engine's
`evidence-ack` message (`{"kind": "evidence-ack", "jobId": ...}`)
deletes it. No ack within 60 s after job end → retained until the
job's `expiresAt`, then deleted by the retention sweep. A `cancel`
message aborts the in-flight job between commands and reports what
was done as evidence, never as success.

## Limits (§2.4, worker-side enforcement)

| Limit | Value | On breach |
|---|---|---|
| One protocol line | 1 MiB | inbound: dropped + logged; outbound: minimal `failed` result naming the limit |
| One evidence body | 10 MiB | failed, `evidence-too-large` |
| Total evidence per job | 50 MiB | failed, `evidence-too-large` |
| Per-target structured result | 64 KiB | target failed, `WORKER_ERROR`, naming the limit |
| Job wall-clock (backstop) | 10 min | checked between commands; Core enforces authoritatively |
| Previous backup inline | 256 KiB | `config.diff` → `not-supported`, `backup-too-large` |

## Pin decision (2026-12-02) — install status

**Pin decided: `nornir-netmiko==1.1.0`** (user decision 2026-12-02,
amending the approved 1.0.1 pin). The four approved pins are now
`nornir==3.6.1`, `nornir-netmiko==1.1.0`, `netmiko==4.8.0`,
`paramiko==5.1.0`. 1.1.0 (released 2026-11-29, Apache-2.0,
requires netmiko>=4.8.0 + nornir>=3.5.0, py ≥3.11) was verified
against the design's relied-upon API surface from its sdist
(SHA-256 `e734cc6fa3870145eaede574cd984f20a2467905f3cd8e61f0feb79aaed368f5`):
`netmiko_send_command(task, command_string, use_timing=False,
enable=False, **kwargs)` returning `Result(result=output)`, and
the connection plugin passing inventory `extras` straight to
`ConnectHandler`. The hash-pinned lockfile is
`relay/requirements-relay.lock` (generated from
`relay/requirements-relay.txt` after the pin decision).

Expected transitive tree (from PyPI `Requires-Dist` metadata,
2026-12-02 — EXPECTED, not a resolved lockfile; versions are
constraints, resolved by pip at install time):

- `nornir==3.6.1` → `ruamel-yaml>=0.17`
- `netmiko==4.8.0` → `ntc-templates>=3.1.0`, `paramiko>=3.5.1`,
  `pyserial>=3.3`, `pyyaml>=6.0.2`, `rich>=13.8`, `scp>=0.13.6`,
  `textfsm>=1.1.3`
- `nornir-netmiko==1.1.0` → `netmiko>=4.8.0`, `nornir>=3.5.0`
- `paramiko==5.1.0` → `bcrypt>=3.2`, `cryptography>=3.3`,
  `invoke>=2.0`, `pynacl>=1.5`
- Second level: `ntc-templates` → `textfsm>=1.1.0`; `scp` →
  `paramiko`; `rich` → `markdown-it-py>=2.2.0`,
  `pygments>=2.13.0,<3.0.0`; `markdown-it-py` → `mdurl~=0.1`;
  `cryptography` → `cffi>=2.0.0` (CPython), `typing-extensions`
  (Python < 3.11 only); `pynacl` → `cffi>=2.0.0`; `cffi` →
  `pycparser`; `bcrypt`, `invoke`, `ruamel-yaml`, `pyserial`,
  `pyyaml`, `textfsm` → no runtime deps.

Licence flags in the tree: `scp` is **LGPL-2.1-or-later** (second
copyleft-family licence in the tree after `paramiko` LGPL-2.1 —
record for the lockfile review; the Dependency Review doc's §2.6
LGPL checklist covers `paramiko` and applies in kind to `scp`).
`cryptography`/`cffi`/`pycparser` are the compiled (native-code)
transitives; `rich`/`pygments`/`markdown-it-py` arrive only as
Netmiko's output-formatting deps and are not used by the worker.

OSV advisory check for the four direct pins (2026-12-02, OSV API
`v1/querybatch`): **zero advisories** for `nornir 3.6.1`,
`netmiko 4.8.0`, `nornir-netmiko 1.1.0`, `paramiko 5.1.0`.
See Dependency Review §4 for the recorded result. (The pre-existing
`paramiko < 5.0.0` CVE-2026-44405 does not affect the 5.1.0 pin.)

## Tests

```sh
cd relay
python -m pytest tests/ -v
```

- The canary test MUST pass before any Relay ships.
- `test_failures.py` (real netmiko exception classes) SKIPS when
  netmiko is not installed — it never fake-passes. `test_inventory.py`
  likewise SKIPS without nornir.
- Live tests (`test_live_linux_ssh.py`, `test_live_drones.py`) are
  skipped unless `MOLECULE_RELAY_LIVE_TESTS=1` plus the target env
  (see the file headers). They run REAL jobs through the REAL driver
  and fail loudly on a real target — never simulated.
- Python 3.10+ compatible (no 3.12-only syntax).

## What is NOT verified (honest list)

- No live run: no venv exists (pin hold), so no test has run
  against installed nornir/netmiko/paramiko; the netmiko-dependent
  tests skip. The FakeDriver tests run the real worker path but
  not a real SSH session.
- No live Kafka, no live host DB upgrade — out of scope for this
  worker (no broker/producer exists; OPEN-13 stands).
- The 10-minute wall-clock backstop is enforced between commands;
  a single blocking socket call is bounded by `conn_timeout` /
  `read_timeout`, not by the wall clock.
- Python strings cannot be reliably zeroized (Threat Model T5):
  credential drop is best-effort reference removal.
- The live-test stub-SSH behaviour for stage (a) (Linux host) is
  documented in `test_live_linux_ssh.py`; a stock Linux shell
  rejects the IOS-XE read commands by design.
