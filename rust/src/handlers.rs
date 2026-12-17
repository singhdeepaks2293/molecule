//! JSON-RPC method dispatch for the Molecule AAA engine.
//!
//! Every method returns an `ApiResult` envelope (`apiVersion: "1"`) as the
//! JSON-RPC `result`, except unknown methods / malformed requests, which are
//! JSON-RPC errors (handled in `main.rs`). No handler ever logs or returns
//! a secret, token, password, TOTP code, or recovery code — except recovery
//! codes and client secrets at the single moment they are created, as the
//! contract requires.

use chrono::Duration;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Map, Value};

use crate::{
    crypto,
    engine::{now, now_str, AuthPolicy, Engine, ALL_PERMISSIONS, BUILTIN_ROLES},
    error::{ApiError, ErrorCode},
    events::{actor_for_username, emit_aaa, emit_aaa_actor},
    itsm::in_tx,
    workflow::WorkflowEngine as _,
};

fn p_str<'a>(params: &'a Value, key: &str) -> Result<&'a str, ApiError> {
    params
        .get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::validation(format!("Missing or empty parameter: {key}")))
}

fn p_opt_str<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params.get(key).and_then(|v| v.as_str())
}

fn p_bool(params: &Value, key: &str, default: bool) -> bool {
    params.get(key).and_then(|v| v.as_bool()).unwrap_or(default)
}

fn valid_username(username: &str) -> Result<(), ApiError> {
    if !(3..=64).contains(&username.len())
        || !username
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
    {
        return Err(ApiError::validation(
            "Username must be 3-64 characters: letters, digits, '.', '_' or '-'",
        ));
    }
    Ok(())
}

/// Step 13: `password_change_required` is true when the login is a
/// pending password-change session (the user must change their
/// password before any full session exists). It is separate from
/// `mfa_required`: a password-change pending session is never also
/// an MFA pending session — the password is changed first, and if
/// MFA is enabled the change returns a fresh MFA pending session.
fn login_response(
    session_id: Option<&str>,
    pending_session_id: Option<&str>,
    user: &crate::engine::UserRow,
    permissions: &[String],
    mfa_required: bool,
    mfa_setup_required: bool,
    password_change_required: bool,
) -> Value {
    // B-D3: `sessionId` is omitted entirely when MFA is required —
    // never emitted as an empty string (the contract says "absent").
    let mut out = json!({
        "pendingSessionId": pending_session_id,
        "mfaRequired": mfa_required,
        "mfaSetupRequired": mfa_setup_required,
        "passwordChangeRequired": password_change_required,
        "username": user.username,
        "displayName": user.display_name,
        "roles": user.roles,
        "permissions": permissions,
    });
    if let Some(id) = session_id {
        out["sessionId"] = json!(id);
    }
    out
}

fn user_summary_json(engine: &Engine, username: &str) -> Result<Value, ApiError> {
    let summaries = engine.user_summaries().map_err(ApiError::from)?;
    summaries
        .into_iter()
        .find(|u| u.get("username").and_then(|v| v.as_str()) == Some(username))
        .ok_or_else(|| ApiError::unknown(format!("User not found: {username}")))
}

fn record_security_event(
    engine: &Engine,
    event_type: &str,
    severity: &str,
    actor: &str,
    detail: &str,
) {
    let _ = engine.conn.execute(
        "INSERT INTO security_events(id, event_type, severity, actor, detail, timestamp) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![crypto::new_uuid(), event_type, severity, actor, detail, now_str()],
    );
}

/// Active session ids for a user (optionally excluding one session).
/// Read BEFORE a revoke, so each session the revoke actually ends gets
/// its own `molecule.security.session_revoked` event (the revoke
/// helpers return no ids). Only `active` sessions are listed: revoking
/// an already-revoked session changes nothing and emits nothing.
fn active_session_ids(
    engine: &Engine,
    username: &str,
    except_id: Option<&str>,
) -> Result<Vec<String>, ApiError> {
    let mut stmt = engine
        .conn
        .prepare(
            "SELECT id FROM sessions WHERE username = ?1 AND state = 'active' AND (?2 IS NULL OR id != ?2)",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![username, except_id], |r| r.get::<_, String>(0))
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(ApiError::from)?);
    }
    Ok(out)
}

/// Emit one `session_revoked` event for a session id, as the given
/// (session) actor. The caller runs this inside the same transaction
/// as the revoke itself.
fn emit_session_revoked(
    engine: &Engine,
    actor: &crate::engine::SessionCtx,
    username: &str,
    session_id: &str,
) -> Result<(), ApiError> {
    emit_aaa(
        engine,
        "molecule.security.session_revoked",
        "session",
        session_id,
        actor,
        json!({"sessionId": session_id, "username": username}),
    )?;
    Ok(())
}

/// Same as [`emit_session_revoked`] but with an explicit actor JSON
/// object, for paths that hold no session yet (the pending
/// password-change path of `auth.changePassword`).
fn emit_session_revoked_actor(
    engine: &Engine,
    actor: &Value,
    username: &str,
    session_id: &str,
) -> Result<(), ApiError> {
    emit_aaa_actor(
        engine,
        "molecule.security.session_revoked",
        "session",
        session_id,
        actor.clone(),
        json!({"sessionId": session_id, "username": username}),
    )?;
    Ok(())
}

fn default_service_config(service: &str) -> Value {
    match service {
        "tacacs" => json!({
            "enabled": false,
            "port": 49,
            "timeoutSeconds": 5,
            "retries": 3,
            "singleConnection": false,
            "serverGroups": [],
            "protocolServer": "not-implemented"
        }),
        _ => json!({
            "enabled": false,
            "port": 1812,
            "authPort": 1812,
            "accountingPort": 1813,
            "timeoutSeconds": 5,
            "retries": 3,
            "serverGroups": [],
            "protocolServer": "not-implemented"
        }),
    }
}

/// Every known RPC method. The Docker-adapter write gate
/// (`crate::docker_gate`) classifies each of these explicitly;
/// a completeness test fails if one is unclassified (D9 item 2).
pub const KNOWN_METHODS: &[&str] = &[
    "app.ping",
    "app.getStatus",
    "health.list",
    "auth.setupFirstAdmin",
    "auth.login",
    "auth.mfaChallenge",
    "auth.logout",
    "auth.changePassword",
    "auth.setupMfa",
    "auth.verifyMfaSetup",
    "auth.regenerateRecoveryCodes",
    "auth.me",
    "auth.adminResetPassword",
    "auth.adminResetMfa",
    "users.list",
    "users.create",
    "users.update",
    "users.delete",
    "users.suspend",
    "users.reactivate",
    "users.revokeSessions",
    "roles.list",
    "roles.create",
    "roles.update",
    "roles.delete",
    "sessions.list",
    "sessions.revoke",
    "sessions.revokeAll",
    "audit.list",
    "audit.verifyChain",
    "policies.getAuth",
    "policies.setAuth",
    "aaa.policies.list",
    "aaa.policies.create",
    "aaa.policies.update",
    "aaa.approvals.list",
    "aaa.approvals.request",
    "aaa.approvals.approve",
    "aaa.approvals.reject",
    "aaa.tacacs.getConfig",
    "aaa.tacacs.setConfig",
    "aaa.tacacs.listClients",
    "aaa.tacacs.addClient",
    "aaa.tacacs.updateClient",
    "aaa.tacacs.disableClient",
    "aaa.tacacs.rotateClientSecret",
    "aaa.tacacs.listAccounting",
    "aaa.radius.getConfig",
    "aaa.radius.setConfig",
    "aaa.radius.listClients",
    "aaa.radius.addClient",
    "aaa.radius.updateClient",
    "aaa.radius.disableClient",
    "aaa.radius.rotateClientSecret",
    "aaa.radius.listAccounting",
    "aaa.groups.list",
    "aaa.groups.create",
    "aaa.groups.update",
    "aaa.groups.delete",
    "aaa.accounting.list",
    "aaa.accessDecisions.list",
    "aaa.securityEvents.list",
    "aaa.securityEvents.acknowledge",
    "aaa.secrets.list",
    "aaa.secrets.create",
    "aaa.secrets.rotate",
    "aaa.secrets.delete",
    "settings.get",
    "settings.set",
    "itsm.incident.list",
    "itsm.incident.get",
    "itsm.incident.create",
    "itsm.incident.update",
    "itsm.incident.transition",
    "itsm.incident.assign",
    "itsm.incident.escalate",
    "itsm.incident.resolve",
    "itsm.incident.close",
    "itsm.incident.reopen",
    "itsm.incident.cancel",
    "itsm.incident.declareMajor",
    "itsm.incident.clearMajor",
    "itsm.incident.addComment",
    "itsm.incident.addWorkNote",
    "itsm.incident.addWatcher",
    "itsm.incident.removeWatcher",
    "itsm.incident.addAttachment",
    "itsm.incident.listActivities",
    "itsm.incident.listAttachments",
    "itsm.incident.addLink",
    "itsm.incident.removeLink",
    "itsm.incident.setCustomFieldValue",
    "itsm.incident.delete",
    "itsm.customField.listDefinitions",
    "itsm.customField.createDefinition",
    "itsm.customField.updateDefinition",
    "itsm.customField.deprecateDefinition",
    "itsm.customField.migrateValues",
    "itsm.outbox.status",
    "itsm.outbox.list",
    "itsm.outbox.dispatch",
    "itsm.outbox.retry",
    "itsm.outbox.discard",
    "itsm.outbox.replay",
    "events.list",
    "events.get",
    "events.schema.list",
    "events.schema.get",
    "events.dlq.list",
    "events.rules.list",
    "events.rules.get",
    "events.rules.create",
    "events.rules.update",
    "events.rules.enable",
    "events.rules.disable",
    "events.rules.test",
    "events.kafka.status",
    "events.kafka.configure",
    "workflow.definition.create",
    "workflow.definition.update",
    "workflow.definition.list",
    "workflow.definition.get",
    "workflow.definition.enable",
    "workflow.definition.disable",
    "workflow.catalog.get",
    "workflow.start",
    "workflow.signal",
    "workflow.cancel",
    "workflow.describe",
    "workflow.getInstance",
    "workflow.listInstances",
    "workflow.advance",
    "workflow.processTimers",
    "workflow.checkStep",
    "workflow.recover",
    "workflow.reconcile",
    "workflow.resume_compensation",
    "workflow.releaseRelaySlot",
    "workflow.abandon_compensation",
    "update.check",
    "update.prepare",
    "update.status",
    "update.set_stage",
    "update.begin_maintenance",
    "update.handover",
    "update.health",
    "update.rollback_decision",
    "update.record_outcome",
    "update.reconstruct",
    "search.query",
    "search.status",
    "search.reindex",
    "search.reconcile",
    "search.mappings.list",
    "search.mappings.update",
    "search.elasticsearch.configure",
    "search.elasticsearch.getConfig",
    "search.elasticsearch.disable",
    "search.elasticsearch.probe",
    "search.elasticsearch.rebuild",
    "search.elasticsearch.reconcile",
    "itsm.change.list",
    "itsm.change.get",
    "itsm.change.create",
    "itsm.change.createFromIncident",
    "itsm.change.update",
    "itsm.change.transition",
    "itsm.change.requestApproval",
    "itsm.change.decideApproval",
    "itsm.change.revokeApproval",
    "itsm.change.schedule",
    "itsm.change.checkConflicts",
    "itsm.change.startPrecheck",
    "itsm.change.completePrecheck",
    "itsm.change.recordBackup",
    "itsm.change.dryRun",
    "itsm.change.execute",
    "itsm.change.recordExecution",
    "itsm.change.rollback",
    "itsm.change.verify",
    "itsm.change.close",
    "itsm.change.cancel",
    "itsm.change.addComment",
    "itsm.change.addWorkNote",
    "itsm.change.addLink",
    "itsm.change.removeLink",
    "itsm.change.addAttachment",
    "itsm.change.listAttachments",
    "itsm.change.setCustomFieldValue",
    "itsm.change.listActivities",
    "itsm.change.listCalendar",
    "itsm.change.addCalendarEntry",
    "itsm.change.createTemplate",
    "itsm.change.listTemplates",
    "itsm.change.getTemplate",
    "itsm.change.deactivateTemplate",
    "itsm.change.delete",
    "itsm.approval.list",
    "itsm.approval.get",
    "itsm.approval.decide",
    "itsm.approval.revoke",
    "itsm.problem.list",
    "itsm.problem.get",
    "itsm.problem.create",
    "itsm.problem.createFromIncidents",
    "itsm.problem.update",
    "itsm.problem.transition",
    "itsm.problem.resolve",
    "itsm.problem.close",
    "itsm.problem.reopen",
    "itsm.problem.cancel",
    "itsm.problem.assign",
    "itsm.problem.recordRootCause",
    "itsm.problem.markKnownError",
    "itsm.problem.addWorkaround",
    "itsm.problem.linkIncident",
    "itsm.problem.unlinkIncident",
    "itsm.problem.recurrence",
    "itsm.problem.addActionItem",
    "itsm.problem.updateActionItem",
    "itsm.problem.addEvidence",
    "itsm.problem.linkChange",
    "itsm.problem.addComment",
    "itsm.problem.listActivities",
    "itsm.problem.delete",
    "itsm.problem.createKnowledgeDraft",
    "itsm.request.list",
    "itsm.request.get",
    "itsm.request.create",
    "itsm.request.transition",
    "itsm.request.triage",
    "itsm.request.requestApproval",
    "itsm.request.decideApproval",
    "itsm.request.startFulfilment",
    "itsm.request.updateTask",
    "itsm.request.fulfil",
    "itsm.request.close",
    "itsm.request.reopen",
    "itsm.request.cancel",
    "itsm.request.addComment",
    "itsm.request.addAttachment",
    "itsm.request.listAttachments",
    "itsm.request.listActivities",
    "itsm.request.delete",
    "itsm.request.createChange",
    "itsm.catalog.list",
    "itsm.catalog.get",
    "itsm.catalog.listCategories",
    "itsm.catalog.create",
    "itsm.catalog.update",
    "itsm.catalog.deactivate",
    "itsm.catalog.activate",
    "itsm.catalog.order",
    "itsm.cmdb.listClasses",
    "itsm.cmdb.getClass",
    "itsm.cmdb.createClass",
    "itsm.cmdb.listCis",
    "itsm.cmdb.getCi",
    "itsm.cmdb.createCi",
    "itsm.cmdb.updateCi",
    "itsm.cmdb.transitionCi",
    "itsm.cmdb.deleteCi",
    "itsm.cmdb.addRelationship",
    "itsm.cmdb.removeRelationship",
    "itsm.cmdb.listRelationships",
    "itsm.cmdb.topology",
    "itsm.cmdb.blastRadius",
    "itsm.cmdb.findDuplicates",
    "itsm.cmdb.mergeCis",
    "itsm.cmdb.reconcileCandidate",
    "itsm.cmdb.listReconConflicts",
    "itsm.cmdb.resolveReconConflict",
    "itsm.cmdb.setCustomFieldValue",
    "itsm.sla.listPolicies",
    "itsm.sla.getPolicy",
    "itsm.sla.createPolicy",
    "itsm.sla.updatePolicy",
    "itsm.sla.deactivatePolicy",
    "itsm.sla.listCalendars",
    "itsm.sla.getCalendar",
    "itsm.sla.createCalendar",
    "itsm.sla.updateCalendar",
    "itsm.sla.evaluate",
    "itsm.sla.pause",
    "itsm.sla.resume",
    "itsm.sla.listEvaluations",
    "itsm.knowledge.list",
    "itsm.knowledge.get",
    "itsm.knowledge.create",
    "itsm.knowledge.update",
    "itsm.knowledge.submitForReview",
    "itsm.knowledge.publish",
    "itsm.knowledge.requestApproval",
    "itsm.knowledge.archive",
    "itsm.knowledge.expire",
    "itsm.knowledge.addFeedback",
    "itsm.knowledge.linkRecord",
    "itsm.knowledge.listRevisions",
    "itsm.knowledge.delete",
    "integration.adapters.list",
    "integration.adapter.profile",
    "integration.adapter.defaultMapping",
    "integration.instance.create",
    "integration.instance.list",
    "integration.instance.get",
    "integration.instance.update",
    "integration.instance.delete",
    "integration.instance.testConnection",
    "integration.capabilities.list",
    "integration.capabilities.discover",
    "integration.mapping.create",
    "integration.mapping.list",
    "integration.mapping.get",
    "integration.mapping.activate",
    "integration.mapping.validate",
    "integration.sync.run",
    "integration.sync.listRuns",
    "integration.sync.getRun",
    "integration.review.list",
    "integration.review.resolve",
    "integration.correlation.list",
    "integration.correlation.link",
    "integration.snapshot.get",
    "integration.generic.importOpenApi",
    "integration.generic.listDefinitions",
    "integration.generic.getDefinition",
    "integration.generic.testConnection",
    "integration.generic.dryRun",
    "integration.health.list",
    "intel.status",
    "intel.provider.list",
    "intel.provider.health",
    "intel.features.extract",
    "intel.decision.request",
    "intel.decision.list",
    "intel.decision.get",
    "intel.feedback.record",
    "intel.feedback.list",
    "intel.model.list",
    "intel.model.get",
    "intel.model.register",
    "intel.model.approve",
    "intel.model.activate",
    "intel.model.deprecate",
    "intel.model.quarantine",
    "intel.model.rollback",
    "intel.dataset.create",
    "intel.dataset.list",
    "intel.dataset.get",
    "intel.dataset.addRow",
    "intel.dataset.quarantine",
    "intel.dataset.unquarantine",
    "intel.evaluation.run",
    "intel.evaluation.list",
    "intel.evaluation.get",
    "intel.prototype.status",
    "intel.prototype.checkpoint.register",
    "intel.prototype.checkpoint.list",
    "intel.prototype.checkpoint.get",
    "intel.prototype.run",
    "intel.prototype.run.list",
    "intel.prototype.run.get",
    "intel.usecase.thresholds.get",
    "intel.usecase.thresholds.set",
    "intel.feedback.summary",
    "intel.compare.run",
    "intel.compare.list",
    "intel.compare.get",
    "intel.calibration.fit",
    "intel.calibration.list",
    "intel.calibration.get",
    "intel.changerisk.gate",
    "intel.changerisk.gate.list",
    "intel.changerisk.gate.get",
    "relay.health",
    "relay.worker.start",
    "relay.job.submit",
    "relay.job.get",
    "relay.job.list",
    "relay.job.cancel",
    "relay.group.create",
    "relay.group.list",
    "relay.group.get",
    "relay.group.addMember",
    "relay.group.removeMember",
    "relay.group.suspend",
    "relay.group.revoke",
    "relay.node.register",
    "relay.node.list",
    "relay.node.get",
    "relay.node.suspend",
    "relay.node.revoke",
    "relay.hostkey.trust",
    "relay.hostkey.list",
    "relay.hostkey.rotate",
    "relay.hostkey.revoke",
    "relay.evidence.list",
    "relay.evidence.get",
    "relay.evidence.getChunk",
    "relay.evidence.delete",
    "relay.endpoint.create",
    "relay.endpoint.list",
    "relay.endpoint.get",
    "relay.endpoint.update",
    "relay.endpoint.retire",
    "relay.device.setPlatformFacts",
    "relay.device.getPlatformFacts",
    "relay.device.setCredential",
    "relay.device.listCredentials",
    "relay.device.revokeCredential",
    "relay.device.rotateCredential",
    "relay.device.compareBaseline",
    "relay.platform.listCapabilities",
    "relay.platform.setCapability",
    "checks.pack.create",
    "checks.pack.get",
    "checks.pack.list",
    "checks.pack.update",
    "checks.pack.publish",
    "checks.pack.retire",
    "checks.pack.test",
    "checks.precheck.run",
    "checks.verify.run",
    "checks.rollback.execute",
    "checks.rollback.get",
    "checks.run.get",
    "checks.run.list",
    "textfsm.template.create",
    "textfsm.template.get",
    "textfsm.template.list",
    "textfsm.template.update",
    "textfsm.template.publish",
    "textfsm.template.retire",
    "textfsm.template.validate",
    "textfsm.template.testParse",
    "textfsm.coverage",
    "vault.status",
    "vault.secrets.list",
    "vault.secrets.create",
    "vault.secrets.rotate",
    "vault.secrets.revoke",
    "vault.secrets.unrevoke",
    "vault.secrets.delete",
    "vault.bindings.list",
    "vault.bindings.bind",
    "vault.bindings.unbind",
    "vault.testSecret",
    "vault.kek.rotate",
    "vault.kek.abortRotation",
    "vault.degraded.acknowledge",
    "vault.degraded.revokeAcknowledgement",
    "vault.promote",
    "vault.audit.list",
    "vault.audit.openAttempts",
    "vault.audit.recover",
    "vault.migration.status",
    "vault.migration.run",
    "vault.migration.reset",
    "vault.destruction.cleanup",
    "vault.restore.reconcile",
    "vault.checkpoint",
    "vault.reservation.reserve",
    "vault.config.set",
    "vault.leases.list",
    "inventory.list",
    "inventory.get",
    "inventory.create",
    "inventory.update",
    "inventory.delete",
    "inventory.observe",
    "inventory.validateStepIo",
    "qapp.definition.list",
    "qapp.definition.get",
    "qapp.definition.create",
    "qapp.definition.update",
    "qapp.definition.publish",
    "qapp.definition.deprecate",
    "qapp.run",
    "qapp.run.list",
    "qapp.run.get",
    "qapp.schema.describe",
    "assurance.definition.create","assurance.definition.get","assurance.definition.list",
    "assurance.definition.update","assurance.definition.publish","assurance.definition.deprecate",
    "assurance.definition.export","assurance.definition.import","assurance.run","assurance.run.list",
    "assurance.schedule.create","assurance.schedule.list","assurance.schedule.update","assurance.schedule.sweep",
    "git.repo.list","git.repo.get","git.repo.create","git.repo.update",
    "git.repo.archive","git.repo.unarchive","git.repo.delete",
    "git.tree.list","git.file.get","git.commit.list","git.commit.get","git.diff.get",
    "git.ref.list","git.protection.list","git.protection.set","git.push_operations.list",
    "git.clone_info","git.consumer.commit","git.consumer.export","git.consumer.import_draft",
    "git.consumer.pins","git.backup.create","git.backup.list","git.backup.restore",
    "git.gc","git.quarantine.list","git.quarantine.purge","git.reconcile",
    "api.token.create","api.token.list","api.token.revoke","api.token.revokeAll",
    "api.token.releaseQuarantine","api.token.verify","api.token.policy.get",
    "api.token.policy.set","api.token.sweep",
    "api.posture.get","api.posture.set","api.http.request",
    "git.transport.begin","git.transport.write","git.transport.finish",
    "git.transport.read","git.transport.abort",
    // SoT #83 T1 (55 methods; docs/schema/11-sot.md)
    "sot.site.list","sot.site.get","sot.site.create","sot.site.update",
    "sot.site.delete","sot.device.list","sot.device.get","sot.device.create",
    "sot.device.update","sot.device.delete","sot.interface.list","sot.interface.get",
    "sot.interface.create","sot.interface.update","sot.interface.delete","sot.prefix.list",
    "sot.prefix.get","sot.prefix.create","sot.prefix.update","sot.prefix.delete",
    "sot.ip.list","sot.ip.get","sot.ip.create","sot.ip.update",
    "sot.ip.delete","sot.vlan.list","sot.vlan.get","sot.vlan.create",
    "sot.vlan.update","sot.vlan.delete","sot.vrf.list","sot.vrf.get",
    "sot.vrf.create","sot.vrf.update","sot.vrf.delete","sot.customField.list",
    "sot.customField.get","sot.customField.create","sot.customField.update","sot.customField.delete",
    "sot.customField.setValue","sot.customField.listValues","sot.tag.list","sot.tag.create",
    "sot.tag.delete","sot.tag.assign","sot.tag.unassign","sot.provenance.list",
    "sot.provenance.setAuthority","sot.observed.record","sot.observed.list","sot.snapshot.create",
    "sot.snapshot.list","sot.snapshot.get","sot.export",
    // Spine #83 T2 (18 methods; docs/schema/12-spine.md)
    "spine.changeset.create","spine.changeset.list","spine.changeset.get",
    "spine.changeset.plan","spine.changeset.submit","spine.changeset.approve",
    "spine.changeset.reject","spine.changeset.cancel","spine.target.list",
    "spine.run.start","spine.run.list","spine.run.get","spine.run.reconcile",
    "spine.lease.list","spine.lease.release","spine.journal.list",
    "spine.reconcile","spine.driver.list",
    // Adapters #83 T3 (12 methods; docs/schema/13-adapters.md)
    "adapter.type.list","adapter.list","adapter.get","adapter.create",
    "adapter.update","adapter.delete","adapter.health.check","adapter.sync",
    "adapter.binding.list","adapter.conflict.list","adapter.customFieldRegistry.list","adapter.conflict.resolve",
    "adapter.syncRun.list",
    "adapter.itsm.ticket.list","adapter.itsm.ticket.get","adapter.itsm.approval.list",
    "adapter.itsm.activity.list","adapter.itsm.stage.request","adapter.itsm.stage.decide",
    "adapter.itsm.comment","adapter.itsm.approval.decide",
    "adapter.itsm.wiring.create","adapter.itsm.wiring.list","adapter.itsm.wiring.delete",
    "adapter.itsm.trigger.list","adapter.itsm.trigger.decide","adapter.itsm.trigger.tick",
    "adapter.cron.list","adapter.cron.create","adapter.cron.update","adapter.cron.delete","adapter.cron.runNow",
    "adapter.webhook.get","adapter.webhook.createOrRotate","adapter.webhook.disable","adapter.webhook.test","adapter.webhook.receive",
    // Config #83 T4 (11 methods; docs/schema/14-config.md)
    "config.varSet.list","config.varSet.create","config.varSet.update",
    "config.varSet.delete","config.render.create","config.render.list",
    "config.render.get","config.drift.create","config.drift.list",
    "config.drift.get","config.propose",
    // Config-push #83 T5 (5 methods; docs/schema/15-config-push.md)
    "push.status","push.killSwitch.set","push.labDevice.upsert",
    "push.labDevice.list","push.record.list",
    // Automation #83 T6 (5 methods; docs/schema/16-automation.md)
    "automation.status","automation.plan.create","automation.plan.list",
    "automation.plan.get","automation.record.list",
    // Writeback #83 T7 (14 methods; docs/schema/17-writeback.md)
    "writeback.status","writeback.field.register","writeback.field.list",
    "writeback.binding.confirm","writeback.binding.list","writeback.binding.revoke",
    "writeback.probe","writeback.labObject.upsert","writeback.proposal.create",
    "writeback.proposal.list","writeback.proposal.get","writeback.outbox.list",
    "writeback.reconcile","writeback.compensate",
    // Discovery #83 T8 (13 methods; docs/schema/18-discovery.md)
    "discovery.status","discovery.scope.create","discovery.scope.list",
    "discovery.scope.get","discovery.scope.sign","discovery.labTarget.upsert",
    "discovery.run.create","discovery.run.list","discovery.run.get",
    "discovery.draft.list","discovery.draft.get","discovery.draft.promote",
    "discovery.draft.reject",
    "discovery.subnet.scan","discovery.subnet.list","discovery.subnet.import","discovery.csv.import",
    // Queen #83 T9 (15 methods; docs/schema/19-queen.md)
    "queen.status","queen.killSwitch.set","queen.subscription.create",
    "queen.subscription.list","queen.subscription.setEnabled",
    "queen.event.publish","queen.event.list","queen.event.get",
    "queen.delivery.claim","queen.delivery.ack","queen.delivery.nack",
    "queen.delivery.list","queen.dlq.list","queen.dlq.requeue","queen.replay",
    // Transports #86 phase 1 (3 methods; docs/schema/20-transports.md)
    "transport.status","transport.settings.set","transport.changes.list",
    // GitOps #82 local E2E + #94 policy + #96 intent editor
    // (15 methods; docs/schema/23-gitops-local.md)
    "gitops.pipeline.create","gitops.pipeline.list","gitops.pipeline.get",
    "gitops.reconcile","gitops.execute","gitops.finalize","gitops.status",
    "gitops.policy.get","gitops.policy.set",
    "gitops.intent.validate","gitops.intent.commit",
    "gitops.pr.list","gitops.pr.get","gitops.pr.comment","gitops.pr.close",
];

