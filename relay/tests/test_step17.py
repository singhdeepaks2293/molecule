"""Step 17 tests: EOS platform, TextFSM parse path, precheck.run.

EOS parsers are verified against real Drones router output captured
live via Netmiko (relay/tests/fixtures/drones_*.txt — EOS SSH 2222,
IOS-XE SSH 2223, release binaries built from current source,
2026-12-03). ``show inventory`` is rejected by BOTH flavours
(``% Invalid input``), so inventory.collect fails honestly with
COMMAND_REJECTED on the live routers; the positive EOS facts test
below uses a canned inventory reply to prove the parse path.
"""

import json
import os
import sys
import tempfile

import pytest

import molecule_relay.capabilities as capabilities
from molecule_relay.capabilities import (
    CAPABILITIES_BY_PLATFORM,
    COMMANDS,
    CapabilityContext,
    parse_ip_interface_brief,
    parse_show_inventory,
    parse_show_version,
    run_capability,
)
from molecule_relay.drivers import DEVICE_TYPE_BY_PLATFORM, FakeDriver
from molecule_relay.envelope import EnvelopeValidator, validate_job_message
from molecule_relay.evidence import EvidenceBuffer
from molecule_relay.textfsm_parse import (
    BUILTIN_PASSWORDS_TEMPLATE,
    TEMPLATE_HASH_MISMATCH,
    TemplateHashMismatch,
    clear_template_cache,
    parse_with_template,
    sha256_hex,
    verify_template_hash,
)
from tests.helpers import (
    SHOW_IP_BRIEF,
    SHOW_VERSION,
    STARTUP_CONFIG,
    FakeDriverFactory,
    make_envelope,
    make_job,
    make_precheck_job,
    make_worker,
    run_job_through_worker,
    template_entry,
)

FIXTURES = os.path.join(os.path.dirname(os.path.abspath(__file__)), "fixtures")


def _fixture(name):
    with open(os.path.join(FIXTURES, name)) as fh:
        return fh.read()


EOS_VERSION = _fixture("drones_eos_show_version.txt")
EOS_BRIEF = _fixture("drones_eos_show_ip_interface_brief.txt")
EOS_RUNNING = _fixture("drones_eos_show_running-config.txt")
EOS_INVENTORY = _fixture("drones_eos_show_inventory.txt")
IOSXE_VERSION = _fixture("drones_iosxe_show_version.txt")
IOSXE_BRIEF = _fixture("drones_iosxe_show_ip_interface_brief.txt")
IOSXE_RUNNING = _fixture("drones_iosxe_show_running-config.txt")
IOSXE_INVENTORY = _fixture("drones_iosxe_show_inventory.txt")

# Config lines in the Appendix A passwords-template shape, carrying
# known fake secret VALUES (never to appear in any parsed row).
SECRETS_CONFIG = """!
service password-encryption
username admin secret 9 $9$FAKESECRET-ADMIN-9f3a7b
username backup password 6 FAKESECRET-BACKUP-77aa11
enable secret 9 $9$FAKESECRET-ENABLE-44cc22
!
"""

BROKEN_TEMPLATE = "Value X (\\S+\n\nStart\n  ^foo -> Record\n"


def _passwords_template_entry(**overrides):
    entry = template_entry("show running-config", "passwords", BUILTIN_PASSWORDS_TEMPLATE)
    entry.update(overrides)
    return entry


def _cap_ctx(platform, outputs):
    """A plain CapabilityContext over a FakeDriver (no checks)."""
    evidence = EvidenceBuffer(tempfile.mkdtemp(prefix="relay-evidence-"), "job_cap")
    driver = FakeDriver(outputs)
    ctx = CapabilityContext(
        ci_id="CI-100", platform=platform, driver=driver,
        evidence=evidence, read_timeout=60,
    )
    return ctx, driver, evidence


def _records(result):
    return result["details"]["collections"]


def _record(records, check_name, command):
    for record in records:
        if record["checkName"] == check_name and record["command"] == command:
            return record
    raise AssertionError("no record for %r / %r in %r" % (check_name, command, records))


# ---------------------------------------------------------------- EOS platform
def test_eos_device_type_mapping():
    assert DEVICE_TYPE_BY_PLATFORM["eos"] == "arista_eos"
    assert DEVICE_TYPE_BY_PLATFORM["ios-xe"] == "cisco_ios"


