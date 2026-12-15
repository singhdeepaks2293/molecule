#!/usr/bin/env python3
"""Fake Relay worker for Step 16 integration tests (stdlib only).

Speaks the real NDJSON stdio protocol (Relay Design §3) so the
engine's supervisor, signing, dispatch and evidence paths are
exercised for real — it is a TEST DOUBLE, never shipped and never
reachable from production code:

  * reads the 32-byte per-launch HMAC key from fd 3,
  * emits a heartbeat immediately, then every 5 s while idle,
  * reads job lines on stdin, VERIFIES the envelope signature and
    validates the job message the way the real worker does
    (credential.password, endpoint.platform, expectedHostKey,
    allowedTargets) — a validation failure is LOUD: it prints
    FAKE-WORKER-VALIDATION-FAILED to stderr and exits 2, so an
    engine bug fails the test instead of being masked as a worker
    failure,
  * acknowledges, sends one progress phase, writes ASCII evidence
    files into the evidenceDir the engine hands it, and emits a
    signed result (HMAC-SHA256 over the canonical result without
    `sig`, same canonicalization as the engine: sort_keys,
    separators (",", ":"), ensure_ascii=False).

Evidence content is ASCII only, so the engine's lossy-UTF-8 hash
(`sha256_hex(from_utf8_lossy(bytes))`) equals the raw sha256 of the
bytes written — the integration test asserts stored bytes hash ==
reported sha256 on both sides.

No device is ever contacted: facts and output are canned per
capability (inventory.collect reports ios-xe / DRN-9300 facts;
config.fetch / config.backup report canned output). Cancel lines
are ignored — fake jobs complete instantly, so there is never an
in-flight job to cancel.

Test modes: FAKE_WORKER_FACTS_SHAPE selects the emitted facts
shape — three-layer (default, the v1 contract), details-only
(legacy flat facts under details.facts only), none (no facts:
engine must fail the target closed), malformed (unknown
schema_version: engine must fail the target closed). See
three_layer_facts() and run_job().

Issue #16 test modes (env-selected, per engine — set on the
engine spawn's env, never process-global):
  FAKE_WORKER_REJECT — reject every dispatch with this reason
    key (a signed `rejected` result, dispatchId echoed).
  FAKE_WORKER_REJECT_BY_TARGET_INDEX — "0:reason,1:reason": the
    reason per dispatch index within a job (0-based, dispatch
    order); overrides FAKE_WORKER_REJECT for listed indexes.
  FAKE_WORKER_NONCE_REPLAY=1 — track seen nonces (the real
    worker's check 3); a repeated nonce is rejected with
    nonce-replay before any other check. A rejection never
    consumes the nonce (recorded only on acceptance), so a
    rejected dispatch can be re-dispatched without tripping
    replay — exactly like the real worker.
  FAKE_WORKER_SILENT_FIRST_DISPATCH=1 — accept the first job line
    (record its nonce) then stay silent for
    FAKE_WORKER_SILENT_SECONDS (default 25) and emit NOTHING for
    it, so the engine re-dispatches at its 20 s ack timeout; the
    replay then trips the nonce check above.
  FAKE_WORKER_STALE_RESULT — "duplicate" (re-emit the identical
    result line after the real one), "conflict" (after a rejected
    result, emit a completed result for the same dispatchId),
    "wrong-id" (before the real result, emit a result with a
    random dispatchId), "wrong-job" (before the real result, emit
    a result for jobId "job_unknown").
  FAKE_WORKER_NO_DISPATCH_ID=1 — emit results without dispatchId
    (the engine must fail the job MALFORMED_RESULT).
  FAKE_WORKER_BAD_SIG=1 — sign results with a wrong key (the
    engine must fail the job MALFORMED_RESULT).
  FAKE_WORKER_REJECT_MALFORMED — "unknown-reason" |
    "oversized-details" | "prohibited-summary" |
    "with-capability-results": a rejected result that violates
    the engine's rejection validation (must fail
    MALFORMED_RESULT).
  FAKE_WORKER_DISPATCH_LOG=<path> — append "jobId dispatchId"
    per received job line, so tests can assert the ack-timeout
    re-dispatch carried a fresh dispatchId.
"""

import hashlib
import hmac
import json
import os
import sys
import threading
import time
import uuid
from datetime import datetime, timezone

PROTOCOL = "molecule.relay/1"

# The real worker's capability table for ios-xe (Relay Design §3 /
# relay/molecule_relay/envelope.py CAPABILITIES_BY_PLATFORM). The
# fake worker knows ios-xe only — the integration tests use ios-xe.
# Issue #17: the fake worker also advertises + serves eos and
# fortios (the same read-only lab set as the real worker), so the
# engine's submit-time advertisement validation (plan §5.2) is
# exercised for real — a fake worker that never advertised would
# make every submit fail closed. FAKE_WORKER_PLATFORM selects the
# platform the fake worker emulates for facts + canned outputs
# ("ios-xe" default, "fortios" for the FortiOS engine tests); the
# advertised set always covers all three platforms, exactly like
# the real worker's CAPABILITIES_BY_PLATFORM.
CAPABILITIES_BY_PLATFORM = {
    # precheck.run is Step 17: the engine dispatches it the same way
    # as the Step 16 read-only capabilities, with planRef = the pack
    # version id (non-null) and a precheck payload of checks[] +
    # templates[] (see run_precheck below).
    "ios-xe": {"inventory.collect", "config.fetch", "config.backup", "config.diff", "precheck.run", "config.apply"},
    "eos": {"inventory.collect", "config.fetch", "config.backup", "config.diff", "precheck.run", "config.apply"},
    "fortios": {"inventory.collect", "config.fetch", "config.backup", "config.diff", "precheck.run"},
}

# Fake worker version, advertised on every heartbeat (the engine
# validates the advertisement payload and surfaces the version in
# relay.health; the value only needs to identify this test double).
FAKE_WORKER_VERSION = "0.1.0-fake"


def advertisement():
    """The heartbeat capability advertisement (issue #17, plan §5.2):
    workerVersion + the platform -> sorted capability list map,
    derived from CAPABILITIES_BY_PLATFORM (single source of truth)."""
    return {
        "workerVersion": FAKE_WORKER_VERSION,
        "capabilities": {
            platform: sorted(caps)
            for platform, caps in sorted(CAPABILITIES_BY_PLATFORM.items())
        },
    }

