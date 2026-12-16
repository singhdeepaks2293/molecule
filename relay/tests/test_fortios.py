"""FortiOS Relay platform tests (issue #17, v0, EXPERIMENTAL).

All fixtures are REAL Drones DRN-FGT outputs captured live
2026-12-04 (relay/tests/fixtures/drones_fortios_*.txt) — never
hand-written. Covers the FortiOS parsers, the three-layer facts
producer (§3.2), failure classification (§10), FortiOS redaction
(§6), the builtin TextFSM templates (§8), the capability matrix,
the precheck worker path, and the regex/TextFSM parser agreement.
"""
import hashlib
import os
import tempfile

import pytest

from molecule_relay.capabilities import (
    CAPABILITIES_BY_PLATFORM,
    COMMANDS,
    EXPERIMENTAL_PLATFORMS,
    FORTIOS_BACKUP_COMMAND,
    FORTIOS_BACKUP_FILENAME,
    CapabilityContext,
    build_inventory_facts,
    parse_get_system_interface,
    parse_get_system_status,
    run_capability,
)
from molecule_relay.drivers import DEVICE_TYPE_BY_PLATFORM, FakeDriver
from molecule_relay.envelope import EnvelopeValidator
from molecule_relay.evidence import EvidenceBuffer
from molecule_relay.failures import detect_command_rejection
from molecule_relay.redaction import scan_bytes, scrub_text
from molecule_relay.textfsm_parse import (
    BUILTIN_FORTIOS_GET_SYSTEM_INTERFACE_TEMPLATE,
    BUILTIN_FORTIOS_GET_SYSTEM_STATUS_TEMPLATE,
    parse_with_template,
    sha256_hex,
    verify_template_hash,
)
from tests.helpers import (
    SHOW_IP_BRIEF,
    SHOW_VERSION,
    template_entry,
)

FIXTURES = os.path.join(os.path.dirname(os.path.abspath(__file__)), "fixtures")


def _fixture(name):
    with open(os.path.join(FIXTURES, name)) as fh:
        return fh.read()


FORTIOS_STATUS = _fixture("drones_fortios_get_system_status.txt")
FORTIOS_INTERFACE = _fixture("drones_fortios_get_system_interface.txt")
FORTIOS_CONFIG = _fixture("drones_fortios_show_full_configuration.txt")

# The admin hash from the real captured config (a salted hash, not
# plaintext — still credential material; it must never survive a scan).
FORTIOS_ADMIN_HASH = "sha256$drones$9be45b2940e464ce2b28cfb1f4f6b365375fd18cd187936ad3959d02b271d3db"


def _fortios_outputs(**overrides):
    outputs = {
        "get system status": FORTIOS_STATUS,
        "get system interface": FORTIOS_INTERFACE,
        "show full-configuration": FORTIOS_CONFIG,
        FORTIOS_BACKUP_COMMAND: "Configuration saved to flash:%s." % FORTIOS_BACKUP_FILENAME,
    }
    outputs.update(overrides)
    return outputs


def _ctx(platform, capability, outputs=None):
    evidence = EvidenceBuffer(tempfile.mkdtemp(prefix="relay-evidence-"), "job_cap")
    driver = FakeDriver(outputs if outputs is not None else _fortios_outputs())
    ctx = CapabilityContext(
        ci_id="CI-FGT", platform=platform, driver=driver,
        evidence=evidence, read_timeout=60,
    )
    return ctx, driver, evidence


def _precheck_ctx(checks, templates):
    evidence = EvidenceBuffer(tempfile.mkdtemp(prefix="relay-evidence-"), "job_cap")
    driver = FakeDriver(_fortios_outputs())
    ctx = CapabilityContext(
        ci_id="CI-FGT", platform="fortios", driver=driver,
        evidence=evidence, read_timeout=60, checks=checks, templates=templates,
    )
    return ctx