def test_eos_capability_and_command_tables():
    assert CAPABILITIES_BY_PLATFORM["eos"] == {
        "inventory.collect", "config.fetch", "config.backup", "config.diff", "precheck.run", "verify.run",
    }
    assert CAPABILITIES_BY_PLATFORM["ios-xe"] == {
        "inventory.collect", "config.fetch", "config.backup", "config.diff", "precheck.run", "verify.run",
    }
    assert COMMANDS["eos"] == {
        "inventory.collect": ["show version", "show inventory", "show ip interface brief"],
        "config.fetch": ["show running-config", "show startup-config"],
        "config.backup": ["show running-config", "show startup-config"],
        "config.diff": ["show running-config"],
    }


def test_parse_show_version_eos_fixture():
    # Real Drones EOS output: model + serial must be facts.
    facts = parse_show_version(EOS_VERSION, "arista_eos")
    assert facts["version"] == "1.0.0"
    assert facts["serial"] == "DRN7050X738138"
    assert facts["model"] == "DRN-7050X"


def test_parse_show_version_iosxe_drones_fixture():
    # Real Drones IOS-XE output: the ntc cisco_ios template parses
    # version + serial; the model comes from the Drones model line.
    facts = parse_show_version(IOSXE_VERSION, "cisco_ios")
    assert facts["version"] == "1.0.0"
    assert facts["serial"] == "DRN9300026877"
    assert facts["model"] == "DRN-9300"


def test_parse_ip_brief_eos_ntc_path():
    # ntc-templates arista_eos parses the real Drones EOS table.
    interfaces = parse_ip_interface_brief(EOS_BRIEF, "arista_eos")
    by_name = {i["name"]: i for i in interfaces}
    assert sorted(by_name) == ["Ethernet1", "Ethernet2", "Loopback0", "Management1"]
    assert by_name["Ethernet1"] == {
        "name": "Ethernet1", "ipAddress": "unassigned", "status": "up", "protocol": "up",
    }
    assert by_name["Loopback0"]["status"] == "up"
    assert by_name["Management1"]["protocol"] == "up"


def test_parse_ip_brief_eos_regex_fallback():
    # Same rows from the EOS regex when ntc-templates is unavailable.
    import molecule_relay.capabilities as cap_mod

    real_ntc = cap_mod._try_ntc_parse
    cap_mod._try_ntc_parse = lambda *args: None
    try:
        interfaces = parse_ip_interface_brief(EOS_BRIEF, "arista_eos")
    finally:
        cap_mod._try_ntc_parse = real_ntc
    by_name = {i["name"]: i for i in interfaces}
    assert sorted(by_name) == ["Ethernet1", "Ethernet2", "Loopback0", "Management1"]
    assert by_name["Ethernet2"]["ipAddress"] == "unassigned"
    assert by_name["Loopback0"]["status"] == "up"
    # CIDR-form address is carried as the raw device token.
    cap_mod._try_ntc_parse = lambda *args: None
    try:
        rows = parse_ip_interface_brief("Ethernet1 10.0.0.1/24 up up 9214\n", "arista_eos")
    finally:
        cap_mod._try_ntc_parse = real_ntc
    assert rows[0]["ipAddress"] == "10.0.0.1/24"


def test_parse_ip_brief_iosxe_drones_fixture():
    interfaces = parse_ip_interface_brief(IOSXE_BRIEF, "cisco_ios")
    by_name = {i["name"]: i for i in interfaces}
    assert sorted(by_name) == ["GigabitEthernet0/0/0", "GigabitEthernet0/0/1", "Loopback0"]
    assert by_name["GigabitEthernet0/0/0"]["status"] == "administratively down"
    assert by_name["Loopback0"]["protocol"] == "down"


def test_inventory_collect_eos_fails_honestly_on_live_rejection():
    # Both Drones flavours reject `show inventory` (% Invalid input),
    # so inventory.collect fails with COMMAND_REJECTED — never faked.
    outputs = {
        "show version": EOS_VERSION,
        "show inventory": EOS_INVENTORY,  # "% Invalid input\n"
        "show ip interface brief": EOS_BRIEF,
    }
    ctx, driver, _evidence = _cap_ctx("eos", outputs)
    result = run_capability("inventory.collect", ctx)
    assert result["status"] == "failed"
    assert result["failureCode"] == "COMMAND_REJECTED"
    assert result["failureKind"] == "command-acceptance"
    assert driver.commands_run == ["show version", "show inventory"]