pub fn is_known_method(method: &str) -> bool {
    KNOWN_METHODS.contains(&method)
}

pub fn dispatch(engine: &Engine, method: &str, params: &Value) -> Result<Value, ApiError> {
    // Docker adapter #35 (D6/D9): recheck the durable gate on every
    // dispatch, then enforce the strict write gate. While gated,
    // only classified read-only methods and `update.*` (own auth)
    // execute; ordinary writes and unclassified methods fail
    // closed, are counted in memory, and create no DB audit row.
    engine.recheck_gate();
    if engine.is_gated() {
        match crate::docker_gate::classify_method(method) {
            Some(crate::docker_gate::MethodClass::Read)
            | Some(crate::docker_gate::MethodClass::Update) => {}
            _ => {
                engine.note_denied_write();
                return Err(ApiError::maintenance_mode(format!(
                    "The engine is gated for a self-update (durable gate set); '{method}' is refused until the update completes and the gate is cleared by the updater"
                )));
            }
        }
    }
    if method.starts_with("inventory.") { return match method { "inventory.list"=>crate::inventory::list(engine,params),"inventory.get"=>crate::inventory::get_one(engine,params),"inventory.create"=>crate::inventory::create(engine,params),"inventory.update"=>crate::inventory::update(engine,params),"inventory.delete"=>crate::inventory::delete(engine,params),"inventory.observe"=>crate::inventory::observe(engine,params),"inventory.validateStepIo"=>crate::inventory::validate_step_io(engine,params),_=>Err(ApiError::validation("unknown inventory method")) }; }
    if method == "api.http.request" { return crate::public_api::dispatch(engine, method, params); }
    if method.starts_with("api.token.") || method.starts_with("api.posture.") {
        return crate::tokens::dispatch(engine, method, params);
    }
    if method.starts_with("sot.") {
        return crate::sot::dispatch(engine, method, params);
    }
    if method.starts_with("spine.") {
        return crate::spine::dispatch(engine, method, params);
    }
    if method.starts_with("gitops.") {
        return crate::gitops::dispatch(engine, method, params);
    }
    if method.starts_with("adapter.") {
        return crate::adapters::dispatch(engine, method, params);
    }
    if method.starts_with("config.") {
        return crate::config::dispatch(engine, method, params);
    }
    if method.starts_with("push.") {
        return crate::push::dispatch(engine, method, params);
    }
    if method.starts_with("automation.") {
        return crate::automation::dispatch(engine, method, params);
    }
    if method.starts_with("writeback.") {
        return crate::writeback::dispatch(engine, method, params);
    }
    if method.starts_with("discovery.") {
        return crate::discovery::dispatch(engine, method, params);
    }
    if method.starts_with("queen.") {
        return crate::queen::dispatch(engine, method, params);
    }
    if method.starts_with("transport.") {
        return crate::transport::dispatch(engine, method, params);
    }
    if method.starts_with("git.") {
        return crate::git::dispatch(engine, method, params);
    }
    if method.starts_with("assurance.") {
        return crate::assurance::dispatch(engine, method, params);
    }
    if method.starts_with("qapp.") {
        return crate::qapp::dispatch(engine, method, params);
    }
    if method.starts_with("vault.") {
        return crate::vault::dispatch(engine, method, params);
    }
    match method {
        // ----- app -----
        "app.ping" => Ok(json!({"status": "ok", "apiVersion": "1"})),
        "app.getStatus" => {
            let first_admin = engine.user_count().map_err(ApiError::from)? == 0;
            Ok(json!({
                "apiVersion": "1",
                "appVersion": crate::engine::APP_VERSION,
                "instanceId": engine.instance_id,
                "backendAvailable": true,
                "firstAdminRequired": first_admin,
                "designPreview": false,
            }))
        }
        "health.list" => {
            // Step 5: dispatcher + kafka-producer entries, and the
            // itsm-outbox entry now carries DLQ counts + oldest
            // pending age (events::outbox_health_detail).
            let dispatcher = crate::events::dispatcher_health(&engine.conn);
            let kafka = crate::events::kafka_health(&engine.conn);
            let outbox_detail = crate::events::outbox_health_detail(&engine.conn);
            let search = crate::search::search_health_entry(&engine.conn);
            let es_search = crate::elasticsearch::health_entry(&engine.conn);
            let workflow = crate::workflow::health_entry(&engine.conn);
            let relay = crate::relay::health_entry(engine);
            Ok(json!([
                {"service": "engine", "state": "running", "detail": "Molecule AAA engine (Rust) is running.", "lastCheckedAt": now_str()},
                {"service": "database", "state": "running", "detail": "SQLite database is reachable.", "lastCheckedAt": now_str()},
                {"service": "secret-store", "state": engine.secret_store.as_str(), "detail": engine.secret_store_detail, "lastCheckedAt": now_str()},
                {"service": "tacacs-server", "state": "not-implemented", "detail": "TACACS+ protocol server is not implemented in this phase; configuration and client registry only.", "lastCheckedAt": now_str()},
                {"service": "radius-server", "state": "not-implemented", "detail": "RADIUS protocol server is not implemented in this phase; configuration and client registry only.", "lastCheckedAt": now_str()},
                {"service": "itsm-outbox", "state": "running", "detail": outbox_detail, "lastCheckedAt": now_str()},
                {"service": "event-dispatcher", "state": dispatcher["state"], "detail": dispatcher["detail"], "lastCheckedAt": now_str()},
                {"service": "kafka-producer", "state": kafka["state"], "detail": kafka["detail"], "lastCheckedAt": now_str()},
                {"service": "search-index", "state": search["state"], "detail": search["detail"], "lastCheckedAt": now_str()},
                {"service": "search-elasticsearch", "state": es_search["state"], "detail": es_search["detail"], "lastCheckedAt": now_str()},
                {"service": "workflow-engine", "state": workflow["state"], "detail": workflow["detail"], "lastCheckedAt": now_str()},
                {"service": "relay-worker", "state": relay["state"], "detail": relay["detail"], "lastCheckedAt": now_str()},
                crate::vault::health_entry(engine),
            ]))
        }

        // ----- auth -----
        "auth.setupFirstAdmin" => setup_first_admin(engine, params),
        "auth.login" => login(engine, params),
        "auth.mfaChallenge" => mfa_challenge(engine, params),
        "auth.logout" => {
            let ctx = engine.require_session(params, method, None)?;
            let token = p_str(params, "sessionId")?;
            // The session being logged out is the caller's own: its id
            // is the session id, and the event names the caller.
            let session_id = ctx.id.clone();
            let changed = in_tx(engine, |engine| {
                let changed = engine
                    .conn
                    .execute(
                        "UPDATE sessions SET state = 'revoked' WHERE token_hash = ?1",
                        params![crypto::token_hash(token)],
                    )
                    .map_err(ApiError::from)?;
                if changed > 0 {
                    emit_session_revoked(engine, &ctx, &ctx.username, &session_id)?;
                }
                Ok(changed)
            })?;
            let _ = changed;
            let _ = engine.audit(&ctx.username, "auth.logout", &ctx.username, "success", "");
            Ok(Value::Null)
        }
        "auth.changePassword" => change_password(engine, params),
        "auth.setupMfa" => setup_mfa(engine, params),
        "auth.verifyMfaSetup" => verify_mfa_setup(engine, params),
        "auth.regenerateRecoveryCodes" => regenerate_recovery_codes(engine, params),
        "auth.me" => auth_me(engine, params),
        "auth.adminResetPassword" => admin_reset_password(engine, params),
        "auth.adminResetMfa" => admin_reset_mfa(engine, params),

        // ----- users -----
        "users.list" => {
            let _ = engine.require_any(params, method, &["user:admin", "aaa.intent:read"])?;
            Ok(Value::Array(
                engine.user_summaries().map_err(ApiError::from)?,
            ))
        }
        "users.create" => users_create(engine, params),
        "users.update" => users_update(engine, params),
        "users.delete" => users_delete(engine, params),
        "users.suspend" => users_set_status(engine, params, "suspended"),
        "users.reactivate" => users_set_status(engine, params, "active"),
        "users.revokeSessions" => {
            let ctx = engine.require_session(params, method, Some("user:admin"))?;
            let username = p_str(params, "username")?.to_string();
            let revoked = active_session_ids(engine, &username, None)?;
            in_tx(engine, |engine| {
                engine
                    .revoke_sessions_for_user(&username, None)
                    .map_err(ApiError::from)?;
                for sid in &revoked {
                    emit_session_revoked(engine, &ctx, &username, sid)?;
                }
                Ok(())
            })?;
            let _ = engine.audit(
                &ctx.username,
                "users.revokeSessions",
                &username,
                "success",
                "",
            );
            Ok(json!({"revoked": true}))
        }

        // ----- roles -----
        "roles.list" => {
            let _ = engine.require_any(params, method, &["role:admin", "aaa.intent:read"])?;
            Ok(Value::Array(list_roles(engine)?))
        }
        "roles.create" => roles_create(engine, params),
        "roles.update" => roles_update(engine, params),
        "roles.delete" => roles_delete(engine, params),

        // ----- sessions -----
        "sessions.list" => {
            let _ = engine.require_any(params, method, &["session:revoke", "user:admin"])?;
            Ok(Value::Array(list_sessions(engine)?))
        }
        "sessions.revoke" => sessions_revoke(engine, params),
        "sessions.revokeAll" => sessions_revoke_all(engine, params),

        // ----- audit -----
        "audit.list" => {
            let _ = engine.require_session(params, method, Some("audit:read"))?;
            Ok(Value::Array(list_audit(engine, params)?))
        }
        "audit.verifyChain" => {
            let _ctx = engine.require_session(params, method, Some("audit:read"))?;
            let (valid, checked, first_bad) =
                engine.verify_audit_chain().map_err(ApiError::from)?;
            // D-OBS-2: verification must not write an audit row for
            // itself — it would mutate the log it verifies (and grow
            // `checked` by one on every call).
            let detail = if valid {
                format!("Hash chain verified over {checked} record(s); no breaks found.")
            } else {
                format!(
                    "Hash chain broken after {checked} verified record(s){}.",
                    first_bad.as_deref().map(|id| format!("; first bad record {id}")).unwrap_or_default()
                )
            };
            Ok(json!({"valid": valid, "checked": checked, "brokenAt": first_bad, "firstBadId": first_bad, "detail": detail}))
        }

        // ----- policies -----
        "policies.getAuth" => {
            let _ = engine.require_any(params, method, &["policy:admin", "aaa.intent:read"])?;
            let policy = engine.get_auth_policy().map_err(ApiError::from)?;
            serde_json::to_value(policy).map_err(ApiError::from)
        }
        "policies.setAuth" => policies_set_auth(engine, params),

        // ----- AAA policies -----
        "aaa.policies.list" => {
            let _ = engine.require_session(params, method, Some("aaa.intent:read"))?;
            Ok(Value::Array(list_aaa_policies(engine)?))
        }
        "aaa.policies.create" => aaa_policy_create(engine, params),
        "aaa.policies.update" => aaa_policy_update(engine, params),

        // ----- approvals -----
        "aaa.approvals.list" => {
            let _ = engine.require_session(params, method, Some("aaa.intent:read"))?;
            Ok(Value::Array(list_approvals(engine)?))
        }
        "aaa.approvals.request" => approvals_request(engine, params),
        "aaa.approvals.approve" => approvals_decide(engine, params, "approved"),
        "aaa.approvals.reject" => approvals_decide(engine, params, "rejected"),

        // ----- TACACS+ / RADIUS -----
        "aaa.tacacs.getConfig" => service_get_config(engine, params, "tacacs"),
        "aaa.tacacs.setConfig" => service_set_config(engine, params, "tacacs"),
        "aaa.tacacs.listClients" => service_list_clients(engine, params, "tacacs"),
        "aaa.tacacs.addClient" => service_add_client(engine, params, "tacacs"),
        "aaa.tacacs.updateClient" => service_update_client(engine, params, "tacacs"),
        "aaa.tacacs.disableClient" => service_disable_client(engine, params, "tacacs"),
        "aaa.tacacs.rotateClientSecret" => service_rotate_client_secret(engine, params, "tacacs"),
        "aaa.tacacs.listAccounting" => service_list_accounting(engine, params, "tacacs"),
        "aaa.radius.getConfig" => service_get_config(engine, params, "radius"),
        "aaa.radius.setConfig" => service_set_config(engine, params, "radius"),
        "aaa.radius.listClients" => service_list_clients(engine, params, "radius"),
        "aaa.radius.addClient" => service_add_client(engine, params, "radius"),
        "aaa.radius.updateClient" => service_update_client(engine, params, "radius"),
        "aaa.radius.disableClient" => service_disable_client(engine, params, "radius"),
        "aaa.radius.rotateClientSecret" => service_rotate_client_secret(engine, params, "radius"),
        "aaa.radius.listAccounting" => service_list_accounting(engine, params, "radius"),

        // ----- server groups -----
        "aaa.groups.list" => {
            let _ = engine.require_any(params, method, &["service:admin", "aaa.intent:read"])?;
            Ok(Value::Array(list_groups(engine, params)?))
        }
        "aaa.groups.create" => groups_create(engine, params),
        "aaa.groups.update" => groups_update(engine, params),
        "aaa.groups.delete" => groups_delete(engine, params),

        // ----- accounting / decisions / security events -----
        "aaa.accounting.list" => {
            let _ = engine.require_any(params, method, &["audit:read", "aaa.intent:read"])?;
            Ok(Value::Array(list_accounting(engine, params)?))
        }
        "aaa.accessDecisions.list" => {
            let _ = engine.require_any(params, method, &["audit:read", "aaa.intent:read"])?;
            Ok(Value::Array(list_access_decisions(engine)?))
        }
        "aaa.securityEvents.list" => {
            let _ = engine.require_any(params, method, &["audit:read", "aaa.intent:read"])?;
            Ok(Value::Array(list_security_events(engine)?))
        }
        "aaa.securityEvents.acknowledge" => acknowledge_security_event(engine, params),

        // ----- secrets (metadata only, except creation/rotation return) -----
        "aaa.secrets.list" => {
            let _ = engine.require_session(params, method, Some("secret:reference:read"))?;
            Ok(Value::Array(list_secrets(engine)?))
        }
        "aaa.secrets.create" => secrets_create(engine, params),
        "aaa.secrets.rotate" => secrets_rotate(engine, params),
        "aaa.secrets.delete" => secrets_delete(engine, params),

        // ----- settings -----
        "settings.get" => {
            let _ = engine.require_session(params, method, None)?;
            settings_get(engine, params)
        }
        "settings.set" => {
            let ctx = engine.require_session(params, method, Some("policy:admin"))?;
            let key = p_str(params, "key")?.to_string();
            if key == "auth_policy" || key == "instance_id" {
                return Err(ApiError::validation(format!(
                    "Setting '{key}' cannot be changed via settings.set"
                )));
            }
            let value = params
                .get("value")
                .cloned()
                .unwrap_or(Value::Null)
                .to_string();
            in_tx(engine, |engine| {
                Engine::set_setting(&engine.conn, &key, &value).map_err(ApiError::from)?;
                // The value is never emitted: settings may hold
                // sensitive configuration.
                emit_aaa(
                    engine,
                    "molecule.security.settings_changed",
                    "settings",
                    &key,
                    &ctx,
                    json!({"name": key}),
                )?;
                Ok(())
            })?;
            let _ = engine.audit(&ctx.username, "settings.set", &key, "success", "");
            Ok(
                json!({"key": key, "value": serde_json::from_str::<Value>(&value).unwrap_or(Value::Null)}),
            )
        }

        // ----- ITSM Step 2: native incident management -----
        // (rust/src/itsm.rs — domain types, state machine, custom-field
        // engine, transactional outbox. apiVersion stays "1".)
        "itsm.incident.list" => crate::itsm::list_incidents(engine, params),
        "itsm.incident.get" => crate::itsm::get_incident(engine, params),
        "itsm.incident.create" => crate::itsm::create_incident(engine, params),
        "itsm.incident.update" => crate::itsm::update_incident(engine, params),
        "itsm.incident.transition" => crate::itsm::transition_incident(engine, params),
        "itsm.incident.assign" => crate::itsm::assign_incident(engine, params),
        "itsm.incident.escalate" => crate::itsm::escalate_incident(engine, params),
        "itsm.incident.resolve" => crate::itsm::resolve_incident(engine, params),
        "itsm.incident.close" => crate::itsm::close_incident(engine, params),
        "itsm.incident.reopen" => crate::itsm::reopen_incident(engine, params),
        "itsm.incident.cancel" => crate::itsm::cancel_incident(engine, params),
        "itsm.incident.declareMajor" => crate::itsm::declare_major_incident(engine, params),
        "itsm.incident.clearMajor" => crate::itsm::clear_major_incident(engine, params),
        "itsm.incident.addComment" => crate::itsm::add_comment(engine, params, false),
        "itsm.incident.addWorkNote" => crate::itsm::add_comment(engine, params, true),
        "itsm.incident.addWatcher" => crate::itsm::add_watcher(engine, params),
        "itsm.incident.removeWatcher" => crate::itsm::remove_watcher(engine, params),
        "itsm.incident.addAttachment" => crate::itsm::add_attachment(engine, params),
        "itsm.incident.listActivities" => crate::itsm::list_activities(engine, params),
        "itsm.incident.listAttachments" => crate::itsm::list_attachments(engine, params),
        "itsm.incident.addLink" => crate::itsm::add_link(engine, params),
        "itsm.incident.removeLink" => crate::itsm::remove_link(engine, params),
        "itsm.incident.setCustomFieldValue" => crate::itsm::set_custom_field_value(engine, params),
        "itsm.incident.delete" => crate::itsm::delete_incident(engine, params),
        "itsm.customField.listDefinitions" => crate::itsm::list_custom_field_defs(engine, params),
        "itsm.customField.createDefinition" => crate::itsm::create_custom_field_def(engine, params),
        "itsm.customField.updateDefinition" => crate::itsm::update_custom_field_def(engine, params),
        "itsm.customField.deprecateDefinition" => {
            crate::itsm::deprecate_custom_field_def(engine, params)
        }
        "itsm.customField.migrateValues" => {
            crate::itsm::migrate_custom_field_values(engine, params)
        }
        "itsm.outbox.status" => crate::events::outbox_status(engine, params),
        "itsm.outbox.list" => crate::events::outbox_list(engine, params),
        "itsm.outbox.dispatch" => crate::events::outbox_dispatch(engine, params),
        "itsm.outbox.retry" => crate::events::outbox_retry(engine, params),
        "itsm.outbox.discard" => crate::events::outbox_discard(engine, params),
        "itsm.outbox.replay" => crate::events::outbox_replay(engine, params),
        "events.list" => crate::events::list_events(engine, params),
        "events.get" => crate::events::get_event(engine, params),
        "events.schema.list" => crate::events::list_schemas(engine, params),
        "events.schema.get" => crate::events::get_schema(engine, params),
        "events.dlq.list" => crate::events::dlq_list(engine, params),
        "events.rules.list" => crate::events::list_rules(engine, params),
        "events.rules.get" => crate::events::get_rule(engine, params),
        "events.rules.create" => crate::events::create_rule(engine, params),
        "events.rules.update" => crate::events::update_rule(engine, params),
        "events.rules.enable" => crate::events::enable_rule(engine, params),
        "events.rules.disable" => crate::events::disable_rule(engine, params),
        "events.rules.test" => crate::events::test_rule(engine, params),
        "events.kafka.status" => crate::events::kafka_status(engine, params),
        "events.kafka.configure" => crate::events::kafka_configure(engine, params),

        // ----- ITSM Step 14: workflow foundation (rust/src/workflow.rs) -----
        // Engine only — no UI work here; the renderer bridge gains
        // these methods in the Step 15 UI pass. start/signal/cancel/
        // describe run through the synchronous WorkflowEngine trait;
        // the definition/instance admin methods are free functions.
        "workflow.definition.create" => crate::workflow::create_definition(engine, params),
        "workflow.definition.update" => crate::workflow::update_definition(engine, params),
        "workflow.definition.list" => crate::workflow::list_definitions(engine, params),
        "workflow.definition.get" => crate::workflow::get_definition(engine, params),
        "workflow.definition.enable" => crate::workflow::enable_definition(engine, params),
        "workflow.definition.disable" => crate::workflow::disable_definition(engine, params),
        // Automation Studio Phase 1 (issue #26): Rust-owned catalogue.
        "workflow.catalog.get" => crate::workflow::get_catalog(engine, params),
        "workflow.start" => crate::workflow::WorkflowService::new(engine).start(params),
        "workflow.signal" => crate::workflow::WorkflowService::new(engine).signal(params),
        "workflow.cancel" => crate::workflow::WorkflowService::new(engine).cancel(params),

        // ----- ITSM Step 16: local Relay (migration v18) -----
        // Permissions are enforced inside each relay.rs method
        // (relay:read / relay:manage / relay:submit /
        // relay:hostkey_trust / relay:evidence_read per the v18
        // grants); the dispatch arms only route.
        "relay.health" => crate::relay::rpc_health(engine, params),
        "relay.worker.start" => crate::relay::rpc_worker_start(engine, params),
        "relay.job.submit" => crate::relay::rpc_job_submit(engine, params),
        "relay.job.get" => crate::relay::rpc_job_get(engine, params),
        "relay.job.list" => crate::relay::rpc_job_list(engine, params),
        "relay.job.cancel" => crate::relay::rpc_job_cancel(engine, params),
        "relay.group.create" => crate::relay::rpc_group_create(engine, params),
        "relay.group.list" => crate::relay::rpc_group_list(engine, params),
        "relay.group.get" => crate::relay::rpc_group_get(engine, params),
        "relay.group.addMember" => crate::relay::rpc_group_add_member(engine, params),
        "relay.group.removeMember" => crate::relay::rpc_group_remove_member(engine, params),
        "relay.group.suspend" => crate::relay::rpc_group_suspend(engine, params),
        "relay.group.revoke" => crate::relay::rpc_group_revoke(engine, params),
        "relay.node.register" => crate::relay::rpc_node_register(engine, params),
        "relay.node.list" => crate::relay::rpc_node_list(engine, params),
        "relay.node.get" => crate::relay::rpc_node_get(engine, params),
        "relay.node.suspend" => crate::relay::rpc_node_suspend(engine, params),
        "relay.node.revoke" => crate::relay::rpc_node_revoke(engine, params),
        "relay.hostkey.trust" => crate::relay::rpc_hostkey_trust(engine, params),
        "relay.hostkey.list" => crate::relay::rpc_hostkey_list(engine, params),
        "relay.hostkey.rotate" => crate::relay::rpc_hostkey_rotate(engine, params),
        "relay.hostkey.revoke" => crate::relay::rpc_hostkey_revoke(engine, params),
        "relay.evidence.list" => crate::relay::rpc_evidence_list(engine, params),
        "relay.evidence.get" => crate::relay::rpc_evidence_get(engine, params),
        "relay.evidence.getChunk" => crate::relay::rpc_evidence_get_chunk(engine, params),
        "relay.evidence.delete" => crate::relay::rpc_evidence_delete(engine, params),
        "relay.endpoint.create" => crate::relay::rpc_endpoint_create(engine, params),
        "relay.endpoint.list" => crate::relay::rpc_endpoint_list(engine, params),
        "relay.endpoint.get" => crate::relay::rpc_endpoint_get(engine, params),
        "relay.endpoint.update" => crate::relay::rpc_endpoint_update(engine, params),
        "relay.endpoint.retire" => crate::relay::rpc_endpoint_retire(engine, params),
        "relay.device.setPlatformFacts" => {
            crate::relay::rpc_device_set_platform_facts(engine, params)
        }
        "relay.device.getPlatformFacts" => {
            crate::relay::rpc_device_get_platform_facts(engine, params)
        }
        "relay.device.setCredential" => crate::relay::rpc_device_set_credential(engine, params),
        "relay.device.listCredentials" => crate::relay::rpc_device_list_credentials(engine, params),
        "relay.device.revokeCredential" => {
            crate::relay::rpc_device_revoke_credential(engine, params)
        }
        "relay.device.rotateCredential" => {
            crate::relay::rpc_device_rotate_credential(engine, params)
        }
        "relay.device.compareBaseline" => crate::relay::rpc_device_compare_baseline(engine, params),
        "relay.platform.listCapabilities" => {
            crate::relay::rpc_platform_list_capabilities(engine, params)
        }
        "relay.platform.setCapability" => crate::relay::rpc_platform_set_capability(engine, params),

        // ----- ITSM Step 17: pre/post check packs + TextFSM templates (migration v19) -----
        // Permissions are enforced inside each checks.rs method
        // (checks:read / checks:manage / checks:publish per the §10
        // grants); the dispatch arms only route. The session is
        // required here so every checks method has an actor.
        "checks.pack.create"
        | "checks.pack.get"
        | "checks.pack.list"
        | "checks.pack.update"
        | "checks.pack.publish"
        | "checks.pack.retire"
        | "checks.pack.test"
        | "checks.precheck.run"
        | "checks.verify.run"
        | "checks.rollback.execute"
        | "checks.rollback.get"
        | "checks.run.get"
        | "checks.run.list"
        | "textfsm.template.create"
        | "textfsm.template.get"
        | "textfsm.template.list"
        | "textfsm.template.update"
        | "textfsm.template.publish"
        | "textfsm.template.retire"
        | "textfsm.template.validate"
        | "textfsm.template.testParse"
        | "textfsm.coverage" => {
            let ctx = engine.require_session(params, method, None)?;
            crate::checks::dispatch(engine, &ctx, method, params)?
                .ok_or_else(|| ApiError::unknown(format!("unknown method {method}")))
        }
        "workflow.describe" => crate::workflow::WorkflowService::new(engine).describe(params),
        "workflow.getInstance" => crate::workflow::get_instance(engine, params),
        "workflow.listInstances" => crate::workflow::list_instances(engine, params),
        "workflow.advance" => crate::workflow::advance(engine, params),
        "workflow.processTimers" => crate::workflow::process_timers(engine, params),
        "workflow.checkStep" => crate::workflow::check_step(engine, params),
        // Automation Studio Phase 2 W6 (OD-11/OD-16/OD-17/OD-18):
        // maintenance tick (per-launch token, `system:maintenance`)
        // or Admin on-demand (`workflow:recover`). Auth is enforced
        // inside `workflow::recover` — the tick path is verified
        // before any permission check.
        "workflow.recover" => crate::workflow::recover(engine, params),

        // Automation Studio Phase 2 W7: reconciliation of
        // `uncertain` nodes (G2-OD-2/G2-OD-5), resuming a stranded
        // post-terminal compensation phase (OD-12), releasing a
        // Relay concurrency slot held by an `uncertain` job
        // (G2-OD-4), and abandoning a stalled compensation run.
        // Auth (`workflow:manage`) is enforced inside each handler.
        "workflow.reconcile" => crate::workflow::reconcile(engine, params),
        "workflow.resume_compensation" => crate::workflow::resume_compensation(engine, params),
        "workflow.releaseRelaySlot" => crate::workflow::release_relay_slot(engine, params),
        "workflow.abandon_compensation" => crate::workflow::abandon_compensation(engine, params),

        // Self-update #35: staged self-update with exclusive
        // engine handover and rollback. Auth (Admin `update:admin`
        // or the per-launch maintenance token) is enforced inside
        // each handler — like `workflow.recover`.
        "update.check" => crate::update::check(engine, params),
        "update.prepare" => crate::update::prepare(engine, params),
        "update.status" => crate::update::status(engine, params),
        "update.set_stage" => crate::update::set_stage(engine, params),
        "update.begin_maintenance" => crate::update::begin_maintenance(engine, params),
        "update.handover" => crate::update::handover(engine, params),
        "update.health" => crate::update::health(engine, params),
        "update.rollback_decision" => crate::update::rollback_decision_rpc(engine, params),
        "update.record_outcome" => crate::update::record_outcome(engine, params),
        "update.reconstruct" => crate::update::reconstruct(engine, params),

        // ----- ITSM Step 6: global search (SQLite FTS5) -----
        "search.query" => crate::search::search_query(engine, params),
        "search.status" => crate::search::search_status(engine, params),
        "search.reindex" => crate::search::search_reindex(engine, params),
        "search.reconcile" => crate::search::search_reconcile(engine, params),
        "search.mappings.list" => crate::search::search_mappings_list(engine, params),
        "search.mappings.update" => crate::search::search_mappings_update(engine, params),

        // ----- ITSM Step 11: Elasticsearch provider -----
        "search.elasticsearch.configure" => {
            crate::elasticsearch::elasticsearch_configure(engine, params)
        }
        "search.elasticsearch.getConfig" => {
            crate::elasticsearch::elasticsearch_get_config(engine, params)
        }
        "search.elasticsearch.disable" => {
            crate::elasticsearch::elasticsearch_disable(engine, params)
        }
        "search.elasticsearch.probe" => crate::elasticsearch::elasticsearch_probe(engine, params),
        "search.elasticsearch.rebuild" => {
            crate::elasticsearch::elasticsearch_rebuild(engine, params)
        }
        "search.elasticsearch.reconcile" => {
            crate::elasticsearch::elasticsearch_reconcile(engine, params)
        }
        // ----- ITSM Step 7: adapter framework -----
        "integration.adapters.list" => crate::itsm_step7::adapters_list(engine, params),
        "integration.adapter.profile" => crate::itsm_step8::adapter_profile(engine, params),
        "integration.adapter.defaultMapping" => {
            crate::itsm_step8::adapter_default_mapping(engine, params)
        }
        "integration.instance.create" => crate::itsm_step7::instance_create(engine, params),
        "integration.instance.list" => crate::itsm_step7::instance_list(engine, params),
        "integration.instance.get" => crate::itsm_step7::instance_get(engine, params),
        "integration.instance.update" => crate::itsm_step7::instance_update(engine, params),
        "integration.instance.delete" => crate::itsm_step7::instance_delete(engine, params),
        "integration.instance.testConnection" => {
            crate::itsm_step7::instance_test_connection(engine, params)
        }
        "integration.capabilities.list" => crate::itsm_step7::capabilities_list(engine, params),
        "integration.capabilities.discover" => {
            crate::itsm_step7::capabilities_discover(engine, params)
        }
        "integration.mapping.create" => crate::itsm_step7::mapping_create(engine, params),
        "integration.mapping.list" => crate::itsm_step7::mapping_list(engine, params),
        "integration.mapping.get" => crate::itsm_step7::mapping_get(engine, params),
        "integration.mapping.activate" => crate::itsm_step7::mapping_activate(engine, params),
        "integration.mapping.validate" => crate::itsm_step7::mapping_validate(engine, params),
        "integration.sync.run" => crate::itsm_step7::sync_run(engine, params),
        "integration.sync.listRuns" => crate::itsm_step7::sync_list_runs(engine, params),
        "integration.sync.getRun" => crate::itsm_step7::sync_get_run(engine, params),
        "integration.review.list" => crate::itsm_step7::review_list(engine, params),
        "integration.review.resolve" => crate::itsm_step7::review_resolve(engine, params),
        "integration.correlation.list" => crate::itsm_step7::correlation_list(engine, params),
        "integration.correlation.link" => crate::itsm_step7::correlation_link(engine, params),
        "integration.snapshot.get" => crate::itsm_step7::snapshot_get(engine, params),
        "integration.generic.importOpenApi" => {
            crate::itsm_step7::generic_import_openapi(engine, params)
        }
        "integration.generic.listDefinitions" => {
            crate::itsm_step7::generic_list_definitions(engine, params)
        }
        "integration.generic.getDefinition" => {
            crate::itsm_step7::generic_get_definition(engine, params)
        }
        "integration.generic.testConnection" => {
            crate::itsm_step7::generic_test_connection(engine, params)
        }
        "integration.generic.dryRun" => crate::itsm_step7::generic_dry_run(engine, params),
        "integration.health.list" => crate::itsm_step7::health_list(engine, params),
        // ----- ITSM Step 9: intelligence foundation -----
        "intel.status" => crate::itsm_step9::status(engine, params),
        "intel.provider.list" => crate::itsm_step9::provider_list(engine, params),
        "intel.provider.health" => crate::itsm_step9::provider_health(engine, params),
        "intel.features.extract" => crate::itsm_step9::features_extract(engine, params),
        "intel.decision.request" => crate::itsm_step9::decision_request(engine, params),
        "intel.decision.list" => crate::itsm_step9::decision_list(engine, params),
        "intel.decision.get" => crate::itsm_step9::decision_get(engine, params),
        "intel.feedback.record" => crate::itsm_step9::feedback_record(engine, params),
        "intel.feedback.list" => crate::itsm_step9::feedback_list(engine, params),
        "intel.model.list" => crate::itsm_step9::model_list(engine, params),
        "intel.model.get" => crate::itsm_step9::model_get(engine, params),
        "intel.model.register" => crate::itsm_step9::model_register(engine, params),
        "intel.model.approve" => crate::itsm_step9::model_approve(engine, params),
        "intel.model.activate" => crate::itsm_step9::model_activate(engine, params),
        "intel.model.deprecate" => crate::itsm_step9::model_deprecate(engine, params),
        "intel.model.quarantine" => crate::itsm_step9::model_quarantine(engine, params),
        "intel.model.rollback" => crate::itsm_step9::model_rollback(engine, params),
        "intel.dataset.create" => crate::itsm_step9::dataset_create(engine, params),
        "intel.dataset.list" => crate::itsm_step9::dataset_list(engine, params),
        "intel.dataset.get" => crate::itsm_step9::dataset_get(engine, params),
        "intel.dataset.addRow" => crate::itsm_step9::dataset_add_row(engine, params),
        "intel.dataset.quarantine" => crate::itsm_step9::dataset_quarantine(engine, params),
        "intel.dataset.unquarantine" => crate::itsm_step9::dataset_unquarantine(engine, params),
        "intel.evaluation.run" => crate::itsm_step9::evaluation_run(engine, params),
        "intel.evaluation.list" => crate::itsm_step9::evaluation_list(engine, params),
        "intel.evaluation.get" => crate::itsm_step9::evaluation_get(engine, params),
        // ----- ITSM Step 10: Laya prototype (evaluation-only) -----
        "intel.prototype.status" => crate::itsm_step10::prototype_status(engine, params),
        "intel.prototype.checkpoint.register" => {
            crate::itsm_step10::checkpoint_register(engine, params)
        }
        "intel.prototype.checkpoint.list" => crate::itsm_step10::checkpoint_list(engine, params),
        "intel.prototype.checkpoint.get" => crate::itsm_step10::checkpoint_get(engine, params),
        "intel.prototype.run" => crate::itsm_step10::prototype_run(engine, params),
        "intel.prototype.run.list" => crate::itsm_step10::prototype_run_list(engine, params),
        "intel.prototype.run.get" => crate::itsm_step10::prototype_run_get(engine, params),
        "intel.usecase.thresholds.get" => {
            crate::itsm_step12::usecase_thresholds_get(engine, params)
        }
        "intel.usecase.thresholds.set" => {
            crate::itsm_step12::usecase_thresholds_set(engine, params)
        }
        "intel.feedback.summary" => crate::itsm_step12::feedback_summary(engine, params),
        "intel.compare.run" => crate::itsm_step12::compare_run(engine, params),
        "intel.compare.list" => crate::itsm_step12::compare_list(engine, params),
        "intel.compare.get" => crate::itsm_step12::compare_get(engine, params),
        "intel.calibration.fit" => crate::itsm_step12::calibration_fit(engine, params),
        "intel.calibration.list" => crate::itsm_step12::calibration_list(engine, params),
        "intel.calibration.get" => crate::itsm_step12::calibration_get(engine, params),
        "intel.changerisk.gate" => crate::itsm_step12::changerisk_gate(engine, params),
        "intel.changerisk.gate.list" => crate::itsm_step12::changerisk_gate_list(engine, params),
        "intel.changerisk.gate.get" => crate::itsm_step12::changerisk_gate_get(engine, params),

        // ----- ITSM Step 3: change management -----
        // (rust/src/itsm.rs — change domain, approval service, execution
        // gate, conflict detection. apiVersion stays "1".)
        "itsm.change.list" => crate::itsm::list_changes(engine, params),
        "itsm.change.get" => crate::itsm::get_change(engine, params),
        "itsm.change.create" => crate::itsm::create_change(engine, params),
        "itsm.change.createFromIncident" => {
            crate::itsm::create_change_from_incident(engine, params)
        }
        "itsm.change.update" => crate::itsm::update_change(engine, params),
        "itsm.change.transition" => crate::itsm::transition_change(engine, params),
        "itsm.change.requestApproval" => crate::itsm::request_approval(engine, params),
        "itsm.change.decideApproval" => crate::itsm::decide_approval(engine, params),
        "itsm.change.revokeApproval" => crate::itsm::revoke_approval(engine, params),
        "itsm.change.schedule" => crate::itsm::schedule_change(engine, params),
        "itsm.change.checkConflicts" => crate::itsm::check_conflicts(engine, params),
        "itsm.change.startPrecheck" => crate::itsm::start_precheck(engine, params),
        "itsm.change.completePrecheck" => crate::itsm::complete_precheck(engine, params),
        "itsm.change.recordBackup" => crate::itsm::record_backup(engine, params),
        "itsm.change.dryRun" => crate::itsm::dry_run_change(engine, params),
        "itsm.change.execute" => crate::itsm::execute_change(engine, params),
        "itsm.change.recordExecution" => crate::itsm::record_execution(engine, params),
        "itsm.change.rollback" => crate::itsm::rollback_change(engine, params),
        "itsm.change.verify" => crate::itsm::verify_change(engine, params),
        "itsm.change.close" => crate::itsm::close_change(engine, params),
        "itsm.change.cancel" => crate::itsm::cancel_change(engine, params),
        "itsm.change.addComment" => crate::itsm::add_change_comment(engine, params, false),
        "itsm.change.addWorkNote" => crate::itsm::add_change_comment(engine, params, true),
        "itsm.change.addLink" => crate::itsm::add_change_link(engine, params),
        "itsm.change.removeLink" => crate::itsm::remove_change_link(engine, params),
        "itsm.change.addAttachment" => crate::itsm::add_change_attachment(engine, params),
        "itsm.change.listAttachments" => crate::itsm::list_change_attachments(engine, params),
        "itsm.change.setCustomFieldValue" => {
            crate::itsm::set_change_custom_field_value(engine, params)
        }
        "itsm.change.listActivities" => crate::itsm::list_change_activities(engine, params),
        "itsm.change.listCalendar" => crate::itsm::list_change_calendar(engine, params),
        "itsm.change.addCalendarEntry" => crate::itsm::add_calendar_entry(engine, params),
        "itsm.change.createTemplate" => crate::itsm::create_change_template(engine, params),
        "itsm.change.listTemplates" => crate::itsm::list_change_templates(engine, params),
        "itsm.change.getTemplate" => crate::itsm::get_change_template(engine, params),
        "itsm.change.deactivateTemplate" => crate::itsm::deactivate_change_template(engine, params),
        "itsm.change.delete" => crate::itsm::delete_change(engine, params),

        // ----- ITSM Step 4: problems, requests, CMDB, catalog, SLA,
        // knowledge (rust/src/itsm_step4.rs; apiVersion stays "1") -----
        "itsm.approval.list" => crate::itsm_step4::list_approvals(engine, params),
        "itsm.approval.get" => crate::itsm_step4::get_approval(engine, params),
        "itsm.approval.decide" => crate::itsm_step4::decide_approval(engine, params),
        "itsm.approval.revoke" => crate::itsm_step4::revoke_approval(engine, params),
        "itsm.problem.list" => crate::itsm_step4::list_problems(engine, params),
        "itsm.problem.get" => crate::itsm_step4::get_problem(engine, params),
        "itsm.problem.create" => crate::itsm_step4::create_problem(engine, params),
        "itsm.problem.createFromIncidents" => {
            crate::itsm_step4::create_problem_from_incidents(engine, params)
        }
        "itsm.problem.update" => crate::itsm_step4::update_problem(engine, params),
        "itsm.problem.transition" => crate::itsm_step4::transition_problem(engine, params),
        "itsm.problem.resolve" => crate::itsm_step4::resolve_problem(engine, params),
        "itsm.problem.close" => crate::itsm_step4::close_problem(engine, params),
        "itsm.problem.reopen" => crate::itsm_step4::reopen_problem(engine, params),
        "itsm.problem.cancel" => crate::itsm_step4::cancel_problem(engine, params),
        "itsm.problem.assign" => crate::itsm_step4::assign_problem(engine, params),
        "itsm.problem.recordRootCause" => crate::itsm_step4::record_root_cause(engine, params),
        "itsm.problem.markKnownError" => crate::itsm_step4::mark_known_error(engine, params),
        "itsm.problem.addWorkaround" => crate::itsm_step4::add_workaround(engine, params),
        "itsm.problem.linkIncident" => crate::itsm_step4::link_problem_incident(engine, params),
        "itsm.problem.unlinkIncident" => crate::itsm_step4::unlink_problem_incident(engine, params),
        "itsm.problem.recurrence" => crate::itsm_step4::problem_recurrence(engine, params),
        "itsm.problem.addActionItem" => crate::itsm_step4::add_problem_action_item(engine, params),
        "itsm.problem.updateActionItem" => {
            crate::itsm_step4::update_problem_action_item(engine, params)
        }
        "itsm.problem.addEvidence" => crate::itsm_step4::add_problem_evidence(engine, params),
        "itsm.problem.linkChange" => crate::itsm_step4::link_problem_change(engine, params),
        "itsm.problem.addComment" => crate::itsm_step4::add_problem_comment(engine, params),
        "itsm.problem.listActivities" => crate::itsm_step4::list_problem_activities(engine, params),
        "itsm.problem.delete" => crate::itsm_step4::delete_problem(engine, params),
        "itsm.problem.createKnowledgeDraft" => {
            crate::itsm_step4::create_knowledge_draft_from_problem(engine, params)
        }
        "itsm.request.list" => crate::itsm_step4::list_requests(engine, params),
        "itsm.request.get" => crate::itsm_step4::get_request(engine, params),
        "itsm.request.create" => crate::itsm_step4::create_request(engine, params),
        "itsm.request.transition" => crate::itsm_step4::transition_request(engine, params),
        "itsm.request.triage" => crate::itsm_step4::triage_request(engine, params),
        "itsm.request.requestApproval" => crate::itsm_step4::request_approval(engine, params),
        "itsm.request.decideApproval" => crate::itsm_step4::decide_request_approval(engine, params),
        "itsm.request.startFulfilment" => crate::itsm_step4::start_fulfilment(engine, params),
        "itsm.request.updateTask" => crate::itsm_step4::update_request_task(engine, params),
        "itsm.request.fulfil" => crate::itsm_step4::fulfil_request(engine, params),
        "itsm.request.close" => crate::itsm_step4::close_request(engine, params),
        "itsm.request.reopen" => crate::itsm_step4::reopen_request(engine, params),
        "itsm.request.cancel" => crate::itsm_step4::cancel_request(engine, params),
        "itsm.request.addComment" => crate::itsm_step4::add_request_comment(engine, params),
        "itsm.request.addAttachment" => crate::itsm_step4::add_request_attachment(engine, params),
        "itsm.request.listAttachments" => {
            crate::itsm_step4::list_request_attachments(engine, params)
        }
        "itsm.request.listActivities" => crate::itsm_step4::list_request_activities(engine, params),
        "itsm.request.delete" => crate::itsm_step4::delete_request(engine, params),
        "itsm.request.createChange" => {
            crate::itsm_step4::create_change_from_request(engine, params)
        }
        "itsm.catalog.list" => crate::itsm_step4::list_catalog(engine, params),
        "itsm.catalog.get" => crate::itsm_step4::get_catalog_item(engine, params),
        "itsm.catalog.listCategories" => crate::itsm_step4::list_catalog_categories(engine, params),
        "itsm.catalog.create" => crate::itsm_step4::create_catalog_item(engine, params),
        "itsm.catalog.update" => crate::itsm_step4::update_catalog_item(engine, params),
        "itsm.catalog.deactivate" => crate::itsm_step4::deactivate_catalog_item(engine, params),
        "itsm.catalog.activate" => crate::itsm_step4::activate_catalog_item(engine, params),
        "itsm.catalog.order" => crate::itsm_step4::order_catalog_item(engine, params),
        "itsm.cmdb.listClasses" => crate::itsm_step4::list_cmdb_classes(engine, params),
        "itsm.cmdb.getClass" => crate::itsm_step4::get_cmdb_class(engine, params),
        "itsm.cmdb.createClass" => crate::itsm_step4::create_cmdb_class(engine, params),
        "itsm.cmdb.listCis" => crate::itsm_step4::list_cis(engine, params),
        "itsm.cmdb.getCi" => crate::itsm_step4::get_ci(engine, params),
        "itsm.cmdb.createCi" => crate::itsm_step4::create_ci(engine, params),
        "itsm.cmdb.updateCi" => crate::itsm_step4::update_ci(engine, params),
        "itsm.cmdb.transitionCi" => crate::itsm_step4::transition_ci(engine, params),
        "itsm.cmdb.deleteCi" => crate::itsm_step4::delete_ci(engine, params),
        "itsm.cmdb.addRelationship" => crate::itsm_step4::add_relationship(engine, params),
        "itsm.cmdb.removeRelationship" => crate::itsm_step4::remove_relationship(engine, params),
        "itsm.cmdb.listRelationships" => crate::itsm_step4::list_relationships(engine, params),
        "itsm.cmdb.topology" => crate::itsm_step4::cmdb_topology(engine, params),
        "itsm.cmdb.blastRadius" => crate::itsm_step4::cmdb_blast_radius(engine, params),
        "itsm.cmdb.findDuplicates" => crate::itsm_step4::find_cmdb_duplicates(engine, params),
        "itsm.cmdb.mergeCis" => crate::itsm_step4::merge_cis(engine, params),
        "itsm.cmdb.reconcileCandidate" => crate::itsm_step4::reconcile_ci_candidate(engine, params),
        "itsm.cmdb.listReconConflicts" => crate::itsm_step4::list_recon_conflicts(engine, params),
        "itsm.cmdb.resolveReconConflict" => {
            crate::itsm_step4::resolve_recon_conflict(engine, params)
        }
        "itsm.cmdb.setCustomFieldValue" => {
            crate::itsm_step4::set_custom_field_value(engine, params)
        }
        "itsm.sla.listPolicies" => crate::itsm_step4::list_sla_policies(engine, params),
        "itsm.sla.getPolicy" => crate::itsm_step4::get_sla_policy(engine, params),
        "itsm.sla.createPolicy" => crate::itsm_step4::create_sla_policy(engine, params),
        "itsm.sla.updatePolicy" => crate::itsm_step4::update_sla_policy(engine, params),
        "itsm.sla.deactivatePolicy" => crate::itsm_step4::deactivate_sla_policy(engine, params),
        "itsm.sla.listCalendars" => crate::itsm_step4::list_sla_calendars(engine, params),
        "itsm.sla.getCalendar" => crate::itsm_step4::get_sla_calendar(engine, params),
        "itsm.sla.createCalendar" => crate::itsm_step4::create_sla_calendar(engine, params),
        "itsm.sla.updateCalendar" => crate::itsm_step4::update_sla_calendar(engine, params),
        "itsm.sla.evaluate" => crate::itsm_step4::evaluate_sla(engine, params),
        "itsm.sla.pause" => crate::itsm_step4::pause_sla(engine, params),
        "itsm.sla.resume" => crate::itsm_step4::resume_sla(engine, params),
        "itsm.sla.listEvaluations" => crate::itsm_step4::list_sla_evaluations(engine, params),
        "itsm.knowledge.list" => crate::itsm_step4::list_knowledge(engine, params),
        "itsm.knowledge.get" => crate::itsm_step4::get_knowledge(engine, params),
        "itsm.knowledge.create" => crate::itsm_step4::create_knowledge(engine, params),
        "itsm.knowledge.update" => crate::itsm_step4::update_knowledge(engine, params),
        "itsm.knowledge.submitForReview" => {
            crate::itsm_step4::submit_knowledge_for_review(engine, params)
        }
        "itsm.knowledge.publish" => crate::itsm_step4::publish_knowledge(engine, params),
        "itsm.knowledge.requestApproval" => {
            crate::itsm_step4::request_knowledge_approval(engine, params)
        }
        "itsm.knowledge.archive" => crate::itsm_step4::archive_knowledge(engine, params),
        "itsm.knowledge.expire" => crate::itsm_step4::expire_knowledge(engine, params),
        "itsm.knowledge.addFeedback" => crate::itsm_step4::add_knowledge_feedback(engine, params),
        "itsm.knowledge.linkRecord" => crate::itsm_step4::link_knowledge_record(engine, params),
        "itsm.knowledge.listRevisions" => {
            crate::itsm_step4::list_knowledge_revisions(engine, params)
        }
        "itsm.knowledge.delete" => crate::itsm_step4::delete_knowledge(engine, params),

        _ => Err(ApiError::new(
            ErrorCode::Unknown,
            format!("Unknown method: {method}"),
        )),
    }
}

