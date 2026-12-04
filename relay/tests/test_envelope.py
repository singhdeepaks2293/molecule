"""Envelope + job-message validation tests (Relay Design §3.4).

Checks run in order: sig, expiresAt, nonce, relayGroup, capability,
plan. The job message's own fields are validated separately: a missing
endpoint/credential/host-key/allow-list/evidence-dir fails the job
with failureKind protocol-response — never a guess.
"""

import pytest

from molecule_relay.envelope import EnvelopeValidator, validate_job_message
from molecule_relay.capabilities import CAPABILITIES_BY_PLATFORM
from tests.helpers import (
    KEY,
    fake_outputs_for,
    FakeDriverFactory,
    make_envelope,
    make_job,
    make_worker,
    run_job_through_worker,
)


def _validator():
    return EnvelopeValidator(KEY, "rg-lab", CAPABILITIES_BY_PLATFORM)


def test_check_order_signature_before_expiry():
    # Both bad: signature fails first (a forged envelope must not get
    # a meaningful expiry answer).
    validator = _validator()
    envelope = make_envelope(expiresAt="2020-01-01T00:00:00Z")
    envelope["sig"] = "0" * 64
    ok, reason, _notes = validator.validate(envelope, "ios-xe")
    assert not ok and reason == "bad-signature"


def test_check_order_expiry_before_nonce():
    validator = _validator()
    envelope = make_envelope(expiresAt="2020-01-01T00:00:00Z")
    ok, reason, _notes = validator.validate(envelope, "ios-xe")
    assert not ok and reason == "expired"
    # ... and the expired nonce was NOT recorded as seen.
    envelope2 = make_envelope(expiresAt="2099-01-01T00:00:00Z")
    ok, _reason, _notes = validator.validate(envelope2, "ios-xe")
    assert ok


def test_nonce_recorded_only_after_all_checks_pass():
    validator = _validator()
    # Rejected at the group check: nonce must NOT be burned, so a
    # re-dispatch of the same (never-accepted) job is not a replay.
    envelope = make_envelope(relayGroup="rg-other")
    ok, reason, _notes = validator.validate(envelope, "ios-xe")
    assert not ok and reason == "wrong-relay-group"
    envelope2 = make_envelope()
    ok, _reason, notes = validator.validate(envelope2, "ios-xe")
    assert ok
    assert notes["plan"] == "no plan"


def test_missing_envelope_field_is_malformed():
    validator = _validator()
    envelope = make_envelope()
    del envelope["nonce"]
    envelope["sig"] = "0" * 64  # sig now invalid too — but the field check fires first
    ok, reason, _notes = validator.validate(envelope, "ios-xe")
    assert not ok and reason == "malformed-envelope"


def test_job_message_missing_credential_fails_protocol_response():
    factory = FakeDriverFactory(outputs=fake_outputs_for("config.fetch"))
    worker, _stdin, stdout, stderr = make_worker(factory=factory)
    job = make_job()
    del job["credential"]
    result, _m = run_job_through_worker(worker, stdout, job)
    assert result["status"] == "failed"
    assert result["failureKind"] == "protocol-response"
    assert factory.drivers == []


def test_job_message_missing_endpoint_fails():
    factory = FakeDriverFactory(outputs=fake_outputs_for("config.fetch"))
    worker, _stdin, stdout, stderr = make_worker(factory=factory)
    job = make_job()
    del job["endpoint"]
    result, _m = run_job_through_worker(worker, stdout, job)
    assert result["status"] == "failed"
    assert result["failureKind"] == "protocol-response"


def test_job_message_missing_host_key_fails():
    factory = FakeDriverFactory(outputs=fake_outputs_for("config.fetch"))
    worker, _stdin, stdout, stderr = make_worker(factory=factory)
    job = make_job()
    del job["expectedHostKey"]
    result, _m = run_job_through_worker(worker, stdout, job)
    assert result["status"] == "failed"
    assert result["failureKind"] == "protocol-response"


def test_target_not_in_allow_list_refused():
    factory = FakeDriverFactory(outputs=fake_outputs_for("config.fetch"))
    worker, _stdin, stdout, stderr = make_worker(factory=factory)
    job = make_job(allowedTargets=["CI-999"])
    result, _m = run_job_through_worker(worker, stdout, job)
    assert result["status"] == "failed"
    assert result["failureKind"] == "protocol-response"
    assert factory.drivers == []


def test_validate_job_message_accepts_valid_job():
    ok, reason, details = validate_job_message(make_job())
    assert ok and reason is None
    assert details["limits"]["connectTimeoutS"] == 15
    assert details["limits"]["perCommandReadTimeoutS"] == 60
    assert details["ciId"] == "CI-100"


def test_validate_job_message_honors_engine_limits():
    job = make_job(limits={"connectTimeoutS": 10, "perCommandReadTimeoutS": 30, "maxTargets": 5})
    ok, _reason, details = validate_job_message(job)
    assert ok
    assert details["limits"]["connectTimeoutS"] == 10
    assert details["limits"]["perCommandReadTimeoutS"] == 30


def test_validate_job_message_refuses_absurd_max_targets():
    job = make_job(limits={"maxTargets": 500})
    ok, reason, _details = validate_job_message(job)
    assert not ok and reason == "over-limit"


def test_fortios_check_five_refusal_carries_platform():
    # §9.1 item 7 (issue #16): a FortiOS target asked for a
    # capability outside the worker's FortiOS set is refused at
    # check 5 with details.platform == "fortios" — and no driver
    # is built (no device contact).
    factory = FakeDriverFactory(outputs=fake_outputs_for("config.fetch"))
    worker, _stdin, stdout, stderr = make_worker(factory=factory)
    job = make_job(envelope=make_envelope(capability="config.apply"))
    job["endpoint"] = dict(job["endpoint"])
    job["endpoint"]["platform"] = "fortios"
    result, _m = run_job_through_worker(worker, stdout, job)
    assert result["status"] == "rejected"
    assert result["reason"] == "unsupported-capability"
    assert result["details"] == {"platform": "fortios"}
    assert factory.drivers == []
