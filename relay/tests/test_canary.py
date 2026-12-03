"""Secret-canary test (Relay Design §8.3). MUST PASS before any Relay ships.

A fake driver (no netmiko needed) returns a config containing two
canary strings:
- ``CANARY-CRED-...`` — the job's credential value, echoed inside the
  device config (a device echoing the credential back);
- ``CANARY-CONFIG-...`` — a canary planted in the config text (a
  description line), simulating config content that must stay inside
  the evidence body only.

The test runs the worker's REAL scan + result path (no mock of it)
and asserts the canaries appear NOWHERE in: the result JSON, any
event payload the worker would emit (simulated payload build), the
worker's stderr log capture, or the evidence index. The credential
canary must additionally appear NOWHERE in the evidence bodies
(the exact-match scan redacts it); the config canary legitimately
remains in the raw evidence body — that is what evidence is for —
but nowhere else.
"""

import json
import os
import shutil

from tests.helpers import (
    FakeDriverFactory,
    make_envelope,
    make_job,
    make_worker,
    run_job_through_worker,
)

CANARY_CRED = "CANARY-CRED-9f3a7b2e4d1c"
CANARY_CONFIG = "CANARY-CONFIG-77aa11cc"

POISONED_RUNNING = """!
version 17.6
hostname lab-switch-01
!
username admin password %s
!
interface GigabitEthernet0/0
 description %s uplink to core
 ip address 10.0.0.1 255.255.255.0
!
end
""" % (CANARY_CRED, CANARY_CONFIG)

POISONED_STARTUP = """!
version 17.6
hostname lab-switch-01
!
end
"""


def simulate_event_payload(result):
    """The payload Core would emit for this job: ids, states, codes,
    hashes only — no configs, command text, device output, credentials
    or free text (event mandate, Relay Design §6.1)."""
    return {
        "jobId": result["jobId"],
        "status": result["status"],
        "failureKind": result.get("failureKind"),
        "failureCode": result.get("failureCode"),
        "capabilityResults": [
            {
                "ciId": r["ciId"],
                "status": r["status"],
                "failureKind": r.get("failureKind"),
                "failureCode": r.get("failureCode"),
                "summary": r.get("summary"),
            }
            for r in result.get("capabilityResults", [])
        ],
        "evidenceRefs": result.get("evidenceRefs", []),
    }


def test_canary_never_leaves_the_evidence_body():
    factory = FakeDriverFactory(
        outputs={"show running-config": POISONED_RUNNING, "show startup-config": POISONED_STARTUP}
    )
    worker, stdin, stdout, stderr = make_worker(factory=factory)
    job = make_job()
    job["credential"] = {"username": "admin", "password": CANARY_CRED}
    evidence_dir = job["evidenceDir"]
    result, messages = run_job_through_worker(worker, stdout, job)
    assert result["status"] == "completed"

    # 1. The result JSON (every stdout protocol line) contains neither canary.
    stdout_text = stdout.getvalue()
    assert CANARY_CRED not in stdout_text
    assert CANARY_CONFIG not in stdout_text
    assert CANARY_CRED not in json.dumps(result)
    assert CANARY_CONFIG not in json.dumps(result)

    # 2. Any event payload the worker would emit contains neither canary.
    payload = simulate_event_payload(result)
    assert CANARY_CRED not in json.dumps(payload)
    assert CANARY_CONFIG not in json.dumps(payload)

    # 3. The worker's stderr log capture contains neither canary.
    stderr_text = stderr.getvalue()
    assert CANARY_CRED not in stderr_text
    assert CANARY_CONFIG not in stderr_text

    # 4. The evidence index (refs: ids + hashes only) contains neither canary.
    assert CANARY_CRED not in json.dumps(result["evidenceRefs"])
    assert CANARY_CONFIG not in json.dumps(result["evidenceRefs"])

    # 5. The credential canary is redacted out of the evidence BODIES too.
    # Bodies live directly in the per-job buffer dir (the engine
    # resolves ref["filename"] there; no job-id subdirectory).
    buffer_dir = evidence_dir
    bodies = ""
    for name in os.listdir(buffer_dir):
        with open(os.path.join(buffer_dir, name), "rb") as fh:
            bodies += fh.read().decode("utf-8", errors="replace")
    assert CANARY_CRED not in bodies
    # ... while the config canary legitimately remains in the raw body.
    assert CANARY_CONFIG in bodies

    # 6. The redaction itself is recorded: pattern + artifact.
    patterns = [entry["pattern"] for entry in result.get("redactionLog", [])]
    assert "exact-credential-match" in patterns
    shutil.rmtree(evidence_dir, ignore_errors=True)