// ============================ auth ============================

fn setup_first_admin(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    if engine.user_count().map_err(ApiError::from)? > 0 {
        return Err(ApiError::validation("First admin already exists"));
    }
    let username = p_str(params, "username")?.to_string();
    let password = p_str(params, "password")?.to_string();
    let enable_mfa = p_bool(params, "enableMfa", false);
    let display_name = p_opt_str(params, "displayName")
        .unwrap_or(&username)
        .to_string();
    valid_username(&username)?;
    let policy = engine.get_auth_policy().map_err(ApiError::from)?;
    if password.len() < policy.min_password_length {
        return Err(ApiError::validation(format!(
            "Password must be at least {} characters",
            policy.min_password_length
        )));
    }
    let password_hash = crypto::hash_password(&password).map_err(ApiError::from)?;
    let (mfa_secret_enc, totp_secret_b32) = if enable_mfa {
        let secret = crypto::new_totp_secret();
        let b32 = crypto::totp_secret_base32(&secret);
        let enc = engine.encrypt_value(&secret).map_err(ApiError::from)?;
        (Some(enc), Some(b32))
    } else {
        (None, None)
    };
    let codes = crypto::new_recovery_codes(policy.recovery_codes_count);
    let code_hashes = crypto::hash_recovery_codes(&codes).map_err(ApiError::from)?;
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "INSERT INTO users(username, display_name, password_hash, mfa_secret_enc, mfa_enabled, recovery_codes_json, status, roles_json, created_at, last_login_at, failed_attempts, locked_until) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'active', '[\"Admin\"]', ?7, NULL, 0, NULL)",
                params![
                    username,
                    display_name,
                    password_hash,
                    mfa_secret_enc,
                    if enable_mfa { 1 } else { 0 },
                    serde_json::to_string(&code_hashes).map_err(ApiError::from)?,
                    now_str(),
                ],
            )
            .map_err(ApiError::from)?;
        // The first admin is created with no session: the actor is the
        // new admin themselves (system bootstrap).
        emit_aaa_actor(
            engine,
            "molecule.security.user_created",
            "user",
            &username,
            actor_for_username(&username),
            json!({"username": username, "roles": ["Admin"], "displayName": display_name}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(&username, "auth.setupFirstAdmin", &username, "success", "");
    let mut out = json!({"username": username, "recoveryCodes": codes});
    if let Some(b32) = totp_secret_b32 {
        out["totpSecret"] = json!(b32);
        out["totpUri"] = json!(crypto::totp_uri(&b32, &username));
    }
    Ok(out)
}

fn login(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let username = p_str(params, "username")?.to_string();
    let password = p_str(params, "password")?.to_string();
    let policy = engine.get_auth_policy().map_err(ApiError::from)?;
    let generic = || {
        ApiError::new(
            ErrorCode::InvalidCredentials,
            "Invalid username or password",
        )
    };
    let user = match engine.get_user(&username).map_err(ApiError::from)? {
        Some(u) => u,
        None => {
            // Dummy verify: same cost as a real wrong-password login.
            let _ = crypto::verify_password(engine.dummy_hash(), &password);
            let _ = engine.audit(
                &username,
                "auth.login",
                &username,
                "failure",
                "invalid credentials",
            );
            // No state change here, so the event is best-effort: the
            // audit row above is the authoritative record of the
            // attempt. (State-changing login paths emit inside the
            // same transaction as the change.)
            let _ = emit_aaa_actor(
                engine,
                "molecule.security.login_failed",
                "user",
                &username,
                actor_for_username(&username),
                json!({"username": username, "reasonCode": "invalid-credentials"}),
            );
            return Err(generic());
        }
    };
    if user.status != "active" {
        let _ = engine.audit(
            &username,
            "auth.login",
            &username,
            "failure",
            "account not active",
        );
        let _ = emit_aaa_actor(
            engine,
            "molecule.security.login_failed",
            "user",
            &username,
            actor_for_username(&username),
            json!({"username": username, "reasonCode": "account-disabled"}),
        );
        return Err(ApiError::new(
            ErrorCode::AccountDisabled,
            "Account is not active",
        ));
    }
    if let Some(locked_until) = &user.locked_until {
        if let Ok(until) = chrono::DateTime::parse_from_rfc3339(locked_until) {
            if now() < until.with_timezone(&chrono::Utc) {
                let _ = engine.audit(
                    &username,
                    "auth.login",
                    &username,
                    "failure",
                    "account locked",
                );
                let _ = emit_aaa_actor(
                    engine,
                    "molecule.security.login_failed",
                    "user",
                    &username,
                    actor_for_username(&username),
                    json!({"username": username, "reasonCode": "account-locked"}),
                );
                return Err(ApiError::new(
                    ErrorCode::AccountLocked,
                    "Account is locked due to repeated failed logins. Try again later.",
                ));
            }
        }
    }
    if !crypto::verify_password(&user.password_hash, &password) {
        let failed = user.failed_attempts + 1;
        let mut locked_until: Option<String> = None;
        if failed >= policy.lockout_threshold {
            locked_until = Some(
                (now() + Duration::minutes(policy.lockout_minutes))
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            );
            record_security_event(
                engine,
                "account-locked",
                "warning",
                &username,
                &format!("Account locked after {failed} failed login attempts."),
            );
        }
        // Counter bump + failure event (+ lockout event on the
        // transition to locked) commit or roll back together.
        in_tx(engine, |engine| {
            let _ = engine.conn.execute(
                "UPDATE users SET failed_attempts = ?1, locked_until = ?2 WHERE username = ?3",
                params![failed, locked_until, username],
            );
            emit_aaa_actor(
                engine,
                "molecule.security.login_failed",
                "user",
                &username,
                actor_for_username(&username),
                json!({"username": username, "reasonCode": "invalid-credentials", "failedAttempts": failed}),
            )?;
            if locked_until.is_some() {
                emit_aaa_actor(
                    engine,
                    "molecule.security.account_locked",
                    "user",
                    &username,
                    actor_for_username(&username),
                    json!({"username": username, "reasonCode": "lockout-threshold", "failedAttempts": failed, "threshold": policy.lockout_threshold, "lockoutMinutes": policy.lockout_minutes}),
                )?;
            }
            Ok(())
        })?;
        let _ = engine.audit(
            &username,
            "auth.login",
            &username,
            "failure",
            "invalid credentials",
        );
        if locked_until.is_some() {
            return Err(ApiError::new(
                ErrorCode::AccountLocked,
                "Account is locked due to repeated failed logins. Try again later.",
            ));
        }
        return Err(generic());
    }
    // Success: reset failure counters, record login time, create the
    // session — and, for users without MFA, emit login_succeeded — all
    // in one transaction. With MFA the login is not complete yet: the
    // success event fires at mfa_challenge instead.
    //
    // Step 13: a user flagged `must_change_password` (admin-created
    // with a temporary password, or after an admin reset) never gets
    // a usable session here — not even an MFA pending one. Login
    // returns a pending session with `passwordChangeRequired: true`;
    // the password is changed first (pending-session path of
    // `auth.changePassword`, which consumes the pending token), and
    // only then does MFA (if enabled) get its own pending session.
    // No `login_succeeded` event fires for this branch: the login is
    // not complete until the password has been changed.
    let mfa_pending = user.mfa_enabled;
    let must_change = user.must_change_password;
    let (_id, token) = in_tx(engine, |engine| {
        let _ = engine.conn.execute(
            "UPDATE users SET failed_attempts = 0, locked_until = NULL, last_login_at = ?1 WHERE username = ?2",
            params![now_str(), username],
        );
        let created = engine
            .create_session(
                &username,
                "password",
                false,
                mfa_pending || must_change,
                &policy,
            )
            .map_err(ApiError::from)?;
        // Kafka expansion (2026-12-02): issuing the session row is
        // its own fact (session_created), distinct from
        // login_succeeded. It fires for the pending session too — the
        // row exists either way; MFA completion only flips it active.
        emit_aaa_actor(
            engine,
            "molecule.security.session_created",
            "session",
            &created.0,
            actor_for_username(&username),
            json!({"username": username, "sessionId": created.0.clone()}),
        )?;
        if !mfa_pending && !must_change {
            emit_aaa_actor(
                engine,
                "molecule.security.login_succeeded",
                "user",
                &username,
                actor_for_username(&username),
                json!({"username": username, "mfaMethod": "password"}),
            )?;
        }
        Ok(created)
    })?;
    let permissions = engine
        .permissions_for_roles(&user.roles)
        .map_err(ApiError::from)?;
    let mfa_setup_required = policy
        .mfa_required_roles
        .iter()
        .any(|r| user.roles.contains(r))
        && !user.mfa_enabled;
    let _ = engine.audit(&username, "auth.login", &username, "success", "");
    if must_change {
        return Ok(login_response(
            None,
            Some(&token),
            &user,
            &permissions,
            false,
            mfa_setup_required,
            true,
        ));
    }
    if mfa_pending {
        Ok(login_response(
            None,
            Some(&token),
            &user,
            &permissions,
            true,
            mfa_setup_required,
            false,
        ))
    } else {
        Ok(login_response(
            Some(&token),
            None,
            &user,
            &permissions,
            false,
            mfa_setup_required,
            false,
        ))
    }
}

fn mfa_challenge(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let pending_token = p_str(params, "sessionId")?.to_string();
    let code = p_str(params, "code")?.to_string();
    let method = p_opt_str(params, "method").unwrap_or("totp");
    let policy = engine.get_auth_policy().map_err(ApiError::from)?;
    let row = engine
        .conn
        .query_row(
            "SELECT id, username, expires_at, state, pending FROM sessions WHERE token_hash = ?1",
            params![crypto::token_hash(&pending_token)],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            },
        )
        .optional()
        .map_err(ApiError::from)?;
    let (id, username, expires_at, state, pending) = match row {
        Some(r) => r,
        None => {
            return Err(ApiError::new(
                ErrorCode::SessionExpired,
                "MFA session expired or invalid",
            ))
        }
    };
    if state != "active" || pending != 1 {
        return Err(ApiError::new(
            ErrorCode::SessionExpired,
            "MFA session expired or invalid",
        ));
    }
    if let Ok(exp) = chrono::DateTime::parse_from_rfc3339(&expires_at) {
        if now() > exp.with_timezone(&chrono::Utc) {
            // Expired MFA session is revoked as system cleanup; the
            // actor is the session's user (no session exists yet).
            let _ = in_tx(engine, |engine| {
                engine.revoke_session_by_id(&id).map_err(ApiError::from)?;
                emit_aaa_actor(
                    engine,
                    "molecule.security.session_revoked",
                    "session",
                    &id,
                    actor_for_username(&username),
                    json!({"sessionId": id, "username": username}),
                )?;
                Ok(())
            });
            return Err(ApiError::new(
                ErrorCode::SessionExpired,
                "MFA session expired",
            ));
        }
    }
    let mut user = engine
        .get_user(&username)
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::new(ErrorCode::SessionExpired, "MFA session expired"))?;
    let verified = match method {
        "recovery-code" => match crypto::find_recovery_code(&user.recovery_code_hashes, &code) {
            Some(idx) => {
                user.recovery_code_hashes.remove(idx);
                let _ = engine.conn.execute(
                    "UPDATE users SET recovery_codes_json = ?1 WHERE username = ?2",
                    params![
                        serde_json::to_string(&user.recovery_code_hashes)
                            .map_err(ApiError::from)?,
                        username
                    ],
                );
                true
            }
            None => false,
        },
        _ => {
            let Some(enc) = &user.mfa_secret_enc else {
                return Err(ApiError::new(
                    ErrorCode::MfaInvalid,
                    "MFA is not set up for this account",
                ));
            };
            let secret = engine.decrypt_value(enc).map_err(ApiError::from)?;
            let now_unix = now().timestamp() as u64;
            crypto::verify_totp(&secret, &code, now_unix)
        }
    };
    if !verified {
        let _ = engine.audit(
            &username,
            "auth.mfaChallenge",
            &username,
            "failure",
            "invalid MFA code",
        );
        record_security_event(
            engine,
            "mfa-failed",
            "warning",
            &username,
            "Failed MFA challenge.",
        );
        let _ = emit_aaa_actor(
            engine,
            "molecule.security.login_failed",
            "user",
            &username,
            actor_for_username(&username),
            json!({"username": username, "reasonCode": "mfa-invalid", "mfaMethod": method}),
        );
        return Err(ApiError::new(ErrorCode::MfaInvalid, "Invalid MFA code"));
    }
    in_tx(engine, |engine| {
        let _ = engine.conn.execute(
            "UPDATE sessions SET pending = 0, mfa_verified = 1, auth_method = 'password+mfa', last_activity_at = ?1 WHERE id = ?2",
            params![now_str(), id],
        );
        emit_aaa_actor(
            engine,
            "molecule.security.login_succeeded",
            "user",
            &username,
            actor_for_username(&username),
            json!({"username": username, "mfaMethod": method}),
        )?;
        Ok(())
    })?;
    let permissions = engine
        .permissions_for_roles(&user.roles)
        .map_err(ApiError::from)?;
    let mfa_setup_required = policy
        .mfa_required_roles
        .iter()
        .any(|r| user.roles.contains(r))
        && !user.mfa_enabled;
    let _ = engine.audit(&username, "auth.mfaChallenge", &username, "success", "");
    Ok(login_response(
        Some(&pending_token),
        None,
        &user,
        &permissions,
        false,
        mfa_setup_required,
        false,
    ))
}

