#!/usr/bin/env python3
"""Generate the machine-checkable Kafka event catalogue (Kafka expansion, 2026-12-02).

Mechanical derivation only — no hand-written entries:
  * registered baseline (168): event_schemas seed in rust/src/migrations.rs.
  * proposed §4 (185): Tables 2-13 of ~/workspace/kafka-expansion-proposal.txt,
    minus the 4 audit drops (audit §1.1) -> 181 registered in migration v17.
  * proposed §5 (153): Tables 14-21 of the proposal, catalogue-only, with the
    audit §2 canonical-name decisions recorded per entry (NOT registered).
    28 of the 153 flipped to registered in migration v18 (Step 16 Relay),
    so 125 remain proposed.
  * Step 16 (v18, 58 rows): the Relay family from migration v18 —
    28 flips from §5 proposed plus 30 new registrations. Emission
    status is "emitted" iff the event is in WIRED_V18 (verified
    against a real emit site in rust/src/relay.rs); the rest are
    "registered_not_yet_emitted". The literal scan in
    emitted_baseline_set() is NOT used for v18: every RELAY_* const
    definition is itself a string literal, so the scan would mark
    all of them emitted regardless of use.
  * Step 17 (v19, 16 rows): the Checks family from migration v19 —
    molecule.checks.* (10) + molecule.textfsm.* (6), all new
    registrations (no §5 flips). Emission status is "emitted" iff
    the event is in WIRED_V19 (verified against a real emit site in
    rust/src/checks.rs / rust/src/itsm.rs); the 3 Step 18 events
    (verification_failed, rollback_offered, rollback_executed) stay
    "registered_not_yet_emitted" (see V19_NOTES).
  * Step 17 release (v20, 1 row): `molecule.relay.credential_rotated`,
    a new registration (no §5 flip). Emission status is "emitted"
    (it is in WIRED_V20 — verified against the real emit site in
    rust/src/relay.rs, `rpc_device_rotate_credential`).
  * emission status for baseline events: an event is "emitted" iff its name
    appears as a string literal in rust/src (outside test modules) or as a
    *_EVENT_* / CHG_EVENT_* const value referenced in code; otherwise
    "registered_not_yet_emitted". The 9 wired §4 events are "emitted".
  * payload allowlists: the family slices + COMMON_KEYS in rust/src/events.rs
    (allowed_fields), filtered to the scan-safe subset (no secret-named keys,
    no free-text keys). §5 families have no engine allow-list yet, so they
    get a generic ids/states/codes/counts allowlist.
  * topics: the NEW topic_for() rules for registered events; proposal
    Table 22 topics for §5 proposed events (NOT added to topic_for).

Outputs:
  * rust/event_catalogue.json (549 entries: 424 registered + 125 proposed)
  * /tmp/migration_v17_inserts.sql (181 INSERT lines for MIGRATION_V17_SQL)
  * /tmp/checklist-new-rows.md (181-row emission-checklist fragment)
  * /tmp/proposed-rows.md (125-row proposed fragment for the checklist doc)
  * /tmp/catalogue-stats.json (counts for the docs)

Usage: python3 scripts/generate-event-catalogue.py
Exit non-zero on any count mismatch (168/185/153/181/58/16/1/424/549).
"""
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PROP = Path("/home/hatch/workspace/kafka-expansion-proposal.txt")
MIG = ROOT / "rust/src/migrations.rs"
EVENTS_RS = ROOT / "rust/src/events.rs"
OUT_JSON = ROOT / "rust/event_catalogue.json"

DROPS = {
    "itsm.cmdb.ci.discovered": "itsm.cmdb.ci_discovered",
    "itsm.cmdb.ci.reconciliation_conflict": "itsm.cmdb.ci_conflict_detected",
    "itsm.sync.record_quarantined": "itsm.sync.quarantined",
    "itsm.customfield.definition_deprecated": "itsm.customfield.deprecated",
}

# §4 events wired to a real backing operation in this step (audit §6).
WIRED = {
    "itsm.sla.paused",
    "itsm.sla.resumed",
    "itsm.knowledge.submitted_for_review",
    "itsm.knowledge.archived",
    "itsm.knowledge.expired",
    "itsm.knowledge.feedback_recorded",
    "molecule.security.session_created",
    "itsm.approval.delegated",
    "itsm.integration.instance_updated",
}

# Step 16 (migration v18): Relay events with a real emit site in
# rust/src/relay.rs. Verified mechanically: each RELAY_*/CMDB_* const
# for these events is referenced at least twice (definition + an
# emit_relay_event / emit_cmdb_event call) in non-test code. The
# remaining 15 v18 events have no emit site and stay
# registered_not_yet_emitted (see V18_NOTES).
WIRED_V18 = {
    "molecule.relay.job.created",
    "molecule.relay.job.validated",
    "molecule.relay.job.dispatched",
    "molecule.relay.job.acknowledged",
    "molecule.relay.job.started",
    "molecule.relay.job.completed",
    "molecule.relay.job.failed",
    "molecule.relay.job.expired",
    "molecule.relay.job.timed_out",
    "molecule.relay.job.cancelled",
    "molecule.relay.job.cancel_requested",
    "molecule.relay.job.evaluated",
    "molecule.relay.job.closed",
    "molecule.relay.job.credential_lease_issued",
    "molecule.relay.job.credential_lease_revoked",
    "molecule.relay.evidence_stored",
    "molecule.relay.node.enrolled",
    "molecule.relay.node.revoked",
    "molecule.relay.group_created",
    "molecule.relay.group_updated",
    "molecule.relay.group_member_added",
    "molecule.relay.group_member_removed",
    "molecule.relay.worker_started",
    "molecule.relay.worker_stopped",
    "molecule.relay.worker_crashed",
    "molecule.relay.worker_restarted",
    "molecule.relay.worker_unresponsive",
    "molecule.relay.runtime_unavailable",
    "molecule.relay.runtime_recovered",
    "molecule.relay.capability_changed",
    "molecule.relay.suspended",
    "molecule.relay.endpoint_changed",
    "molecule.relay.credential_ref_changed",
    "molecule.relay.host_key_trusted",
    "molecule.relay.host_key_rotated",
    "molecule.relay.host_key_mismatch",
    "itsm.cmdb.endpoint_created",
    "itsm.cmdb.endpoint_updated",
    "itsm.cmdb.endpoint_retired",
    "itsm.cmdb.device_platform_facts_updated",
    "itsm.cmdb.device_credential_created",
    "itsm.cmdb.device_credential_revoked",
    "itsm.cmdb.device_credential_suspended",
}

