import { useCallback, useEffect, useState } from "react";
import {
  Badge,
  Button,
  Card,
  PageHeader,
  Select,
  TextField,
  Textarea,
  ValidationSummary,
} from "../components/primitives";
import {
  ConfirmDialog,
  Dialog,
  ErrorState,
  LoadingState,
  Skeleton,
} from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { hasPermission, isDesignPreview } from "../lib/api";
import { useToast } from "../lib/toast";
import {
  combineValidators,
  maxLength,
  required,
  useForm,
  useUnsavedChanges,
} from "../lib/forms";
import { navigate } from "../lib/router";
import type { ApiError } from "../../shared/ipc";
import {
  formatDateTime,
  PERM_SLA_MANAGE,
  PERM_SLA_READ,
  PREVIEW_SLA_CALENDARS,
  PREVIEW_SLA_EVALUATIONS,
  PREVIEW_SLA_POLICIES,
  slaOverByMinutes,
  type SlaCalendar,
  type SlaEvaluation,
  type SlaPolicy,
} from "../lib/itsmStep4";
import { step4Requests, step4Sla } from "../lib/step4Api";
import {
  safeSlaError,
  SlaSecondary,
  SlaStaleBanner,
  SlaWorkspace,
  useSlaLoad,
  type SlaView,
} from "./SlaWorkspace";
import { getApi } from "../lib/api";

const PRIORITIES = ["P1", "P2", "P3", "P4", "P5"];
const WEEKDAYS = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];
/** Engine `working_hours_json` keys are weekday numbers with
 *  0 = Sunday (probed 2026-12-01 — the seed's "1".."5" are
 *  Monday–Friday). The UI shows weekday names; convert at the seam. */
const WEEKDAY_NUMBERS: Record<string, string> = {
  monday: "1",
  tuesday: "2",
  wednesday: "3",
  thursday: "4",
  friday: "5",
  saturday: "6",
  sunday: "0",
};

function minutesToHHMM(minutes: number): string {
  const h = Math.floor(minutes / 60);
  const m = minutes % 60;
  return `${String(h).padStart(2, "0")}:${String(m).padStart(2, "0")}`;
}

function hhmmToMinutes(value: string): number {
  const [h, m] = value.split(":").map((x) => Number(x) || 0);
  return h * 60 + m;
}

/** Engine evaluation states are active | warning | breached | met;
 *  anything else stays unknown, never guessed as breached or met. */
function slaStateLabel(state: string): string {
  return state === "active"
    ? "Active"
    : state === "warning"
      ? "Warning"
      : state === "breached"
        ? "Breached"
        : state === "met"
          ? "Met"
          : "Unknown state";
}

type PolicyFormValues = {
  id: string;
  name: string;
  recordType: string;
  calendarId: string;
  warningPercent: string;
  pauseOnPendingRequester: string;
};

/** Second column is resolution for incidents, fulfilment for
 *  requests — the engine stores three separate minute maps. */
type PolicyTargets = Record<string, { response: string; second: string }>;