/// Step 13: two paths, one method.
///
/// * Full-session path (the pre-Step 13 behaviour): a valid session
///   + the current password. Revokes all other sessions; the current
///     one stays valid.
/// * Pending path: the caller holds a *pending* password-change
///   session (issued by `auth.login` when `must_change_password` is
///   set). No current password is needed — the pending token proves
///   the password was verified at login moments ago — but the token
///   is single-use: it is revoked as part of the change, together
///   with every other session the user holds. On success the login
///   completes: a full session when MFA is off (with a
///   `login_succeeded` event), or a fresh MFA pending session when
///   MFA is on. The return value is therefore a `LoginResponse` on
///   the pending path and `{"changed": true}` on the full path.
fn change_password(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let policy = engine.get_auth_policy().map_err(ApiError::from)?;
    let new = p_str(params, "newPassword")?.to_string();
    if new.len() < policy.min_password_length {
        return Err(ApiError::validation(format!(
            "Password must be at least {} characters",
            policy.min_password_length
        )));
    }
    // Pending path first: require_session rejects pending sessions,
    // so a pending token only reaches this code via the lookup below.
    if engine
        .require_session(params, "auth.changePassword", None)
        .is_err()
    {
        if let Some(out) = try_pending_password_change(engine, params, &new, &policy)? {
            return Ok(out);
        }
    }
    let ctx = engine.require_session(params, "auth.changePassword", None)?;
    let current = p_str(params, "currentPassword")?.to_string();
    let user = engine
        .get_user(&ctx.username)
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::unknown("User not found"))?;
    if !crypto::verify_password(&user.password_hash, &current) {
        return Err(ApiError::new(
            ErrorCode::InvalidCredentials,
            "Current password is incorrect",
        ));
    }
    let hash = crypto::hash_password(&new).map_err(ApiError::from)?;
    // Revoke all other sessions; the current one stays valid. The ids
    // are read first so each revoked session gets its own event.
    let revoked = active_session_ids(engine, &ctx.username, Some(&ctx.id))?;
    in_tx(engine, |engine| {
        let _ = engine.conn.execute(
            "UPDATE users SET password_hash = ?1, must_change_password = 0 WHERE username = ?2",
            params![hash, ctx.username],
        );
        engine
            .revoke_sessions_for_user(&ctx.username, Some(&ctx.id))
            .map_err(ApiError::from)?;
        emit_aaa(
            engine,
            "molecule.security.password_changed",
            "user",
            &ctx.username,
            &ctx,
            json!({"username": ctx.username}),
        )?;
        for sid in &revoked {
            emit_session_revoked(engine, &ctx, &ctx.username, sid)?;
        }
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "auth.changePassword",
        &ctx.username,
        "success",
        "",
    );
    Ok(json!({"changed": true}))
}