# ---------------------------------------------------------------- parsers
def test_parse_get_system_status_identity():
    facts = parse_get_system_status(FORTIOS_STATUS)
    # Identity decision (plan §3.1): model is the FIRST token of the
    # Version line; os_version is the remainder after it.
    assert facts["model"] == "DRN-FGT"
    assert facts["version"] == "v7.4.1,build2463,230830 (GA.F)"
    assert facts["serial"] == "DRN-FGT-000001"
    assert facts["hostname"] == "DRN-FGT"
    assert facts["operation_mode"] == "NAT"
    assert facts["current_virtual_domain"] == "root"
    assert facts["ha_mode"] == "standalone"
    assert "ha_role" not in facts  # standalone carries no role suffix
    assert facts["release_version"] == "7.4.1"
    assert facts["bios_version"] == "05000000"
    assert facts["fips_cc_mode"] == "disable"
    assert facts["max_virtual_domains"] == "10"
    assert facts["virtual_domain_configuration"] == "disable"
    assert facts["branch_point"] == "2463"


def test_parse_get_system_status_ha_role_suffix():
    # The raw HA field carries ", <role>" on clustered units; the
    # parsed mode token drops it and the role is captured separately.
    clustered = FORTIOS_STATUS.replace("Current HA mode: standalone", "Current HA mode: a-a, master")
    facts = parse_get_system_status(clustered)
    assert facts["ha_mode"] == "a-a"
    assert facts["ha_role"] == "master"


def test_parse_get_system_status_volatile_fields_absent():
    # System time / Uptime / Firewall policies / Last reboot reason
    # are volatile — they never enter facts (else compareBaseline
    # would report drift on every re-run).
    facts = parse_get_system_status(FORTIOS_STATUS)
    assert "system_time" not in facts
    assert "uptime" not in facts
    assert "firewall_policies" not in facts
    assert "last_reboot_reason" not in facts


def test_parse_get_system_status_missing_version_is_partial():
    # Absent/unparseable Version -> model AND os_version omitted
    # (partial collection); the engine refuses it fail-closed.
    facts = parse_get_system_status("Serial-Number: DRN-FGT-000001\nHostname: DRN-FGT\n")
    assert "model" not in facts
    assert "version" not in facts
    assert facts["serial"] == "DRN-FGT-000001"


def test_parse_get_system_interface_three_interfaces():
    interfaces = parse_get_system_interface(FORTIOS_INTERFACE)
    assert [i["name"] for i in interfaces] == ["port1", "port2", "port3"]
    assert interfaces[0]["ip_address"] == "10.0.0.1"
    assert interfaces[0]["netmask"] == "255.255.255.0"
    assert interfaces[0]["allowaccess"] == "ping https ssh"
    assert interfaces[0]["role"] == "wan"
    assert interfaces[0]["speed"] == "auto"
    assert interfaces[0]["type"] == "physical"
    assert interfaces[0]["mtu"] == "1500"
    # port3 has no address and no allowaccess field on the device.
    assert interfaces[2]["ip_address"] == "0.0.0.0"
    assert interfaces[2]["allowaccess"] == ""
    assert interfaces[2]["role"] == "dmz"
    assert all(i["status"] == "up" for i in interfaces)


