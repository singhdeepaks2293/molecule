import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Badge,
  Button,
  PageHeader,
  Select,
  TextField,
  Textarea,
  ValidationSummary,
} from "../components/primitives";
import {
  Dialog,
  ErrorState,
  LoadingState,
  Skeleton,
} from "../components/feedback";
import { Icon } from "../components/icons";
import {
  getApi,
  hasPermission,
  isDesignPreview,
} from "../lib/api";
import { useToast } from "../lib/toast";
import { required, useForm } from "../lib/forms";
import { navigate } from "../lib/router";
import type {
  ApiError,
  Change,
  ChangeCalendarEntry,
  ChangeCalendarEntryKind,
  ChangeCalendarResult,
  ChangeConflict,
} from "../../shared/ipc";
import {
  PERM_CHANGE_READ,
  PERM_CHANGE_WRITE,
  changeCalendarKindLabel,
  changeConflictKindLabel,
  changeLifecycleLabel,
  changeTypeLabel,
  formatDateTime,
  parseIds,
} from "../lib/itsm";
import {
  ChangeCalendarSecondary,
  ChangeCalendarStaleBanner,
  ChangeCalendarWorkspace,
  safeChangeCalendarError,
  useChangeCalendarLoad,
} from "./ChangeCalendarWorkspace";

type View = "day" | "week" | "month";

/** Display kinds: the engine's three calendar-entry kinds, plus
 *  changes themselves, plus approval deadlines derived from pending
 *  approvals (see buildDisplayEntries). There is no CAB schedule in
 *  the engine — the UI never invents one. */
type DisplayKind = "change" | "maintenance" | "blackout" | "freeze" | "approval-deadline";

interface DisplayEntry {
  id: string;
  kind: DisplayKind;
  title: string;
  start: string;
  end: string;
  timezone?: string;
  changeNumber?: string;
  changeId?: string;
  detail?: string;
}

const KIND_FILTERS: Array<DisplayKind | "all"> = [
  "all",
  "change",
  "maintenance",
  "blackout",
  "freeze",
  "approval-deadline",
];

function displayKindLabel(kind: DisplayKind): string {
  switch (kind) {
    case "change":
      return "Change";
    case "approval-deadline":
      return "Approval deadline";
    default:
      return changeCalendarKindLabel(kind);
  }
}

function startOfDay(d: Date): Date {
  const out = new Date(d);
  out.setHours(0, 0, 0, 0);
  return out;
}

function addDays(d: Date, n: number): Date {
  const out = new Date(d);
  out.setDate(out.getDate() + n);
  return out;
}

function startOfWeek(d: Date): Date {
  const out = startOfDay(d);
  const day = out.getDay(); // 0 = Sunday
  const diff = (day + 6) % 7; // Monday start
  return addDays(out, -diff);
}

function startOfMonth(d: Date): Date {
  return new Date(d.getFullYear(), d.getMonth(), 1);
}

function endOfMonth(d: Date): Date {
  return new Date(d.getFullYear(), d.getMonth() + 1, 0);
}

function rangeFor(view: View, anchor: Date): [Date, Date] {
  if (view === "day") return [startOfDay(anchor), addDays(startOfDay(anchor), 1)];
  if (view === "week") {
    const start = startOfWeek(anchor);
    return [start, addDays(start, 7)];
  }
  const monthStart = startOfMonth(anchor);
  const gridStart = startOfWeek(monthStart);
  const gridEnd = addDays(startOfWeek(endOfMonth(anchor)), 7);
  return [gridStart, gridEnd];
}

function viewLabel(view: View, anchor: Date): string {
  if (view === "day")
    return anchor.toLocaleDateString(undefined, {
      weekday: "long",
      year: "numeric",
      month: "long",
      day: "numeric",
    });
  if (view === "week") {
    const start = startOfWeek(anchor);
    const end = addDays(start, 6);
    return `${start.toLocaleDateString(undefined, { month: "short", day: "numeric" })} – ${end.toLocaleDateString(undefined, { month: "short", day: "numeric", year: "numeric" })}`;
  }
  return anchor.toLocaleDateString(undefined, { month: "long", year: "numeric" });
}

