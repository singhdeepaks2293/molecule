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

/// Topic mapping, exactly per catalogue §11: one topic per family,
/// keyed by aggregate ID. Unknown families fall back to the incidents
/// topic only when the event type starts with `itsm.`; anything else
/// has no topic and is refused by the caller (never guessed).
pub fn topic_for(event_type: &str) -> Option<&'static str> {
    if event_type.starts_with("itsm.incident.") {
        Some("molecule.itsm.incidents.v1")
    } else if event_type.starts_with("itsm.change.") {
        Some("molecule.itsm.changes.v1")
    } else if event_type.starts_with("itsm.problem.") {
        Some("molecule.itsm.problems.v1")
    } else if event_type.starts_with("itsm.request.") || event_type.starts_with("itsm.task.") {
        Some("molecule.itsm.requests.v1")
    } else if event_type.starts_with("itsm.cmdb.") || event_type.starts_with("itsm.catalog.") {
        Some("molecule.itsm.cmdb.v1")
    } else if event_type.starts_with("itsm.sla.") {
        Some("molecule.itsm.sla.v1")
    } else if event_type.starts_with("itsm.approval.") {
        Some("molecule.itsm.approvals.v1")
    } else if event_type.starts_with("itsm.integration.") || event_type.starts_with("itsm.sync.") {
        Some("molecule.itsm.integrations.v1")
    } else if event_type.starts_with("molecule.workflow.") {
        Some("molecule.workflow.events.v1")
    } else if event_type.starts_with("itsm.notification.") {
        // Catalogue §11 assigns no topic to notification events; no
        // topic is guessed for them — the dispatcher treats a missing
        // topic as a terminal delivery failure, not a silent drop.
        None
    } else if event_type.starts_with("molecule.security.") {
        Some("molecule.security.events.v1")
    } else if event_type.starts_with("molecule.network.") {
        Some("molecule.network.events.v1")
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
        assert_eq!(topic_for("something.else"), None);
    }
}