# Triggers for the 58 v18 events: the backing operation that emits
# (or would emit) each one.
V18_TRIGGERS = {
    "molecule.relay.job.created": "relay.job.submit — job row created after capability, lab-only, concurrency and change-state validation",
    "molecule.relay.job.validated": "relay.job.submit — validation passed, credential lease issued",
    "molecule.relay.job.dispatched": "relay.job.submit / run_job — job line written to the worker",
    "molecule.relay.job.acknowledged": "Worker ack line for the job (20 s window, one re-dispatch)",
    "molecule.relay.job.rejected": "Worker result with status rejected (Step 16 evaluates it as job.failed; no separate emission)",
    "molecule.relay.job.started": "Worker progress/result — job execution started on target",
    "molecule.relay.job.completed": "Worker result evaluated (evaluate_result) — all targets succeeded",
    "molecule.relay.job.failed": "Worker result evaluated (evaluate_result) — a target failed, or the evidence hash mismatched",
    "molecule.relay.job.expired": "Job wall-clock expiry (10 min) without a result",
    "molecule.relay.job.timed_out": "Worker ack window (20 s) exhausted after one re-dispatch",
    "molecule.relay.job.cancelled": "relay.job.cancel — terminal transition after the cancel line",
    "molecule.relay.job.cancel_requested": "relay.job.cancel — cancel line sent to the live worker",
    "molecule.relay.job.approved": "Approval-gated dispatch (future step; change approval is checked at submit, not emitted as a job event)",
    "molecule.relay.job.evaluated": "evaluate_result — per-target results evaluated, evidence hash-verified",
    "molecule.relay.job.closed": "finish_job — terminal state reached, credential lease revoked, workflow instance signalled",
    "molecule.relay.job.offline_buffered": "Offline buffering (not built; a Down supervisor refuses new jobs instead of buffering)",
    "molecule.relay.job.reconciled": "Reconciler (not built; no orphan reconciliation runs in Step 16)",
    "molecule.relay.job.credential_lease_issued": "relay.job.submit — per-job credential lease issued at dispatch",
    "molecule.relay.job.credential_lease_revoked": "finish_job / relay.job.cancel — credential lease revoked at close",
    "molecule.relay.evidence_stored": "store_evidence — artifact stored content-addressed, hash-verified",
    "molecule.relay.node.enrollment_requested": "Node enrolment handshake (not built; enrolment is a single-step register)",
    "molecule.relay.node.enrolled": "relay.node.register",
    "molecule.relay.node.enrollment_rejected": "Node enrolment handshake (not built; no request/approve step exists)",
    "molecule.relay.node.identity_rotated": "Node identity rotation (not implemented in Step 16)",
    "molecule.relay.node.revoked": "relay.node.revoke",
    "molecule.relay.node.connected": "Node transport connect (not applicable; the worker is a stdio child, not a network-connected node)",
    "molecule.relay.node.disconnected": "Node transport disconnect (not applicable; see node.connected)",
    "molecule.relay.node.heartbeat_missed": "Heartbeat staleness (reported via health, not emitted as an event)",
    "molecule.relay.node.health_changed": "Node health change (read via health.list, not emitted)",
    "molecule.relay.node.version_changed": "Node version change (recorded at register, not tracked)",
    "molecule.relay.node.capabilities_reported": "Worker capability report (not consumed in Step 16)",
    "molecule.relay.node.capability_changed": "Node-reported capability change (not consumed; the Core-side molecule.relay.capability_changed is the emitted event)",
    "molecule.relay.group_created": "relay.group.create",
    "molecule.relay.group_updated": "relay.group.suspend / revoke — group state change",
    "molecule.relay.group_member_added": "relay.group.addMember",
    "molecule.relay.group_member_removed": "relay.group.removeMember",
    "molecule.relay.worker_started": "Supervisor spawn — worker child started",
    "molecule.relay.worker_stopped": "Supervisor stop — worker child exited cleanly",
    "molecule.relay.worker_crashed": "Supervisor crash detection — worker child exited unexpectedly",
    "molecule.relay.worker_restarted": "Supervisor one auto-restart after a crash",
    "molecule.relay.worker_unresponsive": "Supervisor heartbeat staleness (over 30 s) with a live child",
    "molecule.relay.runtime_unavailable": "resolve_runtime — worker script or interpreter missing",
    "molecule.relay.runtime_recovered": "resolve_runtime — runtime resolves again after being unavailable",
    "molecule.relay.capability_changed": "relay.platform.setCapability",
    "molecule.relay.suspended": "relay.group.suspend / relay.node.suspend",
    "molecule.relay.resumed": "Resume (no resume method exists in Step 16; suspend is terminal until re-created)",
    "molecule.relay.endpoint_changed": "relay.endpoint.create / update / retire",
    "molecule.relay.credential_ref_changed": "relay.device.setCredential / revokeCredential",
    "molecule.relay.host_key_trusted": "relay.hostkey.trust",
    "molecule.relay.host_key_rotated": "relay.hostkey.rotate",
    "molecule.relay.host_key_mismatch": "evaluate_result — worker reports a host key that does not match the trusted key",
    "itsm.cmdb.endpoint_created": "relay.endpoint.create",
    "itsm.cmdb.endpoint_updated": "relay.endpoint.update",
    "itsm.cmdb.endpoint_retired": "relay.endpoint.retire",
    "itsm.cmdb.device_platform_facts_updated": "inventory.collect evaluation / relay.device.setPlatformFacts",
    "itsm.cmdb.device_credential_created": "relay.device.setCredential",
    "itsm.cmdb.device_credential_revoked": "relay.device.revokeCredential",
    "itsm.cmdb.device_credential_suspended": "evaluate_result — 3 consecutive authentication failures suspend the credential",
}

# Notes for the 15 v18 events with no emit site in Step 16.
V18_NOTES = {
    "molecule.relay.job.rejected": "Registered, never wired in Step 16: a worker 'rejected' result is evaluated as job.failed; no separate rejection emission exists.",
    "molecule.relay.job.approved": "Registered, never wired in Step 16: approval-gated dispatch is a future step.",
    "molecule.relay.job.offline_buffered": "Registered, never wired in Step 16: no offline buffering exists; a Down supervisor refuses new jobs.",
    "molecule.relay.job.reconciled": "Registered, never wired in Step 16: no reconciler exists.",
    "molecule.relay.node.enrollment_requested": "Registered, never wired in Step 16: enrolment is a single-step register, no request/approve handshake.",
    "molecule.relay.node.enrollment_rejected": "Registered, never wired in Step 16: no enrolment handshake exists.",
    "molecule.relay.node.identity_rotated": "Registered, never wired in Step 16: node identity rotation is not implemented.",
    "molecule.relay.node.connected": "Registered, never wired in Step 16: the worker is a stdio child, not a network-connected node.",
    "molecule.relay.node.disconnected": "Registered, never wired in Step 16: the worker is a stdio child, not a network-connected node.",
    "molecule.relay.node.heartbeat_missed": "Registered, never wired in Step 16: heartbeat staleness is reported via health, not an event.",
    "molecule.relay.node.health_changed": "Registered, never wired in Step 16: node health is read via health.list, not emitted.",
    "molecule.relay.node.version_changed": "Registered, never wired in Step 16: node version is recorded at register, not tracked.",
    "molecule.relay.node.capabilities_reported": "Registered, never wired in Step 16: worker capability reports are not consumed.",
    "molecule.relay.node.capability_changed": "Registered, never wired in Step 16: node-reported capability changes are not consumed (Core-side molecule.relay.capability_changed is the emitted event).",
    "molecule.relay.resumed": "Registered, never wired in Step 16: no resume method exists; suspend is terminal until re-created.",
}

# Step 17 (v19, 16 rows): the Checks family. Verified mechanically:
# each CHECKS_*/TEXTFSM_* const for these events is referenced at
# least twice (definition + an emit call) in non-test code. The
# remaining 3 v19 events have no emit site and stay
# registered_not_yet_emitted (see V19_NOTES).
WIRED_V19 = {
    "molecule.checks.pack_created",
    "molecule.checks.pack_published",
    "molecule.checks.pack_retired",
    "molecule.checks.run_started",
    "molecule.checks.run_completed",
    "molecule.checks.run_blocked",
    "molecule.checks.check_unevaluated",
    "molecule.textfsm.template_created",
    "molecule.textfsm.template_published",
    "molecule.textfsm.template_overridden",
    "molecule.textfsm.template_stale_flagged",
    "molecule.textfsm.parse_failed",
    "molecule.textfsm.hash_mismatch",
}

# Triggers for the 16 v19 events: the backing operation that emits
# (or would emit) each one.
V19_TRIGGERS = {
    "molecule.checks.pack_created": "checks.pack.create — pack + draft version 1 created",
    "molecule.checks.pack_published": "checks.pack.publish — draft version passes publish-time validation and the OPEN-C-3 test gate",
    "molecule.checks.pack_retired": "checks.pack.retire — version marked retired",
    "molecule.checks.run_started": "checks.pack.test / checks.precheck.run / change creation with a pack — run row created before dispatch",
    "molecule.checks.run_completed": "checks.pack.test / checks.precheck.run — all checks evaluated, verdict recorded",
    "molecule.checks.run_blocked": "itsm.change.execute — a block pre-check fails or is unevaluated at apply time; the apply is refused",
    "molecule.checks.verification_failed": "verify.run post phase (Step 18) — a post-check fails against the new baseline",
    "molecule.checks.check_unevaluated": "checks.pack.test / checks.precheck.run — a check could not be judged (no_template / parse_failed / collection_failed)",
    "molecule.checks.rollback_offered": "verify.run post phase (Step 18) — a post-check failure offers a rollback",
    "molecule.checks.rollback_executed": "verify.run rollback (Step 18) — the offered rollback was executed",
    "molecule.textfsm.template_created": "textfsm.template.create — template + draft version 1 created",
    "molecule.textfsm.template_published": "textfsm.template.publish — draft version passes §7.4 validation and the §7.9 allow-list",
    "molecule.textfsm.template_overridden": "textfsm.template.create — a device/group/global override created",
    "molecule.textfsm.template_stale_flagged": "textfsm.template.publish — a new built-in version flags overrides for that (platform, command)",
    "molecule.textfsm.parse_failed": "textfsm.template.testParse — the mini-TextFSM interpreter raises Error or cannot compile the template",
    "molecule.textfsm.hash_mismatch": "checks.precheck.run — the worker refuses the whole job on TEMPLATE_HASH_MISMATCH",
}

