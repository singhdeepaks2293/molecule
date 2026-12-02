"""Protocol tests: HMAC verify/reject, nonce replay, expiry, group,
capability, malformed lines, line limits, result signing.

These tests use the FakeDriver factory — no netmiko, no device.
"""

import json

import pytest

from molecule_relay import canonical
from molecule_relay.protocol import MAX_LINE_BYTES
from molecule_relay.worker import Worker
from tests.helpers import (
    KEY,
    OTHER_KEY,
    fake_outputs_for,
    FakeDriverFactory,
    make_envelope,
    make_job,
    make_worker,
    run_job_through_worker,
)


def _worker_with_fetch():
    factory = FakeDriverFactory(outputs=fake_outputs_for("config.fetch"))
    worker, stdin, stdout, stderr = make_worker(factory=factory)
    return worker, stdout, stderr, factory


def test_valid_job_completes_and_result_is_signed():
    worker, stdout, stderr, factory = _worker_with_fetch()
    result, messages = run_job_through_worker(worker, stdout, make_job())
    assert result["status"] == "completed"
    assert result["kind"] == "result"
    assert result["jobId"] == "job_001"
    # The result signature verifies against the launch key.
    assert canonical.hmac_verify(KEY, canonical.strip_sig(result), result["sig"])
    # ... and NOT against a different key.
    assert not canonical.hmac_verify(OTHER_KEY, canonical.strip_sig(result), result["sig"])
    # Progress messages precede the result; seq is monotonic per job.
    seqs = [m["seq"] for m in messages]
    assert seqs == sorted(seqs)
    assert messages[-1]["kind"] == "result"
    assert all(m["protocol"] == "molecule.relay/1" for m in messages)


def test_bad_signature_rejected_without_device_contact():
    worker, stdout, stderr, factory = _worker_with_fetch()
    envelope = make_envelope()
    envelope["sig"] = "0" * 64  # forged signature
    result, _messages = run_job_through_worker(worker, stdout, make_job(envelope=envelope))
    assert result["status"] == "rejected"
    assert result["reason"] == "bad-signature"
    assert factory.drivers == []  # no driver built: no device contact


def test_tampered_envelope_field_rejected():
    worker, stdout, stderr, factory = _worker_with_fetch()
    envelope = make_envelope()
    envelope["capability"] = "config.apply"  # tamper AFTER signing
    result, _messages = run_job_through_worker(worker, stdout, make_job(envelope=envelope))
    assert result["status"] == "rejected"
    assert result["reason"] == "bad-signature"
    assert factory.drivers == []


def test_expired_job_rejected():
    worker, stdout, stderr, factory = _worker_with_fetch()
    envelope = make_envelope(expiresAt="2020-01-01T00:00:00Z")
    result, _messages = run_job_through_worker(worker, stdout, make_job(envelope=envelope))
    assert result["status"] == "rejected"
    assert result["reason"] == "expired"
    assert factory.drivers == []


def test_nonce_replay_rejected():
    worker, stdout, stderr, factory = _worker_with_fetch()
    job = make_job()
    result1, _m = run_job_through_worker(worker, stdout, job)
    assert result1["status"] == "completed"
    # Same envelope (same nonce) a second time: replay.
    result2, _m = run_job_through_worker(worker, stdout, make_job())
    assert result2["status"] == "rejected"
    assert result2["reason"] == "nonce-replay"
    assert len(factory.drivers) == 1  # second job never built a driver


def test_wrong_relay_group_rejected():
    worker, stdout, stderr, factory = _worker_with_fetch()
    envelope = make_envelope(relayGroup="rg-other-site")
    result, _messages = run_job_through_worker(worker, stdout, make_job(envelope=envelope))
    assert result["status"] == "rejected"
    assert result["reason"] == "wrong-relay-group"
    assert factory.drivers == []


def test_unknown_capability_rejected():
    worker, stdout, stderr, factory = _worker_with_fetch()
    envelope = make_envelope(capability="config.apply")
    result, _messages = run_job_through_worker(worker, stdout, make_job(envelope=envelope))
    assert result["status"] == "rejected"
    assert result["reason"] == "unsupported-capability"
    assert factory.drivers == []


def test_unknown_platform_rejected():
    worker, stdout, stderr, factory = _worker_with_fetch()
    job = make_job()
    job["endpoint"]["platform"] = "junos"
    result, _messages = run_job_through_worker(worker, stdout, job)
    assert result["status"] == "rejected"
    assert result["reason"] == "unsupported-capability"
    assert factory.drivers == []


def test_non_null_plan_rejected():
    worker, stdout, stderr, factory = _worker_with_fetch()
    envelope = make_envelope(planRef="plan_1")
    result, _messages = run_job_through_worker(worker, stdout, make_job(envelope=envelope))
    assert result["status"] == "rejected"
    assert result["reason"] == "plan-unexpected"
    assert factory.drivers == []


def test_malformed_line_is_dropped_not_a_crash():
    worker, stdout, stderr, factory = _worker_with_fetch()
    assert worker.handle_line("this is not json") is None
    assert worker.handle_line("[1, 2, 3]") is None
    assert worker.handle_line('{"protocol": "other/1", "kind": "job"}') is None
    assert worker.handle_line('{"protocol": "molecule.relay/1", "kind": "explode"}') is None
    # The worker still serves a good job afterwards.
    result, _m = run_job_through_worker(worker, stdout, make_job())
    assert result["status"] == "completed"


def test_over_limit_line_is_dropped():
    worker, stdout, stderr, factory = _worker_with_fetch()
    big = " " * (MAX_LINE_BYTES + 1)
    assert worker.handle_line(big) is None
    assert factory.drivers == []


def test_result_seq_monotonic_and_job_seq_tracked():
    worker, stdout, stderr, factory = _worker_with_fetch()
    _result, messages = run_job_through_worker(worker, stdout, make_job())
    seqs = [m["seq"] for m in messages]
    assert seqs[0] == 2  # job was seq 1; worker progress starts at 2
    assert seqs == sorted(seqs) and len(set(seqs)) == len(seqs)


def test_cancel_before_job_aborts_without_commands():
    import json as _json

    worker, stdout, stderr, factory = _worker_with_fetch()
    worker.handle_line(
        _json.dumps({"protocol": "molecule.relay/1", "kind": "cancel", "jobId": "job_001", "seq": 5})
    )
    result, _messages = run_job_through_worker(worker, stdout, make_job())
    assert result["status"] == "failed"
    assert result["capabilityResults"][0]["details"]["reason"] == "cancelled"
    assert factory.drivers[0].commands_run == []


def test_heartbeat_emitted_when_idle():
    worker, stdout, stderr, factory = _worker_with_fetch()
    worker._emit_heartbeat()
    stdout.seek(0)
    messages = [json.loads(l) for l in stdout.getvalue().splitlines() if l.strip()]
    assert len(messages) == 1
    assert messages[0]["kind"] == "heartbeat"
    assert messages[0]["protocol"] == "molecule.relay/1"