function PolicyForm({
  policy,
  calendars,
  onClose,
  onSubmit,
}: {
  policy?: SlaPolicy;
  calendars: SlaCalendar[];
  onClose: () => void;
  onSubmit: (values: PolicyFormValues, targets: PolicyTargets) => void;
}) {
  const secondMap = (policy?.recordType ?? "incident") === "request"
    ? policy?.fulfilmentMinutes
    : policy?.resolutionMinutes;
  const [targets, setTargets] = useState<PolicyTargets>(() =>
    Object.fromEntries(
      PRIORITIES.map((p) => [
        p,
        {
          response: String(policy?.responseMinutes[p] ?? ""),
          second: String(secondMap?.[p] ?? ""),
        },
      ]),
    ),
  );
  const form = useForm<PolicyFormValues>({
    initialValues: {
      id: policy?.id ?? "",
      name: policy?.name ?? "",
      recordType: policy?.recordType ?? "incident",
      calendarId: policy?.calendarId ?? "",
      warningPercent: String(policy?.warningPercent ?? 75),
      pauseOnPendingRequester: policy?.pauseOnPendingRequester ? "yes" : "no",
    },
    fields: {
      id: { label: "Policy id", id: "sla-policy-id" },
      name: { label: "Policy name", id: "sla-policy-name" },
      recordType: { label: "Record type", id: "sla-policy-record-type" },
      calendarId: { label: "Calendar", id: "sla-policy-calendar" },
      warningPercent: { label: "Warning threshold (%)", id: "sla-policy-warning" },
      pauseOnPendingRequester: { label: "Pause while pending requester", id: "sla-policy-pause" },
    },
    validators: {
      id: combineValidators(
        required("A policy id is required."),
        maxLength(64, "Id must be at most 64 characters."),
      ),
      name: combineValidators(
        required("A policy name is required."),
        maxLength(200, "Name must be at most 200 characters."),
      ),
      recordType: required("A record type is required."),
      calendarId: required("A calendar is required — the engine refuses a policy without one."),
    },
    onSubmit: (values) => onSubmit(values, targets),
  });
  const unsaved = useUnsavedChanges(form.dirty);
  const setTarget = (priority: string, key: "response" | "second", value: string) => {
    setTargets((prev) => ({
      ...prev,
      [priority]: { ...prev[priority], [key]: value },
    }));
  };

  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <p className="form-note" role="note">
          Targets are durations in minutes, not wall-clock deadlines — the
          deadline is computed at creation from the calendar. A breach is
          an event, not just a flag, and it never auto-closes a record.
        </p>
        {policy ? (
          <p className="form-note" role="note">
            Record type, calendar and pause behaviour are set at creation
            — the engine&apos;s update writes only the name, the targets
            and the warning threshold, so those fields cannot be changed
            here.
          </p>
        ) : null}
        <TextField
          label="Policy id"
          required
          disabled={!!policy}
          hint="Lowercase id, e.g. sla-incident-default — set once, never changes."
          {...form.fieldProps("id")}
        />
        <TextField
          label="Policy name"
          required
          {...form.fieldProps("name")}
        />
        <Select
          label="Record type"
          required
          disabled={!!policy}
          options={[
            { value: "incident", label: "Incident" },
            { value: "request", label: "Service request" },
          ]}
          {...form.fieldProps("recordType")}
        />
        <Select
          label="Calendar"
          required
          disabled={!!policy}
          options={calendars.map((c) => ({
            value: c.id,
            label: `${c.name} (${c.timezone})`,
          }))}
          {...form.fieldProps("calendarId")}
        />
        <TextField
          label="Warning threshold (%)"
          hint="Escalation warning fires at this percentage of the target (e.g. 75)."
          {...form.fieldProps("warningPercent")}
        />
        {form.values.recordType === "request" ? (
          <p className="form-note" role="note">
            Pause while pending requester: not applicable — requests
            have no pending-requester state, so a request SLA clock
            does not pause for pending. (Incident policies only.)
          </p>
        ) : (
          <Select
            label="Pause while pending requester"
            disabled={!!policy}
            options={[
              { value: "yes", label: "Yes — the clock pauses while pending awaiting the requester" },
              { value: "no", label: "No — the clock keeps running while pending" },
            ]}
            {...form.fieldProps("pauseOnPendingRequester")}
          />
        )}
        <fieldset>
          <legend>Targets per priority (minutes)</legend>
          <table>
            <thead>
              <tr>
                <th>Priority</th>
                <th>Response</th>
                <th>{form.values.recordType === "request" ? "Fulfilment" : "Resolution"}</th>
              </tr>
            </thead>
            <tbody>
              {PRIORITIES.map((p) => (
                <tr key={p}>
                  <td>{p}</td>
                  <td>
                    <input
                      type="number"
                      min={0}
                      aria-label={`${p} response minutes`}
                      value={targets[p]?.response ?? ""}
                      onChange={(e) => setTarget(p, "response", e.target.value)}
                    />
                  </td>
                  <td>
                    <input
                      type="number"
                      min={0}
                      aria-label={`${p} ${form.values.recordType === "request" ? "fulfilment" : "resolution"} minutes`}
                      value={targets[p]?.second ?? ""}
                      onChange={(e) => setTarget(p, "second", e.target.value)}
                    />
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
          <p className="form-note">
            Leave a priority blank when the policy sets no target for it.
          </p>
        </fieldset>
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={() => unsaved.requestLeave(onClose)}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            {policy ? "Save policy" : "Create policy"}
          </Button>
        </div>
      </form>
      <ConfirmDialog
        open={unsaved.hasPendingNavigation}
        title="Discard changes?"
        description="You have unsaved changes. Closing will discard them."
        confirmLabel="Discard changes"
        onConfirm={unsaved.confirmLeave}
        onCancel={unsaved.cancelLeave}
      />
    </>
  );
}

type CalendarFormValues = {
  id: string;
  name: string;
  timezone: string;
  offsetMinutes: string;
  holidaysText: string;
};

type CalendarHours = Record<string, { start: string; end: string; working: boolean }>;

function CalendarForm({
  calendar,
  onClose,
  onSubmit,
}: {
  calendar?: SlaCalendar;
  onClose: () => void;
  onSubmit: (values: CalendarFormValues, hours: CalendarHours) => void;
}) {
  const [hours, setHoursState] = useState<CalendarHours>(() =>
    Object.fromEntries(
      WEEKDAYS.map((d) => {
        const h = calendar?.workingHours[WEEKDAY_NUMBERS[d]];
        return [
          d,
          h
            ? { start: minutesToHHMM(h[0]), end: minutesToHHMM(h[1]), working: true }
            : { start: "09:00", end: "18:00", working: false },
        ];
      }),
    ),
  );
  const form = useForm<CalendarFormValues>({
    initialValues: {
      id: calendar?.id ?? "",
      name: calendar?.name ?? "",
      timezone: calendar?.timezone ?? "UTC",
      offsetMinutes: String(calendar?.offsetMinutes ?? 0),
      holidaysText: (calendar?.holidays ?? [])
        .map((h) => `${h.date} | ${h.name}`)
        .join("\n"),
    },
    fields: {
      id: { label: "Calendar id", id: "sla-calendar-id" },
      name: { label: "Calendar name", id: "sla-calendar-name" },
      timezone: { label: "Timezone", id: "sla-calendar-timezone" },
      offsetMinutes: { label: "UTC offset (minutes)", id: "sla-calendar-offset" },
      holidaysText: { label: "Holidays", id: "sla-calendar-holidays" },
    },
    validators: {
      id: combineValidators(
        required("A calendar id is required."),
        maxLength(64, "Id must be at most 64 characters."),
      ),
      name: combineValidators(
        required("A calendar name is required."),
        maxLength(200, "Name must be at most 200 characters."),
      ),
      timezone: required("A timezone is required (IANA name, e.g. Asia/Kolkata)."),
    },
    onSubmit: (values) => onSubmit(values, hours),
  });
  const unsaved = useUnsavedChanges(form.dirty);
  const setHours = (day: string, patch: Partial<{ start: string; end: string; working: boolean }>) => {
    setHoursState((prev) => ({
      ...prev,
      [day]: { ...prev[day], ...patch },
    }));
  };

  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <p className="form-note" role="note">
          All deadlines are computed in the calendar&apos;s timezone and
          stored as UTC instants. DST is handled by doing calendar
          arithmetic in the calendar timezone. Adding a holiday changes
          future deadlines only — existing deadlines are recomputed only
          on explicit request, with an audit entry.
        </p>
        {calendar ? (
          <p className="form-note" role="note">
            Name, timezone and UTC offset are set at creation — the
            engine&apos;s update writes only working hours, holidays and
            DST transitions, so those fields cannot be changed here.
          </p>
        ) : null}
        <TextField label="Calendar id" required disabled={!!calendar} hint="Lowercase id, e.g. cal-business — set once, never changes." {...form.fieldProps("id")} />
        <TextField label="Calendar name" required disabled={!!calendar} {...form.fieldProps("name")} />
        <TextField
          label="Timezone"
          required
          disabled={!!calendar}
          hint="IANA name, e.g. UTC or Asia/Kolkata."
          {...form.fieldProps("timezone")}
        />
        <TextField
          label="UTC offset (minutes)"
          disabled={!!calendar}
          hint="Fixed offset from UTC, e.g. 330 for Asia/Kolkata, 0 for UTC. DST transitions are engine-managed."
          {...form.fieldProps("offsetMinutes")}
        />
        <fieldset>
          <legend>Working hours per weekday</legend>
          <table>
            <thead>
              <tr>
                <th>Day</th>
                <th>Working</th>
                <th>Start</th>
                <th>End</th>
              </tr>
            </thead>
            <tbody>
              {WEEKDAYS.map((d) => (
                <tr key={d}>
                  <td style={{ textTransform: "capitalize" }}>{d}</td>
                  <td>
                    <input
                      type="checkbox"
                      aria-label={`${d} working`}
                      checked={hours[d]?.working ?? false}
                      onChange={(e) => setHours(d, { working: e.target.checked })}
                    />
                  </td>
                  <td>
                    <input
                      type="time"
                      aria-label={`${d} start`}
                      disabled={!hours[d]?.working}
                      value={hours[d]?.start ?? "09:00"}
                      onChange={(e) => setHours(d, { start: e.target.value })}
                    />
                  </td>
                  <td>
                    <input
                      type="time"
                      aria-label={`${d} end`}
                      disabled={!hours[d]?.working}
                      value={hours[d]?.end ?? "18:00"}
                      onChange={(e) => setHours(d, { end: e.target.value })}
                    />
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </fieldset>
        <Textarea
          label="Holidays"
          hint="One per line: YYYY-MM-DD | Name. A holiday is a full non-working day; holiday hours do not count toward response/resolution time."
          rows={4}
          {...form.fieldProps("holidaysText")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={() => unsaved.requestLeave(onClose)}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            {calendar ? "Save calendar" : "Create calendar"}
          </Button>
        </div>
      </form>
      <ConfirmDialog
        open={unsaved.hasPendingNavigation}
        title="Discard changes?"
        description="You have unsaved changes. Closing will discard them."
        confirmLabel="Discard changes"
        onConfirm={unsaved.confirmLeave}
        onCancel={unsaved.cancelLeave}
      />
    </>
  );
}

function parseHolidays(text: string): Array<{ date: string; name: string }> {
  const out: Array<{ date: string; name: string }> = [];
  for (const line of text.split("\n")) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    const [date, ...rest] = trimmed.split("|").map((p) => p.trim());
    if (date && rest.length > 0) out.push({ date, name: rest.join("|").trim() });
  }
  return out;
}

export function SlaPage() {
  const { notify } = useToast();
  const [tab, setTab] = useState<SlaView>("policies");
  const [policies, setPolicies] = useState<SlaPolicy[]>(
    isDesignPreview ? PREVIEW_SLA_POLICIES : [],
  );
  const [calendars, setCalendars] = useState<SlaCalendar[]>(
    isDesignPreview ? PREVIEW_SLA_CALENDARS : [],
  );
  const [evaluations, setEvaluations] = useState<SlaEvaluation[]>(
    isDesignPreview ? PREVIEW_SLA_EVALUATIONS : [],
  );
  /** UUID → { number, kind } for evaluation rows: the engine
   *  stores entity UUIDs, never numbers. */
  const [entityById, setEntityById] = useState<
    Map<string, { number: string; kind: "incident" | "request" }>
  >(
    isDesignPreview
      ? new Map([["preview-inc-2", { number: "INC-000002", kind: "incident" }]])
      : new Map(),
  );
  const [loading, setLoading] = useState(true);
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState<ApiError | null>(null);
  /** Sources that failed on the latest load; their sections are
   *  unavailable (or stale), never silently empty. */
  const [unavailable, setUnavailable] = useState<string[]>([]);
  const slaLoad = useSlaLoad();
  const [policyDialog, setPolicyDialog] = useState<SlaPolicy | "new" | null>(null);
  const [calendarDialog, setCalendarDialog] = useState<SlaCalendar | "new" | null>(null);

  const canRead = isDesignPreview || hasPermission(PERM_SLA_READ);
  const canManage = isDesignPreview || hasPermission(PERM_SLA_MANAGE);

  const load = useCallback(async () => {
    const ticket = slaLoad.begin();
    // Refresh keeps last-good data visible; only the first load
    // shows the loading state.
    setLoading((prev) => prev || !loaded);
    const [pRes, cRes, bRes, iRes, rRes] = await Promise.all([
      step4Sla.listPolicies({ includeInactive: true }),
      step4Sla.listCalendars(),
      step4Sla.listEvaluations({ state: "breached" }),
      getApi().listIncidents({ limit: 200 }),
      step4Requests.list(),
    ]);
    const failed: string[] = [];
    if (!pRes.ok) failed.push("policies");
    if (!cRes.ok) failed.push("calendars");
    if (!bRes.ok) failed.push("breach history");
    if (!iRes.ok || !rRes.ok) failed.push("record numbers");
    if (failed.length > 0) {
      if (!slaLoad.fail(ticket)) {
        // First load failed: unavailable, never empty/zero.
        const firstError = !pRes.ok
          ? pRes.error
          : !cRes.ok
            ? cRes.error
            : !bRes.ok
              ? bRes.error
              : null;
        setError(firstError);
        setUnavailable(failed);
        setLoading(false);
        return;
      }
      // Stale: keep last-good rows for failed sources, update the
      // sources that succeeded, label the rest unavailable/stale.
      setUnavailable(failed);
    } else {
      if (!slaLoad.succeed(ticket)) return;
      setUnavailable([]);
      setError(null);
    }
    if (pRes.ok) setPolicies(pRes.data.rows);
    if (cRes.ok) setCalendars(cRes.data.rows);
    if (bRes.ok) setEvaluations(bRes.data.rows);
    if (iRes.ok && rRes.ok) {
      const map = new Map<string, { number: string; kind: "incident" | "request" }>();
      for (const inc of iRes.data.incidents) {
        map.set(inc.id, { number: inc.number, kind: "incident" });
      }
      for (const req of rRes.data.rows) {
        map.set(req.id, { number: req.number, kind: "request" });
      }
      setEntityById(map);
    }
    setLoaded(true);
    setLoading(false);
  }, [loaded, slaLoad]);

  useEffect(() => {
    void load();
  }, [load]);

  const submitPolicy = async (values: PolicyFormValues, targets: PolicyTargets) => {
    const responseMinutes: Record<string, number> = {};
    const resolutionMinutes: Record<string, number> = {};
    const fulfilmentMinutes: Record<string, number> = {};
    const isRequest = values.recordType === "request";
    for (const p of PRIORITIES) {
      const r = targets[p]?.response;
      const second = targets[p]?.second;
      if (r) responseMinutes[p] = Number(r);
      if (second) {
        if (isRequest) fulfilmentMinutes[p] = Number(second);
        else resolutionMinutes[p] = Number(second);
      }
    }
    const payload = {
      name: values.name.trim(),
      /* The engine validates recordType to incident | request —
       * problems carry a review cadence instead, never an SLA. */
      recordType: values.recordType as "incident" | "request",
      scope: {},
      responseMinutes,
      resolutionMinutes,
      fulfilmentMinutes,
      calendarId: values.calendarId,
      warningPercent: Number(values.warningPercent) || 75,
      // Incident-only behaviour; never claim it for requests.
      pauseOnPendingRequester:
        values.recordType === "incident" &&
        values.pauseOnPendingRequester === "yes",
    };
    if (isDesignPreview) {
      notify("success", "Preview only — no backend change was made");
      setPolicyDialog(null);
      return;
    }
    const res =
      policyDialog && policyDialog !== "new"
        ? /* The engine update writes only name + minute maps +
           * warningPercent — recordType, calendarId and
           * pauseOnPendingRequester are set at creation and are
           * not sent here, so nothing is silently dropped. */
          await step4Sla.updatePolicy({
            id: policyDialog.id,
            version: policyDialog.version,
            name: payload.name,
            responseMinutes,
            resolutionMinutes,
            fulfilmentMinutes,
            warningPercent: payload.warningPercent,
          })
        : await step4Sla.createPolicy({ id: values.id.trim(), ...payload });
    if (!res.ok) {
      notify("error", safeSlaError(res.error));
      return;
    }
    notify("success", `SLA policy ${res.data.name} saved.`);
    setPolicyDialog(null);
    await load();
  };

  const submitCalendar = async (values: CalendarFormValues, hours: CalendarHours) => {
    /* The engine refuses null working-hours entries — non-working
     *  days are omitted from the map, not null. */
    const workingHours: Record<string, [number, number]> = {};
    for (const d of WEEKDAYS) {
      const h = hours[d];
      if (h?.working) {
        workingHours[WEEKDAY_NUMBERS[d]] = [hhmmToMinutes(h.start), hhmmToMinutes(h.end)];
      }
    }
    const payload = {
      name: values.name.trim(),
      timezone: values.timezone.trim(),
      offsetMinutes: Number(values.offsetMinutes) || 0,
      dstTransitions: [],
      workingHours,
      holidays: parseHolidays(values.holidaysText),
    };
    if (isDesignPreview) {
      notify("success", "Preview only — no backend change was made");
      setCalendarDialog(null);
      return;
    }
    const res =
      calendarDialog && calendarDialog !== "new"
        ? /* The engine update writes only dstTransitions +
           * workingHours + holidays — name, timezone and
           * offsetMinutes are set at creation and are not sent
           * here, so nothing is silently dropped. */
          await step4Sla.updateCalendar({
            id: calendarDialog.id,
            version: calendarDialog.version,
            dstTransitions: payload.dstTransitions,
            workingHours: payload.workingHours,
            holidays: payload.holidays,
          })
        : await step4Sla.createCalendar({ id: values.id.trim(), ...payload });
    if (!res.ok) {
      notify("error", safeSlaError(res.error));
      return;
    }
    notify("success", `SLA calendar ${res.data.name} saved.`);
    setCalendarDialog(null);
    await load();
  };

  /** Breach history: evaluation rows whose entity UUIDs resolve
   *  to INC-/REQ- numbers via the loaded records; an unresolvable
   *  id is shown as-is (truncated) with no link, never invented. */
  const evaluationColumns: Column<SlaEvaluation>[] = [
    {
      key: "record",
      header: "Record",
      sortable: true,
      sortValue: (r) => entityById.get(r.entityId)?.number ?? r.entityId,
      render: (r) => {
        const found = entityById.get(r.entityId);
        if (!found) return <span className="mono">{r.entityId.slice(0, 8)}…</span>;
        const base = found.kind === "incident" ? "/app/incidents" : "/app/requests";
        return (
          <button
            type="button"
            className="link-button mono"
            onClick={() => navigate(`${base}/${found.number}`)}
          >
            {found.number}
          </button>
        );
      },
    },
    {
      key: "target",
      header: "Target",
      sortable: true,
      sortValue: (r) => r.target,
      render: (r) =>
        r.target === "response" || r.target === "resolution" || r.target === "fulfilment"
          ? r.target
          : "Unknown target",
    },
    {
      key: "policy",
      header: "Policy",
      sortable: true,
      sortValue: (r) => policies.find((p) => p.id === r.policyId)?.name ?? r.policyId,
      render: (r) =>
        `${policies.find((p) => p.id === r.policyId)?.name ?? r.policyId}${r.policyVersion ? ` (pinned v${r.policyVersion})` : " (version not pinned)"}`,
    },
    {
      key: "state",
      header: "State",
      sortable: true,
      sortValue: (r) => r.state,
      render: (r) => (
        <Badge
          tone={
            r.state === "breached"
              ? "danger"
              : r.state === "warning"
                ? "warning"
                : r.state === "met"
                  ? "ok"
                  : r.state === "active"
                    ? "info"
                    : "warning"
          }
        >
          {slaStateLabel(r.state)}
        </Badge>
      ),
    },
    {
      key: "due",
      header: "Due",
      sortable: true,
      sortValue: (r) => r.dueAt ?? "",
      render: (r) => (r.dueAt ? formatDateTime(r.dueAt) : "—"),
    },
    {
      key: "breached",
      header: "Breached",
      sortable: true,
      sortValue: (r) => r.breachedAt ?? "",
      render: (r) => (r.breachedAt ? formatDateTime(r.breachedAt) : "—"),
    },
    {
      key: "over",
      header: "Over by",
      sortable: true,
      sortValue: (r) => slaOverByMinutes(r) ?? -1,
      render: (r) => {
        const over = slaOverByMinutes(r);
        return over === null ? "—" : `${over} minutes`;
      },
    },
  ];


  return (
    <SlaWorkspace
      view={tab}
      onViewChange={setTab}
      breachCount={loaded ? evaluations.length : null}
    >
      <PageHeader drawingNo="MOL-SL-001"
        title="SLA"
        description="SLA policies bind a scope, targets per priority, a calendar, and escalation rules. Deadlines are computed in the calendar timezone and stored as UTC; the engine's clock is the only clock."
        actions={
          <>
            <Button onClick={() => void load()}>Refresh</Button>
            {tab === "policies" ? (
              <Button
                variant="primary"
                disabled={!canManage}
                title={canManage ? undefined : "Requires the itsm.sla:manage permission."}
                onClick={() => setPolicyDialog("new")}
              >
                New policy
              </Button>
            ) : null}
          </>
        }
      />
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      <SlaStaleBanner staleSince={slaLoad.staleSince} />
      {unavailable.length > 0 && loaded ? (
        <p className="form-note" role="alert">
          Unavailable from the engine: {unavailable.join(", ")}. Those
          sections show last-good data labelled stale where available —
          they are not empty.
        </p>
      ) : null}
      <SlaSecondary title="Ledger scope — loaded rows, caps and totals">
        <p className="form-note">
          {loaded
            ? `${policies.length} policies (inactive included) and ${calendars.length} calendars loaded; breach history shows ${evaluations.length} loaded breached evaluations.`
            : "SLA totals unknown until the ledger loads."}{" "}
          Breach history loads at most the latest 200 breached evaluations
          and the engine reports no global total, so the total is unknown;
          search, filters and sorting cover loaded rows only. Record
          numbers resolve against the latest 200 incidents and loaded
          requests — an unresolved record is shown by id, never invented.
        </p>
      </SlaSecondary>
      {!canRead && !isDesignPreview ? (
        <div style={{ marginTop: 20 }}>
          <ErrorState
            title="You don't have permission to view SLA data"
            description="Your account does not have the itsm.sla:read permission."
            details="Missing permission: itsm.sla:read"
          />
        </div>
      ) : loading ? (
        <div style={{ marginTop: 20 }}>
          <LoadingState label="Loading SLA data…" />
          <Skeleton lines={4} label="Loading SLA data" />
        </div>
      ) : error ? (
        <div style={{ marginTop: 20 }}>
          <ErrorState
            title={
              error.code === "PERMISSION_DENIED"
                ? "You don't have permission to view SLA data"
                : "Could not load SLA data"
            }
            description={safeSlaError(error)}
            onRetry={() => void load()}
          />
        </div>
      ) : tab === "policies" ? (
        <div style={{ marginTop: 20 }}>
          {policies.length === 0 ? (
            <ErrorState
              title={unavailable.includes("policies") ? "Policies unavailable" : "No SLA policies yet"}
              description="No SLA policy exists. A record outside every policy's scope has no SLA policy and no deadlines — displayed honestly as “no SLA applies”."
            />
          ) : (
            <div className="card-grid">
              {policies.map((p) => (
                <Card
                  key={p.id}
                  title={p.name}
                  actions={
                    <Button
                      disabled={!canManage}
                      title={canManage ? undefined : "Requires the itsm.sla:manage permission."}
                      onClick={() => setPolicyDialog(p)}
                    >
                      Edit…
                    </Button>
                  }
                >
                  <dl className="kv-list">
                    <div><dt>Applies to</dt><dd>{p.recordType === "incident" || p.recordType === "request" ? p.recordType : "Unknown record type"}{Object.keys(p.scope ?? {}).length > 0 ? " — scoped (scope recorded, not shown)" : " — any record of this type"}</dd></div>
                    <div><dt>Calendar</dt><dd>{p.calendarName ?? p.calendarId ?? "24x7 (no calendar)"}</dd></div>
                    <div><dt>Warning at</dt><dd>{p.warningPercent}% of target</dd></div>
                    <div><dt>Pause</dt><dd>{p.recordType === "request" ? "Not applicable — requests have no pending-requester state; the clock does not pause for pending" : p.pauseOnPendingRequester ? "Pauses while pending awaiting the requester" : "Does not pause while pending — the clock keeps running"}</dd></div>
                    <div><dt>Version</dt><dd>v{p.version} — records keep the policy/calendar version they were baselined under until explicitly rebaselined</dd></div>
                    {p.escalation && Object.keys(p.escalation).length > 0 ? (
                      <div>
                        <dt>Escalation</dt>
                        <dd>
                          {Object.entries(p.escalation).map(([key, value]) => (
                            <div key={key}>
                              {key}:{" "}
                              {Array.isArray(value)
                                ? value.map((v) => String(v)).join(", ")
                                : String(value)}
                            </div>
                          ))}
                        </dd>
                      </div>
                    ) : null}
                    <div><dt>Status</dt><dd>{p.active ? <Badge tone="ok">Active</Badge> : <Badge tone="muted">Inactive</Badge>}</dd></div>
                  </dl>
                  <table>
                    <thead>
                      <tr>
                        <th>Priority</th>
                        <th>Response (min)</th>
                        <th>{p.recordType === "request" ? "Fulfilment (min)" : "Resolution (min)"}</th>
                      </tr>
                    </thead>
                    <tbody>
                      {PRIORITIES.map((pr) => (
                        <tr key={pr}>
                          <td>{pr}</td>
                          <td>{p.responseMinutes[pr] ?? "—"}</td>
                          <td>{p.recordType === "request" ? (p.fulfilmentMinutes[pr] ?? "—") : (p.resolutionMinutes[pr] ?? "—")}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                  <p className="form-note">
                    Vendor/change waits still count by default — the requester is still waiting.
                  </p>
                </Card>
              ))}
            </div>
          )}
        </div>
      ) : tab === "calendars" ? (
        <div style={{ marginTop: 20 }}>
          <div style={{ display: "flex", gap: 8, marginBottom: 12 }}>
            <Button
              variant="primary"
              disabled={!canManage}
              title={canManage ? undefined : "Requires the itsm.sla:manage permission."}
              onClick={() => setCalendarDialog("new")}
            >
              New calendar
            </Button>
          </div>
          {calendars.length === 0 ? (
            <ErrorState
              title={unavailable.includes("calendars") ? "Calendars unavailable" : "No SLA calendars yet"}
              description="No calendar exists. Without a calendar, policies behave as 24x7 — every minute counts."
            />
          ) : (
            <div className="card-grid">
              {calendars.map((c) => (
                <Card
                  key={c.id}
                  title={`${c.name} (${c.timezone})`}
                  actions={
                    <Button
                      disabled={!canManage}
                      title={canManage ? undefined : "Requires the itsm.sla:manage permission."}
                      onClick={() => setCalendarDialog(c)}
                    >
                      Edit…
                    </Button>
                  }
                >
                  <dl className="kv-list">
                    <div><dt>Timezone</dt><dd>{c.timezone}</dd></div>
                    <div><dt>UTC offset</dt><dd>{c.offsetMinutes} minutes</dd></div>
                    <div><dt>Version</dt><dd>v{c.version}</dd></div>
                    <div><dt>Status</dt><dd>{c.active ? <Badge tone="ok">Active</Badge> : <Badge tone="muted">Inactive</Badge>}</dd></div>
                  </dl>
                  <table>
                    <thead>
                      <tr>
                        <th>Day</th>
                        <th>Hours</th>
                      </tr>
                    </thead>
                    <tbody>
                      {WEEKDAYS.map((d) => (
                        <tr key={d}>
                          <td style={{ textTransform: "capitalize" }}>{d}</td>
                          <td>
                            {c.workingHours[WEEKDAY_NUMBERS[d]]
                              ? `${minutesToHHMM(c.workingHours[WEEKDAY_NUMBERS[d]]![0])}–${minutesToHHMM(c.workingHours[WEEKDAY_NUMBERS[d]]![1])}`
                              : "Non-working"}
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                  <h3>Holidays ({c.holidays.length})</h3>
                  {c.holidays.length === 0 ? (
                    <p className="form-note">No holidays defined.</p>
                  ) : (
                    <ul>
                      {c.holidays.map((h) => (
                        <li key={h.date}>
                          {h.date} — {h.name}
                        </li>
                      ))}
                    </ul>
                  )}
                </Card>
              ))}
            </div>
          )}
        </div>
      ) : (
        <div style={{ marginTop: 20 }}>
          <DataTable<SlaEvaluation>
            columns={evaluationColumns}
            rows={evaluations}
            rowKey={(r) => r.id}
            searchPlaceholder="Search breaches"
            searchText={(r) =>
              `${entityById.get(r.entityId)?.number ?? r.entityId} ${policies.find((p) => p.id === r.policyId)?.name ?? r.policyId} ${r.target}`
            }
            emptyTitle={unavailable.includes("breach history") ? "Breach history unavailable" : "No breaches recorded"}
            emptyDescription="No SLA breach events exist yet. A breach is an event with which target, when, and by how much — not just a flag."
            filters={[
              {
                key: "target",
                label: "Target",
                options: [
                  { value: "response", label: "Response" },
                  { value: "resolution", label: "Resolution" },
                  { value: "fulfilment", label: "Fulfilment" },
                ],
                getValue: (r) => r.target,
              },
              {
                key: "recordType",
                label: "Record type",
                options: [
                  { value: "incident", label: "Incident" },
                  { value: "request", label: "Request" },
                ],
                getValue: (r) => r.entityType,
              },
            ]}
          />
        </div>
      )}

      {policyDialog ? (
        <Dialog
          title={policyDialog === "new" ? "New SLA policy" : `Edit ${policyDialog.name}`}
          onClose={() => setPolicyDialog(null)}
          size="large"
        >
          <PolicyForm
            policy={policyDialog === "new" ? undefined : policyDialog}
            calendars={calendars}
            onClose={() => setPolicyDialog(null)}
            onSubmit={submitPolicy}
          />
        </Dialog>
      ) : null}

      {calendarDialog ? (
        <Dialog
          title={calendarDialog === "new" ? "New SLA calendar" : `Edit ${calendarDialog.name}`}
          onClose={() => setCalendarDialog(null)}
          size="large"
        >
          <CalendarForm
            calendar={calendarDialog === "new" ? undefined : calendarDialog}
            onClose={() => setCalendarDialog(null)}
            onSubmit={submitCalendar}
          />
        </Dialog>
      ) : null}
    </SlaWorkspace>
  );
}
