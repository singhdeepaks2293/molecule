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


# ---------------------------------------------------------------------------
# Issue #16 — worker rejection shape, signature, dispatchId echo (§9.1)
# ---------------------------------------------------------------------------

REJECTION_CASES = [
    # (name, job builder) -> (expected reason, expected details)
    ("bad-signature", lambda: make_job(envelope=_forged_envelope())),
    ("expired", lambda: make_job(envelope=make_envelope(expiresAt="2020-01-01T00:00:00Z"))),
    ("wrong-relay-group", lambda: make_job(envelope=make_envelope(relayGroup="rg-other-site"))),
    ("unsupported-capability", lambda: make_job(envelope=make_envelope(capability="config.apply"))),
    ("plan-unexpected", lambda: make_job(envelope=make_envelope(planRef="plan_1"))),
    ("malformed-envelope", lambda: _missing_field_job()),
]


def _forged_envelope():
    envelope = make_envelope()
    envelope["sig"] = "0" * 64
    return envelope


def _missing_field_job():
    envelope = make_envelope()
    del envelope["nonce"]
    envelope["sig"] = "0" * 64  # sig now invalid too — the field check fires first
    return make_job(envelope=envelope)


def _rejection_for(case):
    """Run one rejection case through a fresh worker; return (result, factory)."""
    worker, stdout, stderr, factory = _worker_with_fetch()
    result, _messages = run_job_through_worker(worker, stdout, case())
    return result, factory


def test_rejected_result_shape():
    # §9.1 item 1: a rejected result carries status "rejected", a
    # controlled reason, details with only missingField/platform —
    # and no failureKind/failureCode/summary/capabilityResults/
    # evidenceRefs/facts with a value.
    result, factory = _rejection_for(lambda: make_job(envelope=make_envelope(capability="config.apply")))
    assert result["status"] == "rejected"
    assert result["reason"] == "unsupported-capability"
    assert result["details"] == {"platform": "ios-xe"}
    assert result.get("failureKind") is None
    assert result.get("failureCode") is None
    assert "summary" not in result
    assert result.get("capabilityResults") == []
    assert result.get("evidenceRefs") == []
    assert "facts" not in result
    assert factory.drivers == []  # no device contact


def test_rejected_result_signature_verifies():
    # §9.1 item 2: the rejected result verifies with hmac_verify
    # against the launch key (cross-language vector — the same
    # canonical bytes are verified by the Rust verify_signature in
    # the engine test, §9.2 item 1), and NOT against another key.
    result, _factory = _rejection_for(lambda: make_job(envelope=make_envelope(capability="config.apply")))
    assert canonical.hmac_verify(KEY, canonical.strip_sig(result), result["sig"])
    assert not canonical.hmac_verify(OTHER_KEY, canonical.strip_sig(result), result["sig"])


def test_dispatch_id_echoed_into_every_result():
    # §9.1 item 3: a job message carrying dispatchId produces a
    # result carrying the same value — completed, failed, and
    # rejected alike.
    dispatch_id = "11111111-2222-4333-8444-555555555555"
    # completed
    worker, stdout, stderr, factory = _worker_with_fetch()
    result, _m = run_job_through_worker(
        worker, stdout, make_job(envelope=make_envelope(dispatchId=dispatch_id))
    )
    assert result["status"] == "completed"
    assert result["dispatchId"] == dispatch_id
    # failed (job-message validation failure, step 0)
    worker, stdout, stderr, factory = _worker_with_fetch()
    bad = make_job(envelope=make_envelope(dispatchId=dispatch_id))
    del bad["credential"]
    result, _m = run_job_through_worker(worker, stdout, bad)
    assert result["status"] == "failed"
    assert result["dispatchId"] == dispatch_id
    # rejected
    worker, stdout, stderr, factory = _worker_with_fetch()
    result, _m = run_job_through_worker(
        worker, stdout, make_job(envelope=make_envelope(capability="config.apply", dispatchId=dispatch_id))
    )
    assert result["status"] == "rejected"
    assert result["dispatchId"] == dispatch_id


def test_dispatch_id_absent_inbound_is_not_invented():
    # §9.1 item 4: no dispatchId inbound -> the worker echoes
    # nothing (the engine-side Malformed is the engine test, §9.2
    # item 2).
    worker, stdout, stderr, factory = _worker_with_fetch()
    result, _m = run_job_through_worker(worker, stdout, make_job())
    assert result["status"] == "completed"
    assert "dispatchId" not in result


def test_rejection_details_bound_for_every_reason():
    # §9.1 item 5: the canonical bytes of `details` fit in 4 KiB
    # for every reason code. The nonce-replay case needs a second
    # run of the same job against one worker; plan-required needs
    # a precheck.run job with a null planRef.
    from tests.helpers import make_precheck_job

    cases = list(REJECTION_CASES)
    for _name, build in cases:
        result, _factory = _rejection_for(build)
        assert result["status"] == "rejected", _name
        details_bytes = len(json.dumps(result["details"], sort_keys=True, separators=(",", ":")).encode("utf-8"))
        assert details_bytes <= 4 * 1024, (_name, details_bytes)
    # nonce-replay
    worker, stdout, stderr, factory = _worker_with_fetch()
    result1, _m = run_job_through_worker(worker, stdout, make_job())
    assert result1["status"] == "completed"
    result2, _m = run_job_through_worker(worker, stdout, make_job())
    assert result2["status"] == "rejected"
    assert result2["reason"] == "nonce-replay"
    assert len(json.dumps(result2["details"], sort_keys=True, separators=(",", ":")).encode("utf-8")) <= 4 * 1024
    # plan-required (precheck.run, null planRef)
    worker, stdout, stderr, factory = _worker_with_fetch()
    job = make_precheck_job(
        checks=[{"name": "c1", "collect": "reachability"}],
        templates=[],
        plan_ref=None,
    )
    result, _m = run_job_through_worker(worker, stdout, job)
    assert result["status"] == "rejected"
    assert result["reason"] == "plan-required"
    assert len(json.dumps(result["details"], sort_keys=True, separators=(",", ":")).encode("utf-8")) <= 4 * 1024


def test_rejected_results_carry_no_retryable():
    # §9.1 item 6: no `retryable` field on any rejected result —
    # the worker must not start setting one (the engine owns retry
    # policy; the workflow retryable list is pinned engine-side,
    # §9.3 item 4).
    for _name, build in REJECTION_CASES:
        result, _factory = _rejection_for(build)
        assert result["status"] == "rejected", _name
        assert "retryable" not in result, _name


def test_worker_emits_acknowledged_before_result_issue23():
    from tests.helpers import FakeDriverFactory, fake_outputs_for, make_job, make_worker, run_job_through_worker
    factory = FakeDriverFactory(fake_outputs_for("config.fetch"))
    worker, _stdin, stdout, _stderr = make_worker(factory)
    _result, messages = run_job_through_worker(worker, stdout, make_job())
    kinds = [m.get("kind") for m in messages]
    assert "acknowledged" in kinds, kinds
    assert kinds.index("acknowledged") < kinds.index("result"), kinds
