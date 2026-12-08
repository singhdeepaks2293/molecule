import { useCallback, useEffect, useState } from "react";
import { Badge, Card, PageHeader } from "../components/primitives";
import { ErrorState, LoadingState, Skeleton } from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { getApi, isDesignPreview } from "../lib/api";
import type { AccessDecision as EngineAccessDecision, ApiError } from "../../shared/ipc";
import { ObservabilitySecondary, ObservabilityStaleBanner, ObservabilityWorkspace, useObservabilityLoad } from "./ObservabilityWorkspace";

/** Engine decisions map onto the display shape: `actor` is the
 *  subject, `resource` is the resource, and the engine verdict
 *  ("allow" / "deny") is the decision. The engine records no policy
 *  name per decision, so that column is shown as not recorded. */
function engineDecisionToRow(d: EngineAccessDecision): AccessDecision {
  return {
    id: d.id,
    decision:
      d.decision === "allow" || d.decision === "permit"
        ? "allow"
        : d.decision === "deny"
          ? "deny"
          : "unknown",
    subject: d.actor,
    resource: d.resource,
    policy: "Not recorded",
    timestamp: d.timestamp,
    reason: d.reason || "—",
  };
}

interface AccessDecision {
  id: string;
  decision: "allow" | "deny" | "unknown";
  subject: string;
  resource: string;
  policy: string;
  timestamp: string;
  reason: string;
}

const PREVIEW_DECISIONS: AccessDecision[] = [
  {
    id: "dec-pv-0001",
    decision: "allow",
    subject: "preview-neteng-1",
    resource: "device:preview-switch-01 (show running-config)",
    policy: "network-operator-read",
    timestamp: "2026-11-30T09:15:40Z",
    reason: "Matched permit rule for read commands",
  },
  {
    id: "dec-pv-0002",
    decision: "deny",
    subject: "preview-neteng-2",
    resource: "device:preview-router-01 (configure terminal)",
    policy: "network-operator-read",
    timestamp: "2026-11-30T09:16:02Z",
    reason: "No matching permit rule; deny is the default",
  },
  {
    id: "dec-pv-0003",
    decision: "allow",
    subject: "preview-admin",
    resource: "user:preview-suspended-1 (suspend)",
    policy: "admin-full",
    timestamp: "2026-11-29T13:22:00Z",
    reason: "Administrator role permits user management",
  },
  {
    id: "dec-pv-0004",
    decision: "deny",
    subject: "preview-readonly-1",
    resource: "user:preview-new-1 (create)",
    policy: "read-only",
    timestamp: "2026-11-28T09:00:00Z",
    reason: "Read-only role has no create permission",
  },
  {
    id: "dec-pv-0005",
    decision: "allow",
    subject: "preview-approver-1",
    resource: "change:preview-change-014 (approve)",
    policy: "approver-policy",
    timestamp: "2026-11-29T11:05:00Z",
    reason: "Approver role permits approval of others' changes",
  },
  {
    id: "dec-pv-0006",
    decision: "deny",
    subject: "preview-approver-1",
    resource: "change:preview-change-015 (approve)",
    policy: "approver-policy",
    timestamp: "2026-11-29T11:10:00Z",
    reason: "Self-approval is blocked",
  },
  {
    id: "dec-pv-0007",
    decision: "allow",
    subject: "preview-neteng-1",
    resource: "device:preview-vpn-gateway-01 (session start)",
    policy: "radius-access",
    timestamp: "2026-11-30T08:52:10Z",
    reason: "Matched RADIUS access policy",
  },
];

function formatDate(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString();
}

