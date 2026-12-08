/**
 * ITSM Step 5 — shared renderer helpers (presentation only).
 *
 * CONTRACT STATUS — READ BEFORE EDITING: Track A (Rust engine) owns
 * the Step 5 IPC contract. The shapes below were RECONCILED against
 * Track A's landed engine code (rust/src/events.rs, read 2026-12-01
 * while uncommitted in the working tree): envelope (snake_case),
 * `events.list` returning `{events, limit, offset}` with NO total,
 * `outbox.status` reporting per-consumer pending as the
 * `perConsumerPending` MAP, DLQ returning a bare array, rules CRUD
 * taking `ruleId` (not `id`) with no optimistic-concurrency version
 * and no renames on update, conditions as `{all|any|not}` +
 * `{field, op, value}`, actions limited to `sla.evaluate` /
 * `notification.send`, Kafka status as `not-configured` /
 * `configured-no-client`. Anything still marked ASSUMPTION below is
 * NOT yet verified against a live engine run — see the Step 5
 * verification notes in the Track C report.
 *
 * Bridge mapping (assumed preload camelCase names, following the
 * existing convention — e.g. `itsm.outbox.status` -> `getOutboxStatus`):
 *   events.list         -> listEvents
 *   events.get          -> getEvent
 *   events.schema.list  -> listEventSchemas
 *   events.schema.get   -> getEventSchema
 *   itsm.outbox.status  -> getOutboxStatus (existing; extended result)
 *   itsm.outbox.list    -> listOutboxEvents (existing; extended filters)
 *   itsm.outbox.dispatch-> dispatchOutbox (existing)
 *   itsm.outbox.retry   -> retryOutboxEvent
 *   itsm.outbox.discard -> discardOutboxEvent
 *   itsm.outbox.replay  -> replayOutbox
 *   events.dlq.list     -> listDlqEntries
 *   events.rules.list   -> listEcaRules
 *   events.rules.get    -> getEcaRule
 *   events.rules.create -> createEcaRule
 *   events.rules.update -> updateEcaRule
 *   events.rules.enable -> enableEcaRule
 *   events.rules.disable-> disableEcaRule
 *   events.rules.test   -> testEcaRule
 *   events.kafka.status -> getKafkaStatus
 * If Track A lands different preload names, change ONLY the
 * `Step5Bridge` interface in `lib/api.ts` — the pages call
 * `getApi()` and never touch the bridge directly.
 *
 * Wire-shape tolerance: the brief gives `events.list` rows in
 * camelCase, but the Step 2 outbox envelope is snake_case. Every
 * normalizer below accepts BOTH casings and produces one canonical
 * camelCase view, so a Track A casing choice cannot break the pages.
 * Unknown extra fields are ignored (never rendered as prose, never
 * logged). No tokens or secrets are ever held here.
 */

export const PERM_EVENTS_READ = "events:read";
export const PERM_EVENTS_MANAGE = "events:manage";

/** Modules the event stream can be filtered by (brief §1). */
export const EVENT_MODULES = [
  "aaa",
  "itsm",
  "network",
  "security",
  "secrets",
] as const;

export type EventModule = (typeof EVENT_MODULES)[number];

export function eventModuleLabel(module: string): string {
  switch (module) {
    case "aaa":
      return "AAA";
    case "itsm":
      return "ITSM";
    case "network":
      return "Network";
    case "security":
      return "Security";
    case "secrets":
      return "Secrets";
    default:
      return module;
  }
}

/** Derive a module label from an event type for display only.
 *  Filtering is server-side (`module` param); this only labels rows
 *  whose type carries a module segment. */
export function moduleOfEventType(eventType: string): string {
  const lower = eventType.toLowerCase();
  for (const m of EVENT_MODULES) {
    if (lower === m || lower.startsWith(`${m}.`) || lower.includes(`.${m}.`)) {
      return m;
    }
  }
  return "";
}

/* ------------------------------------------------------------------ */
/* Events                                                              */
/* ------------------------------------------------------------------ */

export interface Step5Event {
  eventId: string;
  eventType: string;
  eventVersion: number | null;
  schemaId: string | null;
  occurredAt: string;
  producer: string;
  source: string;
  workspace: string;
  entityType: string;
  entityId: string;
  aggregateId: string;
  actorType: string;
  actorId: string;
  actorRoles: string[];
  correlationId: string | null;
  causationId: string | null;
  aggregateSequence: number | null;
  payload: Record<string, unknown>;
  /** Outbox delivery state, when the row came from the outbox. */
  status: string | null;
  attempts: number | null;
  /** The raw row, kept for the detail view's full-envelope JSON. */
  raw: Record<string, unknown>;
}

