"""Capability tests with the FakeDriver (no netmiko, no device).

Covers inventory parsing (ntc-templates path falls back to regex
when the library is absent), config fetch/backup, the baseline
diff (counts + no-baseline + backup-too-large), and the fixed
command tables (no arbitrary CLI text is ever sent).
"""

import hashlib
import os
import tempfile

from molecule_relay.capabilities import (
    CapabilityContext,
    compute_diff_counts,
    parse_ip_interface_brief,
    parse_show_inventory,
    parse_show_version,
    run_capability,
)
from molecule_relay.drivers import FakeDriver
from molecule_relay.evidence import EvidenceBuffer
from tests.helpers import (
    RUNNING_CONFIG,
    SHOW_INVENTORY,
    SHOW_IP_BRIEF,
    SHOW_VERSION,
    STARTUP_CONFIG,
    fake_outputs_for,
)


def _ctx(capability, previous_backup=None):
    evidence = EvidenceBuffer(tempfile.mkdtemp(prefix="relay-evidence-"), "job_cap")
    driver = FakeDriver(fake_outputs_for(capability))
    ctx = CapabilityContext(
        ci_id="CI-100",
        platform="ios-xe",
        driver=driver,
        evidence=evidence,
        read_timeout=60,
        previous_backup=previous_backup,
    )
    return ctx, driver, evidence


def test_parse_show_version():
    facts = parse_show_version(SHOW_VERSION)
    assert facts["version"] == "17.06.05"
    assert facts["serial"] == "FOC1234A5B6"


def test_parse_show_inventory():
    facts = parse_show_inventory(SHOW_INVENTORY)
    assert facts["serial"] == "FOC1234A5B6"
    # Classic Cisco inventory carries the model as PID.
    assert facts["model"] == "C9300-24T"


def test_parse_show_inventory_drones_pid_fallback():
    # Drones routers never emit "Model Number:"; the PID line is
    # the only model source (Drones live test 2026-12-03).
    facts = parse_show_inventory(
        'NAME: "Chassis", DESCR: "Drones DRN-9300 Chassis"\n'
        "PID: DRN-9300, VID: 1.0, SN: DRN93001411999\n"
    )
    assert facts["model"] == "DRN-9300"
    assert facts["serial"] == "DRN93001411999"


def test_parse_ip_interface_brief_regex_fallback():
    interfaces = parse_ip_interface_brief(SHOW_IP_BRIEF)
    by_name = {i["name"]: i for i in interfaces}
    assert by_name["GigabitEthernet0/0"]["status"] == "up"
    assert by_name["GigabitEthernet0/0"]["protocol"] == "up"
    assert by_name["GigabitEthernet0/1"]["status"] == "administratively down"
    assert by_name["Vlan1"]["ipAddress"] == "192.168.1.1"


def test_inventory_collect_returns_facts_and_evidence():
    ctx, driver, evidence = _ctx("inventory.collect")
    result = run_capability("inventory.collect", ctx)
    assert result["status"] == "completed"
    facts = result["facts"]
    assert facts["schema_version"] == 1
    assert facts["vendor"] == "cisco"
    assert facts["platform"] == "ios-xe"
    assert facts["common"]["os_version"] == "17.06.05"
    assert facts["common"]["serial_number"] == "FOC1234A5B6"
    assert len(facts["common"]["interfaces"]) == 3
    assert result["summary"].startswith("2 interfaces up, 1 down")
    assert len(result["evidenceRefs"]) == 3
    assert result["configHashes"] == {"before": None, "after": None}
    # Only the fixed command table was sent — no free-form commands.
    assert driver.commands_run == [
        "show version",
        "show inventory",
        "show ip interface brief",
    ]


