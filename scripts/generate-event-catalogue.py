#!/usr/bin/env python3
"""Generate the machine-checkable Kafka event catalogue (Kafka expansion, 2026-12-02).

Mechanical derivation only — no hand-written entries:
  * registered baseline (168): event_schemas seed in rust/src/migrations.rs.
  * proposed §4 (185): Tables 2-13 of ~/workspace/kafka-expansion-proposal.txt,
    minus the 4 audit drops (audit §1.1) -> 181 registered in migration v17.
  * proposed §5 (153): Tables 14-21 of the proposal, catalogue-only, with the
    audit §2 canonical-name decisions recorded per entry (NOT registered).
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
  * rust/event_catalogue.json (502 entries: 349 registered + 153 proposed)
  * /tmp/migration_v17_inserts.sql (181 INSERT lines for MIGRATION_V17_SQL)
  * /tmp/checklist-new-rows.md (181-row emission-checklist fragment)
  * /tmp/proposed-rows.md (153-row proposed fragment for the checklist doc)
  * /tmp/catalogue-stats.json (counts for the docs)

Usage: python3 scripts/generate-event-catalogue.py
Exit non-zero on any count mismatch (168/185/153/181/349/502).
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
    """Return (baseline_rows, v17_rows).

    Baseline = event_schemas INSERTs seeded by pre-v17 migrations
    (168 rows). v17 rows are the INSERTs inside the MIGRATION_V17_SQL
    raw-string block (181 rows). The split is by source block, not by
    count, so this stays re-runnable after v17 landed.
    """
    text = MIG.read_text()
    m = re.search(r"pub const MIGRATION_V17_SQL: &str = r#\"(.*?)\"#;", text, re.S)
    if not m:
        fail("could not find MIGRATION_V17_SQL block in migrations.rs")
    v17_text = m.group(1)
    insert_re = (
        r"INSERT OR IGNORE INTO event_schemas\(event_type, version, schema_id, "
        r"compatibility, created_at, superseded_by\) VALUES \('([^']+)',"
    )
    v17 = re.findall(insert_re, v17_text)
    baseline = re.findall(insert_re, text[: m.start()] + text[m.end():])
    return baseline, v17


def parse_events_rs_allowlists():
    """Return (family_lists, common_keys) parsed from rust/src/events.rs."""
    text = EVENTS_RS.read_text()
    lists = {}
    for name in [
        "INCIDENT", "CHANGE", "PROBLEM_REQUEST", "CMDB_CATALOG",
        "SLA_APPROVAL_KNOWLEDGE", "SECURITY_NETWORK", "NOTIFICATION",
        "CUSTOMFIELD", "WORKFLOW", "INTEGRATION",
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
    "relay_job": "job_id", "discovery_scope": "scope_id",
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
    existing, v17_rows = parse_registry()
    if len(existing) != 168 or len(set(existing)) != 168:
        fail(f"baseline registry count {len(existing)} != 168")
    if len(v17_rows) != 181 or len(set(v17_rows)) != 181:
        fail(f"v17 registry count {len(v17_rows)} != 181")
    if set(v17_rows) != {n for n, _ in s4} - set(DROPS):
        fail("v17 registry rows != §4 proposed minus the 4 audit drops")
    if set(existing) & set(v17_rows):
        fail("v17 rows overlap the baseline registry")
    if set(n for n, _ in s4) & set(existing):
        fail("§4 overlaps existing registry")
    if set(n for n, _ in s5) & set(existing):
        fail("§5 overlaps existing registry")
    if set(n for n, _ in s4) & set(n for n, _ in s5):
        fail("§4 ∩ §5 non-empty")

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
    # §5: 153 catalogue-only (proposal order, Tables 14-21)
    for ev, trigger in s5:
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

    if len(entries) != 502:
        fail(f"catalogue entry count {len(entries)} != 502")
    names = [e["event"] for e in entries]
    if len(set(names)) != 502:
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
        "total_registered": 349,
        "total_emitted": sum(1 for e in entries
                             if e["emission_status"] == "emitted"),
        "total_not_yet_emitted": sum(1 for e in entries
                                     if e["emission_status"] == "registered_not_yet_emitted"),
        "proposed_s5": 153,
        "catalogue_entries": 502,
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