function asRecord(value: unknown): Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

function asString(value: unknown): string {
  return typeof value === "string" ? value : "";
}

function asStringOrNull(value: unknown): string | null {
  return typeof value === "string" ? value : null;
}

function asNumberOrNull(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function pick(raw: Record<string, unknown>, camel: string, snake: string): unknown {
  return raw[camel] !== undefined ? raw[camel] : raw[snake];
}

/** Normalize one event row (camelCase or snake_case) or return null
 *  when it has no usable event id / type. */
export function normalizeEvent(raw: unknown): Step5Event | null {
  const r = asRecord(raw);
  const eventId = asString(pick(r, "eventId", "event_id"));
  const eventType = asString(pick(r, "eventType", "event_type"));
  if (!eventId || !eventType) return null;
  const entity = asRecord(pick(r, "entity", "entity"));
  const actor = asRecord(pick(r, "actor", "actor"));
  const metadata = asRecord(pick(r, "metadata", "metadata"));
  const actorRolesRaw = actor.roles;
  return {
    eventId,
    eventType,
    eventVersion: asNumberOrNull(pick(r, "eventVersion", "event_version")),
    schemaId:
      asStringOrNull(pick(r, "schemaId", "schema_id")) ??
      asStringOrNull(metadata.schema_id) ??
      asStringOrNull(metadata.schemaId),
    occurredAt: asString(pick(r, "occurredAt", "occurred_at")),
    producer: asString(pick(r, "producer", "producer")),
    source: asString(pick(r, "source", "source")),
    workspace: asString(pick(r, "workspace", "workspace")),
    entityType: asString(entity.type),
    entityId: asString(entity.id),
    aggregateId:
      asString(entity.aggregateId) ||
      asString(entity.aggregate_id) ||
      asString(entity.id),
    actorType: asString(actor.type),
    actorId: asString(actor.id),
    actorRoles: Array.isArray(actorRolesRaw)
      ? actorRolesRaw.filter((x): x is string => typeof x === "string")
      : [],
    correlationId: asStringOrNull(pick(r, "correlationId", "correlation_id")),
    causationId: asStringOrNull(pick(r, "causationId", "causation_id")),
    aggregateSequence: asNumberOrNull(
      pick(r, "aggregateSequence", "aggregate_sequence"),
    ),
    payload: asRecord(pick(r, "payload", "payload")),
    status: asStringOrNull(pick(r, "status", "status")),
    attempts: asNumberOrNull(pick(r, "attempts", "attempts")),
    raw: r,
  };
}

export interface EventListResult {
  events: Step5Event[];
  /** The engine returns a filter-wide `total` (added in the Step 5
   *  verification pass); `totalKnown` is true when it is present. */
  total: number;
  totalKnown: boolean;
  limit: number;
  offset: number;
}

export interface EventListFilters {
  module?: string;
  eventType?: string;
  aggregateId?: string;
  actorId?: string;
  from?: string;
  to?: string;
  limit?: number;
  offset?: number;
}

/** Normalize an `events.list` response: either the brief's
 *  `{events, total, limit, offset}` envelope or a bare array (the
 *  Step 4 lists return bare arrays). The engine returns a filter-wide
 *  `total` (added in the Step 5 verification pass); when it is absent
 *  `totalKnown` is false and `total` is the page length — callers must
 *  not present it as the full match count. */
export function normalizeEventList(raw: unknown): EventListResult {
  if (Array.isArray(raw)) {
    const events = raw
      .map((entry) => normalizeEvent(entry))
      .filter((entry): entry is Step5Event => entry !== null);
    return { events, total: events.length, totalKnown: false, limit: events.length, offset: 0 };
  }
  const r = asRecord(raw);
  const rowsRaw = r.events ?? r.rows ?? r.items;
  const events: Step5Event[] = [];
  if (Array.isArray(rowsRaw)) {
    for (const entry of rowsRaw) {
      const event = normalizeEvent(entry);
      if (event) events.push(event);
    }
  }
  const totalRaw = asNumberOrNull(r.total);
  return {
    events,
    total: totalRaw ?? events.length,
    totalKnown: totalRaw !== null,
    limit: asNumberOrNull(r.limit) ?? events.length,
    offset: asNumberOrNull(r.offset) ?? 0,
  };
}

/** Normalize an `events.get` response: a bare event or `{event}`. */
export function normalizeSingleEvent(raw: unknown): Step5Event | null {
  const r = asRecord(raw);
  if (r.event !== undefined) return normalizeEvent(r.event);
  return normalizeEvent(raw);
}

/** Normalize an `events.schema.list` response: a bare array or
 *  `{schemas: [...]}`. */
export function normalizeEventSchemaList(raw: unknown): EventSchemaEntry[] {
  const rows = Array.isArray(raw)
    ? raw
    : (asRecord(raw).schemas ?? asRecord(raw).entries ?? []);
  if (!Array.isArray(rows)) return [];
  return rows
    .map((entry) => normalizeEventSchema(entry))
    .filter((entry): entry is EventSchemaEntry => entry !== null);
}

/** Normalize an `events.rules.list` response: the brief's `{rules}`
 *  envelope or a bare array. */
export function normalizeEcaRuleList(raw: unknown): EcaRule[] {
  const rows = Array.isArray(raw) ? raw : asRecord(raw).rules;
  if (!Array.isArray(rows)) return [];
  return rows
    .map((entry) => normalizeEcaRule(entry))
    .filter((entry): entry is EcaRule => entry !== null);
}

export interface OutboxActionResult {
  eventId: string;
  status: string | null;
  note: string | null;
  raw: Record<string, unknown>;
}

export function normalizeOutboxActionResult(raw: unknown): OutboxActionResult {
  const r = asRecord(raw);
  return {
    eventId: asString(pick(r, "eventId", "event_id")),
    status: asStringOrNull(pick(r, "status", "status")),
    note: asStringOrNull(pick(r, "note", "note")),
    raw: r,
  };
}

export interface ReplayResult {
  replayedCount: number;
  raw: Record<string, unknown>;
}

export function normalizeReplayResult(raw: unknown): ReplayResult {
  const r = asRecord(raw);
  return {
    replayedCount:
      asNumberOrNull(pick(r, "replayedCount", "replayed_count")) ?? 0,
    raw: r,
  };
}

export interface EventSchemaEntry {
  eventType: string;
  version: number | null;
  schemaId: string;
  compatibility: string | null;
}

export function normalizeEventSchema(raw: unknown): EventSchemaEntry | null {
  const r = asRecord(raw);
  const eventType = asString(pick(r, "eventType", "event_type"));
  const schemaId = asString(pick(r, "schemaId", "schema_id"));
  if (!eventType || !schemaId) return null;
  return {
    eventType,
    version: asNumberOrNull(pick(r, "version", "version")),
    schemaId,
    compatibility: asStringOrNull(
      pick(r, "compatibility", "compatibility"),
    ),
  };
}

/* ------------------------------------------------------------------ */
/* Outbox — extended status, DLQ, replay, Kafka                       */
/* ------------------------------------------------------------------ */

export interface ConsumerDelivery {
  consumer: string;
  pending: number | null;
  lag: number | null;
  oldestPendingAgeSeconds: number | null;
  state: string | null;
}

export function normalizeConsumerDelivery(raw: unknown): ConsumerDelivery | null {
  const r = asRecord(raw);
  const consumer = asString(pick(r, "consumer", "consumer"));
  if (!consumer) return null;
  return {
    consumer,
    pending: asNumberOrNull(pick(r, "pending", "pending")),
    lag: asNumberOrNull(pick(r, "lag", "lag")),
    oldestPendingAgeSeconds: asNumberOrNull(
      pick(r, "oldestPendingAgeSeconds", "oldest_pending_age_seconds"),
    ),
    state: asStringOrNull(pick(r, "state", "state")),
  };
}

/** Per-consumer delivery status, from the extended outbox status.
 *  The engine (Track A) reports it as a MAP — `perConsumerPending:
 *  {consumer: pendingCount}` — so map shapes are accepted as well
 *  as the brief's array shape. Lag / oldest-pending-age per consumer
 *  are NOT reported by the engine (only a global oldest-pending),
 *  so those fields are null unless the engine adds them. Returns
 *  null when the engine build reports nothing per-consumer — the
 *  page must then say so, never invent zeros. */
export function consumerDeliveriesFromStatus(
  status: unknown,
): ConsumerDelivery[] | null {
  const r = asRecord(status);
  const raw = r.perConsumer ?? r.per_consumer ?? r.consumers;
  if (Array.isArray(raw)) {
    return raw
      .map((entry) => normalizeConsumerDelivery(entry))
      .filter((entry): entry is ConsumerDelivery => entry !== null);
  }
  const mapRaw = r.perConsumerPending ?? r.per_consumer_pending ?? raw;
  if (mapRaw !== null && typeof mapRaw === "object" && !Array.isArray(mapRaw)) {
    const entries: ConsumerDelivery[] = [];
    for (const [consumer, count] of Object.entries(
      mapRaw as Record<string, unknown>,
    )) {
      entries.push({
        consumer,
        pending: asNumberOrNull(count),
        lag: null,
        oldestPendingAgeSeconds: null,
        state: null,
      });
    }
    return entries;
  }
  return null;
}

export interface DlqEntry {
  eventId: string;
  eventType: string;
  consumer: string;
  attempts: number | null;
  firstFailedAt: string | null;
  lastAttemptAt: string | null;
  lastError: string | null;
  aggregateId: string | null;
  raw: Record<string, unknown>;
}

export function normalizeDlqEntry(raw: unknown): DlqEntry | null {
  const r = asRecord(raw);
  const eventId = asString(pick(r, "eventId", "event_id"));
  if (!eventId) return null;
  const errorRaw = pick(r, "lastError", "last_error");
  const errorObj = asRecord(errorRaw);
  return {
    eventId,
    eventType: asString(pick(r, "eventType", "event_type")),
    consumer: asString(pick(r, "consumer", "consumer")),
    attempts: asNumberOrNull(pick(r, "attempts", "attempts")),
    firstFailedAt:
      asStringOrNull(pick(r, "firstFailedAt", "first_failed_at")) ??
      // The engine reports the dead-letter row's creation time
      // (`createdAt`); that is when the entry was dead-lettered.
      asStringOrNull(pick(r, "createdAt", "created_at")),
    lastAttemptAt: asStringOrNull(pick(r, "lastAttemptAt", "last_attempt_at")),
    lastError:
      typeof errorRaw === "string"
        ? errorRaw
        : asStringOrNull(errorObj.message) ?? asStringOrNull(errorObj.code),
    aggregateId: asStringOrNull(pick(r, "aggregateId", "aggregate_id")),
    raw: r,
  };
}

export interface DlqListResult {
  entries: DlqEntry[];
  total: number;
}

/** Normalize an `events.dlq.list` response: `{entries, total}` or a
 *  bare array. */
export function normalizeDlqList(raw: unknown): DlqListResult {
  const rows = Array.isArray(raw) ? raw : asRecord(raw).entries;
  const entries: DlqEntry[] = [];
  if (Array.isArray(rows)) {
    for (const entry of rows) {
      const dlq = normalizeDlqEntry(entry);
      if (dlq) entries.push(dlq);
    }
  }
  const totalRaw = Array.isArray(raw)
    ? null
    : asNumberOrNull(asRecord(raw).total);
  return { entries, total: totalRaw ?? entries.length };
}

export type KafkaState =
  | "not-configured"
  | "configured-no-client"
  | "connected"
  | "degraded"
  | "unavailable";

export interface KafkaStatus {
  state: KafkaState;
  broker: string | null;
  tls: string | null;
  saslMechanism: string | null;
  lastError: string | null;
  raw: Record<string, unknown>;
}

export function normalizeKafkaStatus(raw: unknown): KafkaStatus | null {
  const r = asRecord(raw);
  const stateRaw = asString(pick(r, "state", "state"));
  const known: KafkaState[] = [
    "not-configured",
    "configured-no-client",
    "connected",
    "degraded",
    "unavailable",
  ];
  const state: KafkaState = (
    known.includes(stateRaw as KafkaState) ? stateRaw : "unavailable"
  ) as KafkaState;
  const tlsRaw = pick(r, "tls", "tls");
  return {
    state,
    broker: asStringOrNull(pick(r, "broker", "broker")),
    tls:
      typeof tlsRaw === "string"
        ? tlsRaw
        : tlsRaw === true
          ? "enabled"
          : tlsRaw === false
            ? "disabled"
            : null,
    saslMechanism: asStringOrNull(
      pick(r, "saslMechanism", "sasl_mechanism"),
    ),
    lastError: asStringOrNull(pick(r, "lastError", "last_error")),
    raw: r,
  };
}

export function kafkaStateLabel(state: KafkaState): string {
  switch (state) {
    case "not-configured":
      return "Not configured";
    case "configured-no-client":
      return "Configured — no client";
    case "connected":
      return "Connected";
    case "degraded":
      return "Degraded";
    case "unavailable":
      return "Unavailable";
  }
}

export function formatAgeSeconds(seconds: number | null | undefined): string {
  if (seconds === null || seconds === undefined) return "—";
  if (seconds < 60) return `${seconds}s`;
  if (seconds < 3600) return `${Math.floor(seconds / 60)}m ${seconds % 60}s`;
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor((seconds % 3600) / 60);
  return `${hours}h ${minutes}m`;
}

/* ------------------------------------------------------------------ */
/* ECA rules — condition model                                         */
/* ------------------------------------------------------------------ */

/**
 * Condition wire shape (ENGINE-VERIFIED — Track A, rust/src/events.rs
 * `eval_condition` / `validate_condition`, read 2026-12-01):
 *   clause: { field: "payload.priority", op: "==", value: "P1" }
 *   group:  { all: [...] } | { any: [...] } | { not: <condition> }
 * Field paths must start with `payload.` or be one of event_type,
 * entity.type, entity.id, entity.aggregate_id, actor.id, actor.type,
 * aggregate_sequence, occurred_at, correlation_id. Operators:
 * ==, !=, <, <=, >, >=, in, contains, exists (exists takes an
 * optional boolean value, default true). Time-window / correlation
 * conditions are refused by the engine (UNSUPPORTED). The condition
 * is data, never code; the engine validates it at save time and the
 * UI surfaces engine refusals verbatim.
 */
export type EcaCondition =
  | {
      kind: "comparison";
      field: string;
      operator: string;
      value: unknown;
    }
  | {
      kind: "group";
      operator: "and" | "or" | "not";
      conditions: EcaCondition[];
    };

export const CONDITION_OPERATORS = [
  "==",
  "!=",
  "<",
  "<=",
  ">",
  ">=",
  "in",
  "contains",
  "exists",
] as const;

export type ConditionOperator = (typeof CONDITION_OPERATORS)[number];

/** Parse any engine-supplied condition JSON into the form model.
 *  Returns null when the shape is unrecognised — the page then shows
 *  the raw JSON read-only instead of guessing. */
export function parseCondition(raw: unknown): EcaCondition | null {
  const r = asRecord(raw);
  if (Object.keys(r).length === 0) return null;
  const opRaw = r.operator ?? r.op;
  const fieldRaw = r.field ?? r.fieldPath ?? r.path;
  if (typeof fieldRaw === "string" && typeof opRaw === "string") {
    return {
      kind: "comparison",
      field: fieldRaw,
      operator: opRaw,
      value: r.value,
    };
  }
  const groupKey =
    typeof opRaw === "string" ? opRaw.toLowerCase() : null;
  const childrenRaw =
    r.conditions ?? r.all ?? r.any ?? r.clauses ?? r.rules;
  if (
    (groupKey === "and" || groupKey === "or" || groupKey === "not") &&
    Array.isArray(childrenRaw)
  ) {
    const conditions: EcaCondition[] = [];
    for (const child of childrenRaw) {
      const parsed = parseCondition(child);
      if (!parsed) return null;
      conditions.push(parsed);
    }
    return { kind: "group", operator: groupKey, conditions };
  }
  // Engine shape: { not: <single condition> } (no `operator` key).
  if (r.not !== undefined) {
    const innerRaw = Array.isArray(r.not) ? r.not[0] : r.not;
    if (innerRaw === undefined) return null;
    const inner = parseCondition(innerRaw);
    if (!inner) return null;
    return { kind: "group", operator: "not", conditions: [inner] };
  }
  // Bare `all` / `any` keys without an `operator` field.
  if (Array.isArray(r.all) || Array.isArray(r.any)) {
    const key = Array.isArray(r.all) ? "and" : "or";
    const childrenRaw = (r.all ?? r.any) as unknown[];
    const conditions: EcaCondition[] = [];
    for (const child of childrenRaw) {
      const parsed = parseCondition(child);
      if (!parsed) return null;
      conditions.push(parsed);
    }
    return { kind: "group", operator: key, conditions };
  }
  return null;
}

/** Serialize the form model back to the engine wire shape
 *  (`{all|any|not}` groups, `{field, op, value}` clauses). A NOT
 *  group with several children serializes as `{not: {all: [...]}}`,
 *  which the engine accepts (it is a single nested condition). */
export function conditionToWire(condition: EcaCondition): unknown {
  if (condition.kind === "comparison") {
    return {
      field: condition.field,
      op: condition.operator,
      value: condition.value,
    };
  }
  if (condition.operator === "and") {
    return { all: condition.conditions.map((c) => conditionToWire(c)) };
  }
  if (condition.operator === "or") {
    return { any: condition.conditions.map((c) => conditionToWire(c)) };
  }
  if (condition.conditions.length === 1) {
    return { not: conditionToWire(condition.conditions[0]) };
  }
  return {
    not: { all: condition.conditions.map((c) => conditionToWire(c)) },
  };
}

/** Parse a clause value as the user typed it: JSON literals
 *  (numbers, booleans, arrays, quoted strings) fall through to a
 *  plain string when the text is not valid JSON. */
export function parseConditionValue(text: string): unknown {
  const trimmed = text.trim();
  if (trimmed === "") return "";
  try {
    return JSON.parse(trimmed);
  } catch {
    return text;
  }
}

export function formatConditionValue(value: unknown): string {
  if (typeof value === "string") return value;
  return JSON.stringify(value) ?? "";
}

/** Human-readable one-line rendering of a condition, for list/detail
 *  views. Falls back to JSON when the shape is unrecognised. */
export function describeCondition(raw: unknown): string {
  const parsed = parseCondition(raw);
  if (!parsed) return JSON.stringify(raw) ?? "—";
  return describeConditionNode(parsed);
}

function describeConditionNode(node: EcaCondition): string {
  if (node.kind === "comparison") {
    if (node.operator === "exists") {
      return node.value === false
        ? `${node.field} does not exist`
        : `${node.field} exists`;
    }
    return `${node.field} ${node.operator} ${formatConditionValue(node.value)}`;
  }
  if (node.conditions.length === 0) {
    // Engine semantics: all([]) is vacuously true, any([]) is false.
    return node.operator === "or" ? "Never matches" : "Always matches";
  }
  if (node.operator === "not") {
    const inner = node.conditions.map(describeConditionNode).join(" AND ");
    return `NOT (${inner})`;
  }
  const joiner = node.operator === "or" ? " OR " : " AND ";
  return node.conditions.map(describeConditionNode).join(joiner);
}

export interface EcaAction {
  type: string;
  params: Record<string, unknown>;
}

export function normalizeEcaAction(raw: unknown): EcaAction | null {
  const r = asRecord(raw);
  const type = asString(r.type ?? r.kind ?? r.action ?? r.name);
  if (!type) return null;
  const params = asRecord(r.params ?? r.parameters ?? r.args);
  // Keep any extra keys as params so nothing the engine sent is lost.
  const extra: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(r)) {
    if (!["type", "kind", "action", "name", "params", "parameters", "args"].includes(key)) {
      extra[key] = value;
    }
  }
  return { type, params: { ...extra, ...params } };
}

