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
"""

import hashlib
import hmac
import json
import os
import sys
import threading
import time
from datetime import datetime, timezone

PROTOCOL = "molecule.relay/1"

# The real worker's capability table for ios-xe (Relay Design §3 /
# relay/molecule_relay/envelope.py CAPABILITIES_BY_PLATFORM). The
# fake worker knows ios-xe only — the integration tests use ios-xe.
CAPABILITIES_BY_PLATFORM = {
    "ios-xe": {"inventory.collect", "config.fetch", "config.backup", "config.diff"},
}

FACTS = {
    "platform": "ios-xe",
    "platformVersion": "17.12.1",
    "model": "DRN-9300",
    "serial": "FAKE-SERIAL-001",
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
        emit({"protocol": PROTOCOL, "kind": "heartbeat", "state": "idle"})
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
    if not evidence_dir or not os.path.isdir(evidence_dir):
        fail_validation(f"evidenceDir {evidence_dir!r} is not a directory")
    return envelope, ci_id


def run_job(key, msg):
    envelope, ci_id = validate_job_message(key, msg)
    job_id = envelope["jobId"]
    capability = envelope["capability"]
    evidence_dir = msg["evidenceDir"]
    emit({"protocol": PROTOCOL, "kind": "acknowledged", "jobId": job_id})
    emit({"protocol": PROTOCOL, "kind": "progress", "jobId": job_id, "phase": "connecting"})
    now = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    if capability == "inventory.collect":
        content = (
            f"inventory.collect for {ci_id}\n"
            f"platform: {FACTS['platform']}\n"
            f"version: {FACTS['platformVersion']}\n"
            f"model: {FACTS['model']}\n"
            f"serial: {FACTS['serial']}\n"
        )
        filename = f"inventory-{sanitize(ci_id)}.txt"
        kind = "output"
        facts = dict(FACTS)
    elif capability == "config.fetch":
        content = f"config.fetch for {ci_id}\n! canned running-config (fake worker)\nhostname {sanitize(ci_id)}\n"
        filename = f"config-{sanitize(ci_id)}.txt"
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
    if facts is not None:
        target_result["facts"] = facts
    result = {
        "protocol": PROTOCOL,
        "kind": "result",
        "jobId": job_id,
        "status": "completed",
        "failureKind": None,
        "failureCode": None,
        "capabilityResults": [target_result],
        "evidenceRefs": [ref],
        "redactionLog": [],
        "startedAt": now,
        "finishedAt": now,
    }
    result["sig"] = sign(key, result)
    # Signed before emit: no seq may be added after signing.
    emit(result, add_seq=False)


def sanitize(value):
    return "".join(ch if ch.isalnum() or ch in "._-" else "_" for ch in value)


def main():
    key = read_key()
    stop = threading.Event()
    beat = threading.Thread(target=heartbeat_loop, args=(stop,), daemon=True)
    emit({"protocol": PROTOCOL, "kind": "heartbeat", "state": "starting"})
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