function shiftAnchor(view: View, anchor: Date, delta: number): Date {
  if (view === "day") return addDays(anchor, delta);
  if (view === "week") return addDays(anchor, delta * 7);
  return new Date(anchor.getFullYear(), anchor.getMonth() + delta, 1);
}

function kindTone(
  kind: DisplayKind,
): "info" | "warning" | "ok" | "muted" | "danger" {
  switch (kind) {
    case "change":
      return "info";
    case "maintenance":
      return "ok";
    case "blackout":
    case "freeze":
      return "danger";
    case "approval-deadline":
      return "warning";
    default:
      return "muted";
  }
}

/** Flatten a ChangeCalendarResult into display entries. Approval
 *  deadlines are derived, not invented: a pending approval's
 *  expiresAt is a real deadline the engine recorded. CAB meetings
 *  are not in the engine result, so none are shown. */
function buildDisplayEntries(result: ChangeCalendarResult): DisplayEntry[] {
  const out: DisplayEntry[] = [];
  for (const change of result.changes) {
    if (!change.scheduledStart || !change.scheduledEnd) continue;
    out.push({
      id: `change-${change.id}`,
      kind: "change",
      title: `${change.number} — ${change.title}`,
      start: change.scheduledStart,
      end: change.scheduledEnd,
      timezone: change.windowTimezone ?? undefined,
      changeNumber: change.number,
      changeId: change.id,
      detail: `${changeTypeLabel(change.changeType)} · ${changeLifecycleLabel(change.lifecycleState)}`,
    });
    const approval = change.approval;
    if (
      change.approvalState === "pending" &&
      approval?.expiresAt
    ) {
      out.push({
        id: `deadline-${change.id}`,
        kind: "approval-deadline",
        title: `Approval deadline — ${change.number}`,
        start: approval.expiresAt,
        end: approval.expiresAt,
        timezone: change.windowTimezone ?? undefined,
        changeNumber: change.number,
        changeId: change.id,
        detail: `${changePolicyType(change)} · deciders: ${approval.deciders.join(", ") || "none"}`,
      });
    }
  }
  const addEntry = (
    entry: ChangeCalendarEntry,
    kind: "maintenance" | "blackout" | "freeze",
  ) => {
    out.push({
      id: `entry-${entry.id}`,
      kind,
      title: entry.name,
      start: entry.start,
      end: entry.end,
      timezone: entry.timezone,
      detail: [
        entry.reason ? `Reason: ${entry.reason}` : "",
        entry.ciScope.length > 0 ? `CI scope: ${entry.ciScope.join(", ")}` : "",
        entry.owner ? `Owner: ${entry.owner}` : "",
        entry.active ? "" : "Inactive",
      ]
        .filter(Boolean)
        .join(" · "),
    });
  };
  result.maintenanceWindows.forEach((e) => addEntry(e, "maintenance"));
  result.blackoutPeriods.forEach((e) => addEntry(e, "blackout"));
  result.freezePeriods.forEach((e) => addEntry(e, "freeze"));
  return out;
}

function changePolicyType(change: Change): string {
  const t = change.approval?.policyType;
  return t === "single"
    ? "Single approval"
    : t === "sequential"
      ? "Sequential approval"
      : t === "parallel"
        ? "Parallel approval"
        : "Approval";
}

function EntryLink({ entry }: { entry: DisplayEntry }) {
  if (entry.changeNumber) {
    return (
      <button
        type="button"
        className="link-button mono"
        onClick={() => navigate(`/app/changes/${entry.changeNumber}`)}
      >
        {entry.title}
      </button>
    );
  }
  return <span>{entry.title}</span>;
}

/**
 * Change calendar (Step 3, change doc §7). A view over scheduled
 * changes and the engine's maintenance/blackout/freeze entries, plus
 * approval deadlines derived from pending approvals. The calendar is
 * a view over what the engine reports — it never invents an entry.
 * CI/service overlays appear only where references exist (no CMDB
 * yet — none is invented).
 */