export interface EcaRuleRun {
  id: string | null;
  triggeringEventId: string | null;
  eventType: string | null;
  matched: boolean | null;
  conditionResult: string | null;
  actionOutcomes: Array<{
    action: string;
    outcome: string;
    detail: string | null;
  }>;
  durationMs: number | null;
  occurredAt: string | null;
  raw: Record<string, unknown>;
}

export function normalizeEcaRuleRun(raw: unknown): EcaRuleRun | null {
  const r = asRecord(raw);
  const outcomesRaw = r.actionOutcomes ?? r.action_outcomes ?? r.actions;
  const outcomes: EcaRuleRun["actionOutcomes"] = [];
  if (Array.isArray(outcomesRaw)) {
    for (const entry of outcomesRaw) {
      const o = asRecord(entry);
      const action = asString(o.action ?? o.type ?? o.name);
      if (!action) continue;
      outcomes.push({
        action,
        outcome:
          asString(o.outcome ?? o.result ?? o.status) ||
          (o.ok === true
            ? "Succeeded"
            : o.ok === false
              ? "Failed"
              : "Unknown outcome"),
        detail: asStringOrNull(o.detail ?? o.message ?? o.error),
      });
    }
  }
  const matchedRaw = pick(r, "matched", "matched");
  const conditionRaw = pick(r, "conditionResult", "condition_result");
  return {
    id: asStringOrNull(pick(r, "id", "id")),
    triggeringEventId: asStringOrNull(
      pick(r, "triggeringEventId", "triggering_event_id") ??
        pick(r, "eventId", "event_id"),
    ),
    eventType: asStringOrNull(pick(r, "eventType", "event_type")),
    matched:
      typeof matchedRaw === "boolean"
        ? matchedRaw
        : typeof conditionRaw === "boolean"
          ? conditionRaw
          : null,
    conditionResult: asStringOrNull(conditionRaw),
    actionOutcomes: outcomes,
    durationMs: asNumberOrNull(pick(r, "durationMs", "duration_ms")),
    occurredAt: asStringOrNull(
      pick(r, "occurredAt", "occurred_at") ??
        pick(r, "createdAt", "created_at"),
    ),
    raw: r,
  };
}