def _state_path():
    return os.environ.get("FAKE_WORKER_STATE_FILE") or None

def _applied_lines():
    path = _state_path()
    if path and os.path.exists(path):
        with open(path, encoding="utf-8") as fh:
            return fh.read()
    return ""

def _record_applied(text):
    path = _state_path()
    if path:
        with open(path, "a", encoding="utf-8") as fh:
            fh.write(text)

FACTS = {
    "platform": "ios-xe",
    "platformVersion": "17.12.1",
    "model": "DRN-9300",
    "serial": "FAKE-SERIAL-001",
}

# FortiOS facts (issue #17): the §3.2 three-layer shape, canned from
# the real Drones DRN-FGT values (serial is a fake-worker value, not
# a real device serial — the live test uses the real DRN-FGT-000001).
FORTIOS_FACTS = {
    "platform": "fortios",
    "platformVersion": "v7.4.1,build2463,230830 (GA.F)",
    "model": "DRN-FGT",
    "serial": "FAKE-FGT-001",
}


def fake_platform():
    """The platform this fake worker emulates (FAKE_WORKER_PLATFORM
    env; "ios-xe" default). Only the facts + canned outputs change —
    the advertised set always covers all three platforms."""
    return os.environ.get("FAKE_WORKER_PLATFORM", "ios-xe") or "ios-xe"


def three_layer_facts_fortios():
    """The v1 three-layer facts object for fortios (plan §3.2),
    canned from FORTIOS_FACTS — the shape the real worker builds."""
    return {
        "schema_version": 1,
        "vendor": "fortinet",
        "platform": "fortios",
        "common": {
            "model": FORTIOS_FACTS["model"],
            "serial_number": FORTIOS_FACTS["serial"],
            "os_version": FORTIOS_FACTS["platformVersion"],
            "hostname": "DRN-FGT",
            "interfaces": [
                {"name": "port1", "ip_address": "10.0.0.1", "status": "up", "protocol": ""},
                {"name": "port2", "ip_address": "10.0.1.1", "status": "up", "protocol": ""},
                {"name": "port3", "ip_address": "0.0.0.0", "status": "up", "protocol": ""},
            ],
            "management_addresses": ["10.0.0.1", "10.0.1.1"],
            "hardware_inventory": [
                {"model": FORTIOS_FACTS["model"], "serial_number": FORTIOS_FACTS["serial"]}
            ],
            "software_inventory": [
                {"name": "fortios", "version": FORTIOS_FACTS["platformVersion"]}
            ],
        },
        "vendor_specific": {"fortinet": {"fortios": {
            "get_system_status": {
                "operation_mode": "NAT",
                "current_virtual_domain": "root",
                "max_virtual_domains": "10",
                "virtual_domains_status": "1 in NAT mode, 0 in TP mode",
                "virtual_domain_configuration": "disable",
                "fips_cc_mode": "disable",
                "ha_mode": "standalone",
                "branch_point": "2463",
                "release_version": "7.4.1",
                "bios_version": "05000000",
            },
            "get_system_interface": [
                {"name": "port1", "mode": "static", "type": "physical", "mtu": "1500",
                 "speed": "auto", "role": "wan", "allowaccess": "ping https ssh"},
                {"name": "port2", "mode": "static", "type": "physical", "mtu": "1500",
                 "speed": "auto", "role": "lan", "allowaccess": "ping https ssh"},
                {"name": "port3", "mode": "static", "type": "physical", "mtu": "1500",
                 "speed": "auto", "role": "dmz", "allowaccess": ""},
            ],
        }}},
        "source": {
            "collection_method": "ssh",
            "commands": ["get system status", "get system interface"],
            "vdom_scope": "global-only",
            "raw_inventory": {
                "get_system_status": {
                    "regex_facts": {
                        "model": FORTIOS_FACTS["model"],
                        "version": FORTIOS_FACTS["platformVersion"],
                        "serial": FORTIOS_FACTS["serial"],
                        "hostname": "DRN-FGT",
                    },
                    "ntc_rows": None,
                },
                "get_system_interface": [],
            },
        },
    }


def three_layer_facts():
    """The v1 three-layer facts object (Relay Design §4.4, issue
    #13), canned from FACTS — the shape the real worker builds.
    Dispatches on FAKE_WORKER_PLATFORM (fortios -> the §3.2 shape)."""
    if fake_platform() == "fortios":
        return three_layer_facts_fortios()
    return {
        "schema_version": 1,
        "vendor": "cisco",
        "platform": "ios-xe",
        "common": {
            "model": FACTS["model"],
            "serial_number": FACTS["serial"],
            "os_version": FACTS["platformVersion"],
            "interfaces": [],
            "management_addresses": [],
            "hardware_inventory": [
                {"model": FACTS["model"], "serial_number": FACTS["serial"]}
            ],
            "software_inventory": [
                {"name": "ios-xe", "version": FACTS["platformVersion"]}
            ],
        },
        "vendor_specific": {"cisco": {"ios-xe": {}}},
        "source": {
            "collection_method": "ssh",
            "commands": ["show version", "show inventory", "show ip interface brief"],
            "raw_inventory": {},
        },
    }

OUT_LOCK = threading.Lock()
SEQ = [0]


def emit(obj, add_seq=True):
    """Write one NDJSON protocol line, flush, thread-safe.

    Results are signed BEFORE emit, so they must not gain a
    `seq` field after signing (the engine verifies the signature
    over everything except `sig`) — pass add_seq=False for them.
    The engine does not check a result seq."""
    if add_seq:
        SEQ[0] += 1
        obj.setdefault("seq", SEQ[0])
    line = json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
    with OUT_LOCK:
        sys.stdout.write(line + "\n")
        sys.stdout.flush()


def canonical(obj):
    return json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def sign(key, obj):
    return hmac.new(key, canonical(obj).encode("utf-8"), hashlib.sha256).hexdigest()


def sign_result(key, obj):
    """Sign a RESULT (not an envelope): FAKE_WORKER_BAD_SIG=1
    signs with a wrong key, so the engine must fail the job
    MALFORMED_RESULT. Envelope verification keeps using sign()
    with the real key."""
    if os.environ.get("FAKE_WORKER_BAD_SIG") == "1":
        return hmac.new(b"Z" * 32, canonical(obj).encode("utf-8"), hashlib.sha256).hexdigest()
    return sign(key, obj)