def test_inventory_collect_eos_facts_with_canned_inventory():
    # The EOS facts path end to end (model + serial from show version
    # and the inventory PID line, interfaces via ntc arista_eos).
    outputs = {
        "show version": EOS_VERSION,
        "show inventory": 'NAME: "Chassis", DESCR: "Drones DRN-7050X Chassis"\n'
        "PID: DRN-7050X, VID: 1.0, SN: DRN7050X738138\n",
        "show ip interface brief": EOS_BRIEF,
    }
    ctx, driver, _evidence = _cap_ctx("eos", outputs)
    result = run_capability("inventory.collect", ctx)
    assert result["status"] == "completed"
    facts = result["facts"]
    assert facts["schema_version"] == 1
    assert facts["vendor"] == "arista"
    assert facts["platform"] == "eos"
    assert facts["common"]["model"] == "DRN-7050X"
    assert facts["common"]["serial_number"] == "DRN7050X738138"
    assert facts["common"]["os_version"] == "1.0.0"
    assert len(facts["common"]["interfaces"]) == 4
    assert facts["common"]["management_addresses"] == []
    assert facts["common"]["hardware_inventory"] == [
        {"model": "DRN-7050X", "serial_number": "DRN7050X738138"}
    ]


def test_inventory_collect_eos_arista_table_inventory():
    # The real Drones EOS `show inventory` shape (Arista System/Model
    # table, not the Cisco-shaped text): the ntc arista_eos rows feed
    # the hardware inventory, and the vendor namespace stays empty —
    # the rows decompose fully into common.
    outputs = {
        "show version": EOS_VERSION,
        "show inventory": (
            "System DRN-7050X\n"
            "      Model\n"
            "      ---------------------------------------------------------\n"
            "      Description\n"
            "      ---------------------------------------------------------\n"
            "      DRN-7050X\n"
            "      Drones DRN-7050X Chassis\n"
            "      HW: 01.01\n"
            "      1.0 DRN7050X738138 2026-12-03\n"
        ),
        "show ip interface brief": EOS_BRIEF,
    }
    ctx, driver, _evidence = _cap_ctx("eos", outputs)
    result = run_capability("inventory.collect", ctx)
    assert result["status"] == "completed"
    facts = result["facts"]
    assert facts["vendor"] == "arista"
    assert facts["platform"] == "eos"
    assert facts["common"]["model"] == "DRN-7050X"
    assert facts["common"]["serial_number"] == "DRN7050X738138"
    assert facts["common"]["hardware_inventory"] == [
        {
            "model": "DRN-7050X",
            "serial_number": "DRN7050X738138",
            "hardware_revision": "1.0",
            "description": "Drones DRN-7050X Chassis",
        }
    ]
    assert facts["vendor_specific"] == {"arista": {"eos": {}}}


def test_ntc_parse_actually_runs():
    # Regression test for the Step 16 import bug: `ntc_templates`
    # exports no top-level parse_output, so _try_ntc_parse used to
    # return None on every call and all parsing was regex-only.
    parsed = capabilities._try_ntc_parse("arista_eos", "show ip interface brief", EOS_BRIEF)
    assert isinstance(parsed, list) and len(parsed) == 4
    assert parsed[0]["interface"] == "Ethernet1"


# ---------------------------------------------------------------- TextFSM parse path
def test_verify_template_hash_match_and_mismatch():
    body = BUILTIN_PASSWORDS_TEMPLATE
    assert verify_template_hash(body, sha256_hex(body), template_id="passwords") is True
    with pytest.raises(TemplateHashMismatch) as excinfo:
        verify_template_hash(body, "0" * 64, template_id="passwords")
    assert excinfo.value.code == TEMPLATE_HASH_MISMATCH
    assert excinfo.value.template_id == "passwords"
    with pytest.raises(TemplateHashMismatch):
        verify_template_hash(body, None, template_id="passwords")


def test_parse_with_template_passwords_returns_username_and_type_only():
    parsed = parse_with_template(BUILTIN_PASSWORDS_TEMPLATE, SECRETS_CONFIG)
    assert parsed["headers"] == ["USERNAME", "TYPE"]
    assert parsed["rows"] == [
        {"USERNAME": "admin", "TYPE": "9"},
        {"USERNAME": "backup", "TYPE": "6"},
        {"USERNAME": "", "TYPE": "9"},
    ]
    assert "FAKESECRET" not in json.dumps(parsed)