V19_NOTES = {
    "molecule.checks.verification_failed": "Registered, never wired in Step 17: verify.run is Step 18.",
    "molecule.checks.rollback_offered": "Registered, never wired in Step 17: rollback offering is Step 18.",
    "molecule.checks.rollback_executed": "Registered, never wired in Step 17: rollback execution is Step 18.",
}

# Step 17 release (v20, 1 row): the credential-rotation event.
# Verified mechanically: the RELAY_CREDENTIAL_ROTATED const is
# referenced at least twice (definition + an emit_relay_event
# call) in non-test code (rust/src/relay.rs,
# rpc_device_rotate_credential).
WIRED_V20 = {
    "molecule.relay.credential_rotated",
}

# Trigger for the v20 event: the backing operation that emits it.
V20_TRIGGERS = {
    "molecule.relay.credential_rotated": "relay.device.rotateCredential — old credential superseded (or revoked) and new credential active, in one transaction",
}

# §5 canonical-name decisions (audit §2). Value: (canonical_event or None, note)
CANONICAL = {
    "molecule.relay.group.created": (
        "molecule.relay.group_created",
        "Not adopted as proposed; canonical name is the Step 15/16 plan's "
        "molecule.relay.group_created (underscore form).",
    ),
    "molecule.relay.group.membership_changed": (
        "molecule.relay.group_member_added",
        "Not adopted as proposed; covered by the plan's group_member_added / "
        "group_member_removed.",
    ),
    "molecule.relay.job.progressed": (
        None,
        "Not adopted; the plan's volume rule wins (no event per progress tick). "
        "Progress is visible via job state + evidence, not events.",
    ),
    "molecule.relay.job.result_received": (
        "molecule.relay.job.evaluated",
        "Not adopted; covered by the plan's job.evaluated.",
    ),
    "molecule.relay.job.evidence_uploaded": (
        "molecule.relay.evidence_stored",
        "Not adopted; covered by the plan's evidence_stored.",
    ),
    "molecule.automation.diff.generated": (
        "molecule.automation.diff_computed",
        "Not adopted as proposed; canonical name is the plan's diff_computed.",
    ),
    "molecule.relay.node.capability_changed": (
        "molecule.relay.node.capability_changed",
        "Both stand with distinct meanings: the plan's "
        "molecule.relay.capability_changed is Core-side capability "
        "enable/disable (relay/group scope); this is a node-reported "
        "capability change.",
    ),
    "molecule.automation.drift.detected": (
        "molecule.automation.drift.detected",
        "Awaiting the A4 baseline-rule decision (plan E-5: drift_detected "
        "deferred until A4 decided).",
    ),
    "molecule.automation.drift.accepted": (
        "molecule.automation.drift.accepted",
        "Awaiting the A4 baseline-rule decision (plan E-5).",
    ),
}

RELAY_JOB_OVERLAP = {
    "molecule.relay.job.created",
    "molecule.relay.job.dispatched",
    "molecule.relay.job.acknowledged",
    "molecule.relay.job.started",
    "molecule.relay.job.completed",
    "molecule.relay.job.failed",
    "molecule.relay.job.rejected",
    "molecule.relay.job.cancelled",
}


def fail(msg):
    print(f"generate-event-catalogue: ERROR: {msg}", file=sys.stderr)
    sys.exit(1)


# ---------------------------------------------------------------------------
# Inputs
# ---------------------------------------------------------------------------
def parse_proposal_tables():
    text = PROP.read_text()
    parts = re.split(r"### TABLE (\d+) \(", text)
    tables = {}
    for i in range(1, len(parts), 2):
        tables[int(parts[i])] = parts[i + 1]
    out = {}
    for n, body in tables.items():
        rows = []
        for line in body.splitlines():
            m = re.match(r"^((?:molecule|itsm)\.[a-z0-9_.]+) \| (.*)$", line)
            if m:
                rows.append((m.group(1), m.group(2).strip()))
        if rows:
            out[n] = rows
    return out


def parse_registry():
    """Return (baseline_rows, v17_rows, v18_rows, v19_rows, v20_rows).

    Baseline = event_schemas INSERTs seeded by pre-v17 migrations
    (168 rows). v17 rows are the INSERTs inside the MIGRATION_V17_SQL
    raw-string block (181 rows). v18 rows are the INSERTs inside the
    MIGRATION_V18_SQL block (58 rows: the Relay family + its
    itsm.cmdb.* side events). v19 rows are the INSERTs inside the
    MIGRATION_V19_SQL block (16 rows: the Checks family). v20 rows
    are the INSERTs inside the MIGRATION_V20_SQL block (1 row: the
    credential-rotation event). The split is by source block, not
    by count, so this stays re-runnable after v17/v18/v19/v20
    landed.
    """
    text = MIG.read_text()
    m17 = re.search(r"pub const MIGRATION_V17_SQL: &str = r#\"(.*?)\"#;", text, re.S)
    if not m17:
        fail("could not find MIGRATION_V17_SQL block in migrations.rs")
    m18 = re.search(r"pub const MIGRATION_V18_SQL: &str = r#\"(.*?)\"#;", text, re.S)
    if not m18:
        fail("could not find MIGRATION_V18_SQL block in migrations.rs")
    m19 = re.search(r"pub const MIGRATION_V19_SQL: &str = r#\"(.*?)\"#;", text, re.S)
    if not m19:
        fail("could not find MIGRATION_V19_SQL block in migrations.rs")
    m20 = re.search(r"pub const MIGRATION_V20_SQL: &str = r#\"(.*?)\"#;", text, re.S)
    if not m20:
        fail("could not find MIGRATION_V20_SQL block in migrations.rs")
    insert_re = (
        r"INSERT OR IGNORE INTO event_schemas\(event_type, version, schema_id, "
        r"compatibility, created_at, superseded_by\) VALUES \('([^']+)',"
    )
    v17 = re.findall(insert_re, m17.group(1))
    v18 = re.findall(insert_re, m18.group(1))
    v19 = re.findall(insert_re, m19.group(1))
    v20 = re.findall(insert_re, m20.group(1))
    rest = text[: m17.start()] + text[m17.end():m18.start()] + text[m18.end():m19.start()] + text[m19.end():m20.start()] + text[m20.end():]
    baseline = re.findall(insert_re, rest)
    return baseline, v17, v18, v19, v20


def parse_events_rs_allowlists():
    """Return (family_lists, common_keys) parsed from rust/src/events.rs."""
    text = EVENTS_RS.read_text()
    lists = {}
    for name in [
        "INCIDENT", "CHANGE", "PROBLEM_REQUEST", "CMDB_CATALOG",
        "SLA_APPROVAL_KNOWLEDGE", "SECURITY_NETWORK", "NOTIFICATION",
        "CUSTOMFIELD", "WORKFLOW", "INTEGRATION", "RELAY", "CHECKS",
    ]:
        m = re.search(
            r"const " + name + r": &\[[^\]]*\] = &\[(.*?)\];", text, re.S)
        if not m:
            fail(f"could not parse {name} allow-list from events.rs")
        lists[name] = sorted(set(re.findall(r'"([^"]+)"', m.group(1))))
    m = re.search(r"const COMMON_KEYS: &\[[^\]]*\] = &\[(.*?)\];", text, re.S)
    if not m:
        fail("could not parse COMMON_KEYS from events.rs")
    common = sorted(set(re.findall(r'"([^"]+)"', m.group(1))))
    return lists, common