def test_inventory_collect_three_layer_contract():
    # Facts contract (Relay Design §4.4, issue #13): inventory.collect
    # returns a versioned three-layer facts object — common normalized
    # facts, vendor-specific facts namespaced by vendor + platform,
    # and the original parser outputs retained under source. The
    # pre-fix shape (details.facts, flat) is NOT emitted.
    ctx, driver, evidence = _ctx("inventory.collect")
    result = run_capability("inventory.collect", ctx)
    assert result["status"] == "completed"
    assert "facts" not in result.get("details", {})
    facts = result["facts"]
    assert facts["schema_version"] == 1
    assert facts["vendor"] == "cisco"
    assert facts["platform"] == "ios-xe"
    common = facts["common"]
    assert common["model"] == "C9300-24T"
    assert common["serial_number"] == "FOC1234A5B6"
    assert common["os_version"] == "17.06.05"
    assert "hostname" not in common  # the fixture reports no hostname
    assert common["management_addresses"] == ["10.0.0.1", "192.168.1.1"]
    assert common["hardware_inventory"] == [
        {
            "name": "Switch 01",
            "model": "C9300-24T",
            "serial_number": "FOC1234A5B6",
            "hardware_revision": "V01",
            "description": "Cisco Catalyst 9300 Switch",
        }
    ]
    assert common["software_inventory"] == [{"name": "ios-xe", "version": "17.06.05"}]
    # Vendor-specific namespace exists: the ntc show-version row has
    # fields common does not normalize (software image, release).
    # The inventory row decomposes fully into common, so it leaves
    # nothing behind.
    ns = facts["vendor_specific"]["cisco"]["ios-xe"]
    assert ns["show_version"] == {"software_image": "CAT3K_CAA-UNIVERSALK9-M", "release": "fc2"}
    assert "show_inventory" not in ns
    # Source retains the parser outputs + provenance; raw command
    # text stays in evidence, never in facts.
    source = facts["source"]
    assert source["collection_method"] == "ssh"
    assert source["commands"] == ["show version", "show inventory", "show ip interface brief"]
    assert source["raw_inventory"]["show_version"]["regex_facts"]["serial"] == "FOC1234A5B6"
    assert len(source["raw_inventory"]["show_ip_interface_brief"]) == 3


def test_inventory_collect_partial_collection_keeps_what_was_collected():
    # Partial collection: the device answered show version but the
    # inventory text is empty — the worker still emits the three-layer
    # object with what was collected (serial from version) and no
    # invented fields: the model came from the inventory PID line,
    # so with no inventory text it is absent, not guessed.
    # Refusing it is the engine's job, not the worker's: the worker
    # reports, the engine validates.
    ctx, driver, evidence = _ctx("inventory.collect")
    driver.outputs["show inventory"] = ""
    result = run_capability("inventory.collect", ctx)
    assert result["status"] == "completed"
    facts = result["facts"]
    assert facts["common"]["serial_number"] == "FOC1234A5B6"
    assert "model" not in facts["common"]
    assert facts["common"]["hardware_inventory"] == [{"serial_number": "FOC1234A5B6"}]


def test_config_fetch_stores_running_and_startup():
    ctx, driver, evidence = _ctx("config.fetch")
    result = run_capability("config.fetch", ctx)
    assert result["status"] == "completed"
    assert len(result["evidenceRefs"]) == 2
    assert result["details"]["runningSha256"] == hashlib.sha256(RUNNING_CONFIG.encode()).hexdigest()
    assert result["details"]["startupSha256"] == hashlib.sha256(STARTUP_CONFIG.encode()).hexdigest()
    assert result["details"]["isBackup"] is False
    assert driver.commands_run == ["show running-config", "show startup-config"]


def test_evidence_refs_carry_resolvable_filenames():
    # Engine contract (rust/src/relay.rs evaluate_result): it
    # resolves each ref by ref["filename"] joined to the job's
    # buffer dir and verifies the sha256. The worker used to emit
    # only "name" (the display name), so the engine silently
    # skipped every ref and stored no evidence even though the
    # capability completed (Drones live test 2026-12-03).
    ctx, driver, evidence = _ctx("config.fetch")
    result = run_capability("config.fetch", ctx)
    assert result["status"] == "completed"
    for ref in result["evidenceRefs"]:
        filename = ref.get("filename")
        assert filename, "evidence ref must carry the on-disk filename"
        assert "/" not in filename and ".." not in filename
        path = os.path.join(evidence.dir, filename)
        assert os.path.isfile(path), f"ref filename {filename!r} not in evidence dir"
        with open(path, "rb") as fh:
            body = fh.read()
        assert hashlib.sha256(body).hexdigest() == ref["sha256"]
        assert ref["name"] in ("running-config.txt", "startup-config.txt")