# ---------------------------------------------------------------- facts contract (§3.2)
def test_build_inventory_facts_fortios_shape():
    facts = build_inventory_facts("fortios", _fortios_outputs(), "fortinet")
    assert facts["schema_version"] == 1
    assert facts["vendor"] == "fortinet"
    assert facts["platform"] == "fortios"
    common = facts["common"]
    assert common["model"] == "DRN-FGT"
    assert common["serial_number"] == "DRN-FGT-000001"
    assert common["os_version"] == "v7.4.1,build2463,230830 (GA.F)"
    assert common["hostname"] == "DRN-FGT"
    assert common["interfaces"] == [
        {"name": "port1", "ip_address": "10.0.0.1", "status": "up", "protocol": ""},
        {"name": "port2", "ip_address": "10.0.1.1", "status": "up", "protocol": ""},
        {"name": "port3", "ip_address": "0.0.0.0", "status": "up", "protocol": ""},
    ]
    # 0.0.0.0 (no address configured) is excluded from management
    # addresses, like "unassigned" on ios-xe/eos.
    assert common["management_addresses"] == ["10.0.0.1", "10.0.1.1"]
    assert common["hardware_inventory"] == [{"model": "DRN-FGT", "serial_number": "DRN-FGT-000001"}]
    assert common["software_inventory"] == [{"name": "fortios", "version": "v7.4.1,build2463,230830 (GA.F)"}]
    vs = facts["vendor_specific"]["fortinet"]["fortios"]
    assert vs["get_system_status"]["operation_mode"] == "NAT"
    assert vs["get_system_status"]["ha_mode"] == "standalone"
    assert vs["get_system_status"]["release_version"] == "7.4.1"
    assert vs["get_system_status"]["virtual_domain_configuration"] == "disable"
    # speed is the CONFIGURED speed and belongs in vendor_specific
    # (review finding 4 — template and §3.2 example agree on it).
    assert [row["speed"] for row in vs["get_system_interface"]] == ["auto", "auto", "auto"]
    assert vs["get_system_interface"][0]["allowaccess"] == "ping https ssh"
    assert vs["get_system_interface"][2]["allowaccess"] == ""
    # Volatile fields never enter vendor_specific either.
    assert "uptime" not in vs["get_system_status"]
    assert facts["source"]["commands"] == ["get system status", "get system interface"]
    assert facts["source"]["vdom_scope"] == "global-only"
    assert facts["source"]["raw_inventory"]["get_system_status"]["ntc_rows"] is None


def test_build_inventory_facts_fortios_partial_no_identity():
    # Missing Version line -> no identity; the worker still emits
    # the three-layer object and the ENGINE refuses it (FACTS_INVALID).
    facts = build_inventory_facts(
        "fortios",
        {"get system status": "Serial-Number: DRN-FGT-000001\n", "get system interface": FORTIOS_INTERFACE},
        "fortinet",
    )
    assert "model" not in facts["common"]
    assert "os_version" not in facts["common"]
    assert facts["common"]["serial_number"] == "DRN-FGT-000001"


def test_management_addresses_parity_iosxe():
    # Verify-during item (§3.2): ios-xe/eos producers use the same
    # rule — all L3 addresses, excluding "unassigned" (and "0.0.0.0",
    # which their briefs never emit — asserted below from the
    # fixtures, so the extension cannot change their behaviour).
    assert "0.0.0.0" not in SHOW_IP_BRIEF
    facts = build_inventory_facts(
        "ios-xe",
        {"show version": SHOW_VERSION, "show inventory": "", "show ip interface brief": SHOW_IP_BRIEF},
        "cisco_ios",
    )
    assert facts["common"]["management_addresses"] == ["10.0.0.1", "192.168.1.1"]


# ---------------------------------------------------------------- inventory run + VDOM flag
def test_inventory_collect_fortios_run():
    ctx, _driver, _evidence = _ctx("fortios", "inventory.collect")
    result = run_capability("inventory.collect", ctx)
    assert result["status"] == "completed"
    assert result["facts"]["common"]["serial_number"] == "DRN-FGT-000001"
    assert result["summary"].startswith("3 interfaces up, 0 down")
    assert "per_vdom_collection" not in result["details"]


def test_inventory_collect_vdom_enabled_flag():
    # VDOM configuration enabled -> the global-context collection
    # completes, but the result states the limitation explicitly.
    status = FORTIOS_STATUS.replace(
        "Virtual domain configuration: disable", "Virtual domain configuration: enable"
    )
    ctx, _driver, _evidence = _ctx(
        "fortios", "inventory.collect",
        _fortios_outputs(**{"get system status": status}),
    )
    result = run_capability("inventory.collect", ctx)
    assert result["status"] == "completed"
    assert result["details"]["per_vdom_collection"] == "unsupported"


# ---------------------------------------------------------------- config fetch/backup/diff
def test_config_fetch_fortios_uses_full_configuration():
    ctx, driver, _evidence = _ctx("fortios", "config.fetch")
    result = run_capability("config.fetch", ctx)
    assert result["status"] == "completed"
    assert driver.commands_run == ["show full-configuration"]
    # Issue #20: post-redaction hash = stored evidence ref hash
    assert result["details"]["runningSha256"] == result["evidenceRefs"][0]["sha256"]
    assert result["details"]["startupSha256"] is None
    assert result["details"]["isBackup"] is False


