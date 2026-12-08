/**
 * Shared SLA status display (Step 4, domain model §5).
 *
 * Shows, from the engine's own stored data only: the policy (when
 * one applies), response / resolution (or fulfilment) due dates,
 * paused state with total paused time, and breach / warning
 * indicators. The renderer never computes SLA from its own clock.
 * "No SLA applies" is shown only when the engine evaluated the
 * record and recorded that verdict (slaStatus "no-policy"). A
 * null policy id with no evaluation is unknown/unevaluated —
 * never dressed up as no-policy — and stored deadlines/breaches
 * are shown even when the policy id is not recorded.
 */
import { Badge, Card } from "./primitives";
import { formatDateTime } from "../lib/itsm";
import { slaDeadlineTone, type SlaStatus } from "../lib/itsmStep4";

function deadlineBadge(
  label: string,
  dueAt: string | null | undefined,
  breached: boolean,
): JSX.Element {
  const tone = breached ? slaDeadlineTone(dueAt, breached) : dueAt ? slaDeadlineTone(dueAt, breached) : "warning";
  return (
    <div>
      <dt>{label}</dt>
      <dd>
        {dueAt ? formatDateTime(dueAt) : "Unevaluated — no deadline recorded"}{" "}
        <Badge tone={tone}>
          {breached ? "Breached" : dueAt ? "On track" : "Unevaluated"}
        </Badge>
      </dd>
    </div>
  );
}

export function SlaStatusCard({
  status,
  recordKind,
}: {
  /** Engine verdict in slaStatus; null policy alone proves nothing. */
  status: SlaStatus;
  recordKind: "incident" | "request" | "problem" | "change";
}) {
  const secondLabel =
    recordKind === "request" ? "Fulfilment due" : "Resolution due";
  const secondDue =
    recordKind === "request" ? status.fulfilmentDueAt : status.resolutionDueAt;
  const secondBreached =
    recordKind === "request"
      ? status.fulfilmentBreached
      : status.resolutionBreached;
  const anyBreach =
    status.responseBreached || status.resolutionBreached || status.fulfilmentBreached;
  const unevaluated = !status.responseDueAt && !secondDue && !anyBreach;

  const noPolicy = status.slaStatus === "no-policy";
  const hasDeadlines = Boolean(status.responseDueAt || secondDue || anyBreach);

  return (
    <Card title="Service level">
      {noPolicy && !hasDeadlines ? (
        <p className="form-note" role="note">
          <Badge tone="muted">No SLA policy applies</Badge> The engine
          evaluated this {recordKind}
          {status.slaEvaluatedAt
            ? ` on ${formatDateTime(status.slaEvaluatedAt)}`
            : ""}{" "}
          and no active policy scope matched, so no targets or
          deadlines apply. This is an engine verdict, not a missing
          value.
        </p>
      ) : status.policyId || hasDeadlines ? (
        <dl className="kv-list">
          <div>
            <dt>SLA policy</dt>
            <dd>
              {status.policyId
                ? (status.policyName ?? status.policyId)
                : "Not recorded — deadlines below are the last engine evaluation"}
              {noPolicy ? (
                <>
                  {" "}
                  <Badge tone="warning">
                    No policy applies at last evaluation
                  </Badge>
                </>
              ) : null}
            </dd>
          </div>
          {deadlineBadge("Response due", status.responseDueAt, status.responseBreached)}
          {deadlineBadge(secondLabel, secondDue, secondBreached)}
          <div>
            <dt>SLA clock</dt>
            <dd>
              {unevaluated ? (
                <>
                  <Badge tone="warning">Unevaluated</Badge> The engine has
                  not evaluated this policy for the record yet, so clock
                  and breach state are unknown — not running or on track.
                </>
              ) : status.paused ? (
                <>
                  <Badge tone="warning">Paused</Badge> Total paused time:{" "}
                  {status.totalPausedMinutes} minutes.
                </>
              ) : (
                <>
                  <Badge tone="ok">Running</Badge> Total paused time:{" "}
                  {status.totalPausedMinutes} minutes.
                </>
              )}
            </dd>
          </div>
          <div>
            <dt>Breach status</dt>
            <dd>
              {anyBreach ? (
                <Badge tone="danger">Breached — see SLA history</Badge>
              ) : unevaluated ? (
                <Badge tone="warning">Unknown — unevaluated</Badge>
              ) : (
                <Badge tone="ok">No breach recorded</Badge>
              )}
            </dd>
          </div>
        </dl>
      ) : (
        <p className="form-note" role="note">
          <Badge tone="warning">Unknown — unevaluated</Badge> The engine
          has not evaluated SLA for this {recordKind} yet, so whether a
          policy applies, and any deadlines or breach state, are
          unknown — not &ldquo;no SLA&rdquo; and not on track.
        </p>
      )}
    </Card>
  );
}