def next_seq():
    SEQ[0] += 1
    return SEQ[0]


# --- issue #16 test-mode state (per worker process) ---
# Nonces accepted so far (FAKE_WORKER_NONCE_REPLAY=1 only).
SEEN_NONCES = set()
# Whether the silent-first dispatch already ran.
SILENT_DONE = [False]
# Dispatch index per job id (FAKE_WORKER_REJECT_BY_TARGET_INDEX).
JOB_DISPATCH_COUNT = {}


def dispatch_id_of(msg):
    envelope = msg.get("envelope") or {}
    return envelope.get("dispatchId")


def log_dispatch(msg, envelope):
    path = os.environ.get("FAKE_WORKER_DISPATCH_LOG") or ""
    if not path:
        return
    try:
        with open(path, "a", encoding="utf-8") as fh:
            fh.write("%s %s\n" % (envelope.get("jobId"), envelope.get("dispatchId")))
    except OSError:
        pass


def result_base(msg, envelope, ci_id, status):
    """Common result skeleton: the dispatchId echo (issue #16)
    and a seq assigned BEFORE signing (the engine's rejection
    validation requires a positive-integer seq)."""
    now = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    result = {
        "protocol": PROTOCOL,
        "kind": "result",
        "jobId": envelope["jobId"],
        "seq": next_seq(),
        "status": status,
        "failureKind": None,
        "failureCode": None,
        "capabilityResults": [],
        "evidenceRefs": [],
        "redactionLog": [],
        "startedAt": now,
        "finishedAt": now,
    }
    if os.environ.get("FAKE_WORKER_NO_DISPATCH_ID") != "1":
        did = dispatch_id_of(msg)
        if did:
            result["dispatchId"] = did
    return result


def emit_rejected(key, msg, envelope, ci_id, reason):
    """Emit a signed `rejected` result for this dispatch (no ack,
    no progress — like the real worker, a rejection is the first
    and only line for the dispatch)."""
    result = result_base(msg, envelope, ci_id, "rejected")
    result["reason"] = reason
    details = {}
    if reason == "unsupported-capability":
        details = {"platform": (msg.get("endpoint") or {}).get("platform")}
    elif reason == "malformed-envelope":
        details = {"missingField": "nonce"}
    malformed = os.environ.get("FAKE_WORKER_REJECT_MALFORMED") or ""
    if malformed == "unknown-reason":
        result["reason"] = "bogus-reason"
    elif malformed == "oversized-details":
        details = {"platform": "fortios", "padding": "x" * 5000}
    elif malformed == "prohibited-summary":
        result["summary"] = "worker exception text that must never be trusted"
    elif malformed == "with-capability-results":
        result["capabilityResults"] = [{
            "ciId": ci_id,
            "status": "completed",
            "failureKind": None,
            "failureCode": None,
            "evidenceRefs": [],
            "summary": "should not be here",
        }]
    result["details"] = details
    result["sig"] = sign_result(key, result)
    emit(result, add_seq=False)
    return result


def emit_stale_before(key, msg, envelope, ci_id):
    """Emit a stale result BEFORE the real one (wrong-id /
    wrong-job): signed with the real key, so the engine's
    dispatchId matching (not the signature) is what ignores it."""
    mode = os.environ.get("FAKE_WORKER_STALE_RESULT") or ""
    if mode == "wrong-id":
        result = result_base(msg, envelope, ci_id, "completed")
        result["dispatchId"] = str(uuid.uuid4())
        result["sig"] = sign_result(key, result)
        emit(result, add_seq=False)
    elif mode == "wrong-job":
        result = result_base(msg, envelope, ci_id, "completed")
        result["jobId"] = "job_unknown"
        result["dispatchId"] = str(uuid.uuid4())
        result["sig"] = sign_result(key, result)
        emit(result, add_seq=False)


def emit_stale_after(key, msg, envelope, ci_id, result):
    """Emit a stale result AFTER the real one: "duplicate"
    re-emits the identical line; "conflict" emits a completed
    result for the same dispatchId."""
    mode = os.environ.get("FAKE_WORKER_STALE_RESULT") or ""
    if mode == "duplicate":
        emit(result, add_seq=False)
    elif mode == "conflict":
        second = result_base(msg, envelope, ci_id, "completed")
        second["sig"] = sign_result(key, second)
        emit(second, add_seq=False)


def reject_reason_for(job_id):
    """The rejection reason for this dispatch, if any: per-index
    selection first, then the blanket FAKE_WORKER_REJECT."""
    n = JOB_DISPATCH_COUNT.get(job_id, 0)
    JOB_DISPATCH_COUNT[job_id] = n + 1
    by_index = os.environ.get("FAKE_WORKER_REJECT_BY_TARGET_INDEX") or ""
    for part in by_index.split(","):
        if not part.strip():
            continue
        idx, _, reason = part.partition(":")
        if idx.strip() == str(n):
            return reason.strip()
    blanket = os.environ.get("FAKE_WORKER_REJECT") or ""
    return blanket or None


def fail_validation(detail):
    print(f"FAKE-WORKER-VALIDATION-FAILED: {detail}", file=sys.stderr, flush=True)
    sys.exit(2)


def read_key():
    """Read exactly 32 bytes from fd 3 (the per-launch HMAC key)."""
    key = b""
    while len(key) < 32:
        try:
            chunk = os.read(3, 32 - len(key))
        except OSError as exc:
            print(f"FAKE-WORKER: cannot read fd 3: {exc}", file=sys.stderr, flush=True)
            sys.exit(2)
        if not chunk:
            print("FAKE-WORKER: fd 3 closed before 32 key bytes arrived", file=sys.stderr, flush=True)
            sys.exit(2)
        key += chunk
    return key


def heartbeat_loop(stop):
    while not stop.is_set():
        emit({"protocol": PROTOCOL, "kind": "heartbeat", "state": "idle", **advertisement()})
        stop.wait(5.0)