def test_parse_with_template_bad_template_raises():
    with pytest.raises(Exception):
        parse_with_template(BROKEN_TEMPLATE, "anything")


def test_template_cache_keyed_by_triple_never_name():
    clear_template_cache()
    from molecule_relay.textfsm_parse import _compiled_cache, get_compiled_template

    a = get_compiled_template("passwords", "1", sha256_hex(BUILTIN_PASSWORDS_TEMPLATE), BUILTIN_PASSWORDS_TEMPLATE)
    b = get_compiled_template("passwords", "1", sha256_hex(BUILTIN_PASSWORDS_TEMPLATE), BUILTIN_PASSWORDS_TEMPLATE)
    assert a is b
    assert len(_compiled_cache) == 1
    # Same name, different hash (re-published body) -> a different entry.
    other_body = BUILTIN_PASSWORDS_TEMPLATE.replace("secret|password", "secret|passwd")
    c = get_compiled_template("passwords", "2", sha256_hex(other_body), other_body)
    assert c is not a
    assert len(_compiled_cache) == 2
    clear_template_cache()


# ---------------------------------------------------------------- precheck.run end to end
def _four_status_job():
    checks = [
        {"name": "all-secrets-type-6-or-9", "collect": "config.running",
         "parse": "textfsm:passwords", "assert": "every record.type in [6, 9]",
         "on_fail": "block"},
        {"name": "login-still-works", "collect": "reachability",
         "assert": "auth == true", "on_fail": "halt"},
        {"name": "inventory-interfaces", "collect": "inventory",
         "parse": "textfsm:interfaces", "assert": "row_exists",
         "on_fail": "warn"},
        {"name": "bad-template-check", "collect": "config.backup",
         "parse": "textfsm:broken", "assert": "row_exists", "on_fail": "warn"},
    ]
    templates = [
        _passwords_template_entry(sensitive=True),
        template_entry("show startup-config", "broken", BROKEN_TEMPLATE),
    ]
    outputs = {
        "show running-config": SECRETS_CONFIG,
        "show startup-config": STARTUP_CONFIG,
        "show version": SHOW_VERSION,
        "show inventory": "% Invalid input\n",
        "show ip interface brief": SHOW_IP_BRIEF,
    }
    return checks, templates, outputs


def test_precheck_run_four_statuses_via_fake_driver():
    checks, templates, outputs = _four_status_job()
    factory = FakeDriverFactory(outputs=outputs)
    worker, _stdin, stdout, _stderr = make_worker(factory=factory)
    job = make_precheck_job(checks, templates)
    result, _messages = run_job_through_worker(worker, stdout, job)
    assert result["status"] == "completed", json.dumps(result, indent=2)[:2000]
    cap = result["capabilityResults"][0]
    assert cap["status"] == "completed"
    records = _records(cap)

    # collected: passwords parsed from the running config.
    rec = _record(records, "all-secrets-type-6-or-9", "show running-config")
    assert rec["status"] == "collected"
    assert rec["rows"] == [
        {"USERNAME": "admin", "TYPE": "9"},
        {"USERNAME": "backup", "TYPE": "6"},
        {"USERNAME": "", "TYPE": "9"},
    ]
    assert rec["templateId"] == "passwords"
    assert rec["templateVersion"] == "1"
    assert rec["templateSha256"] == sha256_hex(BUILTIN_PASSWORDS_TEMPLATE)
    assert rec["rawSha256"] == sha256_hex(SECRETS_CONFIG)
    # Sensitive command: rows + raw_sha256 ONLY — never rawText.
    assert "rawText" not in rec
    assert "FAKESECRET" not in json.dumps(result)

    # collected: reachability probe — auth true, version facts, raw kept.
    rec = _record(records, "login-still-works", "show version")
    assert rec["status"] == "collected"
    assert rec["auth"] is True
    assert rec["facts"]["version"] == "17.06.05"
    assert rec["rawText"] == SHOW_VERSION

    # collection_failed: the device rejected `show inventory`.
    rec = _record(records, "inventory-interfaces", "show inventory")
    assert rec["status"] == "collection_failed"
    assert rec["errorKind"] == "command-acceptance"
    assert rec["errorCode"] == "COMMAND_REJECTED"

    # no_template: no template entry named `interfaces` for either
    # `show version` or `show ip interface brief`.
    rec = _record(records, "inventory-interfaces", "show version")
    assert rec["status"] == "no_template"
    assert "rows" not in rec
    rec = _record(records, "inventory-interfaces", "show ip interface brief")
    assert rec["status"] == "no_template"
    assert "rows" not in rec

    # parse_failed: the broken template for `show startup-config`
    # cannot compile. (Its sibling record for `show running-config`
    # is no_template: no template named `broken` was resolved for it.)
    rec = _record(records, "bad-template-check", "show startup-config")
    assert rec["status"] == "parse_failed"
    assert rec["errorCode"] == "parse-failed"
    rec = _record(records, "bad-template-check", "show running-config")
    assert rec["status"] == "no_template"

    # The job stayed completed: evaluation is engine-side.
    assert cap["details"]["checkCount"] == 4
    # Each distinct command ran exactly once (show version and show
    # running-config shared across checks).
    assert factory.drivers[0].commands_run == [
        "show running-config", "show version", "show inventory",
        "show ip interface brief", "show startup-config",
    ]


