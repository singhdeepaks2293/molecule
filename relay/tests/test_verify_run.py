"""Verify-loop worker tests: ``verify.run`` capability (D-V4/V6).

``verify.run`` is the pack ``post`` phase on the SAME collect + parse
path as Step 17 ``precheck.run``: allow-listed on ios-xe/eos/fortios,
planRef = pack version id, checks/templates in the job message, and
the worker never evaluates. The redacted parse-debug payload exists
only when the job explicitly requests it (Test Lab); production runs
never carry it.
"""

import json

from molecule_relay.capabilities import CAPABILITIES_BY_PLATFORM
from molecule_relay.envelope import EnvelopeValidator, validate_job_message
from molecule_relay.textfsm_parse import BUILTIN_PASSWORDS_TEMPLATE, sha256_hex
from tests.helpers import (
    SHOW_VERSION,
    FakeDriverFactory,
    make_envelope,
    make_job,
    make_precheck_job,
    make_worker,
    run_job_through_worker,
    template_entry,
)

SECRETS_CONFIG = """!
service password-encryption
username admin secret 9 $9$FAKESECRET-ADMIN-9f3a7b
enable secret 9 $9$FAKESECRET-ENABLE-44cc22
!
"""

BROKEN_TEMPLATE = "Value X (\\S+\n\nStart\n  ^foo -> Record\n"

# A template that compiles but matches nothing in SECRETS_CONFIG.
NO_MATCH_TEMPLATE = """Value USERNAME (\\S+)
Value TYPE ([0-9])

Start
  ^local-user ${USERNAME} credential-type ${TYPE} -> Record
"""


def _post_checks():
    return [
        {"name": "all-secrets-type-6-or-9", "collect": "config.running",
         "parse": "textfsm:passwords", "assert": "every record.type in [6, 9]",
         "on_fail": "halt"},
        {"name": "login-still-works", "collect": "reachability",
         "assert": "auth == true", "on_fail": "halt"},
    ]


def _passwords_entry(**overrides):
    entry = template_entry(
        "show running-config", "passwords", BUILTIN_PASSWORDS_TEMPLATE, sensitive=True
    )
    entry.update(overrides)
    return entry


def _records(result):
    return result["capabilityResults"][0]["details"]["collections"]


def test_verify_run_allowlisted_on_all_three_platforms():
    for platform in ("ios-xe", "eos", "fortios"):
        assert "verify.run" in CAPABILITIES_BY_PLATFORM[platform], platform
        assert "precheck.run" in CAPABILITIES_BY_PLATFORM[platform], platform


def test_verify_run_collects_and_parses_post_phase():
    factory = FakeDriverFactory(outputs={
        "show running-config": SECRETS_CONFIG,
        "show version": SHOW_VERSION,
    })
    worker, _stdin, stdout, _stderr = make_worker(factory=factory)
    job = make_precheck_job(
        _post_checks(), [_passwords_entry()], capability="verify.run"
    )
    result, _messages = run_job_through_worker(worker, stdout, job)
    assert result["status"] == "completed", json.dumps(result, indent=2)[:2000]
    cap = result["capabilityResults"][0]
    assert cap["summary"].startswith("verify.run:")
    records = _records(result)
    rec = [r for r in records if r["checkName"] == "all-secrets-type-6-or-9"][0]
    assert rec["status"] == "collected"
    assert rec["rows"] == [
        {"USERNAME": "admin", "TYPE": "9"},
        {"USERNAME": "", "TYPE": "9"},
    ]
    # Sensitive command: rows + hash only, and no debug payload on a
    # production run (parseDebug not requested).
    assert "rawText" not in rec
    assert "parseDebug" not in rec
    assert "FAKESECRET" not in json.dumps(result)
    rec = [r for r in records if r["checkName"] == "login-still-works"][0]
    assert rec["status"] == "collected" and rec["auth"] is True


def test_verify_run_envelope_requires_plan_ref():
    validator = EnvelopeValidator(b"K" * 32, "rg-lab", CAPABILITIES_BY_PLATFORM)
    ok, reason, _ = validator.validate(
        make_envelope(capability="verify.run", planRef=None), "ios-xe"
    )
    assert not ok and reason == "plan-required"
    for platform in ("ios-xe", "eos", "fortios"):
        validator = EnvelopeValidator(b"K" * 32, "rg-lab", CAPABILITIES_BY_PLATFORM)
        ok, _reason, notes = validator.validate(
            make_envelope(capability="verify.run", planRef="pack:password-encryption:1"),
            platform,
        )
        assert ok, platform
        assert notes["plan"] == "pack:password-encryption:1"
    validator = EnvelopeValidator(b"K" * 32, "rg-lab", CAPABILITIES_BY_PLATFORM)
    ok, reason, _ = validator.validate(
        make_envelope(capability="verify.run", planRef="pack:x:1"), "nxos"
    )
    assert not ok and reason == "unsupported-capability"