def validate_job_message(key, msg):
    """Mirror the real worker's validate_job_message (envelope.py):
    signature first, then the required job-message fields. Returns
    (envelope, target_ci_id)."""
    if msg.get("protocol") != PROTOCOL or msg.get("kind") != "job":
        fail_validation(f"expected a {PROTOCOL} job line, got kind={msg.get('kind')!r}")
    envelope = msg.get("envelope")
    if not isinstance(envelope, dict):
        fail_validation("job message has no envelope object")
    sig = envelope.get("sig")
    if not isinstance(sig, str) or not sig:
        fail_validation("envelope has no sig")
    unsigned = {k: v for k, v in envelope.items() if k != "sig"}
    if not hmac.compare_digest(sign(key, unsigned), sig):
        fail_validation("envelope signature verification failed")
    # Check 4 (envelope.py): relayGroup must be this worker's group.
    # The worker reads MOLECULE_RELAY_GROUP (default "rg-lab") from
    # the environment it inherits at spawn; the engine must name
    # that group in the envelope — NOT the job's CI rollout group
    # (grp_…). Missing this check is what let the engine's
    # wrong-relay-group bug pass every verify run (Drones live test
    # 2026-12-03).
    worker_group = os.environ.get("MOLECULE_RELAY_GROUP", "rg-lab") or "rg-lab"
    if envelope.get("relayGroup") != worker_group:
        fail_validation(
            f"envelope relayGroup {envelope.get('relayGroup')!r} is not this worker's group {worker_group!r}"
        )
    for field in ("jobId", "idempotencyKey", "capability", "target", "expiresAt", "nonce"):
        if envelope.get(field) in (None, ""):
            fail_validation(f"envelope missing required field {field}")
    target = envelope.get("target") or {}
    ci_id = target.get("ciId")
    if not ci_id:
        fail_validation("envelope.target has no ciId")
    credential = msg.get("credential")
    if not isinstance(credential, dict):
        fail_validation("job message has no credential object")
    if not credential.get("username"):
        fail_validation("credential has no username")
    if not credential.get("password"):
        fail_validation("credential has no password (engine must send password, not value)")
    endpoint = msg.get("endpoint")
    if not isinstance(endpoint, dict):
        fail_validation("job message has no endpoint object")
    if not endpoint.get("address"):
        fail_validation("endpoint has no address")
    platform = endpoint.get("platform")
    if not platform or platform == "unknown":
        fail_validation("endpoint has no usable platform (engine must send endpoint.platform)")
    capability = envelope.get("capability")
    allowed_for_platform = CAPABILITIES_BY_PLATFORM.get(platform, set())
    if capability not in allowed_for_platform:
        fail_validation(f"capability {capability!r} is not supported on platform {platform!r}")
    expected = msg.get("expectedHostKey")
    if not isinstance(expected, dict):
        fail_validation("job message has no expectedHostKey object")
    if not expected.get("algorithm") or not expected.get("fingerprint"):
        fail_validation("expectedHostKey needs algorithm + fingerprint")
    allowed = msg.get("allowedTargets")
    if not isinstance(allowed, list) or not allowed:
        fail_validation("allowedTargets must be a non-empty list")
    if ci_id not in allowed:
        fail_validation(f"target ciId {ci_id!r} is not in allowedTargets {allowed!r}")
    evidence_dir = msg.get("evidenceDir")
    # Mirror the real worker's validate_job_message (envelope.py):
    # presence + non-empty string only. The real worker's
    # EvidenceBuffer recreates a missing dir (makedirs
    # exist_ok=True), so a LATE line — one whose buffer dir the
    # engine already deleted when its job expired — must not kill
    # the worker here: the result is stale for the engine anyway,
    # and the worker process is shared with the next job (issue
    # #16, §9.2 item 6).
    if not evidence_dir or not isinstance(evidence_dir, str):
        fail_validation(f"evidenceDir {evidence_dir!r} is not a non-empty string")
    return envelope, ci_id


# Canned command outputs for precheck.run (ios-xe). These mirror the
# Drones facts the coordinator fixed for the engine:
#   * `show inventory` is REJECTED by both Drones flavours (there is no
#     `show inventory` in drones-core) — inventory.collect fails
#     honestly with COMMAND_REJECTED; the fake worker returns a
#     collection_failed record for that command only, the other
#     commands' records are still collected.
#   * `show startup-config` on a fresh Drones router returns the
#     literal text "No startup-config saved yet. Use 'write memory'."
#     — real device output, not an error.
# The canned running-config satisfies the seeded Appendix A
# password-encryption pack: `service password-encryption` is present,
# every username secret is type 6 or 9, no `password 0 ` / `password 7 `
# lines. (The pack's type-5 ban is provisional pending OPEN-C-7; the
# canned config has no type-5 line either way.)
SHOW_VERSION = """Cisco IOS Software, C800 Software (C800-UNIVERSALK9-M), Version 15.2(4)M6a, RELEASE SOFTWARE (fc1)
Technical Support: http://www.cisco.com/techsupport
Copyright (c) 1986-2014 by Cisco Systems, Inc.
Compiled Thu 05-Jun-14 12:00 by prod_rel_team

ROM: System Bootstrap, Version 15.0(1r)M16, RELEASE SOFTWARE (fc1)

lab-router uptime is 1 day, 2 hours, 3 minutes
System returned to ROM by reload at 12:00:00 UTC Mon Jan 1 2024
System restarted at 12:00:00 UTC Mon Jan 1 2024
System image file is "flash:c800-universalk9-mz.SPA.152-4.M6a.bin"
Last reload reason: reload

Cisco CISCO881-SEC-K9 (revision 1.0) with 256K/256K bytes of memory.
Processor board ID FTX12345678
2 FastEthernet interfaces
1 Virtual Private Network (VPN) Module
256K bytes of non-volatile configuration memory.
Configuration register is 0x2102
"""

SHOW_IP_INTERFACE_BRIEF = """Interface              IP-Address      OK? Method Status                Protocol
GigabitEthernet1     10.0.0.1        YES manual up                    up
GigabitEthernet2     unassigned      YES unset  administratively down down
Loopback0            192.168.0.1     YES manual up                    up
"""

SHOW_RUNNING_CONFIG = """! canned running-config (fake worker)
service password-encryption
hostname lab-router
username admin secret 9 $9$fakehashadmin000000000000000000
username ops secret 6 $6$fakehashops00000000000000000000
interface GigabitEthernet1
 ip address 10.0.0.1 255.255.255.0
 no shutdown
!
end
"""

SHOW_STARTUP_CONFIG = "No startup-config saved yet. Use 'write memory'.\n"