export interface EcaRule {
  id: string;
  name: string;
  version: number | null;
  triggerEventType: string;
  condition: unknown;
  actions: EcaAction[];
  enabled: boolean;
  createdBy: string;
  createdAt: string;
  updatedAt: string | null;
  recentRuns: EcaRuleRun[];
  raw: Record<string, unknown>;
}

export function normalizeEcaRule(raw: unknown): EcaRule | null {
  const r = asRecord(raw);
  const id = asString(pick(r, "id", "id"));
  const name = asString(pick(r, "name", "name"));
  if (!id || !name) return null;
  const actionsRaw = pick(r, "actions", "actions");
  const actions: EcaAction[] = [];
  if (Array.isArray(actionsRaw)) {
    for (const entry of actionsRaw) {
      const action = normalizeEcaAction(entry);
      if (action) actions.push(action);
    }
  }
  const runsRaw = pick(r, "recentRuns", "recent_runs") ?? pick(r, "runs", "runs");
  const recentRuns: EcaRuleRun[] = [];
  if (Array.isArray(runsRaw)) {
    for (const entry of runsRaw) {
      const run = normalizeEcaRuleRun(entry);
      if (run) recentRuns.push(run);
    }
  }
  const enabledRaw = pick(r, "enabled", "enabled");
  return {
    id,
    name,
    version: asNumberOrNull(pick(r, "version", "version")),
    triggerEventType: asString(
      pick(r, "triggerEventType", "trigger_event_type"),
    ),
    condition: pick(r, "condition", "condition") ?? null,
    actions,
    enabled: typeof enabledRaw === "boolean" ? enabledRaw : false,
    createdBy: asString(pick(r, "createdBy", "created_by")),
    createdAt: asString(pick(r, "createdAt", "created_at")),
    updatedAt: asStringOrNull(pick(r, "updatedAt", "updated_at")),
    recentRuns,
    raw: r,
  };
}