def is_forbidden_key(key):
    """Mirror of the catalogue test's forbidden-field rule: the secret-key
    rule from events.rs (is_secret_key) plus free-text/config markers."""
    k = key.lower()
    if ("password" in k or "secret" in k or "token" in k or "seed" in k
            or "apikey" in k or k == "key" or k.endswith("_key")
            or k.endswith("key_id")):
        return True
    return k in {
        "body", "description", "notes", "command", "commandtext",
        "output", "deviceoutput", "config", "fullconfig", "freetext",
    }


def family_list_name(event):
    if event.startswith("itsm.incident."):
        return "INCIDENT"
    if event.startswith("itsm.change."):
        return "CHANGE"
    if (event.startswith("itsm.problem.") or event.startswith("itsm.request.")
            or event.startswith("itsm.task.")):
        return "PROBLEM_REQUEST"
    if event.startswith("itsm.cmdb.") or event.startswith("itsm.catalog."):
        return "CMDB_CATALOG"
    if (event.startswith("itsm.sla.") or event.startswith("itsm.approval.")
            or event.startswith("itsm.knowledge.")):
        return "SLA_APPROVAL_KNOWLEDGE"
    if (event.startswith("molecule.security.")
            or event.startswith("molecule.network.")):
        return "SECURITY_NETWORK"
    if event.startswith("itsm.notification."):
        return "NOTIFICATION"
    if event.startswith("itsm.customfield."):
        return "CUSTOMFIELD"
    if event.startswith("molecule.workflow."):
        return "WORKFLOW"
    if (event.startswith("itsm.integration.") or event.startswith("itsm.sync.")
            or event.startswith("itsm.webhook.")):
        return "INTEGRATION"
    if event.startswith("molecule.relay."):
        return "RELAY"
    if event.startswith("molecule.checks.") or event.startswith("molecule.textfsm."):
        return "CHECKS"
    return None


def emitted_baseline_set():
    """Baseline events with an emission site in rust/src (non-test code)."""
    import glob
    handlers = (ROOT / "rust/src/handlers.rs").read_text()
    methods = set(re.findall(r'"((?:itsm|molecule)\.[a-z0-9_.]+)"\s*=>', handlers))
    methods |= set(re.findall(
        r'require_(?:session|any)\(params,\s*"((?:itsm|molecule)\.[^"]+)"',
        handlers + (ROOT / "rust/src/itsm_step4.rs").read_text()
        + (ROOT / "rust/src/itsm_step7.rs").read_text()
        + (ROOT / "rust/src/engine.rs").read_text()))
    topics = set(re.findall(
        r'"(molecule\.[a-z0-9_.]+\.v1)"', (ROOT / "rust/src/kafka.rs").read_text()))
    lits = set()
    consts = {}
    for f in glob.glob(str(ROOT / "rust/src/*.rs")):
        txt = Path(f).read_text()
        for m in re.finditer(
                r'(?:pub )?const (\w+_EVENT_\w+): &str = "((?:itsm|molecule)\.[a-z0-9_.]+)"',
                txt):
            consts[m.group(1)] = m.group(2)
        m = re.search(r"#\[cfg\(test\)\]\s*\nmod tests \{", txt)
        if m:
            txt = txt[:m.start()]
        for x in re.finditer(r'"((?:itsm|molecule)\.[a-z0-9_.]+)"', txt):
            lits.add(x.group(1))
    emitted = (lits - methods - topics - {"molecule.db"})
    # Const-driven emissions: a *_EVENT_* const whose name is referenced
    # outside its definition emits that event.
    for name, ev in consts.items():
        for f in glob.glob(str(ROOT / "rust/src/*.rs")):
            txt = Path(f).read_text()
            uses = len(re.findall(r"\b" + re.escape(name) + r"\b", txt))
            if uses > 1:  # definition + at least one use
                emitted.add(ev)
                break
    return emitted


# ---------------------------------------------------------------------------
# Derivation rules (mirrored by the Rust catalogue test in kafka.rs)
# ---------------------------------------------------------------------------
def aggregate_for(event):
    if event.startswith("itsm.incident."):
        return "incident"
    if event.startswith("itsm.change."):
        return "change"
    if event.startswith("itsm.problem."):
        return "problem"
    if event.startswith("itsm.request."):
        return "request"
    if event.startswith("itsm.task."):
        return "task"
    if event.startswith("itsm.cmdb.ci."):
        return "ci"
    if event.startswith("itsm.cmdb.class_"):
        return "cmdb_class"
    if event.startswith("itsm.cmdb.relationship"):
        return "cmdb_relationship"
    if event.startswith("itsm.cmdb."):
        return "ci"
    if event.startswith("itsm.catalog."):
        return "catalog_item"
    if event.startswith("itsm.sla."):
        return "sla_policy" if "policy" in event else "sla_instance"
    if event.startswith("itsm.approval."):
        return "approval"
    if event.startswith("itsm.integration."):
        return "integration_instance"
    if event.startswith("itsm.sync."):
        if (event.startswith("itsm.sync.record_")
                or event.startswith("itsm.sync.field_conflict")):
            return "sync_record"
        return "sync_run"
    if event.startswith("itsm.knowledge."):
        return "article"
    if event.startswith("itsm.customfield."):
        return "definition"
    if event.startswith("itsm.notification."):
        return "notification"
    if event.startswith("itsm.webhook."):
        return "webhook_event"
    if event.startswith("molecule.workflow.definition_") or event == \
            "molecule.workflow.version_activated":
        return "definition"
    if event.startswith("molecule.workflow."):
        return "instance"
    if event.startswith("molecule.security.session_"):
        return "session"
    if event.startswith("molecule.security.user_"):
        return "user"
    if event.startswith("molecule.security.role_"):
        return "role"
    if event.startswith("molecule.security.secret_"):
        return "secret"
    if event.startswith("molecule.security.policy_"):
        return "policy"
    if event.startswith("molecule.security.api_credential_"):
        return "api_credential"
    if event.startswith("molecule.security.permission_"):
        return "permission"
    if event.startswith("molecule.security."):
        return "user"
    if event.startswith("molecule.network.aaa_intent_"):
        return "aaa_intent"
    if event.startswith("molecule.network.aaa_"):
        return "aaa_config"
    if event.startswith("molecule.network."):
        return "device"
    if event.startswith("molecule.relay.node."):
        return "relay_node"
    if event.startswith("molecule.relay.group."):
        return "relay_group"
    if event.startswith("molecule.relay.job."):
        return "relay_job"
    if event.startswith("molecule.relay.group_"):
        # Step 16 (v18 underscore forms): group_created,
        # group_updated, group_member_added, group_member_removed.
        return "relay_group"
    if event == "molecule.relay.evidence_stored":
        return "relay_job"
    if (event.startswith("molecule.relay.worker_")
            or event.startswith("molecule.relay.runtime_")):
        return "relay_node"
    if event == "molecule.relay.capability_changed":
        return "relay_node"
    if event in ("molecule.relay.suspended", "molecule.relay.resumed"):
        return "relay_group"
    if (event in ("molecule.relay.endpoint_changed",
                 "molecule.relay.credential_ref_changed",
                 "molecule.relay.credential_rotated")
            or event.startswith("molecule.relay.host_key_")):
        return "ci"
    if event.startswith("molecule.checks.pack_"):
        return "check_pack"
    if event.startswith("molecule.checks."):
        return "check_run"
    if event.startswith("molecule.textfsm."):
        return "textfsm_template"
    if event.startswith("molecule.discovery.scope."):
        return "discovery_scope"
    if event.startswith("molecule.discovery.run."):
        return "discovery_run"
    if event.startswith("molecule.discovery.target."):
        return "discovery_target"
    if event.startswith("molecule.discovery."):
        return "discovery_run"
    if event.startswith("molecule.monitoring.source_"):
        return "monitoring_source"
    if event.startswith("molecule.monitoring.alert."):
        return "alert"
    if event.startswith("molecule.monitoring.threshold."):
        return "monitoring_threshold"
    if event.startswith("molecule.monitoring.maintenance_suppression."):
        return "maintenance_suppression"
    if event.startswith("molecule.monitoring."):
        return "monitoring_source"
    if event.startswith("molecule.topology.graph."):
        return "graph_revision"
    if event.startswith("molecule.topology.relationship."):
        return "topology_relationship"
    if event.startswith("molecule.topology.dependency."):
        return "service_dependency"
    if event.startswith("molecule.topology.service."):
        return "service"
    if event.startswith("molecule.topology."):
        return "graph_revision"
    if event.startswith("molecule.automation.run."):
        return "automation_run"
    if (event.startswith("molecule.automation.plan.")
            or event.startswith("molecule.automation.diff.")):
        return "automation_plan"
    if event.startswith("molecule.automation.remediation."):
        return "remediation"
    if event.startswith("molecule.automation.drift."):
        return "automation_run"
    if event.startswith("molecule.automation."):
        return "automation_run"
    if event.startswith("itsm.asset."):
        return "asset"
    if event.startswith("molecule.identity."):
        return "identity"
    if event.startswith("molecule.pam.session_"):
        return "pam_session"
    if event.startswith("molecule.pam."):
        return "pam_request"
    if event.startswith("molecule.securityops.finding."):
        return "finding"
    if event.startswith("molecule.securityops.case."):
        return "case"
    if event.startswith("molecule.securityops.indicator."):
        return "indicator"
    if event.startswith("molecule.securityops.policy_violation."):
        return "policy_violation"
    if event.startswith("molecule.securityops.response."):
        return "response_action"
    if event.startswith("molecule.securityops."):
        return "finding"
    return "unknown"