# FortiOS canned outputs (issue #17): the REAL Drones DRN-FGT
# outputs captured live 2026-12-04 (mol-f17/get-system-status.txt,
# mol-f17/get-system-interface.txt, and the device backup file).
# The precheck path parses these with the seeded FortiOS templates.
FORTIOS_GET_SYSTEM_STATUS = """Version: DRN-FGT v7.4.1,build2463,230830 (GA.F)
Virus-DB: 0.00000(2001-01-01 00:00)
Extended DB: 0.00000(2001-01-01 00:00)
IPS-DB: 0.00000(2001-01-01 00:00)
FortiClient application signature package: 0.00000(2001-01-01 00:00)
Serial-Number: DRN-FGT-000001
BIOS version: 05000000
Log hard disk: Not available
Hostname: DRN-FGT
Operation Mode: NAT
Current virtual domain: root
Max number of virtual domains: 10
Virtual domains status: 1 in NAT mode, 0 in TP mode
Virtual domain configuration: disable
FIPS-CC mode: disable
Current HA mode: standalone
Branch point: 2463
Release Version Information: 7.4.1
System time: Thu Dec 3 19:18:40 2026
Security Level: Low
Firmware Signature: certified
Last reboot reason: power on
Uptime: 0d 0h 0m 9s
Firewall policies: 0"""

FORTIOS_GET_SYSTEM_INTERFACE = """== [ port1 ]
name: port1 mode: static ip: 10.0.0.1 255.255.255.0 status: up type: physical mtu: 1500 speed: auto allowaccess: ping https ssh role: wan netbios-forward: disable ring-rx: 0 ring-tx: 0 netflow-sampler: disable sflow-sampler: disable src-check: enable explicit-web-proxy: disable wccp: disable drop-fragment: disable mtu-override: disable
== [ port2 ]
name: port2 mode: static ip: 10.0.1.1 255.255.255.0 status: up type: physical mtu: 1500 speed: auto allowaccess: ping https ssh role: lan netbios-forward: disable ring-rx: 0 ring-tx: 0 netflow-sampler: disable sflow-sampler: disable src-check: enable explicit-web-proxy: disable wccp: disable drop-fragment: disable mtu-override: disable
== [ port3 ]
name: port3 mode: static ip: 0.0.0.0 0.0.0.0 status: up type: physical mtu: 1500 speed: auto role: dmz netbios-forward: disable ring-rx: 0 ring-tx: 0 netflow-sampler: disable sflow-sampler: disable src-check: enable explicit-web-proxy: disable wccp: disable drop-fragment: disable mtu-override: disable"""

FORTIOS_SHOW_FULL_CONFIGURATION = """config system global
    set hostname DRN-FGT
end
config system interface
edit "port1"
    set mode static
    set ip 10.0.0.1 255.255.255.0
    set allowaccess ping https ssh
    set status up
    set type physical
    set speed auto
    set role wan
    next
edit "port2"
    set mode static
    set ip 10.0.1.1 255.255.255.0
    set allowaccess ping https ssh
    set status up
    set type physical
    set speed auto
    set role lan
    next
edit "port3"
    set mode static
    set status up
    set type physical
    set speed auto
    set role dmz
    next
end
config system console
    set output standard
    set login enable
    set fortiexplorer disable
end
config system admin
edit "admin"
    set accprofile super_admin
    set password ENC sha256$drones$9be45b2940e464ce2b28cfb1f4f6b365375fd18cd187936ad3959d02b271d3db
    set vdom root
    set wildcard disable
    set remote-auth disable
    set force-password-change disable
    set two-factor disable
    set accprofile-override disable
    next
end
config system accprofile
edit "super_admin"
    set secfabgrp read-write
    set ftviewgrp read-write
    set authgrp read-write
    set sysgrp read-write
    set netgrp read-write
    set loggrp read-write
    set fwgrp read-write
    set vpngrp read-write
    set utmgrp read-write
    set wanoptgrp read-write
    set wifi read-write
    set admintimeout-override disable
    set cli-diagnose disable
    set cli-get disable
    set cli-show disable
    set cli-exec disable
    set cli-config disable
    next
edit "prof_admin"
    set secfabgrp none
    set ftviewgrp none
    set authgrp read
    set sysgrp read-write
    set netgrp read-write
    set loggrp read
    set fwgrp read
    set vpngrp none
    set utmgrp none
    set wanoptgrp none
    set wifi none
    set admintimeout-override disable
    set cli-diagnose disable
    set cli-get disable
    set cli-show disable
    set cli-exec disable
    set cli-config disable
    next
end
config user radius
end
config user tacacs+
end
config user group
end
config firewall address
edit "all"
    set type ipmask
    set subnet 0.0.0.0 0.0.0.0
    set visibility enable
    next
end
config firewall addrgrp
end
config firewall service custom
edit "ALL"
    set protocol ALL
    set visibility enable
    next
edit "HTTP"
    set protocol TCP/UDP/SCTP
    set tcp-portrange 80
    set visibility enable
    next
edit "HTTPS"
    set protocol TCP/UDP/SCTP
    set tcp-portrange 443
    set visibility enable
    next
edit "DNS"
    set protocol TCP/UDP/SCTP
    set tcp-portrange 53
    set udp-portrange 53
    set visibility enable
    next
edit "PING"
    set protocol ICMP
    set icmptype 8
    set icmpcode 0
    set visibility enable
    next
edit "FTP"
    set protocol TCP/UDP/SCTP
    set tcp-portrange 21
    set visibility enable
    next
edit "SSH"
    set protocol TCP/UDP/SCTP
    set tcp-portrange 22
    set visibility enable
    next
edit "TELNET"
    set protocol TCP/UDP/SCTP
    set tcp-portrange 23
    set visibility enable
    next
end
config firewall service group
end
config firewall policy
end
"""

CANNED_OUTPUTS = {
    "show version": SHOW_VERSION,
    "show ip interface brief": SHOW_IP_INTERFACE_BRIEF,
    "show running-config": SHOW_RUNNING_CONFIG,
    "show startup-config": SHOW_STARTUP_CONFIG,
    "get system status": FORTIOS_GET_SYSTEM_STATUS,
    "get system interface": FORTIOS_GET_SYSTEM_INTERFACE,
    "show full-configuration": FORTIOS_SHOW_FULL_CONFIGURATION,
}