/// Pending-session path of `auth.changePassword` (Step 13). Returns
/// `Ok(None)` when the supplied token is not a usable pending
/// password-change session, so the caller falls through to the
/// full-session path (which produces the proper SESSION_EXPIRED
/// error for a bogus token); `Ok(Some(login_response))` on success.
fn try_pending_password_change(
    engine: &Engine,
    params: &Value,
    new_password: &str,
    policy: &AuthPolicy,
) -> Result<Option<Value>, ApiError> {
    let token = params
        .get("sessionId")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if token.is_empty() {
        return Ok(None);
    }
    let row = engine
        .conn
        .query_row(
            "SELECT id, username, expires_at, state, pending FROM sessions WHERE token_hash = ?1",
            params![crypto::token_hash(token)],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            },
        )
        .optional()
        .map_err(ApiError::from)?;
    let (_id, username, expires_at, state, pending) = match row {
        Some(r) => r,
        None => return Ok(None),
    };
    if state != "active" || pending != 1 {
        return Ok(None);
    }
    if let Ok(exp) = chrono::DateTime::parse_from_rfc3339(&expires_at) {
        if now() > exp.with_timezone(&chrono::Utc) {
            return Ok(None);
        }
    }
    let user = engine
        .get_user(&username)
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::new(ErrorCode::SessionExpired, "Session expired"))?;
    if !user.must_change_password {
        // A pending token for a user who no longer has the flag
        // (e.g. an MFA pending session, or an already-completed
        // change) is not a password-change session.
        return Ok(None);
    }
    let hash = crypto::hash_password(new_password).map_err(ApiError::from)?;
    // The pending token is consumed: every session the user holds —
    // including this one — is revoked, and the login completes fresh
    // below (full session, or a new MFA pending session).
    let revoked = active_session_ids(engine, &username, None)?;
    let mfa_pending = user.mfa_enabled;
    let (_new_id, new_token) = in_tx(engine, |engine| {
        let _ = engine.conn.execute(
            "UPDATE users SET password_hash = ?1, must_change_password = 0 WHERE username = ?2",
            params![hash, username],
        );
        engine
            .revoke_sessions_for_user(&username, None)
            .map_err(ApiError::from)?;
        let created = engine
            .create_session(&username, "password", false, mfa_pending, policy)
            .map_err(ApiError::from)?;
        // Kafka expansion (2026-12-02): the fresh session issued when
        // the pending password change completes the login is a
        // session_created (same rule as auth.login above). The new
        // session's actor is the user themselves (no session existed
        // yet); the password change and the completion of the login
        // commit together.
        let actor = actor_for_username(&username);
        emit_aaa_actor(
            engine,
            "molecule.security.session_created",
            "session",
            &created.0,
            actor.clone(),
            json!({"username": username, "sessionId": created.0.clone()}),
        )?;
        emit_aaa_actor(
            engine,
            "molecule.security.password_changed",
            "user",
            &username,
            actor.clone(),
            json!({"username": username}),
        )?;
        for sid in &revoked {
            emit_session_revoked_actor(engine, &actor, &username, sid)?;
        }
        if !mfa_pending {
            emit_aaa_actor(
                engine,
                "molecule.security.login_succeeded",
                "user",
                &username,
                actor,
                json!({"username": username, "mfaMethod": "password"}),
            )?;
        }
        Ok(created)
    })?;
    let permissions = engine
        .permissions_for_roles(&user.roles)
        .map_err(ApiError::from)?;
    let mfa_setup_required = policy
        .mfa_required_roles
        .iter()
        .any(|r| user.roles.contains(r))
        && !user.mfa_enabled;
    let _ = engine.audit(&username, "auth.changePassword", &username, "success", "");
    if mfa_pending {
        Ok(Some(login_response(
            None,
            Some(&new_token),
            &user,
            &permissions,
            true,
            mfa_setup_required,
            false,
        )))
    } else {
        Ok(Some(login_response(
            Some(&new_token),
            None,
            &user,
            &permissions,
            false,
            mfa_setup_required,
            false,
        )))
    }
}

