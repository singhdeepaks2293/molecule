"""Shared builders for the Relay worker tests (not collected as tests).

Every job message built here is a complete, valid Step 16 job unless
a test deliberately breaks one field.
"""

from __future__ import annotations

import hashlib
import io
import json
import os
import tempfile

from molecule_relay import canonical
from molecule_relay.drivers import FakeDriver
from molecule_relay.worker import Worker

KEY = b"K" * 32
OTHER_KEY = b"X" * 32
RELAY_GROUP = "rg-lab"

SHOW_VERSION = """Cisco IOS XE Software, Version 17.06.05
Cisco IOS Software [Bengaluru], Catalyst L3 Switch Software (CAT3K_CAA-UNIVERSALK9-M), Version 17.6.5, RELEASE SOFTWARE (fc2)
Technical Support: http://www.cisco.com/techsupport
Copyright (c) 1986-2022 by Cisco Systems, Inc.
Compiled Thu 08-Sep-22 01:45 by mcpre
Cisco IOS XE Software, Version 17.6.5
Cisco Catalyst 9300 Switch, XYZ1234ABCD
Processor board ID FOC1234A5B6
"""

SHOW_INVENTORY = """NAME: "Switch 01", DESCR: "Cisco Catalyst 9300 Switch"
PID: C9300-24T, VID: V01, SN: FOC1234A5B6
"""

SHOW_IP_BRIEF = """Interface              IP-Address      OK? Method Status                Protocol
GigabitEthernet0/0     10.0.0.1        YES manual up                    up
GigabitEthernet0/1     unassigned      YES unset  administratively down down
Vlan1                  192.168.1.1     YES manual up                    up
"""

RUNNING_CONFIG = """!
version 17.6
hostname lab-switch-01
!
interface GigabitEthernet0/0
 description uplink to core
 ip address 10.0.0.1 255.255.255.0
!
interface GigabitEthernet0/1
 shutdown
!
end
"""

STARTUP_CONFIG = """!
version 17.6
hostname lab-switch-01
!
end
"""


def make_envelope(key=KEY, **overrides):
    envelope = {
        "protocol": "molecule.relay/1",
        "jobId": "job_001",
        "idempotencyKey": "chg:chg_1:execute:1",
        "relayGroup": RELAY_GROUP,
        "capability": "config.fetch",
        "target": {"ciId": "CI-100", "managementEndpointRef": "ep_1"},
        "planRef": None,
        "stepRef": "chg:chg_1:step:1",
        "correlation": {
            "workflowInstanceId": "wf_1",
            "changeId": "chg_1",
            "eventId": "evt_1",
        },
        "authorizedBy": "deepak",
        "expiresAt": "2099-01-01T00:00:00Z",
        "nonce": "nonce-001",
        "sig": "",
    }
    envelope.update(overrides)
    envelope["sig"] = canonical.hmac_sign(key, canonical.strip_sig(envelope))
    return envelope


def make_job(envelope=None, evidence_dir=None, **overrides):
    if envelope is None:
        envelope = make_envelope()
    job = {
        "protocol": "molecule.relay/1",
        "kind": "job",
        "seq": 1,
        "envelope": envelope,
        "credential": {"username": "netops", "password": "fake-password-123"},
        "endpoint": {
            "address": "10.0.0.10",
            "port": 22,
            "transport": "ssh",
            "platform": "ios-xe",
            "ciId": "CI-100",
        },
        "expectedHostKey": {"algorithm": "ssh-ed25519", "fingerprint": "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"},
        "allowedTargets": ["CI-100"],
        "limits": {"connectTimeoutS": 15, "perCommandReadTimeoutS": 60, "maxTargets": 20},
        "evidenceDir": evidence_dir or tempfile.mkdtemp(prefix="relay-evidence-"),
        "previousBackup": None,
    }
    job.update(overrides)
    return job


def fake_outputs_for(capability):
    if capability == "inventory.collect":
        return {
            "show version": SHOW_VERSION,
            "show inventory": SHOW_INVENTORY,
            "show ip interface brief": SHOW_IP_BRIEF,
        }
    if capability in ("config.fetch", "config.backup"):
        return {"show running-config": RUNNING_CONFIG, "show startup-config": STARTUP_CONFIG}
    if capability == "config.diff":
        return {"show running-config": RUNNING_CONFIG}
    return {}