# Commands whose raw text is sensitive: the worker OMITS the rawText
# key entirely (never an empty string) and the engine stores rows +
# raw_sha256 only. Mirrors checks.SENSITIVE_COMMANDS in the engine.
SENSITIVE_COMMANDS = {"show running-config", "show startup-config", "show full-configuration"}

# collect value -> commands, mirroring the engine's collect_commands.
COLLECT_COMMANDS = {
    "config.running": ["show running-config"],
    "config.backup": ["show running-config"],
    "inventory": ["show version", "show inventory", "show ip interface brief"],
    "reachability": [],
}

# FortiOS collect mapping (issue #17): the same collects, FortiOS
# commands — `show full-configuration` is the running-config
# equivalent; there is no `show inventory` on FortiOS.
FORTIOS_COLLECT_COMMANDS = {
    "config.running": ["show full-configuration"],
    "config.backup": ["show full-configuration"],
    "inventory": ["get system status", "get system interface"],
    "reachability": [],
}


def collect_commands(collect):
    """collect value -> commands for the emulated platform."""
    table = FORTIOS_COLLECT_COMMANDS if fake_platform() == "fortios" else COLLECT_COMMANDS
    return table.get(collect)


def parse_with_template(body, output):
    """Parse `output` with a TextFSM template body, using the real
    textfsm library when importable (the verify script runs this
    worker with the Step 16 venv Python, which has textfsm 2.1.1).
    Returns (rows, headers) or raises ImportError when the runtime
    is missing — the caller turns that into the contract's
    parser_runtime_missing record (never a faked parse)."""
    import io
    import textfsm

    fsm = textfsm.TextFSM(io.StringIO(body))
    rows = fsm.ParseText(output)
    headers = list(fsm.header)
    return [dict(zip(headers, [str(v) for v in row])) for row in rows]


def run_precheck(key, msg, envelope, ci_id):
    """precheck.run: validate the Step 17 contract, then return one
    collection record per (check, command) in
    capabilityResults[0].details.collections, exactly as the real
    worker does (coordinator follow-up 2)."""
    job_id = envelope["jobId"]
    evidence_dir = msg["evidenceDir"]
    now = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")

    def fail_result(failure_kind, failure_code, summary):
        result = {
            "protocol": PROTOCOL,
            "kind": "result",
            "jobId": job_id,
            "seq": next_seq(),
            "status": "failed",
            "failureKind": failure_kind,
            "failureCode": failure_code,
            "capabilityResults": [
                {
                    "ciId": ci_id,
                    "status": "failed",
                    "failureKind": failure_kind,
                    "failureCode": failure_code,
                    "evidenceRefs": [],
                    "summary": summary,
                }
            ],
            "evidenceRefs": [],
            "redactionLog": [],
            "startedAt": now,
            "finishedAt": now,
        }
        if os.environ.get("FAKE_WORKER_NO_DISPATCH_ID") != "1":
            did = dispatch_id_of(msg)
            if did:
                result["dispatchId"] = did
        result["sig"] = sign_result(key, result)
        emit(result, add_seq=False)

    # planRef is non-null and required; null -> the worker rejects
    # the job (plan-required). A job-level failure, not a per-check
    # result — the engine surfaces it as a job failure.
    if not envelope.get("planRef"):
        fail_result("protocol-response", "plan-required",
                    "precheck.run requires a non-null planRef (pack version id)")
        return
    # The check specs and templates ride on the job message top
    # level (msg["checks"] / msg["templates"]) — the same contract
    # as the real worker (envelope.py validate_job_message).
    checks = msg.get("checks")
    templates = msg.get("templates")
    if not isinstance(checks, list) or not checks:
        fail_result("protocol-response", "plan-required",
                    "precheck payload has no checks[]")
        return
    if not isinstance(templates, list):
        fail_result("protocol-response", "plan-required",
                    "precheck payload has no templates[]")
        return
    # Template hash mismatch refuses the WHOLE job fail-closed.
    for tpl in templates:
        body = tpl.get("body") or ""
        expect = tpl.get("templateSha256") or ""
        if hashlib.sha256(body.encode("utf-8")).hexdigest() != expect:
            fail_result("protocol-response", "TEMPLATE_HASH_MISMATCH",
                        f"template {tpl.get('templateId')!r} body does not match templateSha256")
            return

    emit({"protocol": PROTOCOL, "kind": "acknowledged", "jobId": job_id})
    emit({"protocol": PROTOCOL, "kind": "progress", "jobId": job_id, "phase": "collecting"})

    collections = []
    for check in checks:
        name = check.get("name") or ""
        collect = check.get("collect") or ""
        parse = check.get("parse") or "raw"
        parse_name = parse[8:] if isinstance(parse, str) and parse.startswith("textfsm:") else parse
        commands = collect_commands(collect)
        if commands is None:
            collections.append({
                "checkName": name, "command": collect, "status": "collection_failed",
                "rawSha256": hashlib.sha256(b"").hexdigest(),
                "errorKind": "command-acceptance", "errorCode": "unknown-collect",
            })
            continue
        if collect == "reachability":
            # auth/facts appear only on reachability records.
            facts = FORTIOS_FACTS if fake_platform() == "fortios" else FACTS
            collections.append({
                "checkName": name, "command": "reachability", "status": "collected",
                "rawSha256": hashlib.sha256(b"").hexdigest(),
                "auth": True, "facts": dict(facts),
            })
            continue
        for command in commands:
            record = {"checkName": name, "command": command}
            if command == "show inventory":
                # Drones truth: no `show inventory` in drones-core,
                # so this command is rejected — only this command's
                # records fail; the other commands still collect.
                record["status"] = "collection_failed"
                record["rawSha256"] = hashlib.sha256(b"").hexdigest()
                record["errorKind"] = "command-acceptance"
                record["errorCode"] = "COMMAND_REJECTED"
                collections.append(record)
                continue
            output = CANNED_OUTPUTS.get(command)
            if output is None:
                record["status"] = "collection_failed"
                record["rawSha256"] = hashlib.sha256(b"").hexdigest()
                record["errorKind"] = "command-acceptance"
                record["errorCode"] = "unknown-collect"
                collections.append(record)
                continue
            record["rawSha256"] = hashlib.sha256(output.encode("utf-8")).hexdigest()
            if command not in SENSITIVE_COMMANDS:
                record["rawText"] = output
            # Parse when the check names a template for this command.
            if parse != "raw":
                tpl = next(
                    (t for t in templates
                     if t.get("command") == command and t.get("templateId") == parse_name),
                    None,
                )
                if tpl is None:
                    record["status"] = "no_template"
                    record["errorKind"] = "command-acceptance"
                    record["errorCode"] = "unknown-template"
                    collections.append(record)
                    continue
                record["templateId"] = tpl.get("templateId")
                record["templateVersion"] = tpl.get("templateVersion")
                record["templateSha256"] = tpl.get("templateSha256")
                try:
                    rows = parse_with_template(tpl.get("body") or "", output)
                except ImportError:
                    record["status"] = "parser_runtime_missing"
                    record["errorKind"] = "command-acceptance"
                    record["errorCode"] = "parser-runtime-not-installed"
                    collections.append(record)
                    continue
                except Exception as exc:
                    record["status"] = "parse_failed"
                    record["errorKind"] = "command-acceptance"
                    record["errorCode"] = "parse-failed"
                    collections.append(record)
                    continue
                record["rows"] = rows
            record["status"] = "collected"
            collections.append(record)

    status_counts = {}
    for rec in collections:
        status_counts[rec["status"]] = status_counts.get(rec["status"], 0) + 1
    details = {
        "collections": collections,
        "checkCount": len(checks),
        "statusCounts": status_counts,
    }
    target_result = {
        "ciId": ci_id,
        "status": "completed",
        "failureKind": None,
        "failureCode": None,
        "evidenceRefs": [],
        "summary": "precheck.run completed (fake worker, no device contacted)",
        "details": details,
    }
    result = {
        "protocol": PROTOCOL,
        "kind": "result",
        "jobId": job_id,
        "seq": next_seq(),
        "status": "completed",
        "failureKind": None,
        "failureCode": None,
        "capabilityResults": [target_result],
        "evidenceRefs": [],
        "redactionLog": [],
        "startedAt": now,
        "finishedAt": now,
    }
    if os.environ.get("FAKE_WORKER_NO_DISPATCH_ID") != "1":
        did = dispatch_id_of(msg)
        if did:
            result["dispatchId"] = did
    result["sig"] = sign_result(key, result)
    emit(result, add_seq=False)