fn setup_mfa(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "auth.setupMfa", None)?;
    let secret = crypto::new_totp_secret();
    let b32 = crypto::totp_secret_base32(&secret);
    let enc = engine.encrypt_value(&secret).map_err(ApiError::from)?;
    in_tx(engine, |engine| {
        let _ = engine.conn.execute(
            "UPDATE users SET mfa_secret_enc = ?1 WHERE username = ?2",
            params![enc, ctx.username],
        );
        emit_aaa(
            engine,
            "molecule.security.mfa_changed",
            "user",
            &ctx.username,
            &ctx,
            json!({"username": ctx.username, "mfaMethod": "totp", "action": "setup-started"}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(&ctx.username, "auth.setupMfa", &ctx.username, "success", "");
    Ok(json!({
        "totpSecret": b32,
        "totpUri": crypto::totp_uri(&b32, &ctx.username),
    }))
}

fn verify_mfa_setup(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "auth.verifyMfaSetup", None)?;
    let code = p_str(params, "code")?.to_string();
    let policy = engine.get_auth_policy().map_err(ApiError::from)?;
    let user = engine
        .get_user(&ctx.username)
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::unknown("User not found"))?;
    let Some(enc) = &user.mfa_secret_enc else {
        return Err(ApiError::validation("MFA setup has not been started"));
    };
    let secret = engine.decrypt_value(enc).map_err(ApiError::from)?;
    if !crypto::verify_totp(&secret, &code, now().timestamp() as u64) {
        return Err(ApiError::new(ErrorCode::MfaInvalid, "Invalid MFA code"));
    }
    let codes = crypto::new_recovery_codes(policy.recovery_codes_count);
    let hashes = crypto::hash_recovery_codes(&codes).map_err(ApiError::from)?;
    in_tx(engine, |engine| {
        let _ = engine.conn.execute(
            "UPDATE users SET mfa_enabled = 1, recovery_codes_json = ?1 WHERE username = ?2",
            params![
                serde_json::to_string(&hashes).map_err(ApiError::from)?,
                ctx.username
            ],
        );
        emit_aaa(
            engine,
            "molecule.security.mfa_changed",
            "user",
            &ctx.username,
            &ctx,
            json!({"username": ctx.username, "mfaMethod": "totp", "action": "enabled"}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "auth.verifyMfaSetup",
        &ctx.username,
        "success",
        "",
    );
    Ok(json!({"mfaEnabled": true, "recoveryCodes": codes}))
}

fn regenerate_recovery_codes(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "auth.regenerateRecoveryCodes", None)?;
    let password = p_str(params, "password")?.to_string();
    let policy = engine.get_auth_policy().map_err(ApiError::from)?;
    let user = engine
        .get_user(&ctx.username)
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::unknown("User not found"))?;
    if !crypto::verify_password(&user.password_hash, &password) {
        return Err(ApiError::new(
            ErrorCode::InvalidCredentials,
            "Password is incorrect",
        ));
    }
    let codes = crypto::new_recovery_codes(policy.recovery_codes_count);
    let hashes = crypto::hash_recovery_codes(&codes).map_err(ApiError::from)?;
    in_tx(engine, |engine| {
        let _ = engine.conn.execute(
            "UPDATE users SET recovery_codes_json = ?1 WHERE username = ?2",
            params![
                serde_json::to_string(&hashes).map_err(ApiError::from)?,
                ctx.username
            ],
        );
        emit_aaa(
            engine,
            "molecule.security.recovery_codes_regenerated",
            "user",
            &ctx.username,
            &ctx,
            json!({"username": ctx.username}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "auth.regenerateRecoveryCodes",
        &ctx.username,
        "success",
        "",
    );
    Ok(json!({"recoveryCodes": codes}))
}

/// Step 13: `auth.me` — return the caller's own identity, roles,
/// permissions and MFA state for the session that is being used.
/// The renderer already called this best-effort (`api.refreshSession`
/// treated a failure as "engine may not implement it yet"); with the
/// engine method in place, session refresh is real: role or
/// permission changes made by an admin are picked up without
/// re-login, and a revoked/expired session surfaces SESSION_EXPIRED
/// here. No permission is required beyond a valid session — every
/// authenticated user may read their own identity — but a user
/// flagged `must_change_password` gets PASSWORD_CHANGE_REQUIRED from
/// `require_session` (they must change their password first).
fn auth_me(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "auth.me", None)?;
    let user = engine
        .get_user(&ctx.username)
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::new(ErrorCode::SessionExpired, "Session expired"))?;
    let policy = engine.get_auth_policy().map_err(ApiError::from)?;
    let mfa_setup_required = policy
        .mfa_required_roles
        .iter()
        .any(|r| user.roles.contains(r))
        && !user.mfa_enabled;
    let mut out = json!({
        "username": user.username,
        "displayName": user.display_name,
        "roles": user.roles,
        "permissions": ctx.permissions,
        "mfaEnabled": user.mfa_enabled,
        "mfaSetupRequired": mfa_setup_required,
        "status": user.status,
    });
    // Docker adapter #35 (D2): the sidecar's approval verification
    // carries a fresh nonce over the internal RPC socket; echoing
    // it binds this response to that request.
    if let Some(nonce) = params.get("_approvalNonce") {
        out["approvalNonce"] = nonce.clone();
        out["_approvalNonce"] = nonce.clone();
    }
    Ok(out)
}

/// Step 13: admin password reset — the secure recovery flow for a
/// local-first app with no mail channel (Phase D open item "secure
/// recovery flow"). An admin (`user:admin`) sets a new temporary
/// password for another user; the target's sessions are all revoked
/// and `must_change_password` is set (default true), so the next
/// login returns a pending password-change session instead of access.
/// The reset itself is audited and emitted as
/// `molecule.security.password_reset`. The new password is never
/// returned, logged, or placed in any event payload — the admin
/// conveys it to the user out of band. Self-reset is refused: an
/// admin changes their own password via `auth.changePassword`.
fn admin_reset_password(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "auth.adminResetPassword", Some("user:admin"))?;
    let username = p_str(params, "username")?.to_string();
    let new_password = p_str(params, "newPassword")?.to_string();
    let must_change = params
        .get("mustChangePassword")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    if username == ctx.username {
        return Err(ApiError::validation(
            "Use Change password for your own account; admin reset is for other users.",
        ));
    }
    let policy = engine.get_auth_policy().map_err(ApiError::from)?;
    if new_password.len() < policy.min_password_length {
        return Err(ApiError::validation(format!(
            "Password must be at least {} characters",
            policy.min_password_length
        )));
    }
    let target = engine
        .get_user(&username)
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::unknown(format!("User not found: {username}")))?;
    let _ = target;
    let hash = crypto::hash_password(&new_password).map_err(ApiError::from)?;
    let revoked = active_session_ids(engine, &username, None)?;
    in_tx(engine, |engine| {
        let _ = engine.conn.execute(
            "UPDATE users SET password_hash = ?1, must_change_password = ?2, failed_attempts = 0, locked_until = NULL WHERE username = ?3",
            params![hash, if must_change { 1 } else { 0 }, username],
        );
        engine
            .revoke_sessions_for_user(&username, None)
            .map_err(ApiError::from)?;
        emit_aaa(
            engine,
            "molecule.security.password_reset",
            "user",
            &username,
            &ctx,
            json!({"username": username, "action": "admin-reset"}),
        )?;
        for sid in &revoked {
            emit_session_revoked(engine, &ctx, &username, sid)?;
        }
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "auth.adminResetPassword",
        &username,
        "success",
        "",
    );
    Ok(json!({"reset": true, "mustChangePassword": must_change}))
}

/// Step 13: admin MFA reset — per-user MFA reset (Phase D open
/// item). An admin (`user:admin`) clears another user's MFA
/// enrolment (TOTP secret, enabled flag, recovery codes) so the user
/// re-enrols on next login via `auth.setupMfa` (the MFA-enrolment
/// prompt in the shell already fires from `mfaSetupRequired`). No
/// recovery codes are issued to the admin — the user generates their
/// own at enrolment, so no secret is ever exposed to a second party.
/// All of the target's sessions are revoked. Self-reset is refused:
/// an admin manages their own MFA via the MFA pages.
fn admin_reset_mfa(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "auth.adminResetMfa", Some("user:admin"))?;
    let username = p_str(params, "username")?.to_string();
    if username == ctx.username {
        return Err(ApiError::validation(
            "Use MFA management for your own account; admin reset is for other users.",
        ));
    }
    if engine
        .get_user(&username)
        .map_err(ApiError::from)?
        .is_none()
    {
        return Err(ApiError::unknown(format!("User not found: {username}")));
    }
    let revoked = active_session_ids(engine, &username, None)?;
    in_tx(engine, |engine| {
        let _ = engine.conn.execute(
            "UPDATE users SET mfa_secret_enc = NULL, mfa_enabled = 0, recovery_codes_json = '[]' WHERE username = ?1",
            params![username],
        );
        engine
            .revoke_sessions_for_user(&username, None)
            .map_err(ApiError::from)?;
        emit_aaa(
            engine,
            "molecule.security.mfa_reset",
            "user",
            &username,
            &ctx,
            json!({"username": username, "mfaMethod": "totp", "action": "reset-by-admin"}),
        )?;
        for sid in &revoked {
            emit_session_revoked(engine, &ctx, &username, sid)?;
        }
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "auth.adminResetMfa",
        &username,
        "success",
        "",
    );
    Ok(json!({"reset": true}))
}

// ============================ users ============================

fn users_create(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "users.create", Some("user:admin"))?;
    let username = p_str(params, "username")?.to_string();
    let password = p_str(params, "password")?.to_string();
    let display_name = p_opt_str(params, "displayName")
        .unwrap_or(&username)
        .to_string();
    let roles: Vec<String> = params
        .get("roles")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_else(|| vec!["Read-Only".to_string()]);
    valid_username(&username)?;
    let policy = engine.get_auth_policy().map_err(ApiError::from)?;
    if password.len() < policy.min_password_length {
        return Err(ApiError::validation(format!(
            "Password must be at least {} characters",
            policy.min_password_length
        )));
    }
    if roles.is_empty() || !engine.roles_exist(&roles).map_err(ApiError::from)? {
        return Err(ApiError::validation("One or more roles do not exist"));
    }
    if engine
        .get_user(&username)
        .map_err(ApiError::from)?
        .is_some()
    {
        return Err(ApiError::validation(format!(
            "User already exists: {username}"
        )));
    }
    let hash = crypto::hash_password(&password).map_err(ApiError::from)?;
    // Step 13: an admin creating a user with a temporary password
    // can flag it so the first login forces a change (default false
    // here — the Users page defaults the checkbox on; the engine
    // stays permissive so existing callers are unaffected).
    let must_change = params
        .get("mustChangePassword")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    in_tx(engine, |engine| {
        let _ = engine.conn.execute(
            "INSERT INTO users(username, display_name, password_hash, mfa_secret_enc, mfa_enabled, recovery_codes_json, status, roles_json, created_at, last_login_at, failed_attempts, locked_until, must_change_password) VALUES (?1, ?2, ?3, NULL, 0, '[]', 'active', ?4, ?5, NULL, 0, NULL, ?6)",
            params![
                username,
                display_name,
                hash,
                serde_json::to_string(&roles).map_err(ApiError::from)?,
                now_str(),
                if must_change { 1 } else { 0 },
            ],
        );
        emit_aaa(
            engine,
            "molecule.security.user_created",
            "user",
            &username,
            &ctx,
            json!({"username": username, "roles": roles, "displayName": display_name}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(&ctx.username, "users.create", &username, "success", "");
    user_summary_json(engine, &username)
}

fn users_update(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "users.update", Some("user:admin"))?;
    let username = p_str(params, "username")?.to_string();
    let _existing = engine
        .get_user(&username)
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::unknown(format!("User not found: {username}")))?;
    // Validate everything before touching state, then apply all field
    // updates, session revokes, and the user_updated event in one
    // transaction. (Step 5: the old code swallowed UPDATE errors with
    // `let _ =` and ran each update in its own autocommit — a failed
    // update still returned success. Errors now surface.)
    let new_display_name = p_opt_str(params, "displayName").map(|s| s.to_string());
    let new_roles: Option<Vec<String>> = match params.get("roles") {
        Some(roles_v) => {
            let roles: Vec<String> = serde_json::from_value(roles_v.clone())
                .map_err(|_| ApiError::validation("roles must be an array of role names"))?;
            if roles.is_empty() || !engine.roles_exist(&roles).map_err(ApiError::from)? {
                return Err(ApiError::validation("One or more roles do not exist"));
            }
            Some(roles)
        }
        None => None,
    };
    let new_status = p_opt_str(params, "status").map(|s| s.to_string());
    if let Some(status) = &new_status {
        if !["active", "suspended", "disabled"].contains(&status.as_str()) {
            return Err(ApiError::validation(
                "status must be active, suspended or disabled",
            ));
        }
        // Same last-admin guard as users_set_status (A-D1): the edit
        // form can suspend via users.update too.
        if status != "active" {
            ensure_not_last_active_admin(engine, &username, "suspend or disable")?;
        }
    }
    // Step 13 — A-D1-adjacent hazard, fixed: removing the Admin
    // *role* from the last active admin via users.update was NOT
    // guarded (only status changes were). A role change that would
    // leave zero active Admins is refused the same way.
    if let Some(roles) = &new_roles {
        if !roles.iter().any(|r| r == "Admin") {
            ensure_not_last_active_admin(engine, &username, "remove the Admin role from")?;
            // Self-demotion guard: an admin cannot remove their own
            // Admin role (even when another admin exists) — another
            // administrator must do it, so a stray edit cannot lock
            // the actor out mid-session.
            if ctx.username == username
                && _existing.roles.iter().any(|r| r == "Admin")
            {
                return Err(ApiError::validation(
                    "You cannot remove your own Admin role. Another administrator must do it.",
                ));
            }
        }
    }
    if let Some(status) = &new_status {
        if status != "active" && ctx.username == username {
            return Err(ApiError::validation(
                "You cannot suspend or disable your own account. Another administrator must do it.",
            ));
        }
    }
    let mut changed: Vec<&str> = Vec::new();
    if new_display_name.is_some() {
        changed.push("displayName");
    }
    if new_roles.is_some() {
        changed.push("roles");
    }
    if new_status.is_some() {
        changed.push("status");
    }
    // Role change or deactivation revokes the user's sessions
    // (contract) — read the ids first so each gets its own event.
    let must_revoke =
        new_roles.is_some() || matches!(new_status.as_deref(), Some(s) if s != "active");
    let revoked = if must_revoke {
        active_session_ids(engine, &username, None)?
    } else {
        Vec::new()
    };
    in_tx(engine, |engine| {
        if let Some(display_name) = &new_display_name {
            engine
                .conn
                .execute(
                    "UPDATE users SET display_name = ?1 WHERE username = ?2",
                    params![display_name, username],
                )
                .map_err(ApiError::from)?;
        }
        if let Some(roles) = &new_roles {
            engine
                .conn
                .execute(
                    "UPDATE users SET roles_json = ?1 WHERE username = ?2",
                    params![
                        serde_json::to_string(roles).map_err(ApiError::from)?,
                        username
                    ],
                )
                .map_err(ApiError::from)?;
        }
        if let Some(status) = &new_status {
            engine
                .conn
                .execute(
                    "UPDATE users SET status = ?1 WHERE username = ?2",
                    params![status, username],
                )
                .map_err(ApiError::from)?;
        }
        if must_revoke {
            engine
                .revoke_sessions_for_user(&username, None)
                .map_err(ApiError::from)?;
            for sid in &revoked {
                emit_session_revoked(engine, &ctx, &username, sid)?;
            }
        }
        let mut payload = json!({"username": username, "changedFields": changed});
        if let Some(roles) = &new_roles {
            payload["roles"] = json!(roles);
        }
        if let Some(status) = &new_status {
            payload["status"] = json!(status);
        }
        emit_aaa(
            engine,
            "molecule.security.user_updated",
            "user",
            &username,
            &ctx,
            payload,
        )?;
        Ok(())
    })?;
    let _ = engine.audit(&ctx.username, "users.update", &username, "success", "");
    user_summary_json(engine, &username)
}

/// A-D1: refuse a change that would leave zero active users with
/// the Admin role. Without this, the sole admin can suspend
/// themselves (or have the Admin role removed), revoking their own
/// session with nobody left to reactivate the account — and no
/// recovery endpoint exists. `action` names the refused operation
/// for the error message ("suspend or disable" /
/// "remove the Admin role from").
fn ensure_not_last_active_admin(
    engine: &Engine,
    username: &str,
    action: &str,
) -> Result<(), ApiError> {
    let target = engine
        .get_user(username)
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::unknown(format!("User not found: {username}")))?;
    if target.status != "active" || !target.roles.iter().any(|r| r == "Admin") {
        return Ok(());
    }
    let active_admins: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM users WHERE status = 'active' AND roles_json LIKE '%\"Admin\"%'",
            [],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    if active_admins <= 1 {
        return Err(ApiError::validation(format!(
            "Cannot {action} {username}: they are the last active administrator. Create or reactivate another administrator first."
        )));
    }
    Ok(())
}

fn users_set_status(engine: &Engine, params: &Value, status: &str) -> Result<Value, ApiError> {
    let method = if status == "suspended" {
        "users.suspend"
    } else {
        "users.reactivate"
    };
    let ctx = engine.require_session(params, method, Some("user:admin"))?;
    let username = p_str(params, "username")?.to_string();
    if engine
        .get_user(&username)
        .map_err(ApiError::from)?
        .is_none()
    {
        return Err(ApiError::unknown(format!("User not found: {username}")));
    }
    if status != "active" {
        ensure_not_last_active_admin(engine, &username, "suspend or disable")?;
    }
    let revoked = if status != "active" {
        active_session_ids(engine, &username, None)?
    } else {
        Vec::new()
    };
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "UPDATE users SET status = ?1 WHERE username = ?2",
                params![status, username],
            )
            .map_err(ApiError::from)?;
        if status != "active" {
            engine
                .revoke_sessions_for_user(&username, None)
                .map_err(ApiError::from)?;
            for sid in &revoked {
                emit_session_revoked(engine, &ctx, &username, sid)?;
            }
        }
        emit_aaa(
            engine,
            "molecule.security.user_updated",
            "user",
            &username,
            &ctx,
            json!({"username": username, "changedFields": ["status"], "status": status}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(&ctx.username, method, &username, "success", "");
    user_summary_json(engine, &username)
}

/// Step 13: `users.delete` (Phase D open item — there was no delete
/// path; the `molecule.security.user_deleted` event existed in the
/// catalogue but no method emitted it). Hard delete, explicit and
/// permission-gated per D-21: `user:admin` only, audited, and
/// emitted as `molecule.security.user_deleted`. Guards: an admin
/// cannot delete their own account (another admin must do it), and
/// the last active administrator cannot be deleted. The delete
/// revokes all of the target's sessions first. Audit rows are
/// append-only and are NOT touched — the deleted username remains
/// readable in the audit trail (actor strings, not foreign keys).
/// ITSM records the user created (incidents, changes, …) keep their
/// stored reporter/owner strings; there are no foreign keys from
/// those tables to `users`.
fn users_delete(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "users.delete", Some("user:admin"))?;
    let username = p_str(params, "username")?.to_string();
    if username == ctx.username {
        return Err(ApiError::validation(
            "You cannot delete your own account. Another administrator must delete it.",
        ));
    }
    if engine
        .get_user(&username)
        .map_err(ApiError::from)?
        .is_none()
    {
        return Err(ApiError::unknown(format!("User not found: {username}")));
    }
    ensure_not_last_active_admin(engine, &username, "delete")?;
    let revoked = active_session_ids(engine, &username, None)?;
    in_tx(engine, |engine| {
        engine
            .revoke_sessions_for_user(&username, None)
            .map_err(ApiError::from)?;
        for sid in &revoked {
            emit_session_revoked(engine, &ctx, &username, sid)?;
        }
        let _ = engine
            .conn
            .execute("DELETE FROM users WHERE username = ?1", params![username]);
        emit_aaa(
            engine,
            "molecule.security.user_deleted",
            "user",
            &username,
            &ctx,
            json!({"username": username, "deleted": true, "deletedBy": ctx.username}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(&ctx.username, "users.delete", &username, "success", "");
    Ok(json!({"deleted": true}))
}

// ============================ roles ============================

fn list_roles(engine: &Engine) -> Result<Vec<Value>, ApiError> {
    let perms = engine.all_permissions_map().map_err(ApiError::from)?;
    let mut stmt = engine
        .conn
        .prepare("SELECT name, display_name, builtin, description FROM roles ORDER BY name ASC")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (name, display_name, builtin, description) = row.map_err(ApiError::from)?;
        out.push(json!({
            "name": name,
            "displayName": display_name,
            "builtin": builtin != 0,
            "description": description,
            "permissions": perms.get(&name).cloned().unwrap_or_default(),
        }));
    }
    Ok(out)
}

fn validate_permissions(perms: &[String]) -> Result<(), ApiError> {
    for p in perms {
        if !ALL_PERMISSIONS.contains(&p.as_str()) {
            return Err(ApiError::validation(format!("Unknown permission: {p}")));
        }
    }
    Ok(())
}

fn roles_create(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "roles.create", Some("role:admin"))?;
    let name = p_str(params, "name")?.to_string();
    let description = p_opt_str(params, "description").unwrap_or("").to_string();
    let permissions: Vec<String> = params
        .get("permissions")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    validate_permissions(&permissions)?;
    if name.trim().is_empty() || name.len() > 64 {
        return Err(ApiError::validation("Role name must be 1-64 characters"));
    }
    let exists: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM roles WHERE name = ?1",
            params![name],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    if exists > 0 {
        return Err(ApiError::validation(format!("Role already exists: {name}")));
    }
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "INSERT INTO roles(name, display_name, builtin, description) VALUES (?1, ?2, 0, ?3)",
                params![name, name, description],
            )
            .map_err(ApiError::from)?;
        for p in &permissions {
            engine
                .conn
                .execute(
                    "INSERT INTO role_permissions(role, permission) VALUES (?1, ?2)",
                    params![name, p],
                )
                .map_err(ApiError::from)?;
        }
        emit_aaa(
            engine,
            "molecule.security.role_created",
            "role",
            &name,
            &ctx,
            json!({"name": name, "permissions": permissions}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(&ctx.username, "roles.create", &name, "success", "");
    Ok(
        json!({"name": name, "displayName": name, "builtin": false, "description": description, "permissions": permissions}),
    )
}

fn roles_update(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "roles.update", Some("role:admin"))?;
    let name = p_str(params, "name")?.to_string();
    let builtin: Option<i64> = engine
        .conn
        .query_row(
            "SELECT builtin FROM roles WHERE name = ?1",
            params![name],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?;
    let builtin = match builtin {
        Some(b) => b != 0,
        None => return Err(ApiError::unknown(format!("Role not found: {name}"))),
    };
    let new_description = p_opt_str(params, "description").map(|s| s.to_string());
    let new_permissions: Option<Vec<String>> = match params.get("permissions") {
        Some(perms_v) => {
            if builtin {
                return Err(ApiError::validation(
                    "Built-in roles cannot have their permissions changed",
                ));
            }
            let permissions: Vec<String> = serde_json::from_value(perms_v.clone())
                .map_err(|_| ApiError::validation("permissions must be an array"))?;
            validate_permissions(&permissions)?;
            Some(permissions)
        }
        None => None,
    };
    let mut changed: Vec<&str> = Vec::new();
    if new_description.is_some() {
        changed.push("description");
    }
    if new_permissions.is_some() {
        changed.push("permissions");
    }
    in_tx(engine, |engine| {
        if let Some(description) = &new_description {
            engine
                .conn
                .execute(
                    "UPDATE roles SET description = ?1 WHERE name = ?2",
                    params![description, name],
                )
                .map_err(ApiError::from)?;
        }
        if let Some(permissions) = &new_permissions {
            engine
                .conn
                .execute(
                    "DELETE FROM role_permissions WHERE role = ?1",
                    params![name],
                )
                .map_err(ApiError::from)?;
            for p in permissions {
                engine
                    .conn
                    .execute(
                        "INSERT INTO role_permissions(role, permission) VALUES (?1, ?2)",
                        params![name, p],
                    )
                    .map_err(ApiError::from)?;
            }
        }
        let mut payload = json!({"name": name, "changedFields": changed});
        if let Some(permissions) = &new_permissions {
            payload["permissions"] = json!(permissions);
        }
        emit_aaa(
            engine,
            "molecule.security.role_updated",
            "role",
            &name,
            &ctx,
            payload,
        )?;
        Ok(())
    })?;
    let _ = engine.audit(&ctx.username, "roles.update", &name, "success", "");
    let roles = list_roles(engine)?;
    roles
        .into_iter()
        .find(|r| r.get("name").and_then(|v| v.as_str()) == Some(name.as_str()))
        .ok_or_else(|| ApiError::unknown(format!("Role not found: {name}")))
}

fn roles_delete(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "roles.delete", Some("role:admin"))?;
    let name = p_str(params, "name")?.to_string();
    if BUILTIN_ROLES.iter().any(|(n, _, _)| *n == name) {
        return Err(ApiError::validation(format!(
            "Built-in role cannot be deleted: {name}"
        )));
    }
    let builtin: Option<i64> = engine
        .conn
        .query_row(
            "SELECT builtin FROM roles WHERE name = ?1",
            params![name],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?;
    match builtin {
        Some(1) => {
            return Err(ApiError::validation(format!(
                "Built-in role cannot be deleted: {name}"
            )))
        }
        None => return Err(ApiError::unknown(format!("Role not found: {name}"))),
        _ => {}
    }
    let in_use: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM users WHERE roles_json LIKE ?1",
            params![format!("%\"{name}\"%")],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    if in_use > 0 {
        return Err(ApiError::validation(format!(
            "Role is assigned to {in_use} user(s) and cannot be deleted"
        )));
    }
    in_tx(engine, |engine| {
        engine
            .conn
            .execute(
                "DELETE FROM role_permissions WHERE role = ?1",
                params![name],
            )
            .map_err(ApiError::from)?;
        engine
            .conn
            .execute("DELETE FROM roles WHERE name = ?1", params![name])
            .map_err(ApiError::from)?;
        emit_aaa(
            engine,
            "molecule.security.role_deleted",
            "role",
            &name,
            &ctx,
            json!({"name": name}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(&ctx.username, "roles.delete", &name, "success", "");
    Ok(json!({"deleted": true}))
}

// ============================ sessions ============================

fn list_sessions(engine: &Engine) -> Result<Vec<Value>, ApiError> {
    let mut stmt = engine
        .conn
        .prepare(
            "SELECT id, username, created_at, last_activity_at, expires_at, auth_method, mfa_verified, state FROM sessions WHERE pending = 0 ORDER BY created_at DESC",
        )
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, String>(7)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, username, created, last, expires, method, mfa, state) =
            row.map_err(ApiError::from)?;
        // Expired sessions are reported as expired, not active.
        let state = if state == "active" {
            if let Ok(exp) = chrono::DateTime::parse_from_rfc3339(&expires) {
                if now() > exp.with_timezone(&chrono::Utc) {
                    "expired"
                } else {
                    "active"
                }
            } else {
                "active"
            }
        } else {
            state.as_str()
        };
        out.push(json!({
            "id": id,
            "username": username,
            "createdAt": created,
            "lastActivityAt": last,
            "expiresAt": expires,
            "authMethod": method,
            "mfaVerified": mfa != 0,
            "state": state,
        }));
    }
    Ok(out)
}

fn sessions_revoke(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "sessions.revoke", None)?;
    let id = p_str(params, "id")?.to_string();
    // The caller may revoke their own session without session:revoke.
    let own = id == ctx.id;
    if !own && !ctx.has("session:revoke") {
        return Err(ApiError::denied("Missing permission: session:revoke"));
    }
    // The id may be a session id or a raw token (token_hash match);
    // resolve the owner first so the event names the right user.
    let owner: Option<(String, String)> = engine
        .conn
        .query_row(
            "SELECT id, username FROM sessions WHERE id = ?1 OR token_hash = ?2",
            params![id, crypto::token_hash(&id)],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(ApiError::from)?;
    let Some((session_id, owner)) = owner else {
        return Err(ApiError::unknown(format!("Session not found: {id}")));
    };
    let changed = in_tx(engine, |engine| {
        let changed = engine
            .conn
            .execute(
                "UPDATE sessions SET state = 'revoked' WHERE id = ?1",
                params![session_id],
            )
            .map_err(ApiError::from)?;
        if changed > 0 {
            emit_session_revoked(engine, &ctx, &owner, &session_id)?;
        }
        Ok(changed)
    })?;
    if changed == 0 {
        return Err(ApiError::unknown(format!("Session not found: {id}")));
    }
    let _ = engine.audit(&ctx.username, "sessions.revoke", &id, "success", "");
    Ok(json!({"revoked": true}))
}

fn sessions_revoke_all(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "sessions.revokeAll", Some("session:revoke"))?;
    match p_opt_str(params, "username") {
        Some(username) => {
            let revoked = active_session_ids(engine, username, Some(&ctx.id))?;
            in_tx(engine, |engine| {
                engine
                    .revoke_sessions_for_user(username, Some(&ctx.id))
                    .map_err(ApiError::from)?;
                for sid in &revoked {
                    emit_session_revoked(engine, &ctx, username, sid)?;
                }
                Ok(())
            })?;
            let _ = engine.audit(&ctx.username, "sessions.revokeAll", username, "success", "");
        }
        None => {
            // Every other active session on the instance.
            let revoked: Vec<(String, String)> = {
                let mut stmt = engine
                    .conn
                    .prepare(
                        "SELECT id, username FROM sessions WHERE id != ?1 AND state = 'active'",
                    )
                    .map_err(ApiError::from)?;
                let rows = stmt
                    .query_map(params![ctx.id], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                    })
                    .map_err(ApiError::from)?;
                let mut v = Vec::new();
                for r in rows {
                    v.push(r.map_err(ApiError::from)?);
                }
                v
            };
            in_tx(engine, |engine| {
                let _ = engine.conn.execute(
                    "UPDATE sessions SET state = 'revoked' WHERE id != ?1 AND state = 'active'",
                    params![ctx.id],
                );
                for (sid, owner) in &revoked {
                    emit_session_revoked(engine, &ctx, owner, sid)?;
                }
                Ok(())
            })?;
            let _ = engine.audit(&ctx.username, "sessions.revokeAll", "", "success", "");
        }
    }
    Ok(json!({"revoked": true}))
}

// ============================ audit ============================

fn list_audit(engine: &Engine, params: &Value) -> Result<Vec<Value>, ApiError> {
    let mut sql = String::from(
        "SELECT id, actor, action, resource, timestamp, result, reason FROM audit WHERE 1=1",
    );
    let mut args: Vec<String> = Vec::new();
    if let Some(actor) = p_opt_str(params, "actor") {
        sql.push_str(" AND actor = ?");
        args.push(actor.to_string());
    }
    if let Some(action) = p_opt_str(params, "action") {
        sql.push_str(" AND action = ?");
        args.push(action.to_string());
    }
    if let Some(from) = p_opt_str(params, "from") {
        sql.push_str(" AND timestamp >= ?");
        args.push(from.to_string());
    }
    if let Some(to) = p_opt_str(params, "to") {
        sql.push_str(" AND timestamp <= ?");
        args.push(to.to_string());
    }
    sql.push_str(" ORDER BY rowid DESC LIMIT 500");
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let arg_refs: Vec<&dyn rusqlite::types::ToSql> = args
        .iter()
        .map(|a| a as &dyn rusqlite::types::ToSql)
        .collect();
    let rows = stmt
        .query_map(&arg_refs[..], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, actor, action, resource, timestamp, result, reason) =
            row.map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "actor": actor, "action": action, "resource": resource,
            "timestamp": timestamp, "result": result, "reason": reason,
        }));
    }
    Ok(out)
}

// ============================ auth policy ============================

fn policies_set_auth(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "policies.setAuth", Some("policy:admin"))?;
    let mut policy = engine.get_auth_policy().map_err(ApiError::from)?;
    let p = params
        .get("policy")
        .cloned()
        .unwrap_or_else(|| params.clone());
    let get_usize = |k: &str| p.get(k).and_then(|v| v.as_u64()).map(|v| v as usize);
    let get_i64 = |k: &str| p.get(k).and_then(|v| v.as_i64());
    if let Some(v) = get_usize("minPasswordLength") {
        if !(8..=64).contains(&v) {
            return Err(ApiError::validation("minPasswordLength must be 8-64"));
        }
        policy.min_password_length = v;
    }
    if let Some(v) = get_i64("lockoutThreshold") {
        if !(1..=20).contains(&v) {
            return Err(ApiError::validation("lockoutThreshold must be 1-20"));
        }
        policy.lockout_threshold = v as u32;
    }
    if let Some(v) = get_i64("lockoutMinutes") {
        if !(1..=1440).contains(&v) {
            return Err(ApiError::validation("lockoutMinutes must be 1-1440"));
        }
        policy.lockout_minutes = v;
    }
    if let Some(v) = get_i64("sessionIdleMinutes") {
        if !(1..=1440).contains(&v) {
            return Err(ApiError::validation("sessionIdleMinutes must be 1-1440"));
        }
        policy.session_idle_minutes = v;
    }
    if let Some(v) = get_i64("sessionAbsoluteHours") {
        if !(1..=24).contains(&v) {
            return Err(ApiError::validation("sessionAbsoluteHours must be 1-24"));
        }
        policy.session_absolute_hours = v;
    }
    if let Some(v) = get_i64("recoveryCodesCount") {
        if !(1..=20).contains(&v) {
            return Err(ApiError::validation("recoveryCodesCount must be 1-20"));
        }
        policy.recovery_codes_count = v as usize;
    }
    if let Some(v) = p.get("mfaRequiredRoles") {
        let roles: Vec<String> = serde_json::from_value(v.clone())
            .map_err(|_| ApiError::validation("mfaRequiredRoles must be an array of role names"))?;
        if !engine.roles_exist(&roles).map_err(ApiError::from)? {
            return Err(ApiError::validation(
                "One or more MFA-required roles do not exist",
            ));
        }
        policy.mfa_required_roles = roles;
    }
    in_tx(engine, |engine| {
        engine.set_auth_policy(&policy).map_err(ApiError::from)?;
        emit_aaa(
            engine,
            "molecule.security.policy_changed",
            "policy",
            "auth",
            &ctx,
            json!({"policyKind": "auth", "policyId": "auth"}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(&ctx.username, "policies.setAuth", "", "success", "");
    serde_json::to_value(policy).map_err(ApiError::from)
}

// ============================ AAA policies ============================

fn list_aaa_policies(engine: &Engine) -> Result<Vec<Value>, ApiError> {
    let mut stmt = engine
        .conn
        .prepare("SELECT id, name, description, rules_json, created_by, created_at, updated_at FROM aaa_policies ORDER BY name ASC")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, name, description, rules_json, created_by, created_at, updated_at) =
            row.map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "name": name, "description": description,
            "rules": serde_json::from_str::<Value>(&rules_json).unwrap_or(json!({})),
            "createdBy": created_by, "createdAt": created_at, "updatedAt": updated_at,
        }));
    }
    Ok(out)
}