def topic_for(event, registered):
    """New topic_for() rules for registered events; proposal Table 22
    topics for §5 proposed events (not added to topic_for)."""
    if event.startswith("itsm.incident."):
        return "molecule.itsm.incidents.v1"
    if event.startswith("itsm.change."):
        return "molecule.itsm.changes.v1"
    if event.startswith("itsm.problem."):
        return "molecule.itsm.problems.v1"
    if event.startswith("itsm.request.") or event.startswith("itsm.task."):
        return "molecule.itsm.requests.v1"
    if event.startswith("itsm.cmdb."):
        return "molecule.itsm.cmdb.v1"
    if event.startswith("itsm.catalog."):
        return "molecule.itsm.catalog.v1"
    if event.startswith("itsm.sla."):
        return "molecule.itsm.sla.v1"
    if event.startswith("itsm.approval."):
        return "molecule.itsm.approvals.v1"
    if event.startswith("itsm.integration."):
        return "molecule.itsm.integrations.v1"
    if event.startswith("itsm.sync."):
        return "molecule.itsm.sync.v1"
    if event.startswith("itsm.knowledge."):
        return "molecule.itsm.knowledge.v1"
    if event.startswith("itsm.customfield."):
        return "molecule.itsm.customfields.v1"
    if event.startswith("itsm.notification."):
        return "molecule.itsm.notifications.v1"
    if event.startswith("itsm.webhook."):
        return "molecule.itsm.webhooks.v1"
    if event.startswith("molecule.workflow."):
        return "molecule.workflow.events.v1"
    if event.startswith("molecule.security."):
        return "molecule.security.events.v1"
    if event.startswith("molecule.network."):
        return "molecule.network.events.v1"
    if event.startswith("molecule.relay.job."):
        # Step 16 (D7): job lifecycle events have their own topic.
        return "molecule.relay.jobs.v1"
    if event.startswith("molecule.relay."):
        # Step 16 (D7): node/group/worker/runtime/evidence relay
        # events share the relay events topic.
        return "molecule.relay.events.v1"
    if event.startswith("molecule.checks.") or event.startswith("molecule.textfsm."):
        # Step 17 (v19): check packs, check runs and TextFSM
        # templates share the checks topic.
        return "molecule.itsm.checks.v1"
    if not registered:
        if event.startswith("molecule.relay.node.") or event.startswith("molecule.relay.group."):
            return "molecule.relay.events.v1"
        if event.startswith("molecule.relay.job."):
            return "molecule.relay.jobs.v1"
        if event.startswith("molecule.discovery."):
            return "molecule.discovery.events.v1"
        if event.startswith("molecule.monitoring."):
            return "molecule.observability.events.v1"
        if event.startswith("molecule.topology."):
            return "molecule.topology.events.v1"
        if event.startswith("molecule.automation."):
            return "molecule.automation.events.v1"
        if event.startswith("itsm.asset."):
            return "molecule.itsm.assets.v1"
        if event.startswith("molecule.identity."):
            return "molecule.identity.events.v1"
        if event.startswith("molecule.pam."):
            return "molecule.pam.events.v1"
        if event.startswith("molecule.securityops."):
            return "molecule.securityops.events.v1"
    return None


def owner_for(event):
    if event.startswith("itsm.incident."):
        return "ITSM incidents"
    if event.startswith("itsm.change."):
        return "ITSM changes"
    if event.startswith("itsm.problem."):
        return "ITSM problems"
    if event.startswith("itsm.request.") or event.startswith("itsm.task."):
        return "ITSM requests"
    if event.startswith("itsm.cmdb."):
        return "ITSM CMDB"
    if event.startswith("itsm.catalog."):
        return "ITSM service catalog"
    if event.startswith("itsm.sla."):
        return "ITSM SLA"
    if event.startswith("itsm.approval."):
        return "ITSM approvals"
    if event.startswith("itsm.integration."):
        return "ITSM integrations"
    if event.startswith("itsm.sync."):
        return "ITSM sync"
    if event.startswith("itsm.knowledge."):
        return "ITSM knowledge"
    if event.startswith("itsm.customfield."):
        return "ITSM custom fields"
    if event.startswith("itsm.notification."):
        return "ITSM notifications"
    if event.startswith("itsm.webhook."):
        return "ITSM webhooks"
    if event.startswith("molecule.workflow."):
        return "Workflow engine"
    if event.startswith("molecule.security."):
        return "Security / AAA"
    if event.startswith("molecule.network."):
        return "Network / device AAA"
    if event.startswith("molecule.relay."):
        return "Relay"
    if event.startswith("molecule.checks.") or event.startswith("molecule.textfsm."):
        return "ITSM checks"
    if event.startswith("molecule.discovery."):
        return "Discovery"
    if event.startswith("molecule.monitoring."):
        return "Monitoring"
    if event.startswith("molecule.topology."):
        return "Topology"
    if event.startswith("molecule.automation."):
        return "Governed automation"
    if event.startswith("itsm.asset."):
        return "IT assets"
    if event.startswith("molecule.identity."):
        return "Identity governance"
    if event.startswith("molecule.pam."):
        return "Privileged access"
    if event.startswith("molecule.securityops."):
        return "Security operations"
    return "Molecule"


PARTITION_KEY = {
    "incident": "incident_id", "change": "change_id", "problem": "problem_id",
    "request": "request_id", "task": "task_id", "ci": "ci_id",
    "cmdb_class": "class_id", "cmdb_relationship": "relationship_id",
    "catalog_item": "catalog_item_id", "sla_instance": "sla_instance_id",
    "sla_policy": "policy_id", "approval": "approval_id",
    "integration_instance": "integration_instance_id",
    "sync_run": "sync_run_id", "sync_record": "sync_record_id",
    "article": "article_id", "definition": "definition_id",
    "notification": "notification_id", "webhook_event": "webhook_event_id",
    "instance": "workflow_instance_id", "user": "user_id",
    "session": "session_id", "role": "role_id", "secret": "secret_id",
    "policy": "policy_id", "api_credential": "api_credential_id",
    "permission": "permission_id", "device": "device_id",
    "aaa_intent": "aaa_intent_id", "aaa_config": "aaa_config_id",
    "relay_node": "relay_node_id", "relay_group": "relay_group_id",
    "relay_job": "job_id", "check_pack": "pack_id",
    "check_run": "run_id", "textfsm_template": "template_id",
    "discovery_scope": "scope_id",
    "discovery_run": "discovery_run_id", "discovery_target": "target_id",
    "monitoring_source": "source_id", "alert": "alert_id",
    "monitoring_threshold": "threshold_id",
    "maintenance_suppression": "suppression_id",
    "graph_revision": "graph_revision_id",
    "topology_relationship": "relationship_id",
    "service_dependency": "dependency_id", "service": "service_id",
    "automation_run": "automation_run_id", "automation_plan": "plan_id",
    "remediation": "remediation_id", "asset": "asset_id",
    "identity": "identity_id", "pam_request": "pam_request_id",
    "pam_session": "pam_session_id", "finding": "finding_id",
    "case": "case_id", "indicator": "indicator_id",
    "policy_violation": "violation_id", "response_action": "response_action_id",
}