def test_config_backup_fortios_device_file_details():
    ctx, driver, _evidence = _ctx("fortios", "config.backup")
    result = run_capability("config.backup", ctx)
    assert result["status"] == "completed"
    assert driver.commands_run == [FORTIOS_BACKUP_COMMAND, "show full-configuration"]
    assert result["details"]["isBackup"] is True
    assert result["details"]["backupSha256"] == result["evidenceRefs"][0]["sha256"]  # #20 post-redaction
    assert result["details"]["deviceBackupFile"] == FORTIOS_BACKUP_FILENAME
    assert result["details"]["deviceBackupConfirmation"] == (
        "Configuration saved to flash:%s." % FORTIOS_BACKUP_FILENAME
    )


def test_config_diff_fortios():
    evidence = EvidenceBuffer(tempfile.mkdtemp(prefix="relay-evidence-"), "job_cap")
    driver = FakeDriver(_fortios_outputs())
    ctx = CapabilityContext(
        ci_id="CI-FGT", platform="fortios", driver=driver, evidence=evidence,
        read_timeout=60,
        previous_backup={"backupContent": FORTIOS_CONFIG, "backupSha256": "x"},
    )
    result = run_capability("config.diff", ctx)
    assert result["status"] == "completed"
    assert result["details"]["differs"] is False


# ---------------------------------------------------------------- failure classification (§10)
@pytest.mark.parametrize(
    "output,expected",
    [
        ("command parse error before 'inventory'\nCommand fail. Return code -61\n", "fortios-parse-error"),
        ("command parse error before 'flash'\nCommand fail. Return code -61\n", "fortios-parse-error"),
        ("value parse error before 'x'\nCommand fail. Return code -3\n", "fortios-value-error"),
        ("Command fail. Return code -61\n", "fortios-command-fail"),
        ("Command fail. reboot is not available on this lab device.\n", "fortios-not-available"),
        ("Command fail. Not implemented in this build: execute restore config (no transfer client in Phase 1)\n", "fortios-not-implemented"),
    ],
)
def test_fortios_rejection_patterns(output, expected):
    assert detect_command_rejection(output) == expected


def test_unknown_return_code_variant_is_not_command_rejected():
    # Review verify-during item: an unknown `Command fail. Return
    # code -N` variant falls to a generic failure, NOT
    # auto-COMMAND_REJECTED.
    assert detect_command_rejection("entry not found in datasource\nCommand fail. Return code -3\n") is None
    assert detect_command_rejection("Command fail. Return code -99\n") is None


def test_rejected_fortios_command_fails_closed():
    # A rejected inventory command is a per-target failure with a
    # named code — never silent success data, never empty facts.
    ctx, _driver, _evidence = _ctx(
        "fortios", "inventory.collect",
        _fortios_outputs(**{"get system interface": "command parse error before 'interface'\nCommand fail. Return code -61\n"}),
    )
    result = run_capability("inventory.collect", ctx)
    assert result["status"] == "failed"
    assert result["failureCode"] == "COMMAND_REJECTED"


# ---------------------------------------------------------------- redaction (§6)
def test_redaction_real_drones_config():
    scrubbed, hits = scan_bytes(FORTIOS_CONFIG.encode())
    text = scrubbed.decode()
    assert FORTIOS_ADMIN_HASH not in text
    # The FortiOS pattern is `set`-anchored, so the whole span
    # `set password ENC <hash>` is replaced (the generic patterns
    # eat the key name the same way); the line survives as a
    # redacted marker and no hash material remains anywhere.
    assert "sha256$" not in text
    assert "fortios-set-secret" in hits
    # No false positive: the force-password-change line survives.
    assert "set force-password-change disable" in text


