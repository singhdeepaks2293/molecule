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

from molecule_relay.textfsm_parse import BUILTIN_PASSWORDS_TEMPLATE, parse_with_template
from tests.helpers import (
    FakeDriverFactory,
    make_envelope,
    make_job,
    make_precheck_job,
    make_worker,
    run_job_through_worker,
    template_entry,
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


# ---------------------------------------------------------------- Step 17: parsed output
# The Appendix A passwords template captures username + type digit
# only — the secret VALUE is matched but never a Value. These canaries
# sit in the secret-value position of template-shaped lines; none may
# appear in any fact, evidence object, or result field.
CANARY_PARSE_ADMIN = "CANARY-PARSE-9f3a7b2e-admin"
CANARY_PARSE_BACKUP = "CANARY-PARSE-77aa11cc-backup"
CANARY_PARSE_ENABLE = "CANARY-PARSE-44cc22-enable"

PARSE_POISONED_RUNNING = """!
service password-encryption
username admin secret 9 $9$%s
username backup password 6 %s
enable secret 9 $9$%s
!
""" % (CANARY_PARSE_ADMIN, CANARY_PARSE_BACKUP, CANARY_PARSE_ENABLE)

PARSE_CANARIES = (CANARY_PARSE_ADMIN, CANARY_PARSE_BACKUP, CANARY_PARSE_ENABLE)


def test_canary_never_in_parsed_output():
    # Unit level: the parse path itself never returns a secret value.
    parsed = parse_with_template(BUILTIN_PASSWORDS_TEMPLATE, PARSE_POISONED_RUNNING)
    assert parsed["rows"] == [
        {"USERNAME": "admin", "TYPE": "9"},
        {"USERNAME": "backup", "TYPE": "6"},
        {"USERNAME": "", "TYPE": "9"},
    ]
    for canary in PARSE_CANARIES:
        assert canary not in json.dumps(parsed)

    # Worker level: a precheck.run job through the REAL worker path.
    checks = [
        {"name": "all-secrets-type-6-or-9", "collect": "config.running",
         "parse": "textfsm:passwords", "assert": "every record.type in [6, 9]",
         "on_fail": "block"},
    ]
    templates = [
        template_entry("show running-config", "passwords", BUILTIN_PASSWORDS_TEMPLATE,
                       sensitive=True),
    ]
    factory = FakeDriverFactory(outputs={"show running-config": PARSE_POISONED_RUNNING})
    worker, _stdin, stdout, stderr = make_worker(factory=factory)
    job = make_precheck_job(checks, templates)
    evidence_dir = job["evidenceDir"]
    try:
        result, _messages = run_job_through_worker(worker, stdout, job)
        assert result["status"] == "completed"
        cap = result["capabilityResults"][0]
        records = cap["details"]["collections"]
        assert len(records) == 1
        record = records[0]
        assert record["status"] == "collected"
        assert record["rows"] == parsed["rows"]

        # 1. No canary in the result JSON (every stdout protocol line).
        for canary in PARSE_CANARIES:
            assert canary not in stdout.getvalue()
            assert canary not in json.dumps(result)

        # 2. No canary in any event payload the worker would emit.
        payload = simulate_event_payload(result)
        for canary in PARSE_CANARIES:
            assert canary not in json.dumps(payload)

        # 3. No canary in the worker's stderr log capture.
        for canary in PARSE_CANARIES:
            assert canary not in stderr.getvalue()

        # 4. No canary in the evidence index — and precheck writes no
        # evidence files at all (collections ARE the result), so there
        # is no evidence body for a secret to hide in either.
        assert result["evidenceRefs"] == []
        for canary in PARSE_CANARIES:
            assert canary not in json.dumps(result["evidenceRefs"])
        assert os.listdir(evidence_dir) == []

        # 5. The sensitive command's raw text is suppressed entirely.
        assert "rawText" not in record
    finally:
        shutil.rmtree(evidence_dir, ignore_errors=True)
