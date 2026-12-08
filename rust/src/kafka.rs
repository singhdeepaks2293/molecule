//! Kafka producer trait (ITSM Step 5).
//!
//! Kafka is a *transport*, never a workflow engine and never storage of
//! record (event architecture doc §6; S-10 decision). The local SQLite
//! outbox remains authoritative; the producer publishes outbox events
//! to Kafka only when a broker is configured.
//!
//! No Kafka client crate is approved in this phase, so there is no real
//! producer implementation here — only the trait and a `NoopProducer`
//! that honestly reports "not configured". A real client (`rdkafka` or
//! a pure-Rust client) is a separate, separately approved decision; the
//! `kafka` Cargo feature flag exists for it but has no dependencies
//! behind it. No broker is ever contacted by this module, in tests or
//! by default: `publish` on the no-op producer fails closed with
//! [`KafkaError::NotConfigured`], and `events.kafka.status` reports
//! `configured-no-client` (never `connected`) when a broker is
//! configured but no client exists.

use std::fmt;

/// Errors from a Kafka producer. Terminal vs. retryable matters to the
/// dispatcher: [`KafkaError::NotConfigured`] and
/// [`KafkaError::Unsupported`] are terminal (no retry storm), network /
/// broker errors are retryable.
// The variants a real producer will construct are part of the
// producer contract (see the trait below); the NoopProducer only ever
// yields NoClient, so dead-code is expected for the rest in this phase.
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KafkaError {
    /// No broker is configured.
    NotConfigured,
    /// A broker is configured but no client crate is compiled in, so
    /// nothing can be published. Honest, not a connectivity failure.
    NoClient,
    /// The broker is unreachable / the publish was rejected transiently.
    Unavailable(String),
    /// The topic or payload is not supported by this producer.
    Unsupported(String),
}

impl fmt::Display for KafkaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KafkaError::NotConfigured => write!(f, "kafka is not configured"),
            KafkaError::NoClient => write!(
                f,
                "kafka broker is configured but no Kafka client is compiled in (configured-no-client); events accumulate in the outbox"
            ),
            KafkaError::Unavailable(msg) => write!(f, "kafka broker unavailable: {msg}"),
            KafkaError::Unsupported(msg) => write!(f, "kafka publish unsupported: {msg}"),
        }
    }
}

impl std::error::Error for KafkaError {}

/// Health of a Kafka producer, in the vocabulary `events.kafka.status`
/// reports. `Connected` is unreachable in this phase (no client crate);
/// it exists so a future real producer can report it honestly.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KafkaHealth {
    NotConfigured,
    ConfiguredNoClient,
    Connected,
    Degraded,
    Unavailable,
}

impl KafkaHealth {
    pub fn as_str(self) -> &'static str {
        match self {
            KafkaHealth::NotConfigured => "not-configured",
            KafkaHealth::ConfiguredNoClient => "configured-no-client",
            KafkaHealth::Connected => "connected",
            KafkaHealth::Degraded => "degraded",
            KafkaHealth::Unavailable => "unavailable",
        }
    }
}

/// The Kafka producer contract. `publish` sends one event envelope
/// (already-serialized JSON) to `topic` with `key` as the partition
/// key (aggregate ID — per-aggregate order within a partition,
/// catalogue §11). Implementations must never log or return secret
/// material; payloads are already redacted at emission time.
pub trait KafkaProducer {
    fn publish(&self, topic: &str, key: &str, payload: &str) -> Result<(), KafkaError>;
    fn health(&self) -> KafkaHealth;
}

/// The only producer in this phase: publishes nothing, and says so.
/// Used whenever Kafka is not configured, and also when a broker *is*
/// configured — because without a client crate there is still nothing
/// that can publish. The dispatcher treats its error as a delivery
/// failure (retryable up to the DLQ bound), never as a success.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopProducer;

impl KafkaProducer for NoopProducer {
    fn publish(&self, _topic: &str, _key: &str, _payload: &str) -> Result<(), KafkaError> {
        Err(KafkaError::NoClient)
    }

    fn health(&self) -> KafkaHealth {
        KafkaHealth::ConfiguredNoClient
    }
}