def test_precheck_run_bare_template_name_parses():
    # Regression (live test 2026-12-03): the seeded Appendix A pack
    # writes bare `parse: passwords` (the engine resolves bare names
    # at publish, checks.rs, and the fake worker accepts them), but
    # the real worker only honoured `textfsm:` and returned
    # parse_failed/unknown-parse without ever parsing — so the seeded
    # pack was unevaluated against live output. A bare name IS the
    # template name.
    checks, templates, outputs = _four_status_job()
    checks[0] = dict(checks[0], parse="passwords")
    factory = FakeDriverFactory(outputs=outputs)
    worker, _stdin, stdout, _stderr = make_worker(factory=factory)
    expected_rows = [
        {"USERNAME": "admin", "TYPE": "9"},
        {"USERNAME": "backup", "TYPE": "6"},
        {"USERNAME": "", "TYPE": "9"},
    ]
    # Parse twice with the same worker (same cached compiled
    # template): a TextFSM object accumulates records across
    # ParseText calls unless Reset() is called, so the second parse
    # used to return 6 rows (the first 3 duplicated). Both parses
    # must return exactly the 3 rows.
    for _ in range(2):
        job = make_precheck_job(checks, templates)
        result, _messages = run_job_through_worker(worker, stdout, job)
        assert result["status"] == "completed", json.dumps(result, indent=2)[:2000]
        rec = _record(_records(result["capabilityResults"][0]),
                      "all-secrets-type-6-or-9", "show running-config")
        assert rec["status"] == "collected"
        assert rec["rows"] == expected_rows
        assert rec["templateId"] == "passwords"
        assert "rawText" not in rec


def test_precheck_run_template_hash_mismatch_refuses_job():
    checks, templates, outputs = _four_status_job()
    templates[0] = _passwords_template_entry(templateSha256="0" * 64, sensitive=True)
    factory = FakeDriverFactory(outputs=outputs)
    worker, _stdin, stdout, _stderr = make_worker(factory=factory)
    job = make_precheck_job(checks, templates)
    result, _messages = run_job_through_worker(worker, stdout, job)
    assert result["status"] == "failed"
    assert result["failureKind"] == "protocol-response"
    assert result["failureCode"] == TEMPLATE_HASH_MISMATCH
    assert result["capabilityResults"][0]["details"]["templateId"] == "passwords"


def test_precheck_run_parser_runtime_missing(monkeypatch):
    clear_template_cache()
    monkeypatch.setitem(sys.modules, "textfsm", None)
    checks = [
        {"name": "all-secrets-type-6-or-9", "collect": "config.running",
         "parse": "textfsm:passwords", "assert": "every record.type in [6, 9]",
         "on_fail": "block"},
    ]
    templates = [_passwords_template_entry(sensitive=True)]
    outputs = {"show running-config": SECRETS_CONFIG}
    factory = FakeDriverFactory(outputs=outputs)
    worker, _stdin, stdout, _stderr = make_worker(factory=factory)
    job = make_precheck_job(checks, templates)
    try:
        result, _messages = run_job_through_worker(worker, stdout, job)
    finally:
        monkeypatch.undo()
        clear_template_cache()
    assert result["status"] == "completed"
    rec = _records(result["capabilityResults"][0])[0]
    assert rec["status"] == "parser_runtime_missing"
    assert rec["errorCode"] == "parser-runtime-not-installed"
    assert "rawText" not in rec  # still sensitive, even without a parser