CONSUMERS = {
    "ITSM incidents": ["audit", "search-indexer", "workflow-trigger", "eca"],
    "ITSM changes": ["audit", "search-indexer", "workflow-trigger", "eca"],
    "ITSM problems": ["audit", "search-indexer", "workflow-trigger"],
    "ITSM requests": ["audit", "search-indexer", "workflow-trigger"],
    "ITSM CMDB": ["audit", "search-indexer", "sync-engine"],
    "ITSM service catalog": ["audit", "search-indexer"],
    "ITSM SLA": ["audit", "workflow-trigger", "eca"],
    "ITSM approvals": ["audit", "workflow-trigger"],
    "ITSM integrations": ["audit", "sync-engine"],
    "ITSM sync": ["audit", "sync-engine"],
    "ITSM knowledge": ["audit", "search-indexer"],
    "ITSM custom fields": ["audit"],
    "ITSM notifications": ["audit", "notification-service"],
    "ITSM webhooks": ["audit", "sync-engine"],
    "Workflow engine": ["audit", "workflow-engine"],
    "Security / AAA": ["audit", "security-monitoring"],
    "Network / device AAA": ["audit", "security-monitoring"],
    "Relay": ["audit", "relay-control-plane"],
    "ITSM checks": ["audit", "search-indexer"],
    "Discovery": ["audit", "cmdb-identification"],
    "Monitoring": ["audit", "incident-correlation"],
    "Topology": ["audit", "impact-analysis"],
    "Governed automation": ["audit", "relay-control-plane"],
    "IT assets": ["audit", "cmdb-identification"],
    "Identity governance": ["audit", "security-monitoring"],
    "Privileged access": ["audit", "security-monitoring"],
    "Security operations": ["audit", "security-monitoring"],
}

GENERIC_S5_ALLOWLIST = [
    "id", "version", "reason", "reasonCode", "fromState", "toState",
    "status", "result", "outcome", "errorCode", "recordId", "recordType",
    "entityId", "entityType", "counts", "durationMs", "createdBy",
    "createdAt", "at",
]
S5_EXTRA_IDS = {
    "molecule.relay.node.": ["nodeId"],
    "molecule.relay.group.": ["groupId"],
    "molecule.relay.job.": ["jobId"],
    "molecule.discovery.scope.": ["scopeId"],
    "molecule.discovery.run.": ["runId"],
    "molecule.discovery.target.": ["targetId"],
    "molecule.discovery.": ["runId"],
    "molecule.monitoring.source_": ["sourceId"],
    "molecule.monitoring.alert.": ["alertId"],
    "molecule.monitoring.threshold.": ["thresholdId"],
    "molecule.monitoring.maintenance_suppression.": ["suppressionId"],
    "molecule.monitoring.": ["sourceId"],
    "molecule.topology.graph.": ["graphRevisionId"],
    "molecule.topology.relationship.": ["relationshipId"],
    "molecule.topology.dependency.": ["dependencyId"],
    "molecule.topology.service.": ["serviceId"],
    "molecule.topology.": ["graphRevisionId"],
    "molecule.automation.run.": ["runId"],
    "molecule.automation.plan.": ["planId"],
    "molecule.automation.diff.": ["planId"],
    "molecule.automation.drift.": ["runId"],
    "molecule.automation.remediation.": ["remediationId"],
    "molecule.automation.": ["runId"],
    "itsm.asset.": ["assetId"],
    "molecule.identity.": ["identityId"],
    "molecule.pam.session_": ["pamSessionId"],
    "molecule.pam.": ["pamRequestId"],
    "molecule.securityops.finding.": ["findingId"],
    "molecule.securityops.case.": ["caseId"],
    "molecule.securityops.indicator.": ["indicatorId"],
    "molecule.securityops.policy_violation.": ["violationId"],
    "molecule.securityops.response.": ["responseActionId"],
    "molecule.securityops.": ["findingId"],
}


def s5_allowlist(event):
    extra = []
    for prefix, ids in S5_EXTRA_IDS.items():
        if event.startswith(prefix):
            extra = ids
            break
    return sorted(set(GENERIC_S5_ALLOWLIST + extra))


def classification_for(event):
    if (event.startswith("molecule.security.")
            or event.startswith("itsm.approval.")
            or event.startswith("molecule.pam.")
            or event.startswith("molecule.identity.")
            or event.startswith("molecule.securityops.")):
        return "restricted"
    return "internal"