class FakeDriverFactory:
    """Driver factory for worker tests: ignores the endpoint, serves canned outputs."""

    def __init__(self, outputs=None, exceptions=None):
        self.outputs = dict(outputs or {})
        self.exceptions = dict(exceptions or {})
        self.built = []
        self.drivers = []

    def __call__(self, **kwargs):
        self.built.append(kwargs)
        outputs = dict(self.outputs)
        outputs.update(self.exceptions)
        driver = FakeDriver(outputs)
        self.drivers.append(driver)
        return driver


def make_worker(factory=None, key=KEY, relay_group=RELAY_GROUP):
    stdin = io.StringIO()
    stdout = io.StringIO()
    stderr = io.StringIO()
    worker = Worker(key, relay_group, stdin=stdin, stdout=stdout, stderr=stderr, driver_factory=factory)
    return worker, stdin, stdout, stderr


def run_job_through_worker(worker, stdout, job):
    """Send one job line through handle_line; return (result, new stdout messages).

    Parses only the lines emitted for THIS job (the StringIO position
    must not be rewound — writing after a seek(0) would overwrite
    earlier bytes).
    """
    start = len(stdout.getvalue())
    line = json.dumps(job, ensure_ascii=False)
    result = worker.handle_line(line)
    new_text = stdout.getvalue()[start:]
    messages = [json.loads(l) for l in new_text.splitlines() if l.strip()]
    return result, messages


def sha256_hex(text):
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def template_entry(command, template_id, body, version="1", sensitive=False):
    """One engine-resolved template entry for a precheck.run job message."""
    return {
        "command": command,
        "templateId": template_id,
        "templateVersion": version,
        "templateSha256": sha256_hex(body),
        "body": body,
        "sensitive": sensitive,
    }


_PRECHECK_NONCE_COUNTER = [0]


def make_precheck_job(checks, templates, plan_ref="pack:test:1", platform="ios-xe",
                      capability="precheck.run", evidence_dir=None, **overrides):
    """A complete, valid precheck.run job (envelope planRef = pack version id)."""
    _PRECHECK_NONCE_COUNTER[0] += 1
    envelope = make_envelope(
        capability=capability,
        planRef=plan_ref,
        nonce="nonce-precheck-%03d" % _PRECHECK_NONCE_COUNTER[0],
    )
    job = make_job(envelope=envelope, evidence_dir=evidence_dir)
    job["endpoint"] = dict(job["endpoint"])
    job["endpoint"]["platform"] = platform
    job["checks"] = checks
    job["templates"] = templates
    job["parameters"] = {}
    job.update(overrides)
    return job


# ---------------------------------------------------------------- live tests
def live_job(host, port, user, password, hostkey, capability):
    """Build a real signed job for a live target.

    ``hostkey`` is ``"<algorithm>:<fingerprint>"``, e.g.
    ``"ssh-ed25519:SHA256:..."`` or ``"ssh-rsa:aa:bb:cc:..."``.
    """
    if ":" not in hostkey:
        raise ValueError("hostkey must be '<algorithm>:<fingerprint>'")
    algorithm, fingerprint = hostkey.split(":", 1)
    envelope = make_envelope(capability=capability, nonce="live-%s" % capability)
    evidence_dir = tempfile.mkdtemp(prefix="relay-live-evidence-")
    return make_job(
        envelope=envelope,
        evidence_dir=evidence_dir,
        credential={"username": user, "password": password},
        endpoint={
            "address": host,
            "port": int(port),
            "transport": "ssh",
            "platform": "ios-xe",
            "ciId": "CI-100",
        },
        expectedHostKey={"algorithm": algorithm, "fingerprint": fingerprint},
    )


def run_live(job):
    """Run a live job through the REAL worker + REAL driver; assert completion."""
    worker = Worker(KEY, "rg-lab", stdin=io.StringIO(), stdout=io.StringIO(), stderr=io.StringIO())
    result = worker.handle_line(json.dumps(job))
    assert result is not None, "worker produced no result"
    assert result["status"] == "completed", "live job failed: %s" % json.dumps(result, indent=2)[:2000]
    assert result["evidenceRefs"], "live job completed with no evidence"
    return result


def require_live_env(*names):
    import pytest as _pytest

    missing = [n for n in names if not os.environ.get(n)]
    if missing:
        _pytest.skip("live test env missing: %s" % ", ".join(missing))