export interface EcaTestResult {
  matched: boolean | null;
  actionsWouldFire: string[];
  conditionResult: string | null;
  /** Engine note, e.g. trigger mismatch or the dry-run disclaimer. */
  note: string | null;
  raw: Record<string, unknown>;
}

export function normalizeEcaTestResult(raw: unknown): EcaTestResult {
  const r = asRecord(raw);
  const actionsRaw = pick(r, "actionsWouldFire", "actions_would_fire");
  const actions: string[] = [];
  if (Array.isArray(actionsRaw)) {
    for (const entry of actionsRaw) {
      if (typeof entry === "string") actions.push(entry);
      else {
        const a = normalizeEcaAction(entry);
        if (a) actions.push(a.type);
      }
    }
  }
  const matchedRaw = pick(r, "matched", "matched");
  return {
    matched: typeof matchedRaw === "boolean" ? matchedRaw : null,
    actionsWouldFire: actions,
    conditionResult: asStringOrNull(
      pick(r, "conditionResult", "condition_result"),
    ),
    note: asStringOrNull(pick(r, "note", "note")),
    raw: r,
  };
}

/** Pretty JSON for envelope / condition display. Payloads carry ids,
 *  states and codes only — rendered as JSON, never as prose. */
export function prettyJson(value: unknown): string {
  try {
    return JSON.stringify(value, null, 2) ?? "—";
  } catch {
    return "—";
  }
}