def test_redaction_set_secret_synthetic():
    # The captured config's RADIUS/TACACS+ sections are empty, so
    # `set secret` is verified against a synthetic FortiOS-syntax
    # fixture (clearly labelled synthetic — review finding 1).
    synthetic = (
        "config user radius\n"
        "    edit \"radius1\"\n"
        "        set server 10.0.0.5\n"
        "        set secret RADIUSSHAREDSECRET123\n"
        "    next\n"
        "end\n"
        "config user tacacs+\n"
        "    edit \"tacacs1\"\n"
        "        set server 10.0.0.6\n"
        "        set secret TACACSSECRET456\n"
        "    next\n"
        "end\n"
    )
    scrubbed, hits = scrub_text(synthetic)
    assert "RADIUSSHAREDSECRET123" not in scrubbed
    assert "TACACSSECRET456" not in scrubbed
    assert "fortios-set-secret" in hits


@pytest.mark.parametrize(
    "line",
    [
        "    set password ENC sha256$abc$0123456789abcdef\n",
        "    set password plaintextsecret\n",
        "    set preshared-key IPSECPSK789\n",
        "    set psksecret IPSECPSK789\n",
        "    set private-key -----BEGIN PRIVATE KEY-----\n",
        "    set community SNMP COMMUNITY\n",
        "    set auth-password SNMPv3AUTH\n",
        "    set priv-password SNMPv3PRIV\n",
        "    set key SOMEKEYMATERIAL\n",
    ],
)
def test_redaction_full_key_set(line):
    # Plan §6: the full FortiOS secret key set, verified against
    # FortiOS syntax at implementation.
    scrubbed, hits = scan_bytes(line.encode())
    assert b"[REDACTED]" in scrubbed
    assert "fortios-set-secret" in hits


# ---------------------------------------------------------------- templates (§8)
def test_templates_parse_fixtures():
    status = parse_with_template(BUILTIN_FORTIOS_GET_SYSTEM_STATUS_TEMPLATE, FORTIOS_STATUS)
    assert len(status["rows"]) == 1
    row = status["rows"][0]
    assert row["MODEL"] == "DRN-FGT"
    assert row["VERSION"] == "v7.4.1,build2463,230830 (GA.F)"
    assert row["SERIAL"] == "DRN-FGT-000001"
    assert row["OPERATION_MODE"] == "NAT"
    assert row["HA_MODE"] == "standalone"
    assert row["HA_ROLE"] == ""
    iface = parse_with_template(BUILTIN_FORTIOS_GET_SYSTEM_INTERFACE_TEMPLATE, FORTIOS_INTERFACE)
    assert len(iface["rows"]) == 3
    assert [r["NAME"] for r in iface["rows"]] == ["port1", "port2", "port3"]
    assert iface["rows"][2]["ALLOWACCESS"] == ""
    assert iface["rows"][0]["SPEED"] == "auto"


def test_template_hash_verifies_and_tamper_fails():
    assert verify_template_hash(
        BUILTIN_FORTIOS_GET_SYSTEM_STATUS_TEMPLATE,
        sha256_hex(BUILTIN_FORTIOS_GET_SYSTEM_STATUS_TEMPLATE),
        template_id="get_system_status",
    ) is True
    with pytest.raises(Exception):
        verify_template_hash(
            BUILTIN_FORTIOS_GET_SYSTEM_STATUS_TEMPLATE,
            "0" * 64,
            template_id="get_system_status",
        )


def test_parser_agreement_regex_vs_textfsm():
    # Verify-during item: regex (facts) and TextFSM (checks) parse
    # the SAME output — an explicit agreement assertion, so a
    # precheck cannot pass while the identity gate fails on the
    # same bytes (and vice versa).
    regex_facts = parse_get_system_status(FORTIOS_STATUS)
    rows = parse_with_template(BUILTIN_FORTIOS_GET_SYSTEM_STATUS_TEMPLATE, FORTIOS_STATUS)["rows"]
    assert len(rows) == 1
    row = rows[0]
    assert row["MODEL"] == regex_facts["model"]
    assert row["VERSION"] == regex_facts["version"]
    assert row["SERIAL"] == regex_facts["serial"]
    assert row["HOSTNAME"] == regex_facts["hostname"]
    assert row["OPERATION_MODE"] == regex_facts["operation_mode"]
    assert row["HA_MODE"] == regex_facts["ha_mode"]
    regex_ifaces = parse_get_system_interface(FORTIOS_INTERFACE)
    tpl_ifaces = parse_with_template(BUILTIN_FORTIOS_GET_SYSTEM_INTERFACE_TEMPLATE, FORTIOS_INTERFACE)["rows"]
    assert len(tpl_ifaces) == len(regex_ifaces) == 3
    for regex_row, tpl_row in zip(regex_ifaces, tpl_ifaces):
        assert tpl_row["NAME"] == regex_row["name"]
        assert tpl_row["IP_ADDRESS"] == regex_row["ip_address"]
        assert tpl_row["STATUS"] == regex_row["status"]
        assert tpl_row["SPEED"] == regex_row["speed"]
        assert tpl_row["ROLE"] == regex_row["role"]
        assert tpl_row["ALLOWACCESS"] == regex_row["allowaccess"]