export function AccessDecisionsPage() {
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [backendAvailable, setBackendAvailable] = useState(true);
  const [realRows, setRealRows] = useState<AccessDecision[]>([]);
  const loadState = useObservabilityLoad();

  const load = useCallback(async () => {
    const ticket = loadState.begin();
    setLoading(true);
    setError(null);
    const api = getApi();
    const [statusRes, decisionsRes] = await Promise.all([
      api.getStatus(),
      api.listAccessDecisions(),
    ]);
    const failure = !statusRes.ok ? statusRes.error : !decisionsRes.ok ? decisionsRes.error : null;
    if (failure) {
      if (!loadState.fail(ticket)) setError(failure);
    } else if (statusRes.ok && decisionsRes.ok && loadState.succeed(ticket)) {
      setBackendAvailable(statusRes.data.backendAvailable);
      setRealRows(decisionsRes.data.map(engineDecisionToRow));
    }
    setLoading(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const rows = isDesignPreview ? PREVIEW_DECISIONS : realRows;

  const columns: Column<AccessDecision>[] = [
    {
      key: "decision",
      header: "Decision",
      render: (r) => (
        <Badge
          tone={
            r.decision === "allow"
              ? "ok"
              : r.decision === "deny"
                ? "danger"
                : "warning"
          }
        >
          {r.decision === "allow"
            ? "Allow"
            : r.decision === "deny"
              ? "Deny"
              : "Unknown"}
        </Badge>
      ),
    },
    {
      key: "subject",
      header: "Subject",
      sortable: true,
      sortValue: (r) => r.subject,
      render: (r) => <span className="mono">{r.subject}</span>,
    },
    {
      key: "resource",
      header: "Resource",
      render: (r) => <span className="mono">{r.resource}</span>,
    },
    { key: "policy", header: "Policy", render: (r) => r.policy },
    {
      key: "timestamp",
      header: "Timestamp",
      sortable: true,
      sortValue: (r) => r.timestamp,
      render: (r) => formatDate(r.timestamp),
    },
    {
      key: "reason",
      header: "Reason",
      hideable: true,
      render: (r) => r.reason,
    },
  ];

  return (
    <ObservabilityWorkspace active="access">
    <div>
      <PageHeader drawingNo="MOL-AD-001"
        title="Access decisions"
        description="Individual allow/deny decisions made by the AAA engine."
      />
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      <ObservabilitySecondary title="What is an access decision, how it is made, outcomes">
      <div style={{ marginBottom: 20 }}>
        <Card title="What is an access decision?">
          <p style={{ marginTop: 0, lineHeight: 1.6 }}>
            An access decision is the recorded outcome of one authorization
            check: a subject (a user, a role, or a device client) requested an
            action on a resource, the engine evaluated the applicable AAA
            policies and the subject&apos;s permissions, and returned allow or
            deny — with the policy and reason recorded. Every decision is
            written to the audit log. Decisions are made by the Rust AAA engine
            only; the UI displays them and never decides access itself.
          </p>
        </Card>
      </div>
      <div className="card-grid" style={{ marginBottom: 20 }}>
        <Card title="How a decision is made">
          <ol className="timeline">
            <li>The subject requests an action on a resource.</li>
            <li>The engine loads the subject&apos;s roles and permissions.</li>
            <li>The engine evaluates the applicable AAA policies in order.</li>
            <li>The first matching rule decides allow or deny; no match means deny.</li>
            <li>The decision, policy, and reason are recorded and audited.</li>
          </ol>
        </Card>
        <Card title="Decision outcomes">
          <dl className="kv-list">
            <dt>Allow</dt>
            <dd>The request matched a permitting rule and no denying rule.</dd>
            <dt>Deny</dt>
            <dd>No permitting rule matched, or a denying rule matched. Deny is the default.</dd>
            <dt>Reason</dt>
            <dd>Every decision carries a human-readable reason so denials can be explained, not just enforced.</dd>
          </dl>
          <p className="form-note">
            The UI never overrides a decision. If a button appears enabled,
            that is presentation only — the engine still decides at request
            time.
          </p>
        </Card>
      </div>
      </ObservabilitySecondary>
      {loading && !loadState.staleSince && realRows.length === 0 ? (
        <>
          <LoadingState label="Loading access decisions…" />
          <Skeleton lines={4} label="Loading access decisions" />
        </>
      ) : error ? (
        <ErrorState
          title={
            error.code === "PERMISSION_DENIED"
              ? "You don't have permission to view access decisions"
              : error.code === "AUTH_SERVICE_UNAVAILABLE" ||
                  error.code === "NOT_CONFIGURED"
                ? "Access decisions are unavailable"
                : "Could not load access decisions"
          }
          description={
            error.code === "PERMISSION_DENIED"
              ? "Your account is not allowed to list access decisions. Ask an administrator for access."
              : error.code === "AUTH_SERVICE_UNAVAILABLE" ||
                  error.code === "NOT_CONFIGURED"
                ? "Access decisions could not be loaded because the AAA engine is unavailable. It may have stopped — use Restart engine on the Service Health page and try again."
                : "Access decisions could not be loaded."
          }
          onRetry={() => void load()}
        />
      ) : (
        <>
          {!isDesignPreview && !backendAvailable ? (
            <p className="form-note" role="note">
              The Rust AAA engine is unavailable, so no access decisions
              exist yet. Install and configure the engine to evaluate access
              requests; you can check service status on the Health page.
            </p>
          ) : null}
          <ObservabilityStaleBanner staleSince={loadState.staleSince} />
          <DataTable<AccessDecision>
            columns={columns}
            rows={rows}
            rowKey={(r) => r.id}
            searchPlaceholder="Search access decisions"
            searchText={(r) =>
              `${r.subject} ${r.resource} ${r.policy} ${r.decision} ${r.reason}`
            }
            emptyTitle="No access decisions recorded"
            emptyDescription="No authorization decisions have been recorded. Decisions appear here once the Rust AAA engine evaluates access requests."
            filters={[
              {
                key: "decision",
                label: "Decision",
                options: ["allow", "deny"],
                getValue: (r) => r.decision,
              },
              {
                key: "policy",
                label: "Policy",
                options: [...new Set(rows.map((r) => r.policy))].sort(),
                getValue: (r) => r.policy,
              },
            ]}
            loading={false}
          />
        </>
      )}
    </div>
    </ObservabilityWorkspace>
  );
}