def main():
    tables = parse_proposal_tables()
    s4 = []
    for n in range(2, 14):
        s4.extend(tables.get(n, []))
    s5 = []
    for n in range(14, 22):
        s5.extend(tables.get(n, []))
    if len(s4) != 185:
        fail(f"§4 proposed count {len(s4)} != 185")
    if len(s5) != 153:
        fail(f"§5 proposed count {len(s5)} != 153")
    if len(set(n for n, _ in s4)) != 185 or len(set(n for n, _ in s5)) != 153:
        fail("duplicates inside §4 or §5")
    existing, v17_rows, v18_rows, v19_rows, v20_rows = parse_registry()
    if len(existing) != 168 or len(set(existing)) != 168:
        fail(f"baseline registry count {len(existing)} != 168")
    if len(v17_rows) != 181 or len(set(v17_rows)) != 181:
        fail(f"v17 registry count {len(v17_rows)} != 181")
    if len(v18_rows) != 58 or len(set(v18_rows)) != 58:
        fail(f"v18 registry count {len(v18_rows)} != 58")
    if len(v19_rows) != 16 or len(set(v19_rows)) != 16:
        fail(f"v19 registry count {len(v19_rows)} != 16")
    if len(v20_rows) != 1 or len(set(v20_rows)) != 1:
        fail(f"v20 registry count {len(v20_rows)} != 1")
    if set(v17_rows) != {n for n, _ in s4} - set(DROPS):
        fail("v17 registry rows != §4 proposed minus the 4 audit drops")
    if set(existing) & set(v17_rows):
        fail("v17 rows overlap the baseline registry")
    if set(existing) & set(v18_rows):
        fail("v18 rows overlap the baseline registry")
    if set(v17_rows) & set(v18_rows):
        fail("v18 rows overlap the v17 registry")
    if set(v19_rows) & (set(existing) | set(v17_rows) | set(v18_rows)):
        fail("v19 rows overlap the baseline/v17/v18 registry")
    if set(v20_rows) & (set(existing) | set(v17_rows) | set(v18_rows) | set(v19_rows)):
        fail("v20 rows overlap the baseline/v17/v18/v19 registry")
    if set(n for n, _ in s4) & set(existing):
        fail("§4 overlaps existing registry")
    if set(n for n, _ in s4) & set(v18_rows):
        fail("§4 overlaps the v18 registry")
    # §5 vs the registry: 28 §5 names flipped to registered in v18;
    # the rest of §5 must not appear in the baseline/v17 registry.
    v18_set = set(v18_rows)
    s5_flips = {n for n, _ in s5} & v18_set
    if len(s5_flips) != 28:
        fail(f"§5→v18 flips {len(s5_flips)} != 28")
    if set(n for n, _ in s5) & (set(existing) | set(v17_rows)):
        fail("§5 overlaps the baseline/v17 registry")
    if set(n for n, _ in s4) & set(n for n, _ in s5):
        fail("§4 ∩ §5 non-empty")
    if set(V18_TRIGGERS) != v18_set:
        fail("V18_TRIGGERS keys != v18 registry rows")
    if not set(WIRED_V18) <= v18_set:
        fail("WIRED_V18 has events outside the v18 registry")
    if len(WIRED_V18) != 43:
        fail(f"WIRED_V18 count {len(WIRED_V18)} != 43")
    if set(V18_NOTES) != (v18_set - WIRED_V18):
        fail("V18_NOTES must cover exactly the 15 not-yet-emitted v18 events")
    v19_set = set(v19_rows)
    if set(V19_TRIGGERS) != v19_set:
        fail("V19_TRIGGERS keys != v19 registry rows")
    if not set(WIRED_V19) <= v19_set:
        fail("WIRED_V19 has events outside the v19 registry")
    if len(WIRED_V19) != 13:
        fail(f"WIRED_V19 count {len(WIRED_V19)} != 13")
    if set(V19_NOTES) != (v19_set - WIRED_V19):
        fail("V19_NOTES must cover exactly the 3 not-yet-emitted v19 events")
    v20_set = set(v20_rows)
    if set(V20_TRIGGERS) != v20_set:
        fail("V20_TRIGGERS keys != v20 registry rows")
    if not set(WIRED_V20) <= v20_set:
        fail("WIRED_V20 has events outside the v20 registry")
    if len(WIRED_V20) != 1:
        fail(f"WIRED_V20 count {len(WIRED_V20)} != 1")

    fam_lists, common = parse_events_rs_allowlists()
    emitted = emitted_baseline_set()

    def registered_allowlist(event):
        fam = family_list_name(event)
        fields = list(common)
        if fam:
            fields += fam_lists[fam]
        return sorted({f for f in fields if not is_forbidden_key(f)})

    entries = []
    # Baseline 168
    for ev in sorted(existing):
        agg = aggregate_for(ev)
        topic = topic_for(ev, registered=True)
        if topic is None:
            fail(f"no topic for registered baseline event {ev}")
        notes = None
        if ev in DROPS.values():
            dropped = [k for k, v in DROPS.items() if v == ev][0]
            notes = (f"Canonical name; proposed {dropped} dropped as a duplicate "
                     f"spelling (audit §1.1).")
        if ev == "itsm.incident.sla_breached":
            notes = ("Superseded by itsm.sla.breached (Step 6); retained in the "
                     "registry, not emitted.")
        entries.append({
            "event": ev,
            "owner": owner_for(ev),
            "aggregate": agg,
            "topic": topic,
            "partition_key": PARTITION_KEY[agg],
            "schema_id": f"{ev}/v1",
            "trigger": ("Registered baseline event (Steps 2-14); trigger is the "
                        "domain operation named in "
                        "docs/itsm/MOLECULE_ITSM_EVENT_CATALOGUE.md."),
            "payload_allowlist": registered_allowlist(ev),
            "classification": classification_for(ev),
            "retention_class": ("90-day approval/security (RECOMMENDATION — "
                                "not approved policy)"
                                if classification_for(ev) == "restricted"
                                else "30-day standard (RECOMMENDATION — not "
                                     "approved policy)"),
            "local_only": False,
            "exportable": True,
            "consumer_use_cases": CONSUMERS[owner_for(ev)],
            "emission_status": ("emitted" if ev in emitted
                                else "registered_not_yet_emitted"),
            **({"notes": notes} if notes else {}),
        })
    # §4: 181 new registrations (proposal order, Tables 2-13)
    table_of = {}
    for n in range(2, 14):
        for name, _ in tables.get(n, []):
            table_of[name] = n
    new_registered = []
    for ev, trigger in s4:
        if ev in DROPS:
            continue
        new_registered.append((ev, trigger))
    if len(new_registered) != 181:
        fail(f"§4 registered count {len(new_registered)} != 181")
    for ev, trigger in new_registered:
        agg = aggregate_for(ev)
        topic = topic_for(ev, registered=True)
        if topic is None:
            fail(f"no topic for new registered event {ev}")
        status = "emitted" if ev in WIRED else "registered_not_yet_emitted"
        notes = None
        if ev == "molecule.workflow.step_skipped":
            notes = ("Registered, never wired: skip semantics are OPEN-14-5; "
                     "no engine change to checkStep outcomes in this step.")
        elif ev in WIRED:
            notes = "Wired in this step to a real backing operation (audit §6)."
        elif ev.startswith("molecule.network.aaa_"):
            notes = ("No device AAA execution exists; no intent/render/apply "
                     "operation to wire to.")
        elif ev.startswith("itsm.webhook."):
            notes = "No webhook listener in v1."
        elif ev.startswith("itsm.notification."):
            notes = ("No notification service emits yet; registration only "
                     "(2026-12-01 resolution, decision 8).")
        entries.append({
            "event": ev,
            "owner": owner_for(ev),
            "aggregate": agg,
            "topic": topic,
            "partition_key": PARTITION_KEY[agg],
            "schema_id": f"{ev}/v1",
            "trigger": trigger,
            "payload_allowlist": registered_allowlist(ev),
            "classification": classification_for(ev),
            "retention_class": ("90-day approval/security (RECOMMENDATION — "
                                "not approved policy)"
                                if classification_for(ev) == "restricted"
                                else "30-day standard (RECOMMENDATION — not "
                                     "approved policy)"),
            "local_only": False,
            "exportable": True,
            "consumer_use_cases": CONSUMERS[owner_for(ev)],
            "emission_status": status,
            **({"notes": notes} if notes else {}),
        })
    # v18: 58 new registrations (migration order, Step 16 Relay).
    # 28 are §5 flips, 30 are new. Emission is WIRED_V18 only —
    # the literal scan is not used here (see the docstring).
    for ev in v18_rows:
        agg = aggregate_for(ev)
        topic = topic_for(ev, registered=True)
        if topic is None:
            fail(f"no topic for new registered event {ev}")
        status = "emitted" if ev in WIRED_V18 else "registered_not_yet_emitted"
        if ev in WIRED_V18:
            notes = "Wired in Step 16 to a real backing operation (Relay)."
        else:
            notes = V18_NOTES[ev]
        entry = {
            "event": ev,
            "owner": owner_for(ev),
            "aggregate": agg,
            "topic": topic,
            "partition_key": PARTITION_KEY[agg],
            "schema_id": f"{ev}/v1",
            "trigger": V18_TRIGGERS[ev],
            "payload_allowlist": registered_allowlist(ev),
            "classification": classification_for(ev),
            "retention_class": ("90-day approval/security (RECOMMENDATION — "
                                "not approved policy)"
                                if classification_for(ev) == "restricted"
                                else "30-day standard (RECOMMENDATION — not "
                                     "approved policy)"),
            "local_only": False,
            "exportable": True,
            "consumer_use_cases": CONSUMERS[owner_for(ev)],
            "emission_status": status,
            "notes": notes,
        }
        if ev in CANONICAL:
            canon, note = CANONICAL[ev]
            if canon is not None and canon != ev:
                entry["canonical_event"] = canon
                entry["notes"] = notes + " " + note
        entries.append(entry)
    # v19: 16 new registrations (migration order, Step 17 Checks).
    # All new (no §5 flips). Emission is WIRED_V19 only — the
    # literal scan is not used here (see the v18 note: every
    # CHECKS_*/TEXTFSM_* const definition is itself a string
    # literal, so the scan would mark all of them emitted).
    for ev in v19_rows:
        agg = aggregate_for(ev)
        topic = topic_for(ev, registered=True)
        if topic is None:
            fail(f"no topic for new registered event {ev}")
        status = "emitted" if ev in WIRED_V19 else "registered_not_yet_emitted"
        if ev in WIRED_V19:
            notes = "Wired in Step 17 to a real backing operation (Checks)."
        else:
            notes = V19_NOTES[ev]
        entry = {
            "event": ev,
            "owner": owner_for(ev),
            "aggregate": agg,
            "topic": topic,
            "partition_key": PARTITION_KEY[agg],
            "schema_id": f"{ev}/v1",
            "trigger": V19_TRIGGERS[ev],
            "payload_allowlist": registered_allowlist(ev),
            "classification": classification_for(ev),
            "retention_class": ("90-day approval/security (RECOMMENDATION — "
                                "not approved policy)"
                                if classification_for(ev) == "restricted"
                                else "30-day standard (RECOMMENDATION — not "
                                     "approved policy)"),
            "local_only": False,
            "exportable": True,
            "consumer_use_cases": CONSUMERS[owner_for(ev)],
            "emission_status": status,
            "notes": notes,
        }
        entries.append(entry)
    # v20: 1 new registration (migration order, Step 17 release).
    # New (no §5 flip). Emission is WIRED_V20 only — the literal
    # scan is not used here (see the v18 note: the
    # RELAY_CREDENTIAL_ROTATED const definition is itself a string
    # literal, so the scan would mark it emitted regardless of use).
    for ev in v20_rows:
        agg = aggregate_for(ev)
        topic = topic_for(ev, registered=True)
        if topic is None:
            fail(f"no topic for new registered event {ev}")
        status = "emitted" if ev in WIRED_V20 else "registered_not_yet_emitted"
        notes = "Wired in the Step 17 release to a real backing operation (relay.device.rotateCredential)."
        entry = {
            "event": ev,
            "owner": owner_for(ev),
            "aggregate": agg,
            "topic": topic,
            "partition_key": PARTITION_KEY[agg],
            "schema_id": f"{ev}/v1",
            "trigger": V20_TRIGGERS[ev],
            "payload_allowlist": registered_allowlist(ev),
            "classification": classification_for(ev),
            "retention_class": ("90-day approval/security (RECOMMENDATION — "
                                "not approved policy)"
                                if classification_for(ev) == "restricted"
                                else "30-day standard (RECOMMENDATION — not "
                                     "approved policy)"),
            "local_only": False,
            "exportable": True,
            "consumer_use_cases": CONSUMERS[owner_for(ev)],
            "emission_status": status,
            "notes": notes,
        }
        entries.append(entry)
    # §5: 153 catalogue-only (proposal order, Tables 14-21) —
    # minus the 28 that flipped to registered in v18 (Step 16).
    for ev, trigger in s5:
        if ev in v18_set:
            continue
        agg = aggregate_for(ev)
        topic = topic_for(ev, registered=False)
        if topic is None:
            fail(f"no proposed topic for §5 event {ev}")
        entry = {
            "event": ev,
            "owner": owner_for(ev),
            "aggregate": agg,
            "topic": topic,
            "partition_key": PARTITION_KEY[agg],
            "schema_id": f"{ev}/v1",
            "trigger": trigger,
            "payload_allowlist": s5_allowlist(ev),
            "classification": classification_for(ev),
            "retention_class": ("90-day approval/security (RECOMMENDATION — "
                                "not approved policy)"
                                if classification_for(ev) == "restricted"
                                else "30-day standard (RECOMMENDATION — not "
                                     "approved policy)"),
            "local_only": False,
            "exportable": False,
            "consumer_use_cases": CONSUMERS[owner_for(ev)],
            "emission_status": "proposed",
            "gate": "awaiting domain state-machine approval",
        }
        if ev in CANONICAL:
            canon, note = CANONICAL[ev]
            if canon is not None and canon != ev:
                entry["canonical_event"] = canon
            entry["notes"] = note
        elif ev in RELAY_JOB_OVERLAP:
            entry["notes"] = ("Shared canonical name with the Step 15/16 plan; "
                              "Table 14 job events and the plan's job events "
                              "are ONE family, registered once when the Relay "
                              "domain is approved.")
        elif ev.startswith("molecule.monitoring."):
            entry["notes"] = ("Proposed topic molecule.observability.events.v1 "
                              "carries molecule.monitoring.* (alerts only, not "
                              "metric samples).")
        entries.append(entry)

    if len(entries) != 549:
        fail(f"catalogue entry count {len(entries)} != 549")
    names = [e["event"] for e in entries]
    if len(set(names)) != 549:
        fail("duplicate catalogue entries")

    OUT_JSON.write_text(json.dumps(entries, indent=2) + "\n")

    # Migration v17 INSERT lines (proposal order)
    lines = []
    for ev, _ in new_registered:
        lines.append(
            "INSERT OR IGNORE INTO event_schemas(event_type, version, schema_id, "
            f"compatibility, created_at, superseded_by) VALUES ('{ev}', 1, "
            f"'{ev}/v1', 'Kafka expansion 2026-12-02: proposal §4 Table "
            f"{table_of[ev]}', '2026-12-02T00:00:00Z', NULL);"
        )
    Path("/tmp/migration_v17_inserts.sql").write_text("\n".join(lines) + "\n")

    # Checklist fragments
    rows = []
    for ev, trigger in new_registered:
        status = "emitted" if ev in WIRED else "registered, not yet emitted"
        reason = {
            "itsm.sla.paused": "pause_sla (itsm_step4.rs) — replaces itsm.sla.updated",
            "itsm.sla.resumed": "resume_sla (itsm_step4.rs) — replaces itsm.sla.updated",
            "itsm.knowledge.submitted_for_review": "submit_knowledge_for_review via set_kb_revision_state — replaces itsm.knowledge.updated",
            "itsm.knowledge.archived": "archive_knowledge via set_kb_revision_state — replaces itsm.knowledge.updated",
            "itsm.knowledge.expired": "expire_knowledge via set_kb_revision_state — replaces itsm.knowledge.updated",
            "itsm.knowledge.feedback_recorded": "add_knowledge_feedback — replaces itsm.knowledge.updated",
            "molecule.security.session_created": "auth.login / pending password-change completion (handlers.rs create_session)",
            "itsm.approval.delegated": "itsm.approval.decide delegateTo branch (itsm_step4.rs)",
            "itsm.integration.instance_updated": "integration.instance.update (itsm_step7.rs), now in the same transaction",
        }.get(ev)
        if reason is None:
            reason = "No backing operation wired in this step — see catalogue entry notes"
            if ev == "molecule.workflow.step_skipped":
                reason = "NEVER wire: skip semantics are OPEN-14-5"
            elif ev.startswith("itsm.integration.instance_"):
                reason = ("instance_created/instance_deleted already recorded by "
                          "itsm.integration.connected/disconnected — no double-emission")
            elif ev.startswith("itsm.sync.batch_"):
                reason = ("Sync runs already emit itsm.integration.sync_started/completed/failed — no double-emission")
            elif ev in ("itsm.incident.urgency_changed", "itsm.incident.category_changed",
                        "itsm.incident.assignment_group_changed", "itsm.incident.owner_changed"):
                reason = "Covered by itsm.incident.updated today; specific emission is a future refinement"
            elif ev in ("itsm.approval.vote_recorded", "itsm.approval.quorum_reached",
                        "itsm.approval.quorum_failed"):
                reason = "No vote rows in code — no backing operation"
        rows.append(
            f"| `{ev}` | {status} | {reason} |")
    Path("/tmp/checklist-new-rows.md").write_text("\n".join(rows) + "\n")

    prows = []
    for ev, trigger in s5:
        if ev in v18_set:
            continue
        note = "awaiting domain state-machine approval"
        if ev in CANONICAL:
            note += f"; {CANONICAL[ev][1]}"
        elif ev in RELAY_JOB_OVERLAP:
            note += "; shared canonical name with the Step 15/16 plan"
        prows.append(f"| `{ev}` | proposed (catalogue only) | {note} |")
    Path("/tmp/proposed-rows.md").write_text("\n".join(prows) + "\n")

    stats = {
        "baseline_registered": 168,
        "baseline_emitted": sum(1 for e in entries[:168]
                                if e["emission_status"] == "emitted"),
        "baseline_not_yet_emitted": sum(1 for e in entries[:168]
                                        if e["emission_status"] == "registered_not_yet_emitted"),
        "new_registered": 181,
        "new_wired_emitted": len(WIRED),
        "new_not_yet_emitted": 181 - len(WIRED),
        "v18_registered": 58,
        "v18_wired_emitted": len(WIRED_V18),
        "v18_not_yet_emitted": 58 - len(WIRED_V18),
        "v19_registered": 16,
        "v19_wired_emitted": len(WIRED_V19),
        "v19_not_yet_emitted": 16 - len(WIRED_V19),
        "v20_registered": 1,
        "v20_wired_emitted": len(WIRED_V20),
        "v20_not_yet_emitted": 1 - len(WIRED_V20),
        "total_registered": 424,
        "total_emitted": sum(1 for e in entries
                             if e["emission_status"] == "emitted"),
        "total_not_yet_emitted": sum(1 for e in entries
                                     if e["emission_status"] == "registered_not_yet_emitted"),
        "proposed_s5": 125,
        "catalogue_entries": 549,
        "topics": len({e["topic"] for e in entries
                       if e["emission_status"] != "proposed"}),
        "proposed_topics": sorted({e["topic"] for e in entries
                                   if e["emission_status"] == "proposed"}),
        "dropped": sorted(DROPS),
    }
    Path("/tmp/catalogue-stats.json").write_text(json.dumps(stats, indent=2) + "\n")
    print(json.dumps(stats, indent=2))
    print("wrote", OUT_JSON)


if __name__ == "__main__":
    main()