fn aaa_policy_create(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "aaa.policies.create", Some("aaa.intent:write"))?;
    let name = p_str(params, "name")?.to_string();
    let description = p_opt_str(params, "description").unwrap_or("").to_string();
    let rules = params.get("rules").cloned().unwrap_or(json!({}));
    let id = crypto::new_uuid();
    let r = in_tx(engine, |engine| {
        let r = engine.conn.execute(
            "INSERT INTO aaa_policies(id, name, description, rules_json, created_by, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![id, name, description, rules.to_string(), ctx.username, now_str(), now_str()],
        );
        if r.is_err() {
            return Err(ApiError::validation(format!(
                "AAA policy already exists: {name}"
            )));
        }
        emit_aaa(
            engine,
            "molecule.security.policy_changed",
            "policy",
            &id,
            &ctx,
            json!({"policyKind": "aaa", "policyId": id, "policyName": name}),
        )?;
        Ok(())
    });
    r?;
    let _ = engine.audit(&ctx.username, "aaa.policies.create", &name, "success", "");
    Ok(
        json!({"id": id, "name": name, "description": description, "rules": rules, "createdBy": ctx.username}),
    )
}

fn aaa_policy_update(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "aaa.policies.update", Some("aaa.intent:write"))?;
    let id = p_str(params, "id")?.to_string();
    let exists: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM aaa_policies WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    if exists == 0 {
        return Err(ApiError::unknown(format!("AAA policy not found: {id}")));
    }
    let new_name = p_opt_str(params, "name").map(|s| s.to_string());
    let has_description = params.get("description").is_some();
    let has_rules = params.get("rules").is_some();
    let mut changed: Vec<&str> = Vec::new();
    if new_name.is_some() {
        changed.push("name");
    }
    if has_description {
        changed.push("description");
    }
    if has_rules {
        changed.push("rules");
    }
    in_tx(engine, |engine| {
        if let Some(name) = &new_name {
            engine
                .conn
                .execute(
                    "UPDATE aaa_policies SET name = ?1 WHERE id = ?2",
                    params![name, id],
                )
                .map_err(ApiError::from)?;
        }
        if let Some(description) = p_opt_str(params, "description") {
            engine
                .conn
                .execute(
                    "UPDATE aaa_policies SET description = ?1 WHERE id = ?2",
                    params![description, id],
                )
                .map_err(ApiError::from)?;
        }
        if let Some(rules) = params.get("rules") {
            engine
                .conn
                .execute(
                    "UPDATE aaa_policies SET rules_json = ?1 WHERE id = ?2",
                    params![rules.to_string(), id],
                )
                .map_err(ApiError::from)?;
        }
        engine
            .conn
            .execute(
                "UPDATE aaa_policies SET updated_at = ?1 WHERE id = ?2",
                params![now_str(), id],
            )
            .map_err(ApiError::from)?;
        emit_aaa(
            engine,
            "molecule.security.policy_changed",
            "policy",
            &id,
            &ctx,
            json!({"policyKind": "aaa", "policyId": id, "changedFields": changed}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(&ctx.username, "aaa.policies.update", &id, "success", "");
    let policies = list_aaa_policies(engine)?;
    policies
        .into_iter()
        .find(|p| p.get("id").and_then(|v| v.as_str()) == Some(id.as_str()))
        .ok_or_else(|| ApiError::unknown(format!("AAA policy not found: {id}")))
}

// ============================ approvals ============================

fn list_approvals(engine: &Engine) -> Result<Vec<Value>, ApiError> {
    let mut stmt = engine
        .conn
        .prepare("SELECT id, title, description, requested_by, status, reason, decided_by, created_at, decided_at FROM approvals ORDER BY created_at DESC")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, Option<String>>(8)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (
            id,
            title,
            description,
            requested_by,
            status,
            reason,
            decided_by,
            created_at,
            decided_at,
        ) = row.map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "title": title, "description": description,
            "requestedBy": requested_by, "status": status, "reason": reason,
            "decidedBy": decided_by, "createdAt": created_at, "decidedAt": decided_at,
        }));
    }
    Ok(out)
}

fn approvals_request(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "aaa.approvals.request", Some("aaa.apply:request"))?;
    let title = p_str(params, "title")?.to_string();
    let description = p_opt_str(params, "description").unwrap_or("").to_string();
    let id = crypto::new_uuid();
    in_tx(engine, |engine| {
        let _ = engine.conn.execute(
            "INSERT INTO approvals(id, title, description, requested_by, status, reason, decided_by, created_at, decided_at) VALUES (?1, ?2, ?3, ?4, 'pending', '', NULL, ?5, NULL)",
            params![id, title, description, ctx.username, now_str()],
        );
        emit_aaa(
            engine,
            "molecule.security.approval_requested",
            "approval",
            &id,
            &ctx,
            json!({"requestedBy": ctx.username}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(&ctx.username, "aaa.approvals.request", &id, "success", "");
    Ok(
        json!({"id": id, "title": title, "description": description, "requestedBy": ctx.username, "status": "pending"}),
    )
}

fn approvals_decide(engine: &Engine, params: &Value, status: &str) -> Result<Value, ApiError> {
    let method = if status == "approved" {
        "aaa.approvals.approve"
    } else {
        "aaa.approvals.reject"
    };
    let ctx = engine.require_session(params, method, Some("change:approve"))?;
    let id = p_str(params, "id")?.to_string();
    let reason = p_str(params, "reason")?.to_string();
    let row = engine
        .conn
        .query_row(
            "SELECT requested_by, status FROM approvals WHERE id = ?1",
            params![id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(ApiError::from)?;
    let (requested_by, cur) = match row {
        Some(r) => r,
        None => return Err(ApiError::unknown(format!("Approval not found: {id}"))),
    };
    if cur != "pending" {
        return Err(ApiError::validation(format!("Approval is already {cur}")));
    }
    // Engine-enforced separation of duties: no self-approval (and no
    // self-rejection either — the requester cannot decide their own request).
    if requested_by == ctx.username {
        let _ = engine.audit(
            &ctx.username,
            method,
            &id,
            "denied",
            "self-approval refused",
        );
        return Err(ApiError::denied(
            "You cannot decide your own approval request",
        ));
    }
    let event_type = if status == "approved" {
        "molecule.security.approval_approved"
    } else {
        "molecule.security.approval_rejected"
    };
    in_tx(engine, |engine| {
        let _ = engine.conn.execute(
            "UPDATE approvals SET status = ?1, reason = ?2, decided_by = ?3, decided_at = ?4 WHERE id = ?5",
            params![status, reason, ctx.username, now_str(), id],
        );
        emit_aaa(
            engine,
            event_type,
            "approval",
            &id,
            &ctx,
            json!({"requestedBy": requested_by, "decidedBy": ctx.username}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(&ctx.username, method, &id, "success", "");
    let approvals = list_approvals(engine)?;
    approvals
        .into_iter()
        .find(|a| a.get("id").and_then(|v| v.as_str()) == Some(id.as_str()))
        .ok_or_else(|| ApiError::unknown(format!("Approval not found: {id}")))
}

// ============================ TACACS+ / RADIUS ============================


/// Only these config keys may be stored or returned. Anything else
/// (sessionId from the flat request shape, sharedSecret/secret/
/// password/token keys, arbitrary caller JSON) is secret-bearing or
/// unknown and must never be persisted in config_json or echoed by
/// getConfig to aaa.intent:read holders.
fn sanitize_service_config(service: &str, config: &Value) -> Value {
    let allowed: &[&str] = if service == "tacacs" {
        &["enabled","port","timeoutSeconds","retries","singleConnection","serverGroups","protocolServer"]
    } else {
        &["enabled","port","authPort","accountingPort","timeoutSeconds","retries","serverGroups","protocolServer"]
    };
    let mut out = default_service_config(service);
    if let (Some(dst), Some(src)) = (out.as_object_mut(), config.as_object()) {
        for key in allowed {
            if let Some(v) = src.get(*key) { dst.insert(key.to_string(), v.clone()); }
        }
    }
    out
}

fn service_get_config(engine: &Engine, params: &Value, service: &str) -> Result<Value, ApiError> {
    let _ = engine.require_any(
        params,
        &format!("aaa.{service}.getConfig"),
        &["service:admin", "aaa.intent:read"],
    )?;
    let stored: Option<String> = engine
        .conn
        .query_row(
            "SELECT config_json FROM service_config WHERE service = ?1",
            params![service],
            |r| r.get(0),
        )
        .optional()
        .map_err(ApiError::from)?;
    match stored {
        // Legacy rows may contain sessionId/secret keys stored by
        // older builds: strip to the whitelist on every read so no
        // plaintext secret is ever returned.
        Some(v) => Ok(sanitize_service_config(service, &serde_json::from_str(&v).unwrap_or_else(|_| default_service_config(service)))),
        None => Ok(default_service_config(service)),
    }
}

fn service_set_config(engine: &Engine, params: &Value, service: &str) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        &format!("aaa.{service}.setConfig"),
        Some("service:admin"),
    )?;
    let config = params
        .get("config")
        .cloned()
        .unwrap_or_else(|| params.clone());
    if !config.is_object() {
        return Err(ApiError::validation("config must be an object"));
    }
    // Whitelist before storage: the flat request shape carries
    // sessionId, and callers could add secret keys — neither may be
    // persisted in plaintext config_json or echoed back.
    let config = sanitize_service_config(service, &config);
    in_tx(engine, |engine| {
        let _ = engine.conn.execute(
            "INSERT INTO service_config(service, config_json, updated_at) VALUES (?1, ?2, ?3) ON CONFLICT(service) DO UPDATE SET config_json = excluded.config_json, updated_at = excluded.updated_at",
            params![service, config.to_string(), now_str()],
        );
        // Config values are never emitted: they may hold shared
        // secrets (TACACS+/RADIUS keys). The event names the service
        // only.
        emit_aaa(
            engine,
            "molecule.network.aaa_config_changed",
            "aaa-config",
            service,
            &ctx,
            json!({"service": service}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        &format!("aaa.{service}.setConfig"),
        service,
        "success",
        "",
    );
    Ok(config)
}

fn client_json(
    id: &str,
    service: &str,
    name: &str,
    address: &str,
    enabled: bool,
    secret_configured: bool,
    created: &str,
    updated: &str,
) -> Value {
    // secretConfigured is the only secret state a read ever carries:
    // a boolean, never the plaintext (or ciphertext) value.
    json!({
        "id": id, "service": service, "name": name, "address": address,
        "enabled": enabled, "secretConfigured": secret_configured,
        "createdAt": created, "updatedAt": updated,
    })
}

fn service_list_clients(engine: &Engine, params: &Value, service: &str) -> Result<Value, ApiError> {
    let _ = engine.require_any(
        params,
        &format!("aaa.{service}.listClients"),
        &["service:admin", "aaa.intent:read"],
    )?;
    let mut stmt = engine
        .conn
        .prepare("SELECT id, name, address, enabled, created_at, updated_at, (secret_enc <> '') FROM clients WHERE service = ?1 ORDER BY name ASC")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map(params![service], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, i64>(6)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, name, address, enabled, created, updated, secret_configured) =
            row.map_err(ApiError::from)?;
        out.push(client_json(
            &id,
            service,
            &name,
            &address,
            enabled != 0,
            secret_configured != 0,
            &created,
            &updated,
        ));
    }
    Ok(Value::Array(out))
}

fn valid_ipv4(address: &str) -> bool {
    let parts: Vec<&str> = address.split('.').collect();
    if parts.len() != 4 {
        return false;
    }
    parts.iter().all(|p| {
        !p.is_empty()
            && p.len() <= 3
            && p.chars().all(|c| c.is_ascii_digit())
            && p.parse::<u16>().map(|n| n <= 255).unwrap_or(false)
    })
}

/// A-D4: a dotted-numeric address must be a valid IPv4 address —
/// `999.999.999.999` is not a hostname. Anything else is left to the
/// UI's hostname pattern (the engine does not resolve hostnames).
fn valid_client_address(address: &str) -> Result<(), ApiError> {
    if !address.is_empty()
        && address.chars().all(|c| c.is_ascii_digit() || c == '.')
        && !valid_ipv4(address)
    {
        return Err(ApiError::validation(format!(
            "Invalid client address: {address} is not a valid IPv4 address"
        )));
    }
    Ok(())
}

fn service_add_client(engine: &Engine, params: &Value, service: &str) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        &format!("aaa.{service}.addClient"),
        Some("service:admin"),
    )?;
    let name = p_str(params, "name")?.to_string();
    let address = p_str(params, "address")?.to_string();
    valid_client_address(&address)?;
    // A-D4: duplicate client names are rejected, as for users, roles
    // and AAA policies (unique per service).
    let existing: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM clients WHERE service = ?1 AND name = ?2",
            params![service, name],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    if existing > 0 {
        return Err(ApiError::validation(format!(
            "Client already exists: {name}"
        )));
    }
    // Write-only: the operator supplies the secret; the engine never
    // generates-and-returns plaintext (no return path exists).
    let secret = p_opt_str(params, "sharedSecret")
        .or_else(|| p_opt_str(params, "secret"))
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.to_string())
        .ok_or_else(|| ApiError::validation(
            "sharedSecret required: client secrets are write-only and never returned, so the operator must supply one",
        ))?;
    let id = crypto::new_uuid();
    let enc = engine
        .encrypt_value(secret.as_bytes())
        .map_err(ApiError::from)?;
    in_tx(engine, |engine| {
        let _ = engine.conn.execute(
            "INSERT INTO clients(id, service, name, address, secret_enc, enabled, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6, ?7)",
            params![id, service, name, address, enc, now_str(), now_str()],
        );
        emit_aaa(
            engine,
            "molecule.network.aaa_client_changed",
            "aaa-client",
            &id,
            &ctx,
            json!({"clientId": id, "service": service, "name": name, "address": address, "enabled": true, "action": "added"}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        &format!("aaa.{service}.addClient"),
        &name,
        "success",
        "",
    );
    // Metadata only — the secret value is never returned.
    Ok(client_json(&id, service, &name, &address, true, true, &now_str(), &now_str()))
}

fn service_update_client(
    engine: &Engine,
    params: &Value,
    service: &str,
) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        &format!("aaa.{service}.updateClient"),
        Some("service:admin"),
    )?;
    let id = p_str(params, "id")?.to_string();
    let exists: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM clients WHERE id = ?1 AND service = ?2",
            params![id, service],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    if exists == 0 {
        return Err(ApiError::unknown(format!("Client not found: {id}")));
    }
    let new_name = p_opt_str(params, "name").map(|s| s.to_string());
    if let Some(name) = &new_name {
        // A-D4: a rename must not collide with another client of the
        // same service.
        let clash: i64 = engine
            .conn
            .query_row(
                "SELECT COUNT(*) FROM clients WHERE service = ?1 AND name = ?2 AND id != ?3",
                params![service, name, id],
                |r| r.get(0),
            )
            .map_err(ApiError::from)?;
        if clash > 0 {
            return Err(ApiError::validation(format!(
                "Client already exists: {name}"
            )));
        }
    }
    let new_address = p_opt_str(params, "address").map(|s| s.to_string());
    if let Some(address) = &new_address {
        valid_client_address(address)?;
    }
    let new_enabled = params.get("enabled").and_then(|v| v.as_bool());
    let mut changed: Vec<&str> = Vec::new();
    if new_name.is_some() {
        changed.push("name");
    }
    if new_address.is_some() {
        changed.push("address");
    }
    if new_enabled.is_some() {
        changed.push("enabled");
    }
    in_tx(engine, |engine| {
        if let Some(name) = &new_name {
            engine
                .conn
                .execute(
                    "UPDATE clients SET name = ?1 WHERE id = ?2",
                    params![name, id],
                )
                .map_err(ApiError::from)?;
        }
        if let Some(address) = &new_address {
            engine
                .conn
                .execute(
                    "UPDATE clients SET address = ?1 WHERE id = ?2",
                    params![address, id],
                )
                .map_err(ApiError::from)?;
        }
        if let Some(enabled) = new_enabled {
            engine
                .conn
                .execute(
                    "UPDATE clients SET enabled = ?1 WHERE id = ?2",
                    params![if enabled { 1 } else { 0 }, id],
                )
                .map_err(ApiError::from)?;
        }
        engine
            .conn
            .execute(
                "UPDATE clients SET updated_at = ?1 WHERE id = ?2",
                params![now_str(), id],
            )
            .map_err(ApiError::from)?;
        let mut payload = json!({"clientId": id, "service": service, "action": "updated", "changedFields": changed});
        if let Some(name) = &new_name {
            payload["name"] = json!(name);
        }
        if let Some(address) = &new_address {
            payload["address"] = json!(address);
        }
        if let Some(enabled) = new_enabled {
            payload["enabled"] = json!(enabled);
        }
        emit_aaa(
            engine,
            "molecule.network.aaa_client_changed",
            "aaa-client",
            &id,
            &ctx,
            payload,
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        &format!("aaa.{service}.updateClient"),
        &id,
        "success",
        "",
    );
    let clients = service_list_clients(engine, params, service)?;
    clients
        .as_array()
        .and_then(|a| {
            a.iter()
                .find(|c| c.get("id").and_then(|v| v.as_str()) == Some(id.as_str()))
                .cloned()
        })
        .ok_or_else(|| ApiError::unknown(format!("Client not found: {id}")))
}

fn service_disable_client(
    engine: &Engine,
    params: &Value,
    service: &str,
) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        &format!("aaa.{service}.disableClient"),
        Some("service:admin"),
    )?;
    let id = p_str(params, "id")?.to_string();
    let changed = in_tx(engine, |engine| {
        let changed = engine
            .conn
            .execute(
                "UPDATE clients SET enabled = 0, updated_at = ?1 WHERE id = ?2 AND service = ?3",
                params![now_str(), id, service],
            )
            .map_err(ApiError::from)?;
        if changed > 0 {
            emit_aaa(
                engine,
                "molecule.network.aaa_client_changed",
                "aaa-client",
                &id,
                &ctx,
                json!({"clientId": id, "service": service, "action": "disabled", "enabled": false}),
            )?;
        }
        Ok(changed)
    })?;
    if changed == 0 {
        return Err(ApiError::unknown(format!("Client not found: {id}")));
    }
    let _ = engine.audit(
        &ctx.username,
        &format!("aaa.{service}.disableClient"),
        &id,
        "success",
        "",
    );
    Ok(json!({"disabled": true}))
}

fn service_rotate_client_secret(
    engine: &Engine,
    params: &Value,
    service: &str,
) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        &format!("aaa.{service}.rotateClientSecret"),
        Some("service:admin"),
    )?;
    let id = p_str(params, "id")?.to_string();
    let exists: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM clients WHERE id = ?1 AND service = ?2",
            params![id, service],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    if exists == 0 {
        return Err(ApiError::unknown(format!("Client not found: {id}")));
    }
    // Write-only rotation: operator supplies the replacement; the
    // engine never generates-and-returns plaintext.
    let secret = p_opt_str(params, "sharedSecret")
        .or_else(|| p_opt_str(params, "secret"))
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.to_string())
        .ok_or_else(|| ApiError::validation(
            "sharedSecret required: client secrets are write-only and never returned, so the operator must supply the replacement",
        ))?;
    let enc = engine
        .encrypt_value(secret.as_bytes())
        .map_err(ApiError::from)?;
    let rotated_at = now_str();
    in_tx(engine, |engine| {
        let _ = engine.conn.execute(
            "UPDATE clients SET secret_enc = ?1, updated_at = ?2 WHERE id = ?3",
            params![enc, rotated_at, id],
        );
        // Metadata only: the secret value never enters an event
        // and is never returned to the caller.
        emit_aaa(
            engine,
            "molecule.network.aaa_client_changed",
            "aaa-client",
            &id,
            &ctx,
            json!({"clientId": id, "service": service, "action": "secret-rotated", "rotatedAt": rotated_at}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        &format!("aaa.{service}.rotateClientSecret"),
        &id,
        "success",
        "",
    );
    // Metadata only — no plaintext secret in the response.
    Ok(json!({"id": id, "secretConfigured": true, "rotatedAt": rotated_at}))
}

fn accounting_rows(
    engine: &Engine,
    service: Option<&str>,
    username: Option<&str>,
) -> Result<Vec<Value>, ApiError> {
    let mut sql = String::from(
        "SELECT id, service, username, client, action, started_at, stopped_at, result, details_json FROM accounting WHERE 1=1",
    );
    let mut args: Vec<String> = Vec::new();
    if let Some(s) = service {
        sql.push_str(" AND service = ?");
        args.push(s.to_string());
    }
    if let Some(u) = username {
        sql.push_str(" AND username = ?");
        args.push(u.to_string());
    }
    sql.push_str(" ORDER BY started_at DESC LIMIT 500");
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let arg_refs: Vec<&dyn rusqlite::types::ToSql> = args
        .iter()
        .map(|a| a as &dyn rusqlite::types::ToSql)
        .collect();
    let rows = stmt
        .query_map(&arg_refs[..], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, String>(8)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, service, username, client, action, started, stopped, result, details) =
            row.map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "service": service, "username": username, "client": client,
            "action": action, "startedAt": started, "stoppedAt": stopped,
            "result": result,
            "details": serde_json::from_str::<Value>(&details).unwrap_or(json!({})),
        }));
    }
    Ok(out)
}

fn service_list_accounting(
    engine: &Engine,
    params: &Value,
    service: &str,
) -> Result<Value, ApiError> {
    let _ = engine.require_any(
        params,
        &format!("aaa.{service}.listAccounting"),
        &["service:admin", "audit:read", "aaa.intent:read"],
    )?;
    Ok(Value::Array(accounting_rows(
        engine,
        Some(service),
        p_opt_str(params, "username"),
    )?))
}

// ============================ server groups ============================

fn list_groups(engine: &Engine, params: &Value) -> Result<Vec<Value>, ApiError> {
    let service = p_opt_str(params, "service");
    let mut sql = String::from(
        "SELECT id, service, name, members_json, description, created_at FROM server_groups WHERE 1=1",
    );
    let mut args: Vec<String> = Vec::new();
    if let Some(s) = service {
        sql.push_str(" AND service = ?");
        args.push(s.to_string());
    }
    sql.push_str(" ORDER BY name ASC");
    let mut stmt = engine.conn.prepare(&sql).map_err(ApiError::from)?;
    let arg_refs: Vec<&dyn rusqlite::types::ToSql> = args
        .iter()
        .map(|a| a as &dyn rusqlite::types::ToSql)
        .collect();
    let rows = stmt
        .query_map(&arg_refs[..], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, service, name, members_json, description, created_at) =
            row.map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "service": service, "name": name,
            "members": serde_json::from_str::<Value>(&members_json).unwrap_or(json!([])),
            "description": description, "createdAt": created_at,
        }));
    }
    Ok(out)
}