def run_job(key, msg):
    envelope, ci_id = validate_job_message(key, msg)
    job_id = envelope["jobId"]
    capability = envelope["capability"]
    evidence_dir = msg["evidenceDir"]
    if capability == "precheck.run":
        run_precheck(key, msg, envelope, ci_id)
        return
    # (issue #16) per-line dispatch log, before any branching.
    log_dispatch(msg, envelope)
    # (issue #16) nonce-replay emulation (the real worker's check
    # 3): a repeated nonce is rejected before any other check.
    if os.environ.get("FAKE_WORKER_NONCE_REPLAY") == "1":
        if envelope.get("nonce") in SEEN_NONCES:
            emit_stale_before(key, msg, envelope, ci_id)
            result = emit_rejected(key, msg, envelope, ci_id, "nonce-replay")
            emit_stale_after(key, msg, envelope, ci_id, result)
            return
    # (issue #16) silent-first dispatch: accept (record the nonce)
    # then stay silent past the engine's 20 s ack timeout,
    # emitting NOTHING for this line. The engine re-dispatches;
    # the replay then trips the nonce check above.
    if os.environ.get("FAKE_WORKER_SILENT_FIRST_DISPATCH") == "1" and not SILENT_DONE[0]:
        SILENT_DONE[0] = True
        SEEN_NONCES.add(envelope.get("nonce"))
        time.sleep(float(os.environ.get("FAKE_WORKER_SILENT_SECONDS") or "25"))
        return
    # (issue #16) rejection selection: per-dispatch-index first,
    # then the blanket reason. A rejection never consumes the
    # nonce, so a later dispatch of the same job still reaches
    # its own failing check.
    reason = reject_reason_for(job_id)
    if reason is not None:
        emit_stale_before(key, msg, envelope, ci_id)
        result = emit_rejected(key, msg, envelope, ci_id, reason)
        emit_stale_after(key, msg, envelope, ci_id, result)
        return
    # Acceptance records the nonce (nonce tracking only).
    if os.environ.get("FAKE_WORKER_NONCE_REPLAY") == "1":
        SEEN_NONCES.add(envelope.get("nonce"))
    emit({"protocol": PROTOCOL, "kind": "acknowledged", "jobId": job_id})
    emit({"protocol": PROTOCOL, "kind": "progress", "jobId": job_id, "phase": "connecting"})
    now = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    # The platform this fake worker emulates (FAKE_WORKER_PLATFORM):
    # the evidence text + flat facts follow it; the three-layer
    # facts object dispatches the same way (three_layer_facts).
    pfacts = FORTIOS_FACTS if fake_platform() == "fortios" else FACTS
    if capability == "inventory.collect":
        content = (
            f"inventory.collect for {ci_id}\n"
            f"platform: {pfacts['platform']}\n"
            f"version: {pfacts['platformVersion']}\n"
            f"model: {pfacts['model']}\n"
            f"serial: {pfacts['serial']}\n"
        )
        filename = f"inventory-{sanitize(ci_id)}.txt"
        kind = "output"
        facts = dict(pfacts)
    elif capability == "config.fetch":
        content = (f"hostname switch01\n! canned running-config (fake worker)\n"
                   + _applied_lines())
        filename = f"config-{sanitize(ci_id)}.txt"
        kind = "config"
        facts = None
    elif capability == "config.apply":
        apply = msg.get("apply") or {}
        ops = apply.get("ops") or []
        rendered = []
        for op in ops:
            if op.get("op") == "remove_vlan":
                rendered.append(f"no interface Vlan{op['vlanId']}")
            elif op.get("op") == "add_vlan":
                rendered += [f"interface Vlan{op['vlanId']}",
                             f" description {op['name']}",
                             f" ip address {op['gateway']}/24",
                             f" ip address {op['gateway']} 255.255.255.0",
                             " no shutdown"]
            elif op.get("op") == "set_ntp_server":
                rendered.append(f"ntp server {op['address']}")
            elif op.get("op") == "set_hostname":
                rendered.append(f"hostname {op['name']}")
            else:
                rendered.append(f"! typed op {op.get('op')}")
        if apply.get("mode") == "real":
            state = _state_path() or ""
            ops_kinds = [o.get("op") for o in ops]
            if "remove_vlan" in ops_kinds:
                if not (state and os.path.exists(state + ".fail-rollback")):
                    vid = ops[0]["vlanId"]
                    kept = [l for l in _applied_lines().splitlines()
                            if f"Vlan{vid}" not in l and "10.0.15.1" not in l
                            and "user-vlan" not in l and "no shutdown" not in l]
                    if state:
                        with open(state, "w", encoding="utf-8") as fh:
                            fh.write("\n".join(kept) + ("\n" if kept else ""))
            elif "add_vlan" in ops_kinds and state and os.path.exists(state + ".fail-postcheck"):
                _record_applied("interface Vlan15\n description wrong-name\n ip address 10.0.99.1/24\n")
            else:
                _record_applied("\n".join(rendered) + "\n")
        content = "\n".join(rendered) + "\n"
        filename = f"apply-{sanitize(ci_id)}.txt"
        kind = "output"
        facts = None
    elif capability == "config.backup":
        content = f"config.backup for {ci_id}\n! canned backup (fake worker)\nhostname {sanitize(ci_id)}\n"
        filename = f"backup-{sanitize(ci_id)}.txt"
        kind = "backup"
        facts = None
    else:
        fail_validation(f"fake worker cannot run capability {capability!r}")
    data = content.encode("utf-8")
    # The engine deletes a job's buffer dir when the job ends, so
    # a late line may name a dir that no longer exists — recreate
    # it, like the real worker's EvidenceBuffer (makedirs
    # exist_ok=True). The result is stale for the engine anyway.
    os.makedirs(evidence_dir, exist_ok=True)
    path = os.path.join(evidence_dir, filename)
    with open(path, "wb") as fh:
        fh.write(data)
    os.chmod(path, 0o600)
    digest = hashlib.sha256(data).hexdigest()
    ref = {"kind": kind, "filename": filename, "sha256": digest}
    target_result = {
        "ciId": ci_id,
        "status": "completed",
        "failureKind": None,
        "failureCode": None,
        "evidenceRefs": [ref],
        "summary": f"{capability} completed (fake worker, no device contacted)",
    }
    if capability == "config.apply":
        target_result["details"] = {
            "applied": (msg.get("apply") or {}).get("mode") == "real",
            "outcome": "applied", "postcheck": "passed",
            "ops": (msg.get("apply") or {}).get("ops") or [],
        }
    if capability in ("config.fetch", "config.backup"):
        # Mirror the real worker's _finish_config details (the
        # engine passes config details through to relay.job.get):
        # hashes + flags, and for a fortios backup the fixed
        # device filename + the device's confirmation line.
        details = {
            "runningSha256": digest,
            "startupSha256": None,
            "isBackup": capability == "config.backup",
        }
        if capability == "config.backup":
            details["backupSha256"] = digest
            if fake_platform() == "fortios":
                details["deviceBackupFile"] = "molecule-backup.conf"
                details["deviceBackupConfirmation"] = (
                    "Configuration saved to flash:molecule-backup.conf."
                )
        target_result["details"] = details
    if facts is not None:
        # Test modes (facts-fix regression tests, issue #13):
        # FAKE_WORKER_FACTS_SHAPE selects the emitted facts shape:
        #  three-layer (default) — the v1 contract;
        #  details-only — legacy flat facts under details.facts
        #    only (the pre-fix real-worker shape), exercising the
        #    engine's legacy normalization;
        #  none — no facts anywhere: the engine must fail the
        #    target closed (FACTS_NOT_COLLECTED);
        #  malformed — a three-layer object with an unknown
        #    schema_version: the engine must fail the target
        #    closed (FACTS_INVALID).
        # The mode is per-engine (set on the engine spawn's env),
        # never process-global, so parallel tests cannot leak it.
        shape = os.environ.get("FAKE_WORKER_FACTS_SHAPE", "three-layer")
        if shape == "details-only":
            target_result["details"] = {"facts": dict(FACTS)}
        elif shape == "none":
            pass
        elif shape == "malformed":
            bad = three_layer_facts()
            bad["schema_version"] = 99
            target_result["facts"] = bad
        else:
            target_result["facts"] = three_layer_facts()
    result = {
        "protocol": PROTOCOL,
        "kind": "result",
        "jobId": job_id,
        "seq": next_seq(),
        "status": "completed",
        "failureKind": None,
        "failureCode": None,
        "capabilityResults": [target_result],
        "evidenceRefs": [ref],
        "redactionLog": [],
        "startedAt": now,
        "finishedAt": now,
    }
    if os.environ.get("FAKE_WORKER_NO_DISPATCH_ID") != "1":
        did = dispatch_id_of(msg)
        if did:
            result["dispatchId"] = did
    result["sig"] = sign_result(key, result)
    # Signed before emit: no seq may be added after signing.
    emit_stale_before(key, msg, envelope, ci_id)
    emit(result, add_seq=False)
    emit_stale_after(key, msg, envelope, ci_id, result)


