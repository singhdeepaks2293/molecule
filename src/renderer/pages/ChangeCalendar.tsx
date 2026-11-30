import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Badge,
  Button,
  PageHeader,
  Select,
} from "../components/primitives";
import {
  ErrorState,
  LoadingState,
  Skeleton,
} from "../components/feedback";
import {
  getApi,
  hasPermission,
  isDesignPreview,
} from "../lib/api";
import { navigate } from "../lib/router";
import type { ApiError, ChangeCalendarEntry, ChangeCalendarEntryKind } from "../../shared/ipc";
import {
  PERM_CHANGE_READ,
  changeCalendarKindLabel,
  formatDateTime,
} from "../lib/itsm";

type View = "day" | "week" | "month";

const KIND_FILTERS: Array<ChangeCalendarEntryKind | "all"> = [
  "all",
  "change",
  "maintenance-window",
  "blackout",
  "freeze",
  "cab-meeting",
  "approval-deadline",
];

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
  kind: ChangeCalendarEntryKind,
): "info" | "warning" | "ok" | "muted" | "danger" {
  switch (kind) {
    case "change":
      return "info";
    case "maintenance-window":
      return "ok";
    case "blackout":
    case "freeze":
      return "danger";
    case "cab-meeting":
      return "warning";
    case "approval-deadline":
      return "warning";
    default:
      return "muted";
  }
}

function EntryLink({ entry }: { entry: ChangeCalendarEntry }) {
  const label = entry.changeNumber ?? entry.title;
  if (entry.changeNumber) {
    return (
      <button
        type="button"
        className="link-button mono"
        onClick={() => navigate(`/app/changes/${entry.changeNumber}`)}
      >
        {label}
      </button>
    );
  }
  return <span>{entry.title}</span>;
}

/**
 * Change calendar (Step 3, change doc §7). A view over scheduled
 * changes (and maintenance windows), not a separate record type:
 * every change with a scheduled window appears on it. Maintenance
 * windows, blackout/freeze periods, CAB meetings and approval
 * deadlines appear only where the engine reports them — the UI never
 * invents one. CI/service overlays appear only where references
 * exist (no CMDB yet — none is invented).
 */
export function ChangeCalendarPage() {
  const [view, setView] = useState<View>("month");
  const [anchor, setAnchor] = useState<Date>(() => new Date());
  const [entries, setEntries] = useState<ChangeCalendarEntry[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [kindFilter, setKindFilter] = useState<string>("all");

  const canRead = isDesignPreview || hasPermission(PERM_CHANGE_READ);
  const [from, to] = useMemo(() => rangeFor(view, anchor), [view, anchor]);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    const res = await getApi().listChangeCalendar(
      from.toISOString(),
      to.toISOString(),
    );
    if (!res.ok) {
      setError(res.error);
      setLoading(false);
      return;
    }
    setEntries(res.data);
    setLoading(false);
  }, [from, to]);

  useEffect(() => {
    void load();
  }, [load]);

  // Design preview: the wrapper returns the labelled preview rows
  // only when there is no session; in the app the preview session
  // still goes through listChangeCalendar, whose preview value is
  // PREVIEW_CALENDAR_ENTRIES. Filter them to the visible range.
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
    [
      "maintenance-window",
      "blackout",
      "freeze",
      "cab-meeting",
      "approval-deadline",
    ] as ChangeCalendarEntryKind[]
  ).filter((k) => !kindsPresent.has(k));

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

  const entriesForDay = (day: Date): ChangeCalendarEntry[] => {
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

  return (
    <div>
      <PageHeader
        title="Change calendar"
        description="Scheduled changes, maintenance windows, blackout and freeze periods, CAB meetings and approval deadlines. The calendar is a view over what the engine reports — it never invents an entry."
        actions={
          <Button onClick={() => setAnchor(new Date())}>Today</Button>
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
      ) : loading ? (
        <>
          <LoadingState label="Loading calendar…" />
          <Skeleton lines={4} label="Loading calendar" />
        </>
      ) : error ? (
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
          details={error.message}
          onRetry={() => void load()}
        />
      ) : (
        <div>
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
                label: k === "all" ? "All kinds" : changeCalendarKindLabel(k),
              }))}
              value={kindFilter}
              onChange={(e) => setKindFilter(e.target.value)}
            />
          </div>

          {visibleEntries.length === 0 ? (
            <p className="form-note">
              No calendar entries in this range. Changes with a scheduled
              window appear here automatically.
            </p>
          ) : null}
          {missingKinds.length > 0 && visibleEntries.length > 0 ? (
            <p className="form-note" role="note">
              No {missingKinds.map((k) => changeCalendarKindLabel(k)).join(", ")}{" "}
              registered in this range — the calendar shows only what the
              engine reports, and no CI/service overlay exists because
              there is no CMDB yet.
            </p>
          ) : null}

          {view === "day" ? (
            <ol style={{ margin: 0, paddingLeft: 20 }}>
              {visibleEntries.map((e) => (
                <li key={e.id} style={{ marginBottom: 12 }}>
                  <p style={{ margin: "0 0 4px" }}>
                    <Badge tone={kindTone(e.kind)}>
                      {changeCalendarKindLabel(e.kind)}
                    </Badge>{" "}
                    {e.hasConflict ? <Badge tone="danger">Conflict</Badge> : null}{" "}
                    <span className="form-note">
                      {formatDateTime(e.start)} → {formatDateTime(e.end)}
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
                gridTemplateColumns: `repeat(${view === "week" ? 7 : 7}, 1fr)`,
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
                      border: "1px solid var(--hatch-widget-border)",
                      borderRadius: 6,
                      padding: 6,
                      minHeight: 88,
                      opacity: inMonth ? 1 : 0.45,
                      background: isToday(day)
                        ? "var(--hatch-widget-surface-muted)"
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
                        {e.hasConflict ? "⚠ " : ""}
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
            Clicking a change entry opens the change. Conflict indicators
            (⚠) mark entries the engine reports a conflict for; the
            conflict itself is shown on the change detail page.
          </p>
        </div>
      )}
    </div>
  );
}