fn groups_create(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "aaa.groups.create", Some("service:admin"))?;
    let service = p_str(params, "service")?.to_string();
    let name = p_str(params, "name")?.to_string();
    let description = p_opt_str(params, "description").unwrap_or("").to_string();
    let members = params.get("members").cloned().unwrap_or(json!([]));
    if !["tacacs", "radius"].contains(&service.as_str()) {
        return Err(ApiError::validation("service must be tacacs or radius"));
    }
    let id = crypto::new_uuid();
    in_tx(engine, |engine| {
        let _ = engine.conn.execute(
            "INSERT INTO server_groups(id, service, name, members_json, description, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, service, name, members.to_string(), description, now_str()],
        );
        emit_aaa(
            engine,
            "molecule.network.server_group_changed",
            "server-group",
            &id,
            &ctx,
            json!({"groupId": id, "service": service, "name": name, "members": members, "action": "created"}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(&ctx.username, "aaa.groups.create", &name, "success", "");
    Ok(
        json!({"id": id, "service": service, "name": name, "members": members, "description": description}),
    )
}

fn groups_update(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "aaa.groups.update", Some("service:admin"))?;
    let id = p_str(params, "id")?.to_string();
    let exists: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM server_groups WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    if exists == 0 {
        return Err(ApiError::unknown(format!("Server group not found: {id}")));
    }
    let new_name = p_opt_str(params, "name").map(|s| s.to_string());
    let new_description = p_opt_str(params, "description").map(|s| s.to_string());
    let new_members = params.get("members").cloned();
    let mut changed: Vec<&str> = Vec::new();
    if new_name.is_some() {
        changed.push("name");
    }
    if new_description.is_some() {
        changed.push("description");
    }
    if new_members.is_some() {
        changed.push("members");
    }
    in_tx(engine, |engine| {
        if let Some(name) = &new_name {
            engine
                .conn
                .execute(
                    "UPDATE server_groups SET name = ?1 WHERE id = ?2",
                    params![name, id],
                )
                .map_err(ApiError::from)?;
        }
        if let Some(description) = &new_description {
            engine
                .conn
                .execute(
                    "UPDATE server_groups SET description = ?1 WHERE id = ?2",
                    params![description, id],
                )
                .map_err(ApiError::from)?;
        }
        if let Some(members) = &new_members {
            engine
                .conn
                .execute(
                    "UPDATE server_groups SET members_json = ?1 WHERE id = ?2",
                    params![members.to_string(), id],
                )
                .map_err(ApiError::from)?;
        }
        let mut payload = json!({"groupId": id, "action": "updated", "changedFields": changed});
        if let Some(name) = &new_name {
            payload["name"] = json!(name);
        }
        if let Some(members) = &new_members {
            payload["members"] = members.clone();
        }
        emit_aaa(
            engine,
            "molecule.network.server_group_changed",
            "server-group",
            &id,
            &ctx,
            payload,
        )?;
        Ok(())
    })?;
    let _ = engine.audit(&ctx.username, "aaa.groups.update", &id, "success", "");
    let groups = list_groups(engine, &json!({}))?;
    groups
        .into_iter()
        .find(|g| g.get("id").and_then(|v| v.as_str()) == Some(id.as_str()))
        .ok_or_else(|| ApiError::unknown(format!("Server group not found: {id}")))
}

fn json_references(value: &Value, needles: &[&str]) -> bool {
    match value {
        Value::String(s) => needles.contains(&s.as_str()),
        Value::Array(items) => items.iter().any(|v| json_references(v, needles)),
        Value::Object(map) => map.values().any(|v| json_references(v, needles)),
        _ => false,
    }
}

fn groups_delete(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(params, "aaa.groups.delete", Some("service:admin"))?;
    let id = p_str(params, "id")?.to_string();
    // In-use check + delete + event in ONE transaction: checking
    // first and deleting later would let a config/policy reference
    // be inserted between check and delete, stranding it.
    let changed = in_tx(engine, |engine| {
        // In-use check: refuse while a service configuration or an AAA
        // policy still references this group (by id or by name — config
        // serverGroups entries are free text). Deleting first would
        // silently strand the reference.
        let group: Option<(String, String)> = engine
            .conn
            .query_row(
                "SELECT name, service FROM server_groups WHERE id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(ApiError::from)?;
        let Some((name, _service)) = group else {
            return Err(ApiError::unknown(format!("Server group not found: {id}")));
        };
        let needles = [id.as_str(), name.as_str()];
        let mut stmt = engine
            .conn
            .prepare("SELECT service, config_json FROM service_config")
            .map_err(ApiError::from)?;
        let configs = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(ApiError::from)?;
        for row in configs {
            let (service, config_json) = row.map_err(ApiError::from)?;
            let config: Value = serde_json::from_str(&config_json).unwrap_or(Value::Null);
            let referenced = config
                .get("serverGroups")
                .map(|groups| json_references(groups, &needles))
                .unwrap_or(false);
            if referenced {
                return Err(ApiError::conflict(format!(
                    "Server group {name} is in use by the {service} configuration; remove it there before deleting"
                )));
            }
        }
        drop(stmt);
        let mut stmt = engine
            .conn
            .prepare("SELECT name, rules_json FROM aaa_policies")
            .map_err(ApiError::from)?;
        let policies = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(ApiError::from)?;
        for row in policies {
            let (policy_name, rules_json) = row.map_err(ApiError::from)?;
            let rules: Value = serde_json::from_str(&rules_json).unwrap_or(Value::Null);
            if json_references(&rules, &needles) {
                return Err(ApiError::conflict(format!(
                    "Server group {name} is in use by AAA policy {policy_name}; remove it there before deleting"
                )));
            }
        }
        drop(stmt);
        let changed = engine
            .conn
            .execute("DELETE FROM server_groups WHERE id = ?1", params![id])
            .map_err(ApiError::from)?;
        if changed > 0 {
            emit_aaa(
                engine,
                "molecule.network.server_group_changed",
                "server-group",
                &id,
                &ctx,
                json!({"groupId": id, "action": "deleted"}),
            )?;
        }
        if changed == 0 {
            return Err(ApiError::unknown(format!("Server group not found: {id}")));
        }
        Ok(changed)
    })?;
    let _ = engine.audit(&ctx.username, "aaa.groups.delete", &id, "success", "");
    Ok(json!({"deleted": true}))
}

// ============================ accounting / decisions / events ============================

fn list_accounting(engine: &Engine, params: &Value) -> Result<Vec<Value>, ApiError> {
    accounting_rows(
        engine,
        p_opt_str(params, "service"),
        p_opt_str(params, "username"),
    )
}

fn list_access_decisions(engine: &Engine) -> Result<Vec<Value>, ApiError> {
    let mut stmt = engine
        .conn
        .prepare("SELECT id, actor, resource, decision, reason, timestamp FROM access_decisions ORDER BY timestamp DESC LIMIT 500")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, actor, resource, decision, reason, timestamp) = row.map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "actor": actor, "resource": resource,
            "decision": decision, "reason": reason, "timestamp": timestamp,
        }));
    }
    Ok(out)
}

fn list_security_events(engine: &Engine) -> Result<Vec<Value>, ApiError> {
    let mut stmt = engine
        .conn
        .prepare("SELECT id, event_type, severity, actor, detail, timestamp, acknowledged_by, acknowledged_at FROM security_events ORDER BY timestamp DESC LIMIT 500")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, Option<String>>(7)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, event_type, severity, actor, detail, timestamp, ack_by, ack_at) =
            row.map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "eventType": event_type, "severity": severity,
            "actor": actor, "detail": detail, "timestamp": timestamp,
            "acknowledgedBy": ack_by, "acknowledgedAt": ack_at,
        }));
    }
    Ok(out)
}

/// Step 13: `aaa.securityEvents.acknowledge` (Phase D open item —
/// security events were list-only). Records who acknowledged an
/// event and when (migration v15 columns); acknowledgement is an
/// operator triage marker, not a deletion — the event row stays.
/// Gated like the list (`audit:read` or `aaa.intent:read`). The
/// acknowledgement is audited and emitted as
/// `molecule.security.security_event_acknowledged`. Re-acknowledging
/// an already-acknowledged event updates the marker (idempotent in
/// effect: the latest acknowledgement wins).
fn acknowledge_security_event(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_any(
        params,
        "aaa.securityEvents.acknowledge",
        &["audit:read", "aaa.intent:read"],
    )?;
    let id = p_str(params, "id")?.to_string();
    let exists: i64 = engine
        .conn
        .query_row(
            "SELECT COUNT(*) FROM security_events WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )
        .map_err(ApiError::from)?;
    if exists == 0 {
        return Err(ApiError::unknown(format!("Security event not found: {id}")));
    }
    let at = now_str();
    in_tx(engine, |engine| {
        let _ = engine.conn.execute(
            "UPDATE security_events SET acknowledged_by = ?1, acknowledged_at = ?2 WHERE id = ?3",
            params![ctx.username, at, id],
        );
        emit_aaa(
            engine,
            "molecule.security.security_event_acknowledged",
            "security-event",
            &id,
            &ctx,
            json!({"recordId": id, "action": "acknowledged"}),
        )?;
        Ok(())
    })?;
    let _ = engine.audit(
        &ctx.username,
        "aaa.securityEvents.acknowledge",
        &id,
        "success",
        "",
    );
    let events = list_security_events(engine)?;
    events
        .into_iter()
        .find(|e| e.get("id").and_then(|v| v.as_str()) == Some(id.as_str()))
        .ok_or_else(|| ApiError::unknown(format!("Security event not found: {id}")))
}

// ============================ secrets ============================

fn list_secrets(engine: &Engine) -> Result<Vec<Value>, ApiError> {
    let mut stmt = engine
        .conn
        .prepare("SELECT id, name, kind, reference, created_by, created_at, updated_at FROM secrets ORDER BY name ASC")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
            ))
        })
        .map_err(ApiError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, name, kind, reference, created_by, created_at, updated_at) =
            row.map_err(ApiError::from)?;
        out.push(json!({
            "id": id, "name": name, "kind": kind, "reference": reference,
            "createdBy": created_by, "createdAt": created_at, "updatedAt": updated_at,
        }));
    }
    Ok(out)
}

fn secrets_create(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    // Vault Phase 1: the legacy surface delegates to the vault
    // (envelope-encrypted version 1); response stays metadata-only.
    let ctx = engine.require_session(
        params,
        "aaa.secrets.create",
        Some("secret:reference:manage"),
    )?;
    let name = p_str(params, "name")?.to_string();
    let kind = p_opt_str(params, "kind").unwrap_or("generic").to_string();
    let reference = p_opt_str(params, "reference").unwrap_or("").to_string();
    let value = zeroize::Zeroizing::new(p_str(params, "value")?.as_bytes().to_vec());
    let meta = crate::vault::create_secret(
        engine,
        &ctx.username,
        &name,
        &kind,
        &reference,
        &value,
        None,
        false,
    )?;
    Ok(json!({
        "id": meta["id"], "name": name, "kind": kind, "reference": reference,
        "createdBy": ctx.username,
    }))
}

fn secrets_rotate(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "aaa.secrets.rotate",
        Some("secret:reference:manage"),
    )?;
    let id = p_str(params, "id")?.to_string();
    let value = zeroize::Zeroizing::new(p_str(params, "value")?.as_bytes().to_vec());
    crate::vault::rotate_secret(engine, &ctx.username, &id, &value, None).map_err(|e| {
        if e.message.contains("not found") {
            ApiError::unknown(format!("Secret not found: {id}"))
        } else {
            e
        }
    })?;
    Ok(json!({"rotated": true}))
}

fn secrets_delete(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    let ctx = engine.require_session(
        params,
        "aaa.secrets.delete",
        Some("secret:reference:manage"),
    )?;
    let id = p_str(params, "id")?.to_string();
    // Deletion is blocked while bindings exist (vault D2); the
    // legacy surface counts as confirmed by the explicit call.
    crate::vault::delete_secret(engine, &ctx.username, &id, true).map_err(|e| {
        if e.message.contains("not found") {
            ApiError::unknown(format!("Secret not found: {id}"))
        } else {
            e
        }
    })?;
    Ok(json!({"deleted": true}))
}

fn settings_get(engine: &Engine, params: &Value) -> Result<Value, ApiError> {
    if let Some(key) = p_opt_str(params, "key") {
        let value = Engine::get_setting(&engine.conn, key).map_err(ApiError::from)?;
        return Ok(json!({
            "key": key,
            "value": value.and_then(|v| serde_json::from_str::<Value>(&v).ok()),
        }));
    }
    let mut stmt = engine
        .conn
        .prepare("SELECT key, value FROM settings ORDER BY key ASC")
        .map_err(ApiError::from)?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(ApiError::from)?;
    let mut map = Map::new();
    for row in rows {
        let (k, v) = row.map_err(ApiError::from)?;
        if k == "instance_id" {
            continue; // instance id is reported via app.getStatus, not settings.
        }
        map.insert(
            k,
            serde_json::from_str::<Value>(&v).unwrap_or(Value::String(v)),
        );
    }
    Ok(Value::Object(map))
}