# ---------------------------------------------------------------- capability matrix + driver
def test_fortios_capability_matrix_and_experimental():
    assert DEVICE_TYPE_BY_PLATFORM["fortios"] == "fortinet"
    assert "fortios" in EXPERIMENTAL_PLATFORMS
    assert CAPABILITIES_BY_PLATFORM["fortios"] == {
        "inventory.collect", "config.fetch", "config.backup", "config.diff", "precheck.run", "verify.run",
    }
    assert COMMANDS["fortios"] == {
        "inventory.collect": ["get system status", "get system interface"],
        "config.fetch": ["show full-configuration"],
        "config.backup": [FORTIOS_BACKUP_COMMAND, "show full-configuration"],
        "config.diff": ["show full-configuration"],
    }
    # No apply path anywhere in the worker set — config.apply is
    # refused at the engine submit gate, never dispatched.
    assert "config.apply" not in CAPABILITIES_BY_PLATFORM["fortios"]
    assert "config.rollback" not in CAPABILITIES_BY_PLATFORM["fortios"]
    assert "config.dryrun" not in CAPABILITIES_BY_PLATFORM["fortios"]


def test_envelope_check5_fortios():
    # Envelope check 5 is generic over CAPABILITIES_BY_PLATFORM:
    # fortios + a supported capability passes, fortios + config.apply
    # fails unsupported-capability, an unknown platform fails too.
    # (Full signed envelopes via the shared helper.)
    from tests.helpers import KEY, make_envelope

    validator = EnvelopeValidator(KEY, "rg-lab", CAPABILITIES_BY_PLATFORM)
    ok, _reason, _notes = validator.validate(
        make_envelope(capability="inventory.collect", nonce="nonce-fgt-001"), "fortios"
    )
    assert ok is True
    ok, reason, _notes = validator.validate(
        make_envelope(capability="config.apply", nonce="nonce-fgt-002"), "fortios"
    )
    assert ok is False
    assert reason == "unsupported-capability"
    ok, reason, _notes = validator.validate(
        make_envelope(capability="inventory.collect", nonce="nonce-fgt-003"), "unknown-platform"
    )
    assert ok is False
    assert reason == "unsupported-capability"


def test_unknown_platform_capability_not_supported():
    ctx, _driver, _evidence = _ctx("unknown-platform", "inventory.collect")
    result = run_capability("inventory.collect", ctx)
    assert result["status"] == "not-supported"


# ---------------------------------------------------------------- precheck worker path
def _status_template_entry(**overrides):
    entry = template_entry(
        "get system status", "get_system_status", BUILTIN_FORTIOS_GET_SYSTEM_STATUS_TEMPLATE
    )
    entry.update(overrides)
    return entry


def _iface_template_entry(**overrides):
    entry = template_entry(
        "get system interface", "get_system_interface", BUILTIN_FORTIOS_GET_SYSTEM_INTERFACE_TEMPLATE
    )
    entry.update(overrides)
    return entry