def test_precheck_run_eos_end_to_end_via_fake_driver():
    # EOS flavour: reachability probe parses the real EOS show version.
    checks = [
        {"name": "login-still-works", "collect": "reachability",
         "assert": "auth == true", "on_fail": "halt"},
    ]
    outputs = {"show version": EOS_VERSION}
    factory = FakeDriverFactory(outputs=outputs)
    worker, _stdin, stdout, _stderr = make_worker(factory=factory)
    job = make_precheck_job(checks, [], platform="eos")
    result, _messages = run_job_through_worker(worker, stdout, job)
    assert result["status"] == "completed"
    rec = _records(result["capabilityResults"][0])[0]
    assert rec["status"] == "collected"
    assert rec["auth"] is True
    assert rec["facts"]["model"] == "DRN-7050X"
    assert rec["facts"]["serial"] == "DRN7050X738138"


# ---------------------------------------------------------------- envelope check 6
def _validator():
    return EnvelopeValidator(b"K" * 32, "rg-lab", CAPABILITIES_BY_PLATFORM)


def test_envelope_check6_precheck_requires_plan_ref():
    validator = _validator()
    envelope = make_envelope(capability="precheck.run", planRef=None)
    ok, reason, _notes = validator.validate(envelope, "ios-xe")
    assert not ok and reason == "plan-required"


def test_envelope_check6_precheck_accepts_pack_version_id():
    validator = _validator()
    envelope = make_envelope(capability="precheck.run", planRef="pack:password-encryption:1")
    ok, _reason, notes = validator.validate(envelope, "ios-xe")
    assert ok
    assert notes["plan"] == "pack:password-encryption:1"


def test_envelope_check6_precheck_accepts_eos_too():
    validator = _validator()
    envelope = make_envelope(capability="precheck.run", planRef="pack:password-encryption:1")
    ok, _reason, _notes = validator.validate(envelope, "eos")
    assert ok


def test_envelope_check6_step16_capability_still_rejects_plan_ref():
    validator = _validator()
    envelope = make_envelope(capability="config.fetch", planRef="pack:password-encryption:1")
    ok, reason, _notes = validator.validate(envelope, "ios-xe")
    assert not ok and reason == "plan-unexpected"


def test_envelope_check5_precheck_rejected_on_unknown_platform():
    validator = _validator()
    envelope = make_envelope(capability="precheck.run", planRef="pack:x:1")
    ok, reason, _notes = validator.validate(envelope, "nxos")
    assert not ok and reason == "unsupported-capability"


def test_job_message_precheck_requires_checks_and_templates():
    job = make_precheck_job([], [])
    del job["checks"]
    ok, reason, details = validate_job_message(job)
    assert not ok and reason == "missing-field"
    assert details["missingField"] == "checks"

    job = make_precheck_job([], [])
    del job["templates"]
    ok, reason, details = validate_job_message(job)
    assert not ok and reason == "missing-field"
    assert details["missingField"] == "templates"

    job = make_precheck_job([{"name": "x"}], [])
    ok, reason, details = validate_job_message(job)
    assert not ok and reason == "missing-field"
    assert details["missingField"] == "checks[].name/collect"

    job = make_precheck_job([], [{"command": "show version"}])
    ok, reason, details = validate_job_message(job)
    assert not ok and reason == "missing-field"
    assert details["missingField"] == "templates[].templateId"


def test_job_message_precheck_missing_checks_fails_before_driver():
    checks, templates, outputs = _four_status_job()
    factory = FakeDriverFactory(outputs=outputs)
    worker, _stdin, stdout, _stderr = make_worker(factory=factory)
    job = make_precheck_job(checks, templates)
    del job["checks"]
    result, _messages = run_job_through_worker(worker, stdout, job)
    assert result["status"] == "failed"
    assert result["failureKind"] == "protocol-response"
    assert factory.drivers == []


def test_job_message_step16_needs_no_checks():
    # Step 16 jobs carry no checks/templates; validation is unchanged.
    ok, _reason, _details = validate_job_message(make_job())
    assert ok