def test_config_backup_flagged_as_backup():
    ctx, driver, evidence = _ctx("config.backup")
    result = run_capability("config.backup", ctx)
    assert result["status"] == "completed"
    assert result["details"]["isBackup"] is True
    assert result["details"]["backupSha256"] == hashlib.sha256(RUNNING_CONFIG.encode()).hexdigest()
    kinds = {ref["kind"] for ref in result["evidenceRefs"]}
    assert kinds == {"backup"}


def test_config_diff_counts_added_removed_changed():
    before = "a\nb\nc\nd\ne\n"
    after = "a\nB\nc\ne\nf\n"
    # equal a; replace b->B (changed 1); equal c; delete d (removed 1);
    # equal e; insert f (added 1).
    counts = compute_diff_counts(before, after)
    assert counts["added"] == 1
    assert counts["removed"] == 1
    assert counts["changed"] == 1
    assert counts["differs"] is True
    assert "B" in counts["diffText"]


def test_config_diff_identical_is_no_diff():
    counts = compute_diff_counts(RUNNING_CONFIG, RUNNING_CONFIG)
    assert counts["differs"] is False
    assert counts["added"] == 0 and counts["removed"] == 0 and counts["changed"] == 0


def test_config_diff_against_previous_backup():
    previous = {
        "backupSha256": hashlib.sha256(RUNNING_CONFIG.encode()).hexdigest(),
        "backupContent": RUNNING_CONFIG.replace("hostname lab-switch-01", "hostname old-name"),
    }
    ctx, driver, evidence = _ctx("config.diff", previous_backup=previous)
    result = run_capability("config.diff", ctx)
    assert result["status"] == "completed"
    assert result["details"]["differs"] is True
    assert result["details"]["changed"] == 1
    assert result["details"]["added"] == 0
    assert result["details"]["removed"] == 0
    assert any(ref["kind"] == "diff" for ref in result["evidenceRefs"])


def test_config_diff_no_baseline_is_completed_with_null():
    ctx, driver, evidence = _ctx("config.diff", previous_backup=None)
    result = run_capability("config.diff", ctx)
    assert result["status"] == "completed"
    assert result["details"]["differs"] is None
    assert result["details"]["note"] == "no-baseline"
    # A baseline is never invented: no diff evidence, no counts.
    assert not any(ref["kind"] == "diff" for ref in result["evidenceRefs"])


def test_config_diff_backup_too_large_is_not_supported():
    big = "x\n" * (300 * 1024)  # > 256 KiB inline limit
    previous = {"backupSha256": "deadbeef", "backupContent": big}
    ctx, driver, evidence = _ctx("config.diff", previous_backup=previous)
    result = run_capability("config.diff", ctx)
    assert result["status"] == "not-supported"
    assert result["details"]["reason"] == "backup-too-large"


def test_unknown_capability_for_platform_is_not_supported():
    ctx, driver, evidence = _ctx("config.fetch")
    result = run_capability("config.apply", ctx)
    assert result["status"] == "not-supported"


def test_command_rejection_in_output_fails_the_target():
    ctx, driver, evidence = _ctx("config.fetch")
    driver.outputs["show running-config"] = "% Invalid input detected at '^' marker."
    result = run_capability("config.fetch", ctx)
    assert result["status"] == "failed"
    assert result["failureCode"] == "COMMAND_REJECTED"
    assert result["failureKind"] == "command-acceptance"


def test_running_sha256_is_post_redaction_issue20():
    ctx, driver, evidence = _ctx("config.fetch")
    secret_cfg = RUNNING_CONFIG + "username admin secret sha512 deadbeefhash\n"
    driver.outputs["show running-config"] = secret_cfg
    result = run_capability("config.fetch", ctx)
    ref = result["evidenceRefs"][0]
    assert result["details"]["runningSha256"] == ref["sha256"]
    assert result["details"]["runningSha256"] != hashlib.sha256(secret_cfg.encode()).hexdigest()