def test_precheck_reachability_runs_get_system_status():
    checks = [{"name": "login-works", "collect": "reachability", "assert": "auth == true"}]
    ctx = _precheck_ctx(checks, [])
    result = run_capability("precheck.run", ctx)
    assert result["status"] == "completed"
    records = result["details"]["collections"]
    assert len(records) == 1
    # The reachability record carries the probe command's name
    # (`get system status` on FortiOS, `show version` on ios-xe/eos)
    # — the check judges `auth`, not the command name.
    assert records[0]["command"] == "get system status"
    assert records[0]["auth"] is True
    # Reachability facts come from the FortiOS identity parse, not
    # `show version` (which does not exist on FortiOS).
    assert records[0]["facts"]["model"] == "DRN-FGT"
    assert records[0]["facts"]["serial"] == "DRN-FGT-000001"


def test_precheck_inventory_collects_with_fortios_templates():
    checks = [
        {"name": "identity-present", "collect": "inventory", "parse": "get_system_status"},
        {"name": "interfaces-up", "collect": "inventory", "parse": "get_system_interface"},
    ]
    ctx = _precheck_ctx(
        checks, [_status_template_entry(), _iface_template_entry()]
    )
    result = run_capability("precheck.run", ctx)
    assert result["status"] == "completed"
    records = result["details"]["collections"]
    by_check = {(r["checkName"], r["command"]): r for r in records}
    status_rec = by_check[("identity-present", "get system status")]
    assert status_rec["status"] == "collected"
    assert status_rec["rows"][0]["SERIAL"] == "DRN-FGT-000001"
    assert status_rec["templateId"] == "get_system_status"
    iface_rec = by_check[("interfaces-up", "get system interface")]
    assert iface_rec["status"] == "collected"
    assert len(iface_rec["rows"]) == 3
    assert iface_rec["templateId"] == "get_system_interface"
    # No ios-xe/eos template is ever selected for a fortios check.
    assert all(r.get("templateId", "").startswith("get_system_") for r in records if r.get("templateId"))


def test_precheck_config_running_maps_to_full_configuration_and_withholds_raw():
    checks = [{"name": "config-check", "collect": "config.running", "parse": "raw"}]
    ctx = _precheck_ctx(checks, [])
    result = run_capability("precheck.run", ctx)
    assert result["status"] == "completed"
    records = result["details"]["collections"]
    assert len(records) == 1
    assert records[0]["command"] == "show full-configuration"
    assert records[0]["status"] == "collected"
    # Sensitive command: rows + rawSha256 only, never rawText.
    assert "rawText" not in records[0]
    assert records[0]["rawSha256"] == hashlib.sha256(FORTIOS_CONFIG.encode()).hexdigest()


def test_driver_setup_failure_is_attributed_to_the_target():
    """A driver-setup failure (here: the host-key pre-check raising
    HostKeyMismatch before any auth) must reach the engine as a
    per-target failed entry — not as an empty capabilityResults,
    which the engine reports as MISSING_TARGET_RESULT and loses the
    real cause. Found by the #17 live test: a wrong host key closed
    the job as MISSING_TARGET_RESULT instead of HOST_KEY_MISMATCH.
    The entry carries no evidence and no facts, so the target still
    fails closed — only the diagnosis is preserved."""
    from molecule_relay.hostkey import HostKeyMismatch
    from tests.helpers import make_envelope, make_job, make_worker, run_job_through_worker

    class RaisingFactory:
        def __call__(self, **kwargs):
            raise HostKeyMismatch("presented key does not match the trusted fingerprint")

    worker, _stdin, stdout, _stderr = make_worker(factory=RaisingFactory())
    job = make_job(envelope=make_envelope(capability="inventory.collect", nonce="nonce-fgt-hk-001"))
    job["endpoint"]["platform"] = "fortios"
    result, _messages = run_job_through_worker(worker, stdout, job)
    assert result["status"] == "failed"
    assert result["failureCode"] == "HOST_KEY_MISMATCH"
    assert result["failureKind"] == "connectivity"
    entries = result["capabilityResults"]
    assert len(entries) == 1
    assert entries[0]["ciId"] == "CI-100"
    assert entries[0]["status"] == "failed"
    assert entries[0]["failureCode"] == "HOST_KEY_MISMATCH"
    assert entries[0]["failureKind"] == "connectivity"
    assert entries[0]["evidenceRefs"] == []
    assert entries[0]["facts"] is None