export function ChangeCalendarPage() {
  const { notify } = useToast();
  const [view, setView] = useState<View>("month");
  const [anchor, setAnchor] = useState<Date>(() => new Date());
  const [result, setResult] = useState<ChangeCalendarResult | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [kindFilter, setKindFilter] = useState<string>("all");
  const [showAddEntry, setShowAddEntry] = useState(false);
  const loadGuard = useChangeCalendarLoad();

  const canRead = isDesignPreview || hasPermission(PERM_CHANGE_READ);
  const canWrite = isDesignPreview || hasPermission(PERM_CHANGE_WRITE);
  const [from, to] = useMemo(() => rangeFor(view, anchor), [view, anchor]);

  const load = useCallback(async () => {
    const ticket = loadGuard.begin();
    setLoading(true);
    const res = await getApi().listChangeCalendar(
      from.toISOString(),
      to.toISOString(),
    );
    if (!res.ok) {
      // Failed refresh keeps last-good calendar labelled stale;
      // only a first-load failure is unavailable.
      if (!loadGuard.fail(ticket)) setError(res.error);
      setLoading(false);
      return;
    }
    if (!loadGuard.succeed(ticket)) return;
    setError(null);
    setResult(res.data);
    setLoading(false);
    // loadGuard identity changes with stale state; range drives reloads.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [from, to]);

  useEffect(() => {
    void load();
  }, [load]);

  const entries = useMemo(
    () => (result ? buildDisplayEntries(result) : []),
    [result],
  );
  const conflicts = useMemo(() => result?.conflicts ?? [], [result]);

  const visibleEntries = useMemo(() => {
    const inRange = entries.filter((e) => {
      const start = new Date(e.start);
      const end = new Date(e.end);
      return start < to && end >= from;
    });
    const filtered =
      kindFilter === "all"
        ? inRange
        : inRange.filter((e) => e.kind === kindFilter);
    return [...filtered].sort(
      (a, b) => new Date(a.start).getTime() - new Date(b.start).getTime(),
    );
  }, [entries, from, to, kindFilter]);

  const kindsPresent = useMemo(
    () => new Set(entries.map((e) => e.kind)),
    [entries],
  );
  const missingKinds = (
    ["maintenance", "blackout", "freeze"] as const
  ).filter((k) => !kindsPresent.has(k));

  /** A conflict record names the *other* side; a change entry is
   *  flagged when it is that other side (by id or number). The full
   *  conflict list is shown above the grid, so nothing is hidden
   *  when attribution is ambiguous. */
  const hasConflict = (entry: DisplayEntry): boolean =>
    conflicts.some(
      (c) =>
        (entry.changeId && c.otherId === entry.changeId) ||
        (entry.changeNumber && c.otherNumber === entry.changeNumber),
    );

  const days: Date[] = useMemo(() => {
    if (view === "day") return [startOfDay(anchor)];
    if (view === "week") {
      const start = startOfWeek(anchor);
      return Array.from({ length: 7 }, (_, i) => addDays(start, i));
    }
    const [gridStart, gridEnd] = rangeFor("month", anchor);
    const out: Date[] = [];
    for (let d = gridStart; d < gridEnd; d = addDays(d, 1)) out.push(d);
    return out;
  }, [view, anchor]);

  const entriesForDay = (day: Date): DisplayEntry[] => {
    const dayStart = startOfDay(day);
    const dayEnd = addDays(dayStart, 1);
    return visibleEntries.filter((e) => {
      const start = new Date(e.start);
      const end = new Date(e.end);
      return start < dayEnd && end >= dayStart;
    });
  };

  const isToday = (d: Date) => {
    const now = new Date();
    return (
      d.getFullYear() === now.getFullYear() &&
      d.getMonth() === now.getMonth() &&
      d.getDate() === now.getDate()
    );
  };

  const addEntry = async (req: {
    kind: ChangeCalendarEntryKind;
    name: string;
    start: string;
    end: string;
    timezone: string;
    ciScope: string[];
    owner: string;
    reason: string;
  }) => {
    if (isDesignPreview) {
      notify("success", "Preview only — no backend change was made");
      setShowAddEntry(false);
      return;
    }
    const res = await getApi().addChangeCalendarEntry({
      kind: req.kind,
      name: req.name,
      start: req.start,
      end: req.end,
      timezone: req.timezone,
      ciScope: req.ciScope,
      owner: req.owner || undefined,
      reason: req.reason || undefined,
    });
    if (!res.ok) {
      notify("error", safeChangeCalendarError(res.error));
      return;
    }
    notify("success", `Calendar entry “${req.name}” added.`);
    setShowAddEntry(false);
    await load();
  };

  return (
    <ChangeCalendarWorkspace>
      <PageHeader drawingNo="MOL-CC-001"
        title="Change calendar"
        description="Scheduled changes, maintenance windows, blackout and freeze periods, and approval deadlines. The calendar is a view over what the engine reports — it never invents an entry. The engine reports no CAB schedule, so none is shown."
        actions={
          <>
            <Button onClick={() => setAnchor(new Date())}>Today</Button>
            <Button onClick={() => void load()}>Refresh</Button>
            {canWrite ? (
              <Button variant="primary" onClick={() => setShowAddEntry(true)}>
                Add calendar entry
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
      {!canRead && !isDesignPreview ? (
        <ErrorState
          title="You don't have permission to view the change calendar"
          description="Your account does not have the itsm.change:read permission."
          details="Missing permission: itsm.change:read"
        />
      ) : loading && !result ? (
        <>
          <LoadingState label="Loading calendar…" />
          <Skeleton lines={4} label="Loading calendar" />
        </>
      ) : error && !result ? (
        <ErrorState
          title={
            error.code === "PERMISSION_DENIED"
              ? "You don't have permission to view the change calendar"
              : "Could not load the calendar"
          }
          description={
            error.code === "PERMISSION_DENIED"
              ? "Your account does not have the itsm.change:read permission."
              : "The change calendar could not be loaded."
          }
          details={safeChangeCalendarError(error)}
          onRetry={() => void load()}
        />
      ) : (
        <div>
          <ChangeCalendarStaleBanner staleSince={loadGuard.staleSince} />
          <ChangeCalendarSecondary title="Calendar scope — engine entries for this range only, no CAB schedule">
            <p className="form-note">
              {visibleEntries.length} entr
              {visibleEntries.length === 1 ? "y" : "ies"} shown for{" "}
              {viewLabel(view, anchor)} from the last successful load;
              the kind filter covers loaded entries only. Changes
              without a scheduled window do not appear, and the engine
              reports no CAB schedule, so none is shown. CI scope is
              shown as recorded on each entry; no overlay is inferred.
            </p>
          </ChangeCalendarSecondary>
          <div
            style={{
              display: "flex",
              gap: 8,
              flexWrap: "wrap",
              alignItems: "center",
              marginBottom: 12,
            }}
          >
            <Button onClick={() => setAnchor((a) => shiftAnchor(view, a, -1))}>
              ← Previous
            </Button>
            <Button onClick={() => setAnchor((a) => shiftAnchor(view, a, 1))}>
              Next →
            </Button>
            <strong>{viewLabel(view, anchor)}</strong>
            <span style={{ display: "flex", gap: 4 }} role="group" aria-label="Calendar view">
              {(["day", "week", "month"] as View[]).map((v) => (
                <Button
                  key={v}
                  variant={view === v ? "primary" : "secondary"}
                  onClick={() => setView(v)}
                >
                  {v === "day" ? "Day" : v === "week" ? "Week" : "Month"}
                </Button>
              ))}
            </span>
            <Select
              id="calendar-kind"
              label="Show"
              options={KIND_FILTERS.map((k) => ({
                value: k,
                label: k === "all" ? "All kinds" : displayKindLabel(k),
              }))}
              value={kindFilter}
              onChange={(e) => setKindFilter(e.target.value)}
            />
          </div>

          {conflicts.length > 0 ? (
            <div style={{ marginBottom: 12 }}>
              <p className="field-error" role="alert">
                {conflicts.length} conflict
                {conflicts.length === 1 ? "" : "s"} reported in this range:
              </p>
              <ul style={{ margin: 0, paddingLeft: 18 }}>
                {conflicts.map((c: ChangeConflict) => (
                  <li key={c.id}>
                    {changeConflictKindLabel(c.kind)}
                    {c.otherNumber ? ` with ${c.otherNumber}` : ""} ·{" "}
                    {formatDateTime(c.overlapStart)} →{" "}
                    {formatDateTime(c.overlapEnd)} ·{" "}
                    {c.state === "open"
                      ? "Open"
                      : c.state === "overridden-with-reason"
                        ? "Overridden with reason"
                        : "Unknown state"}
                    {c.sharedCiIds.length > 0 ? (
                      <>
                        <br />
                        <span className="form-note">
                          Shared CIs: {c.sharedCiIds.join(", ")}
                        </span>
                      </>
                    ) : null}
                  </li>
                ))}
              </ul>
            </div>
          ) : null}

          {visibleEntries.length === 0 ? (
            <p className="form-note">
              {loadGuard.staleSince
                ? "Entries for this range are unknown — the latest refresh failed, so this is not a claim that nothing is scheduled."
                : "No calendar entries in this range. Changes with a scheduled window appear here automatically; unscheduled changes do not."}
            </p>
          ) : null}
          {missingKinds.length > 0 &&
          visibleEntries.length > 0 &&
          !loadGuard.staleSince ? (
            <p className="form-note" role="note">
              No{" "}
              {missingKinds.map((k) => changeCalendarKindLabel(k)).join(", ")}{" "}
              registered in this range — the calendar shows only what the
              engine reports. CI scope is shown as recorded on each
              entry; no overlay is inferred.
            </p>
          ) : null}

          {view === "day" ? (
            <ol style={{ margin: 0, paddingLeft: 20 }}>
              {visibleEntries.map((e) => (
                <li key={e.id} style={{ marginBottom: 12 }}>
                  <p style={{ margin: "0 0 4px" }}>
                    <Badge tone={kindTone(e.kind)}>
                      {displayKindLabel(e.kind)}
                    </Badge>{" "}
                    {hasConflict(e) ? <Badge tone="danger">Conflict</Badge> : null}{" "}
                    <span className="form-note">
                      {formatDateTime(e.start)}
                      {e.end !== e.start ? ` → ${formatDateTime(e.end)}` : ""}
                      {e.timezone ? ` (${e.timezone})` : ""}
                    </span>
                  </p>
                  <p style={{ margin: 0 }}>
                    <EntryLink entry={e} />
                    {e.detail ? (
                      <>
                        <br />
                        <span className="form-note">{e.detail}</span>
                      </>
                    ) : null}
                  </p>
                </li>
              ))}
            </ol>
          ) : (
            <div
              style={{
                display: "grid",
                gridTemplateColumns: "repeat(7, 1fr)",
                gap: 4,
              }}
            >
              {["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"].map((d) => (
                <div
                  key={d}
                  style={{ fontWeight: 600, padding: "4px 6px" }}
                >
                  {d}
                </div>
              ))}
              {days.map((day) => {
                const dayEntries = entriesForDay(day);
                const inMonth =
                  view !== "month" || day.getMonth() === anchor.getMonth();
                return (
                  <div
                    key={day.toISOString()}
                    style={{
                      border: "1px solid var(--surface-border)",
                      borderRadius: 6,
                      padding: 6,
                      minHeight: 88,
                      opacity: inMonth ? 1 : 0.45,
                      background: isToday(day)
                        ? "var(--sheet-2)"
                        : undefined,
                    }}
                  >
                    <div style={{ fontWeight: isToday(day) ? 700 : 400 }}>
                      {day.getDate()}
                    </div>
                    {dayEntries.slice(0, 3).map((e) => (
                      <div
                        key={e.id}
                        style={{
                          fontSize: 12,
                          marginTop: 4,
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                        title={e.title}
                      >
                        {hasConflict(e) ? (
                          <span
                            className="calendar-conflict"
                            role="img"
                            aria-label="Conflict reported by the engine"
                            title="Conflict reported by the engine"
                          >
                            <Icon name="alert" size={12} />
                          </span>
                        ) : null}
                        <EntryLink entry={e} />
                      </div>
                    ))}
                    {dayEntries.length > 3 ? (
                      <div className="form-note">
                        +{dayEntries.length - 3} more
                      </div>
                    ) : null}
                  </div>
                );
              })}
            </div>
          )}
          <p className="form-note">
            Clicking a change entry opens the change. The alert marker
            marks entries the engine reports a conflict for; the
            full conflict list is shown above the grid.
          </p>
        </div>
      )}
      {showAddEntry ? (
        <AddCalendarEntryDialog
          onClose={() => setShowAddEntry(false)}
          onSubmit={addEntry}
        />
      ) : null}
    </ChangeCalendarWorkspace>
  );
}

function AddCalendarEntryDialog({
  onClose,
  onSubmit,
}: {
  onClose: () => void;
  onSubmit: (req: {
    kind: ChangeCalendarEntryKind;
    name: string;
    start: string;
    end: string;
    timezone: string;
    ciScope: string[];
    owner: string;
    reason: string;
  }) => void;
}) {
  const form = useForm<{
    kind: string;
    name: string;
    start: string;
    end: string;
    timezone: string;
    ciScope: string;
    owner: string;
    reason: string;
  }>({
    initialValues: {
      kind: "maintenance",
      name: "",
      start: "",
      end: "",
      timezone: "UTC",
      ciScope: "",
      owner: "",
      reason: "",
    },
    fields: {
      kind: { label: "Kind", id: "cal-kind" },
      name: { label: "Name", id: "cal-name" },
      start: { label: "Start", id: "cal-start" },
      end: { label: "End", id: "cal-end" },
      timezone: { label: "Timezone", id: "cal-tz" },
      ciScope: { label: "CI scope", id: "cal-ci" },
      owner: { label: "Owner", id: "cal-owner" },
      reason: { label: "Reason", id: "cal-reason" },
    },
    validators: {
      name: required("A name is required."),
      start: required("A start is required."),
      end: required("An end is required."),
      timezone: required("A timezone is required."),
    },
    onSubmit: (v) => {
      const start = new Date(v.start);
      const end = new Date(v.end);
      if (!Number.isNaN(start.getTime()) && !Number.isNaN(end.getTime()) && end <= start) {
        return;
      }
      onSubmit({
        kind: v.kind as ChangeCalendarEntryKind,
        name: v.name.trim(),
        start: start.toISOString(),
        end: end.toISOString(),
        timezone: v.timezone.trim(),
        ciScope: parseIds(v.ciScope),
        owner: v.owner.trim(),
        reason: v.reason.trim(),
      });
    },
  });
  const startMs = form.values.start ? new Date(form.values.start).getTime() : NaN;
  const endMs = form.values.end ? new Date(form.values.end).getTime() : NaN;
  const windowInvalid =
    !Number.isNaN(startMs) && !Number.isNaN(endMs) && endMs <= startMs;
  return (
    <Dialog title="Add calendar entry" onClose={onClose}>
      <p className="form-note">
        Maintenance windows, blackout and freeze periods are what
        conflict checks refuse or override against. A freeze or
        blackout overlap is a hard refusal for scheduling; a
        maintenance overlap can be overridden with a reason.
      </p>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <Select
          label="Kind"
          options={[
            { value: "maintenance", label: "Maintenance window" },
            { value: "blackout", label: "Blackout" },
            { value: "freeze", label: "Freeze" },
          ]}
          {...form.fieldProps("kind")}
        />
        <TextField label="Name" required {...form.fieldProps("name")} />
        <TextField label="Start" required type="datetime-local" {...form.fieldProps("start")} />
        <TextField label="End" required type="datetime-local" {...form.fieldProps("end")} />
        {windowInvalid ? (
          <p className="field-error" role="alert">
            The end must be after the start.
          </p>
        ) : null}
        <TextField
          label="Timezone"
          required
          hint="IANA timezone name, e.g. UTC or Asia/Kolkata."
          {...form.fieldProps("timezone")}
        />
        <TextField
          label="CI scope"
          hint="Comma-separated free-text CI references this entry covers. Empty means all CIs."
          {...form.fieldProps("ciScope")}
        />
        <TextField label="Owner" hint="Optional." {...form.fieldProps("owner")} />
        <Textarea
          label="Reason"
          hint="Optional. Why this window exists."
          rows={2}
          {...form.fieldProps("reason")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting} disabled={windowInvalid}>
            Add entry
          </Button>
        </div>
      </form>
    </Dialog>
  );
}