/// Topic mapping, exactly per catalogue §11 as expanded 2026-12-02
/// (Kafka catalogue expansion): one topic per family, keyed by
/// aggregate ID. Unknown families fall back to the incidents
/// topic only when the event type starts with `itsm.`; anything else
/// has no topic and is refused by the caller (never guessed).
///
/// The 2026-12-02 expansion splits two previously shared topics:
/// `itsm.sync.*` moves from `molecule.itsm.integrations.v1` to
/// `molecule.itsm.sync.v1`, and `itsm.catalog.*` moves from
/// `molecule.itsm.cmdb.v1` to `molecule.itsm.catalog.v1` (4 sync + 2
/// catalog already-registered events change topic). This is safe
/// because no producer exists and no broker has ever carried these
/// topics — there are no live streams to migrate. Four previously
/// unmapped families gain topics: knowledge, customfields,
/// notifications, webhooks. 11 topics -> 17; zero registered events
/// are unmapped. Step 16 (migration v18) registers the Relay family
/// (58 events) and maps it: molecule.relay.job.* ->
/// molecule.relay.jobs.v1, all other molecule.relay.* ->
/// molecule.relay.events.v1. 17 topics -> 19. Step 17 (migration
/// v19) registers the Checks family (16 events) and maps it:
/// molecule.checks.* and molecule.textfsm.* ->
/// molecule.itsm.checks.v1. 19 topics -> 20. Step 17 release
/// (migration v20) registers `molecule.relay.credential_rotated`
/// (1 event); it maps by the existing `molecule.relay.*` prefix
/// to `molecule.relay.events.v1`, so no kafka.rs change and no
/// new topic — still 20 topics. The remaining §5
/// proposed families (discovery, monitoring, topology, automation,
/// assets, identity, PAM, securityops) are catalogue-only and are
/// NOT mapped here.
pub fn topic_for(event_type: &str) -> Option<&'static str> {
    if event_type.starts_with("itsm.incident.") {
        Some("molecule.itsm.incidents.v1")
    } else if event_type.starts_with("itsm.change.") {
        Some("molecule.itsm.changes.v1")
    } else if event_type.starts_with("itsm.problem.") {
        Some("molecule.itsm.problems.v1")
    } else if event_type.starts_with("itsm.request.") || event_type.starts_with("itsm.task.") {
        Some("molecule.itsm.requests.v1")
    } else if event_type.starts_with("itsm.cmdb.") {
        Some("molecule.itsm.cmdb.v1")
    } else if event_type.starts_with("itsm.catalog.") {
        Some("molecule.itsm.catalog.v1")
    } else if event_type.starts_with("itsm.sla.") {
        Some("molecule.itsm.sla.v1")
    } else if event_type.starts_with("itsm.approval.") {
        Some("molecule.itsm.approvals.v1")
    } else if event_type.starts_with("itsm.integration.") {
        Some("molecule.itsm.integrations.v1")
    } else if event_type.starts_with("itsm.sync.") {
        Some("molecule.itsm.sync.v1")
    } else if event_type.starts_with("itsm.knowledge.") {
        Some("molecule.itsm.knowledge.v1")
    } else if event_type.starts_with("itsm.customfield.") {
        Some("molecule.itsm.customfields.v1")
    } else if event_type.starts_with("itsm.notification.") {
        // Approved direction (2026-12-01 resolution, decision 8):
        // notifications have their own topic. Registration only —
        // no notification service emits yet and no producer exists.
        Some("molecule.itsm.notifications.v1")
    } else if event_type.starts_with("itsm.webhook.") {
        Some("molecule.itsm.webhooks.v1")
    } else if event_type.starts_with("molecule.workflow.") {
        Some("molecule.workflow.events.v1")
    } else if event_type.starts_with("molecule.security.") {
        Some("molecule.security.events.v1")
    } else if event_type.starts_with("molecule.network.") {
        Some("molecule.network.events.v1")
    } else if event_type.starts_with("molecule.relay.job.") {
        // Step 16 (D7): job lifecycle events have their own topic.
        Some("molecule.relay.jobs.v1")
    } else if event_type.starts_with("molecule.relay.") {
        // Step 16 (D7): node/group/worker/runtime/evidence relay
        // events share the relay events topic.
        Some("molecule.relay.events.v1")
    } else if event_type.starts_with("molecule.checks.")
        || event_type.starts_with("molecule.textfsm.")
    {
        // Step 17 (v19): check packs, check runs and TextFSM
        // templates share the checks topic.
        Some("molecule.itsm.checks.v1")
    } else if event_type.starts_with("molecule.qapp.") {
        // Qapp (#31): definition/run lifecycle events.
        Some("molecule.qapp.events.v1")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noop_producer_fails_closed_and_never_claims_connected() {
        let p = NoopProducer;
        assert_eq!(p.health(), KafkaHealth::ConfiguredNoClient);
        assert_eq!(
            p.publish("molecule.itsm.incidents.v1", "INC-1", "{}"),
            Err(KafkaError::NoClient)
        );
    }

    #[test]
    fn topic_mapping_matches_catalogue_section_11() {
        assert_eq!(
            topic_for("itsm.incident.created"),
            Some("molecule.itsm.incidents.v1")
        );
        assert_eq!(
            topic_for("itsm.change.approved"),
            Some("molecule.itsm.changes.v1")
        );
        assert_eq!(
            topic_for("itsm.cmdb.ci.created"),
            Some("molecule.itsm.cmdb.v1")
        );
        assert_eq!(topic_for("itsm.sla.breached"), Some("molecule.itsm.sla.v1"));
        assert_eq!(
            topic_for("itsm.approval.requested"),
            Some("molecule.itsm.approvals.v1")
        );
        assert_eq!(
            topic_for("molecule.security.login_succeeded"),
            Some("molecule.security.events.v1")
        );
        assert_eq!(
            topic_for("molecule.network.aaa_client_changed"),
            Some("molecule.network.events.v1")
        );
        assert_eq!(
            topic_for("molecule.workflow.started"),
            Some("molecule.workflow.events.v1")
        );
        assert_eq!(
            topic_for("molecule.workflow.step_failed"),
            Some("molecule.workflow.events.v1")
        );
        // Step 17 (v19): the Checks family shares one topic.
        assert_eq!(
            topic_for("molecule.checks.pack_created"),
            Some("molecule.itsm.checks.v1")
        );
        assert_eq!(
            topic_for("molecule.checks.run_completed"),
            Some("molecule.itsm.checks.v1")
        );
        assert_eq!(
            topic_for("molecule.textfsm.template_published"),
            Some("molecule.itsm.checks.v1")
        );
        assert_eq!(topic_for("something.else"), None);
    }

    #[test]
    fn topic_mapping_expansion_2026_12_02() {
        // Sync/catalog splits: 6 already-registered events move topics
        // (safe: no producer exists, no broker ever carried them).
        // The 4 sync movers: quarantined, record_created,
        // record_synchronized, conflict_resolved. The 2 catalog
        // movers: created, updated.
        assert_eq!(
            topic_for("itsm.sync.quarantined"),
            Some("molecule.itsm.sync.v1")
        );
        assert_eq!(
            topic_for("itsm.sync.record_synchronized"),
            Some("molecule.itsm.sync.v1")
        );
        assert_eq!(
            topic_for("itsm.integration.sync_started"),
            Some("molecule.itsm.integrations.v1")
        );
        assert_eq!(
            topic_for("itsm.catalog.created"),
            Some("molecule.itsm.catalog.v1")
        );
        assert_eq!(
            topic_for("itsm.catalog.updated"),
            Some("molecule.itsm.catalog.v1")
        );
        assert_eq!(
            topic_for("itsm.cmdb.ci.created"),
            Some("molecule.itsm.cmdb.v1")
        );
        // Previously unmapped families now map to exactly one topic.
        assert_eq!(
            topic_for("itsm.knowledge.submitted_for_review"),
            Some("molecule.itsm.knowledge.v1")
        );
        assert_eq!(
            topic_for("itsm.customfield.definition_published"),
            Some("molecule.itsm.customfields.v1")
        );
        assert_eq!(
            topic_for("itsm.notification.delivery.started"),
            Some("molecule.itsm.notifications.v1")
        );
        assert_eq!(
            topic_for("itsm.webhook.validated"),
            Some("molecule.itsm.webhooks.v1")
        );
        // §5 proposed families are catalogue-only: NOT mapped here.
        // (Relay left this list in Step 16: v18 registers it and
        // topic_for maps it — see the relay arms above.)
        assert_eq!(topic_for("molecule.discovery.run.started"), None);
        assert_eq!(topic_for("molecule.monitoring.alert.created"), None);
        assert_eq!(topic_for("molecule.topology.graph.rebuild_started"), None);
        assert_eq!(topic_for("molecule.automation.run.created"), None);
        assert_eq!(topic_for("itsm.asset.created"), None);
        assert_eq!(topic_for("molecule.identity.joiner_started"), None);
        assert_eq!(topic_for("molecule.pam.requested"), None);
        assert_eq!(topic_for("molecule.securityops.finding.created"), None);
    }

    #[test]
    fn topic_mapping_relay_2026_12_02() {
        // Step 16 (D7): the v18 Relay family is registered and
        // mapped — job lifecycle events on their own topic, every
        // other relay event on the relay events topic.
        assert_eq!(
            topic_for("molecule.relay.job.created"),
            Some("molecule.relay.jobs.v1")
        );
        assert_eq!(
            topic_for("molecule.relay.job.cancelled"),
            Some("molecule.relay.jobs.v1")
        );
        assert_eq!(
            topic_for("molecule.relay.node.enrolled"),
            Some("molecule.relay.events.v1")
        );
        assert_eq!(
            topic_for("molecule.relay.group_created"),
            Some("molecule.relay.events.v1")
        );
        assert_eq!(
            topic_for("molecule.relay.evidence_stored"),
            Some("molecule.relay.events.v1")
        );
        assert_eq!(
            topic_for("molecule.relay.worker_crashed"),
            Some("molecule.relay.events.v1")
        );
        assert_eq!(
            topic_for("molecule.relay.host_key_mismatch"),
            Some("molecule.relay.events.v1")
        );
        // The itsm.cmdb.* relay-side events stay on the CMDB topic.
        assert_eq!(
            topic_for("itsm.cmdb.endpoint_created"),
            Some("molecule.itsm.cmdb.v1")
        );
    }

    /// Aggregate derivation, mirroring scripts/generate-event-catalogue.py
    /// `aggregate_for` exactly. The catalogue test below fails if the
    /// generator and this function ever disagree about an event.
    fn expected_aggregate(event_type: &str) -> &'static str {
        if event_type.starts_with("itsm.incident.") {
            "incident"
        } else if event_type.starts_with("itsm.change.") {
            "change"
        } else if event_type.starts_with("itsm.problem.") {
            "problem"
        } else if event_type.starts_with("itsm.request.") {
            "request"
        } else if event_type.starts_with("itsm.task.") {
            "task"
        } else if event_type.starts_with("itsm.cmdb.ci.") {
            "ci"
        } else if event_type.starts_with("itsm.cmdb.class_") {
            "cmdb_class"
        } else if event_type.starts_with("itsm.cmdb.relationship") {
            "cmdb_relationship"
        } else if event_type.starts_with("itsm.cmdb.") {
            "ci"
        } else if event_type.starts_with("itsm.catalog.") {
            "catalog_item"
        } else if event_type.starts_with("itsm.sla.") {
            if event_type.contains("policy") {
                "sla_policy"
            } else {
                "sla_instance"
            }
        } else if event_type.starts_with("itsm.approval.") {
            "approval"
        } else if event_type.starts_with("itsm.integration.") {
            "integration_instance"
        } else if event_type.starts_with("itsm.sync.record_")
            || event_type.starts_with("itsm.sync.field_conflict")
        {
            "sync_record"
        } else if event_type.starts_with("itsm.sync.") {
            "sync_run"
        } else if event_type.starts_with("itsm.knowledge.") {
            "article"
        } else if event_type.starts_with("itsm.customfield.") {
            "definition"
        } else if event_type.starts_with("itsm.notification.") {
            "notification"
        } else if event_type.starts_with("itsm.webhook.") {
            "webhook_event"
        } else if event_type.starts_with("molecule.workflow.definition_")
            || event_type == "molecule.workflow.version_activated"
        {
            "definition"
        } else if event_type.starts_with("molecule.workflow.") {
            "instance"
        } else if event_type.starts_with("molecule.security.session_") {
            "session"
        } else if event_type.starts_with("molecule.security.user_") {
            "user"
        } else if event_type.starts_with("molecule.security.role_") {
            "role"
        } else if event_type.starts_with("molecule.security.secret_") {
            "secret"
        } else if event_type.starts_with("molecule.security.policy_") {
            "policy"
        } else if event_type.starts_with("molecule.security.api_credential_") {
            "api_credential"
        } else if event_type.starts_with("molecule.security.permission_") {
            "permission"
        } else if event_type.starts_with("molecule.security.") {
            "user"
        } else if event_type.starts_with("molecule.network.aaa_intent_") {
            "aaa_intent"
        } else if event_type.starts_with("molecule.network.aaa_") {
            "aaa_config"
        } else if event_type.starts_with("molecule.network.") {
            "device"
        } else if event_type.starts_with("molecule.relay.node.") {
            "relay_node"
        } else if event_type.starts_with("molecule.relay.group.") {
            "relay_group"
        } else if event_type.starts_with("molecule.relay.job.") {
            "relay_job"
        } else if event_type.starts_with("molecule.relay.group_") {
            // Step 16 (v18 underscore forms): group_created,
            // group_updated, group_member_added, group_member_removed.
            "relay_group"
        } else if event_type == "molecule.relay.evidence_stored" {
            "relay_job"
        } else if event_type.starts_with("molecule.relay.worker_")
            || event_type.starts_with("molecule.relay.runtime_")
            || event_type == "molecule.relay.capability_changed"
        {
            "relay_node"
        } else if event_type == "molecule.relay.suspended" || event_type == "molecule.relay.resumed"
        {
            "relay_group"
        } else if event_type.starts_with("molecule.qapp.") {
            "qapp"
        } else if event_type.starts_with("molecule.checks.pack_") {
            "check_pack"
        } else if event_type.starts_with("molecule.checks.") {
            "check_run"
        } else if event_type.starts_with("molecule.textfsm.") {
            "textfsm_template"
        } else if event_type == "molecule.relay.endpoint_changed"
            || event_type == "molecule.relay.credential_ref_changed"
            // Step 17 release (v20): the rotation event is
            // CI-scoped, like credential_ref_changed.
            || event_type == "molecule.relay.credential_rotated"
            || event_type.starts_with("molecule.relay.host_key_")
        {
            "ci"
        } else if event_type.starts_with("molecule.discovery.scope.") {
            "discovery_scope"
        } else if event_type.starts_with("molecule.discovery.run.") {
            "discovery_run"
        } else if event_type.starts_with("molecule.discovery.target.") {
            "discovery_target"
        } else if event_type.starts_with("molecule.discovery.") {
            "discovery_run"
        } else if event_type.starts_with("molecule.monitoring.source_") {
            "monitoring_source"
        } else if event_type.starts_with("molecule.monitoring.alert.") {
            "alert"
        } else if event_type.starts_with("molecule.monitoring.threshold.") {
            "monitoring_threshold"
        } else if event_type.starts_with("molecule.monitoring.maintenance_suppression.") {
            "maintenance_suppression"
        } else if event_type.starts_with("molecule.monitoring.") {
            "monitoring_source"
        } else if event_type.starts_with("molecule.topology.graph.") {
            "graph_revision"
        } else if event_type.starts_with("molecule.topology.relationship.") {
            "topology_relationship"
        } else if event_type.starts_with("molecule.topology.dependency.") {
            "service_dependency"
        } else if event_type.starts_with("molecule.topology.service.") {
            "service"
        } else if event_type.starts_with("molecule.topology.") {
            "graph_revision"
        } else if event_type.starts_with("molecule.automation.run.") {
            "automation_run"
        } else if event_type.starts_with("molecule.automation.plan.")
            || event_type.starts_with("molecule.automation.diff.")
        {
            "automation_plan"
        } else if event_type.starts_with("molecule.automation.remediation.") {
            "remediation"
        } else if event_type.starts_with("molecule.automation.") {
            "automation_run"
        } else if event_type.starts_with("itsm.asset.") {
            "asset"
        } else if event_type.starts_with("molecule.identity.") {
            "identity"
        } else if event_type.starts_with("molecule.pam.session_") {
            "pam_session"
        } else if event_type.starts_with("molecule.pam.") {
            "pam_request"
        } else if event_type.starts_with("molecule.securityops.finding.") {
            "finding"
        } else if event_type.starts_with("molecule.securityops.case.") {
            "case"
        } else if event_type.starts_with("molecule.securityops.indicator.") {
            "indicator"
        } else if event_type.starts_with("molecule.securityops.policy_violation.") {
            "policy_violation"
        } else if event_type.starts_with("molecule.securityops.response.") {
            "response_action"
        } else if event_type.starts_with("molecule.securityops.") {
            "finding"
        } else {
            "unknown"
        }
    }

    /// A catalogue payload field is forbidden when it names secret
    /// material (same rule as events::is_secret_key) or is a free-text
    /// / config / command marker. Mirrors the generator's filter.
    fn catalogue_field_forbidden(field: &str) -> bool {
        let k = field.to_ascii_lowercase();
        k.contains("password")
            || k.contains("secret")
            || k.contains("token")
            || k.contains("seed")
            || k.contains("apikey")
            || k == "key"
            || k.ends_with("_key")
            || k.ends_with("key_id")
            || matches!(
                k.as_str(),
                "body"
                    | "description"
                    | "notes"
                    | "command"
                    | "commandtext"
                    | "output"
                    | "deviceoutput"
                    | "config"
                    | "fullconfig"
                    | "freetext"
            )
    }

    #[test]
    fn catalogue_matches_registry_and_topics() {
        // The committed machine-checkable catalogue
        // (rust/event_catalogue.json, generated by
        // scripts/generate-event-catalogue.py) must agree with the
        // registry and with topic_for() — this test fails on any
        // divergence, so the catalogue can never silently drift.
        let raw = include_str!("../event_catalogue.json");
        let catalogue: Vec<serde_json::Value> =
            serde_json::from_str(raw).expect("event_catalogue.json must parse");
        assert_eq!(catalogue.len(), 564, "catalogue must hold 564 entries");

        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::migrations::run_migrations(&mut conn).unwrap();
        assert_eq!(crate::migrations::latest_version(), 34);
        let mut stmt = conn
            .prepare("SELECT event_type FROM event_schemas ORDER BY event_type")
            .unwrap();
        let registry: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(registry.len(), 439, "registry must hold 439 types");

        let by_event: std::collections::HashMap<&str, &serde_json::Value> = catalogue
            .iter()
            .map(|e| (e["event"].as_str().unwrap(), e))
            .collect();
        assert_eq!(by_event.len(), 564, "catalogue event names must be unique");

        let mut emitted = 0usize;
        let mut not_yet = 0usize;
        let mut proposed = 0usize;
        let mut topics = std::collections::HashSet::new();
        for event_type in &registry {
            let entry = by_event
                .get(event_type.as_str())
                .unwrap_or_else(|| panic!("registered event {event_type} has no catalogue entry"));
            let status = entry["emission_status"].as_str().unwrap();
            assert!(
                matches!(status, "emitted" | "registered_not_yet_emitted"),
                "{event_type}: registered entries must be emitted or registered_not_yet_emitted, got {status}"
            );
            match status {
                "emitted" => emitted += 1,
                _ => not_yet += 1,
            }
            assert_eq!(
                entry["topic"].as_str().unwrap(),
                topic_for(event_type).unwrap_or_else(|| panic!(
                    "{event_type}: registered event has no topic in topic_for()"
                )),
                "{event_type}: catalogue topic must match topic_for()"
            );
            topics.insert(entry["topic"].as_str().unwrap().to_string());
            assert_eq!(
                entry["aggregate"].as_str().unwrap(),
                expected_aggregate(event_type),
                "{event_type}: catalogue aggregate disagrees with the derivation rule"
            );
            assert_eq!(
                entry["schema_id"].as_str().unwrap(),
                format!("{event_type}/v1"),
                "{event_type}: schema_id must be <event>/v1"
            );
            assert!(
                !entry["local_only"].as_bool().unwrap(),
                "{event_type}: no registered event may be local_only after the expansion"
            );
            assert!(
                entry["exportable"].as_bool().unwrap(),
                "{event_type}: registered events are exportable"
            );
            let allowlist = entry["payload_allowlist"].as_array().unwrap();
            assert!(
                !allowlist.is_empty(),
                "{event_type}: payload allowlist must not be empty"
            );
            for f in allowlist {
                let f = f.as_str().unwrap();
                assert!(
                    !catalogue_field_forbidden(f),
                    "{event_type}: payload allowlist contains forbidden field '{f}'"
                );
            }
            assert!(
                !entry["partition_key"].as_str().unwrap().is_empty(),
                "{event_type}: partition key must be set"
            );
        }
        assert_eq!(topics.len(), 21, "21 topics for registered events");
        // Step 17 release (v20): molecule.relay.credential_rotated
        // is emitted, so emitted goes 212 -> 213; not-yet-emitted
        // stays 211; total 423 -> 424.
        // Phase 2 W1 (v25): 5 new workflow event types registered
        // (node.uncertain, node.reconciled, compensation.started/
        // .completed, recovered), all registered_not_yet_emitted, so
        // not-yet goes 211 -> 216; total 424 -> 429; emitted stays 213.
        // Phase 2 W8 (v26): compensation.unblocked registered (+1
        // registered, +1 catalogue entry) and the Phase 2 dotted
        // events become real — node.uncertain, node.reconciled,
        // compensation.started/.completed, recovered, and
        // step_compensated (emitted since W5, catalogue stale until
        // now) flip to emitted (+6 emitted), while the Step 14
        // underscore compensation_started/completed stop being
        // emitted (the dotted names replace them on the
        // compensation path — the W1 near-collision, resolved) and
        // flip to registered_not_yet_emitted (+2 not-yet). Emitted
        // 213 -> 218, not-yet 216 -> 212, total 429 -> 430
        // registered / 554 -> 555 catalogue.
        assert_eq!(emitted, 227, "227 registered events are emitted"); // +6 vault (v29), +3 qapp (v34)
        assert_eq!(
            not_yet, 212,
            "212 registered events are registered, not yet emitted"
        );

        for entry in &catalogue {
            let status = entry["emission_status"].as_str().unwrap();
            let event_type = entry["event"].as_str().unwrap();
            if status == "proposed" {
                proposed += 1;
                assert!(
                    !registry.iter().any(|r| r == event_type),
                    "{event_type}: proposed entries must NOT exist in event_schemas"
                );
                assert!(
                    !entry["exportable"].as_bool().unwrap(),
                    "{event_type}: proposed entries are not exportable yet"
                );
                assert_eq!(
                    entry["gate"].as_str().unwrap(),
                    "awaiting domain state-machine approval",
                    "{event_type}: proposed entries carry the domain gate"
                );
                assert!(
                    !entry["topic"].as_str().unwrap().is_empty(),
                    "{event_type}: proposed entries still name their proposed topic"
                );
            }
        }
        assert_eq!(proposed, 125, "125 §5 proposed entries");

        // Audit decisions (§1–§2): the 4 drops are in neither the
        // registry nor the catalogue; step_skipped is registered but
        // never wired; the 9 wired §4 events are emitted; the §5
        // canonical names are recorded, not silently renamed.
        for dropped in [
            "itsm.cmdb.ci.discovered",
            "itsm.cmdb.ci.reconciliation_conflict",
            "itsm.sync.record_quarantined",
            "itsm.customfield.definition_deprecated",
        ] {
            assert!(
                !registry.iter().any(|r| r == dropped),
                "dropped event {dropped} must not be registered"
            );
            assert!(
                !by_event.contains_key(dropped),
                "dropped event {dropped} must not be in the catalogue"
            );
        }
        assert_eq!(
            by_event["molecule.workflow.step_skipped"]["emission_status"]
                .as_str()
                .unwrap(),
            "registered_not_yet_emitted",
            "step_skipped is registered but never wired (OPEN-14-5)"
        );
        for wired in [
            "itsm.sla.paused",
            "itsm.sla.resumed",
            "itsm.knowledge.submitted_for_review",
            "itsm.knowledge.archived",
            "itsm.knowledge.expired",
            "itsm.knowledge.feedback_recorded",
            "molecule.security.session_created",
            "itsm.approval.delegated",
            "itsm.integration.instance_updated",
        ] {
            assert_eq!(
                by_event[wired]["emission_status"].as_str().unwrap(),
                "emitted",
                "wired event {wired} must be marked emitted"
            );
        }
        assert_eq!(
            by_event["molecule.automation.diff.generated"]["canonical_event"]
                .as_str()
                .unwrap(),
            "molecule.automation.diff_computed"
        );
        assert!(
            by_event["molecule.relay.job.progressed"]
                .get("canonical_event")
                .is_none(),
            "job.progressed is not adopted — no canonical event"
        );
        assert_eq!(
            by_event["molecule.relay.group.created"]["canonical_event"]
                .as_str()
                .unwrap(),
            "molecule.relay.group_created"
        );
    }
}