def sanitize(value):
    return "".join(ch if ch.isalnum() or ch in "._-" else "_" for ch in value)


def main():
    key = read_key()
    stop = threading.Event()
    beat = threading.Thread(target=heartbeat_loop, args=(stop,), daemon=True)
    emit({"protocol": PROTOCOL, "kind": "heartbeat", "state": "starting", **advertisement()})
    beat.start()
    # readline() in a loop, NOT `for line in sys.stdin`: iterating
    # a pipe-backed stdin can block on readahead buffering.
    while True:
        line = sys.stdin.readline()
        if not line:
            break
        line = line.strip()
        if not line:
            continue
        try:
            msg = json.loads(line)
        except json.JSONDecodeError as exc:
            print(f"FAKE-WORKER: non-JSON protocol line: {exc}", file=sys.stderr, flush=True)
            sys.exit(2)
        kind = msg.get("kind")
        if kind == "job":
            run_job(key, msg)
        elif kind == "cancel":
            # Fake jobs complete instantly; there is never an
            # in-flight job to cancel. The cancel is acknowledged
            # by doing nothing — the engine's cancel is best-effort
            # and the job row is the record of the cancellation.
            continue
        elif kind == "heartbeat":
            continue
        else:
            # Unknown protocol line kinds are ignored (same
            # tolerance as the engine's run_job loop).
            continue
    stop.set()
    return 0


if __name__ == "__main__":
    sys.exit(main())
