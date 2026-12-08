/**
 * Shared SLA status display (Step 4, domain model §5).
 *
 * Shows, from the engine's own stored data only: the policy (when
 * one applies), response / resolution (or fulfilment) due dates,
 * paused state with total paused time, and breach / warning
 * indicators. The renderer never computes SLA from its own clock.
 * When no policy applies the card says so honestly — "no SLA
 * applies" is a real state, not a missing value.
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
  /** Null policy + null deadlines = "no SLA applies". */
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

  return (
    <Card title="Service level">
      {status.policyId ? (
        <dl className="kv-list">
          <div>
            <dt>SLA policy</dt>
            <dd>{status.policyName ?? status.policyId}</dd>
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
          No SLA policy applies to this {recordKind}. The engine assigns
          no targets to records outside every policy&apos;s scope, and
          no deadlines are shown rather than invented ones.
        </p>
      )}
    </Card>
  );
}