def test_verify_run_job_message_requires_checks_and_templates():
    job = make_precheck_job([], [], capability="verify.run")
    del job["checks"]
    ok, reason, details = validate_job_message(job)
    assert not ok and details["missingField"] == "checks"
    job = make_precheck_job([], [], capability="verify.run")
    del job["templates"]
    ok, reason, details = validate_job_message(job)
    assert not ok and details["missingField"] == "templates"


def test_verify_run_template_hash_mismatch_refuses_job():
    factory = FakeDriverFactory(outputs={"show running-config": SECRETS_CONFIG})
    worker, _stdin, stdout, _stderr = make_worker(factory=factory)
    job = make_precheck_job(
        _post_checks()[:1],
        [_passwords_entry(templateSha256="0" * 64)],
        capability="verify.run",
    )
    result, _messages = run_job_through_worker(worker, stdout, job)
    assert result["status"] == "failed"
    assert result["failureCode"] == "TEMPLATE_HASH_MISMATCH"


def _run_with_debug(template_body, parse_debug_marker):
    checks = [
        {"name": "all-secrets-type-6-or-9", "collect": "config.running",
         "parse": "textfsm:passwords", "assert": "row_exists", "on_fail": "halt"},
    ]
    entry = template_entry(
        "show running-config", "passwords", template_body, sensitive=True
    )
    factory = FakeDriverFactory(outputs={"show running-config": SECRETS_CONFIG})
    worker, _stdin, stdout, _stderr = make_worker(factory=factory)
    overrides = {} if parse_debug_marker is None else {"parseDebug": parse_debug_marker}
    job = make_precheck_job(checks, [entry], capability="verify.run", **overrides)
    result, _messages = run_job_through_worker(worker, stdout, job)
    return result


def test_parse_debug_only_when_explicitly_requested():
    # Production (no flag): a failed parse carries NO debug payload.
    result = _run_with_debug(BROKEN_TEMPLATE, None)
    rec = _records(result)[0]
    assert rec["status"] == "parse_failed"
    assert "parseDebug" not in rec
    assert "FAKESECRET" not in json.dumps(result)

    # Explicit false is also production.
    result = _run_with_debug(BROKEN_TEMPLATE, False)
    assert "parseDebug" not in _records(result)[0]


def test_parse_debug_payload_is_redacted():
    result = _run_with_debug(BROKEN_TEMPLATE, True)
    assert result["status"] == "completed"
    rec = _records(result)[0]
    assert rec["status"] == "parse_failed"
    debug = rec["parseDebug"]
    assert debug["reason"] == "parse_failed"
    assert debug["templateName"] == "passwords"
    assert debug["templateVersion"] == "1"
    assert debug["command"] == "show running-config"
    assert debug["redacted"] is True
    assert "error" in debug
    # The excerpt is present for the author but every secret span is
    # redacted by the worker secret scan — the fake secret values
    # appear nowhere in the whole result.
    assert "[REDACTED]" in debug["excerpt"]
    assert "FAKESECRET" not in json.dumps(result)
    assert "rawText" not in rec


def test_parse_debug_no_rows_names_fields_and_unmatched_lines():
    result = _run_with_debug(NO_MATCH_TEMPLATE, True)
    rec = _records(result)[0]
    assert rec["status"] == "collected"
    assert rec["rows"] == []
    debug = rec["parseDebug"]
    assert debug["reason"] == "no_rows"
    assert debug["fields"] == ["USERNAME", "TYPE"]
    # Lines no rule matched are named (redacted), so the author can
    # see the shape the template missed.
    assert any("service password-encryption" in line for line in debug["unmatchedLines"])
    assert "FAKESECRET" not in json.dumps(result)


def test_parse_debug_absent_when_parse_succeeds():
    result = _run_with_debug(BUILTIN_PASSWORDS_TEMPLATE, True)
    rec = _records(result)[0]
    assert rec["status"] == "collected"
    assert rec["rows"]
    assert "parseDebug" not in rec


def test_parse_debug_must_be_boolean_and_check_run_only():
    job = make_precheck_job([], [], capability="verify.run", parseDebug="yes")
    ok, reason, details = validate_job_message(job)
    assert not ok and details["missingField"] == "parseDebug"
    # A Step 16 job may not request parse debug at all.
    job = make_job(parseDebug=True)
    ok, reason, details = validate_job_message(job)
    assert not ok and details["missingField"] == "parseDebug"
    # The hash in the record still pins the template actually used.
    result = _run_with_debug(BUILTIN_PASSWORDS_TEMPLATE, True)
    assert _records(result)[0]["templateSha256"] == sha256_hex(BUILTIN_PASSWORDS_TEMPLATE)
