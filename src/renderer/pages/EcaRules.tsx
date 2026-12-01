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
  Dialog,
  ErrorState,
  LoadingState,
  Skeleton,
} from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { getApi, hasPermission, isDesignPreview } from "../lib/api";
import { useToast } from "../lib/toast";
import {
  required,
  useForm,
} from "../lib/forms";
import type { ApiError } from "../../shared/ipc";
import {
  CONDITION_OPERATORS,
  PERM_EVENTS_MANAGE,
  PERM_EVENTS_READ,
  conditionToWire,
  describeCondition,
  formatConditionValue,
  parseCondition,
  parseConditionValue,
  prettyJson,
  type EcaAction,
  type EcaCondition,
  type EcaRule,
  type EcaTestResult,
} from "../lib/step5";
import { formatDateTime } from "../lib/itsm";

/* ------------------------------------------------------------------ */
/* Condition builder (structured form, not a raw JSON textarea)        */
/* ------------------------------------------------------------------ */

const MAX_CONDITION_DEPTH = 3;

function emptyClause(): EcaCondition {
  return { kind: "comparison", field: "payload.priority", operator: "==", value: "" };
}

function emptyGroup(): EcaCondition {
  return { kind: "group", operator: "and", conditions: [emptyClause()] };
}

function countClauses(node: EcaCondition): number {
  if (node.kind === "comparison") return 1;
  return node.conditions.reduce((n, c) => n + countClauses(c), 0);
}

function ClauseEditor({
  value,
  onChange,
  index,
}: {
  value: Extract<EcaCondition, { kind: "comparison" }>;
  onChange: (next: EcaCondition) => void;
  index: number;
}) {
  const [valueText, setValueText] = useState(formatConditionValue(value.value));
  useEffect(() => {
    setValueText(formatConditionValue(value.value));
    // Re-sync when the edited rule changes; typing is local state.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [value.field, value.operator]);
  return (
    <div
      style={{
        display: "flex",
        flexWrap: "wrap",
        gap: 8,
        alignItems: "flex-end",
        border: "1px solid var(--color-border, #ccc)",
        borderRadius: 6,
        padding: 8,
        marginTop: 8,
      }}
    >
      <div style={{ minWidth: 180, flex: "2 1 180px" }}>
        <TextField
          id={`cond-field-${index}`}
          label="Field path"
          hint="Dot path, e.g. payload.priority"
          value={value.field}
          onChange={(e) => onChange({ ...value, field: e.target.value })}
          autoComplete="off"
        />
      </div>
      <div style={{ minWidth: 110, flex: "0 1 110px" }}>
        <Select
          id={`cond-op-${index}`}
          label="Operator"
          value={value.operator}
          options={[...CONDITION_OPERATORS]}
          onChange={(e) =>
            onChange({ ...value, operator: e.target.value })
          }
        />
      </div>
      {value.operator !== "exists" ? (
        <div style={{ minWidth: 140, flex: "2 1 140px" }}>
          <TextField
            id={`cond-value-${index}`}
            label="Value"
            hint="Number, true/false, or text"
            value={valueText}
            onChange={(e) => {
              setValueText(e.target.value);
              onChange({ ...value, value: parseConditionValue(e.target.value) });
            }}
            autoComplete="off"
          />
        </div>
      ) : null}
    </div>
  );
}

function ConditionEditor({
  value,
  onChange,
  depth,
}: {
  value: EcaCondition;
  onChange: (next: EcaCondition) => void;
  depth: number;
}) {
  if (value.kind === "comparison") {
    return (
      <ClauseEditor
        value={value}
        index={depth}
        onChange={onChange}
      />
    );
  }
  const updateChild = (i: number, next: EcaCondition) => {
    const conditions = value.conditions.map((c, j) => (j === i ? next : c));
    onChange({ ...value, conditions });
  };
  const removeChild = (i: number) => {
    onChange({
      ...value,
      conditions: value.conditions.filter((_, j) => j !== i),
    });
  };
  return (
    <div
      style={{
        border: "1px solid var(--color-border, #ccc)",
        borderRadius: 6,
        padding: 8,
        marginTop: 8,
      }}
    >
      <div style={{ display: "flex", gap: 8, alignItems: "flex-end" }}>
        <div style={{ minWidth: 140, flex: "0 1 160px" }}>
          <Select
            id={`cond-group-op-${depth}`}
            label="Group operator"
            value={value.operator}
            options={[
              { value: "and", label: "AND — all must match" },
              { value: "or", label: "OR — any must match" },
              { value: "not", label: "NOT — none must match" },
            ]}
            onChange={(e) =>
              onChange({
                ...value,
                operator: e.target.value as "and" | "or" | "not",
              })
            }
          />
        </div>
        <span className="form-note" style={{ marginBottom: 8 }}>
          {value.conditions.length} condition
          {value.conditions.length === 1 ? "" : "s"}
        </span>
      </div>
      {value.conditions.length === 0 ? (
        <p className="form-note">
          This group has no conditions yet — add one below. A rule with no
          conditions cannot be saved.
        </p>
      ) : null}
      {value.conditions.map((child, i) => (
        <div key={i}>
          <ConditionEditor
            value={child}
            depth={depth + 1}
            onChange={(next) => updateChild(i, next)}
          />
          <div style={{ marginTop: 4 }}>
            <Button variant="ghost" onClick={() => removeChild(i)}>
              Remove {child.kind === "group" ? "group" : "condition"} {i + 1}
            </Button>
          </div>
        </div>
      ))}
      <div style={{ display: "flex", gap: 8, marginTop: 8, flexWrap: "wrap" }}>
        <Button
          onClick={() =>
            onChange({
              ...value,
              conditions: [...value.conditions, emptyClause()],
            })
          }
        >
          Add condition
        </Button>
        {depth < MAX_CONDITION_DEPTH ? (
          <Button
            onClick={() =>
              onChange({
                ...value,
                conditions: [...value.conditions, emptyGroup()],
              })
            }
          >
            Add group
          </Button>
        ) : null}
      </div>
    </div>
  );
}

/** Readable rendering of a stored condition (nested list + JSON). */
function ConditionView({ raw }: { raw: unknown }) {
  const parsed = parseCondition(raw);
  if (!parsed) {
    return (
      <>
        <p className="form-note">
          The stored condition uses a shape this UI does not render
          structurally, so it is shown as JSON. It was not modified.
        </p>
        <pre
          className="mono"
          style={{
            background: "var(--color-surface-muted, #f0f2f5)",
            border: "1px solid var(--color-border, #ccc)",
            borderRadius: 6,
            padding: 12,
            maxHeight: 300,
            overflow: "auto",
            fontSize: 12,
            whiteSpace: "pre-wrap",
            wordBreak: "break-word",
          }}
        >
          {prettyJson(raw)}
        </pre>
      </>
    );
  }
  return (
    <>
      <p>
        <span className="mono">{describeCondition(raw)}</span>
      </p>
      <details>
        <summary>Condition JSON</summary>
        <pre
          className="mono"
          style={{
            background: "var(--color-surface-muted, #f0f2f5)",
            border: "1px solid var(--color-border, #ccc)",
            borderRadius: 6,
            padding: 12,
            maxHeight: 300,
            overflow: "auto",
            fontSize: 12,
            whiteSpace: "pre-wrap",
            wordBreak: "break-word",
          }}
        >
          {prettyJson(raw)}
        </pre>
      </details>
    </>
  );
}

/* ------------------------------------------------------------------ */
/* Rule form                                                           */
/* ------------------------------------------------------------------ */

interface ActionDraft {
  type: string;
  paramsText: string;
}

type RuleFormValues = {
  ruleId: string;
  name: string;
  triggerEventType: string;
};

function RuleForm({
  initial,
  onClose,
  onSubmit,
}: {
  initial: EcaRule | null;
  onClose: () => void;
  onSubmit: (values: {
    ruleId?: string;
    name: string;
    triggerEventType: string;
    condition: unknown;
    actions: unknown[];
  }) => void;
}) {
  const parsedInitial = initial ? parseCondition(initial.condition) : null;
  const [condition, setCondition] = useState<EcaCondition>(
    parsedInitial ?? emptyGroup(),
  );
  const [conditionUnparsed] = useState<boolean>(
    initial !== null && parsedInitial === null,
  );
  const [actions, setActions] = useState<ActionDraft[]>(
    (initial?.actions ?? []).map((a: EcaAction) => ({
      type: a.type,
      paramsText:
        Object.keys(a.params).length > 0 ? prettyJson(a.params) : "",
    })),
  );
  const [actionsError, setActionsError] = useState<string | null>(null);
  const [conditionError, setConditionError] = useState<string | null>(null);

  const form = useForm<RuleFormValues>({
    initialValues: {
      ruleId: initial?.id ?? "",
      name: initial?.name ?? "",
      triggerEventType: initial?.triggerEventType ?? "",
    },
    fields: {
      ruleId: { label: "Rule ID", id: "rule-id" },
      name: { label: "Rule name", id: "rule-name" },
      triggerEventType: {
        label: "Trigger event type",
        id: "rule-trigger",
      },
    },
    validators: {
      name: required("Enter a rule name."),
      triggerEventType: required("Enter the event type that triggers this rule."),
    },
    onSubmit: (values) => {
      if (conditionUnparsed) {
        setConditionError(
          "This rule's stored condition cannot be edited structurally. Saving would replace it — edit the condition JSON instead, or cancel.",
        );
        return;
      }
      if (countClauses(condition) === 0) {
        setConditionError("Add at least one condition clause.");
        return;
      }
      const parsedActions: unknown[] = [];
      for (const [i, action] of actions.entries()) {
        if (!action.type.trim()) {
          setActionsError(`Action ${i + 1} needs a type.`);
          return;
        }
        let params: Record<string, unknown> = {};
        if (action.paramsText.trim()) {
          try {
            const parsed: unknown = JSON.parse(action.paramsText);
            if (
              parsed === null ||
              typeof parsed !== "object" ||
              Array.isArray(parsed)
            ) {
              setActionsError(
                `Action ${i + 1} parameters must be a JSON object.`,
              );
              return;
            }
            params = parsed as Record<string, unknown>;
          } catch {
            setActionsError(
              `Action ${i + 1} parameters are not valid JSON.`,
            );
            return;
          }
        }
        // Engine rule (Track A): only sla.evaluate and
        // notification.send exist in this phase; notification.send
        // needs a non-empty `to` array of recipient references.
        if (
          action.type === "notification.send" &&
          (!Array.isArray(params.to) || params.to.length === 0)
        ) {
          setActionsError(
            `Action ${i + 1} (notification.send) needs a non-empty "to" array of recipient references, e.g. {"to": ["payload.assignmentGroup"]}.`,
          );
          return;
        }
        parsedActions.push({ type: action.type.trim(), ...params });
      }
      setActionsError(null);
      setConditionError(null);
      onSubmit({
        ruleId: values.ruleId.trim() || undefined,
        name: values.name.trim(),
        triggerEventType: values.triggerEventType.trim(),
        condition: conditionToWire(condition),
        actions: parsedActions,
      });
    },
  });

  return (
    <form onSubmit={form.handleSubmit}>
      <ValidationSummary errors={form.errorList} />
      {initial ? (
        <p className="form-note">
          Rule ID <span className="mono">{initial.id}</span> — rule IDs
          and names cannot be changed after creation; only the trigger,
          condition and actions can be edited.
        </p>
      ) : (
        <TextField
          label="Rule ID (optional)"
          hint="Blank = the engine generates one (rule-<id>). Use a dotted id like itsm.sla.breach-notify to match the seed rules."
          {...form.fieldProps("ruleId")}
          autoComplete="off"
        />
      )}
      <TextField
        label="Rule name"
        hint={
          initial
            ? "Shown for reference — the engine does not rename rules on update."
            : undefined
        }
        {...form.fieldProps("name")}
        required
        disabled={initial !== null}
        autoComplete="off"
      />
      <TextField
        label="Trigger event type"
        hint="The event type this rule reacts to, e.g. itsm.incident.created. It must be registered in the event schema registry — the engine refuses unregistered triggers."
        {...form.fieldProps("triggerEventType")}
        required
        autoComplete="off"
      />
      <h3 style={{ marginTop: 16 }}>Condition</h3>
      <p className="form-note">
        When the trigger event arrives, the condition decides whether the
        rule fires. Conditions are stored data, never code; the engine
        validates the condition when the rule is saved. Field paths must
        start with <span className="mono">payload.</span> or be one of{" "}
        <span className="mono">
          event_type, entity.type, entity.id, entity.aggregate_id, actor.id,
          actor.type, aggregate_sequence, occurred_at, correlation_id
        </span>
        . Time-window / correlation conditions are not supported by the
        engine in this phase.
      </p>
      {conditionUnparsed ? (
        <p className="form-note" role="alert">
          The stored condition for this rule uses a shape this editor does
          not render structurally. It is shown read-only below; saving
          this form would replace it with the new condition.
        </p>
      ) : null}
      {initial && conditionUnparsed ? (
        <pre
          className="mono"
          style={{
            background: "var(--color-surface-muted, #f0f2f5)",
            border: "1px solid var(--color-border, #ccc)",
            borderRadius: 6,
            padding: 12,
            maxHeight: 200,
            overflow: "auto",
            fontSize: 12,
            whiteSpace: "pre-wrap",
            wordBreak: "break-word",
          }}
        >
          {prettyJson(initial.condition)}
        </pre>
      ) : null}
      <ConditionEditor value={condition} onChange={setCondition} depth={0} />
      {conditionError ? (
        <p className="form-note" role="alert" style={{ color: "var(--color-danger, #B3261E)" }}>
          {conditionError}
        </p>
      ) : null}
      <details style={{ marginTop: 8 }}>
        <summary>Condition JSON (preview)</summary>
        <pre
          className="mono"
          style={{
            background: "var(--color-surface-muted, #f0f2f5)",
            border: "1px solid var(--color-border, #ccc)",
            borderRadius: 6,
            padding: 12,
            maxHeight: 300,
            overflow: "auto",
            fontSize: 12,
            whiteSpace: "pre-wrap",
            wordBreak: "break-word",
          }}
        >
          {prettyJson(conditionToWire(condition))}
        </pre>
      </details>
      <h3 style={{ marginTop: 16 }}>Actions</h3>
      <p className="form-note">
        Actions run only when the condition matches. Only two action
        types exist in this phase (engine):{" "}
        <span className="mono">sla.evaluate</span> (evaluate SLA for the
        record — no parameters) and{" "}
        <span className="mono">notification.send</span> (needs a{" "}
        <span className="mono">to</span> array of recipient references,
        e.g.{" "}
        <span className="mono">
          {`{"to": ["payload.assignmentGroup"], "subjectRef": "sla-breach"}`}
        </span>
        ). The engine refuses any other action type. Actions never
        execute device changes directly — anything needing approval goes
        through the approval pipeline.
      </p>
      {actions.length === 0 ? (
        <p className="form-note">
          No actions yet — a rule with no actions matches but does nothing.
          Add at least one action for the rule to be useful.
        </p>
      ) : null}
      {actions.map((action, i) => (
        <div
          key={i}
          style={{
            border: "1px solid var(--color-border, #ccc)",
            borderRadius: 6,
            padding: 8,
            marginTop: 8,
          }}
        >
          <Select
            id={`rule-action-type-${i}`}
            label={`Action ${i + 1} type`}
            placeholder="Choose an action type"
            options={[
              {
                value: "sla.evaluate",
                label: "sla.evaluate — evaluate SLA for the record",
              },
              {
                value: "notification.send",
                label: "notification.send — send a notification",
              },
            ]}
            value={action.type}
            onChange={(e) =>
              setActions((prev) =>
                prev.map((a, j) =>
                  j === i ? { ...a, type: e.target.value } : a,
                ),
              )
            }
          />
          <Textarea
            id={`rule-action-params-${i}`}
            label="Parameters (JSON object)"
            hint="Leave blank for no parameters."
            rows={3}
            value={action.paramsText}
            onChange={(e) =>
              setActions((prev) =>
                prev.map((a, j) =>
                  j === i ? { ...a, paramsText: e.target.value } : a,
                ),
              )
            }
          />
          <Button
            variant="ghost"
            onClick={() =>
              setActions((prev) => prev.filter((_, j) => j !== i))
            }
          >
            Remove action
          </Button>
        </div>
      ))}
      <div style={{ marginTop: 8 }}>
        <Button
          onClick={() =>
            setActions((prev) => [...prev, { type: "", paramsText: "" }])
          }
        >
          Add action
        </Button>
      </div>
      {actionsError ? (
        <p className="form-note" role="alert" style={{ color: "var(--color-danger, #B3261E)" }}>
          {actionsError}
        </p>
      ) : null}
      <div
        style={{ display: "flex", gap: 8, marginTop: 16, justifyContent: "flex-end" }}
      >
        <Button onClick={onClose}>Cancel</Button>
        <Button variant="primary" type="submit" loading={form.isSubmitting}>
          {initial ? "Save changes" : "Create rule"}
        </Button>
      </div>
    </form>
  );
}

/* ------------------------------------------------------------------ */
/* Page                                                                */
/* ------------------------------------------------------------------ */

export function EcaRulesPage() {
  const { notify } = useToast();
  const [rules, setRules] = useState<EcaRule[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [selected, setSelected] = useState<EcaRule | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);
  const [formRule, setFormRule] = useState<EcaRule | null | undefined>(undefined);
  const [saving, setSaving] = useState(false);
  const [togglingId, setTogglingId] = useState<string | null>(null);
  const [testRule, setTestRule] = useState<EcaRule | null>(null);
  const [testEventId, setTestEventId] = useState("");
  const [testResult, setTestResult] = useState<EcaTestResult | null>(null);
  const [testing, setTesting] = useState(false);

  const canRead = isDesignPreview || hasPermission(PERM_EVENTS_READ);
  const canManage = isDesignPreview || hasPermission(PERM_EVENTS_MANAGE);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    const res = await getApi().listEcaRules();
    if (!res.ok) {
      setError(res.error);
      setLoading(false);
      return;
    }
    setRules(res.data);
    setLoading(false);
  }, []);

  useEffect(() => {
    if (!canRead) return;
    void load();
  }, [canRead, load]);

  const loadDetail = useCallback(async (id: string) => {
    setSelectedId(id);
    setDetailLoading(true);
    const res = await getApi().getEcaRule(id);
    setDetailLoading(false);
    if (!res.ok) {
      notify("error", res.error.message);
      setSelected(null);
      return;
    }
    setSelected(res.data);
  }, [notify]);

  const refreshAfterMutation = useCallback(
    async (keepSelectedId: string | null) => {
      await load();
      if (keepSelectedId) await loadDetail(keepSelectedId);
    },
    [load, loadDetail],
  );

  const submitForm = async (values: {
    ruleId?: string;
    name: string;
    triggerEventType: string;
    condition: unknown;
    actions: unknown[];
  }) => {
    if (isDesignPreview) {
      notify("success", "Preview only — no backend change was made");
      setFormRule(undefined);
      return;
    }
    setSaving(true);
    const api = getApi();
    // Engine (Track A): update takes ruleId only — no version, and
    // it does not rename rules; create takes an optional id.
    const res = formRule
      ? await api.updateEcaRule({
          id: formRule.id,
          triggerEventType: values.triggerEventType,
          condition: values.condition,
          actions: values.actions,
        })
      : await api.createEcaRule({
          id: values.ruleId,
          name: values.name,
          triggerEventType: values.triggerEventType,
          condition: values.condition,
          actions: values.actions,
        });
    setSaving(false);
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    notify(
      "success",
      formRule ? `Rule "${res.data.name}" updated.` : `Rule "${res.data.name}" created.`,
    );
    setFormRule(undefined);
    await refreshAfterMutation(res.data.id);
  };

  const toggleRule = async (rule: EcaRule) => {
    if (isDesignPreview) {
      notify("success", "Preview only — no backend change was made");
      return;
    }
    setTogglingId(rule.id);
    const res = rule.enabled
      ? await getApi().disableEcaRule(rule.id)
      : await getApi().enableEcaRule(rule.id);
    setTogglingId(null);
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    notify(
      "success",
      `Rule "${rule.name}" ${res.data.enabled ? "enabled" : "disabled"}.`,
    );
    await refreshAfterMutation(rule.id);
  };

  const runTest = async () => {
    if (!testRule) return;
    if (!testEventId.trim()) {
      notify("error", "Enter an event ID to test against.");
      return;
    }
    setTesting(true);
    setTestResult(null);
    const res = await getApi().testEcaRule({
      ruleId: testRule.id,
      eventId: testEventId.trim(),
    });
    setTesting(false);
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    setTestResult(res.data);
  };

  const columns: Column<EcaRule>[] = [
    {
      key: "name",
      header: "Rule",
      sortable: true,
      sortValue: (r) => r.name,
      render: (r) => (
        <Button variant="ghost" onClick={() => void loadDetail(r.id)}>
          {r.name}
        </Button>
      ),
    },
    {
      key: "version",
      header: "Version",
      sortable: true,
      sortValue: (r) => r.version ?? 0,
      render: (r) => (r.version !== null ? `v${r.version}` : "—"),
    },
    {
      key: "trigger",
      header: "Trigger event type",
      sortable: true,
      sortValue: (r) => r.triggerEventType,
      render: (r) => <span className="mono">{r.triggerEventType || "—"}</span>,
    },
    {
      key: "condition",
      header: "Condition",
      render: (r) => (
        <span className="mono">{describeCondition(r.condition)}</span>
      ),
    },
    {
      key: "enabled",
      header: "Enabled",
      sortable: true,
      sortValue: (r) => (r.enabled ? "yes" : "no"),
      render: (r) => (
        <Badge tone={r.enabled ? "ok" : "muted"}>
          {r.enabled ? "Enabled" : "Disabled"}
        </Badge>
      ),
    },
    {
      key: "createdBy",
      header: "Created by",
      hideable: true,
      render: (r) => r.createdBy || "—",
    },
    {
      key: "createdAt",
      header: "Created",
      sortable: true,
      sortValue: (r) => r.createdAt,
      hideable: true,
      render: (r) => formatDateTime(r.createdAt || null),
    },
  ];

  return (
    <div>
      <PageHeader
        title="Automation Rules"
        description="Event-condition-action rules: when a matching event arrives and the condition holds, the rule's actions fire. Rules are stored data, never code — the engine validates every condition and action."
        actions={
          <Button
            variant="primary"
            disabled={!canManage}
            title={
              canManage
                ? "Create a new automation rule."
                : "Requires the events:manage permission."
            }
            onClick={() => setFormRule(null)}
          >
            New rule
          </Button>
        }
      />
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      <p className="form-note">
        Rule changes are Admin-only (events:manage) and recorded in the
        audit log. Disabling a rule takes effect for events arriving after
        the disable; runs already in flight finish or are cancelled by the
        engine.
      </p>
      {!canRead && !isDesignPreview ? (
        <ErrorState
          title="You don't have permission to view automation rules"
          description="Your account does not have the events:read permission."
          details="Missing permission: events:read"
        />
      ) : loading ? (
        <>
          <LoadingState label="Loading rules…" />
          <Skeleton lines={4} label="Loading rules" />
        </>
      ) : error ? (
        <ErrorState
          title={
            error.code === "PERMISSION_DENIED"
              ? "You don't have permission to view automation rules"
              : "Could not load rules"
          }
          description={
            error.code === "PERMISSION_DENIED"
              ? "Your account does not have the events:read permission."
              : "The automation rules could not be loaded."
          }
          details={error.message}
          onRetry={() => void load()}
        />
      ) : (
        <>
          <DataTable<EcaRule>
            columns={columns}
            rows={rules}
            rowKey={(r) => r.id}
            searchPlaceholder="Search rules"
            searchText={(r) => `${r.name} ${r.triggerEventType}`}
            emptyTitle="No automation rules"
            emptyDescription={
              canManage
                ? "No rules exist yet. Create the first rule — the engine ships with seed rules once Step 5 is enabled."
                : "No rules exist yet. Creating rules requires the events:manage permission."
            }
            emptyAction={
              canManage ? (
                <Button variant="primary" onClick={() => setFormRule(null)}>
                  New rule
                </Button>
              ) : undefined
            }
          />
          {selectedId ? (
            <div style={{ marginTop: 20 }}>
              {detailLoading ? (
                <LoadingState label="Loading rule…" />
              ) : selected ? (
                <Card title={`Rule: ${selected.name}`}>
                  <dl className="kv-list">
                    <dt>Rule ID</dt>
                    <dd className="mono">{selected.id}</dd>
                    <dt>Version</dt>
                    <dd>{selected.version !== null ? `v${selected.version}` : "—"}</dd>
                    <dt>Trigger event type</dt>
                    <dd className="mono">{selected.triggerEventType || "—"}</dd>
                    <dt>Enabled</dt>
                    <dd>{selected.enabled ? "Enabled" : "Disabled"}</dd>
                    <dt>Created by</dt>
                    <dd>{selected.createdBy || "—"}</dd>
                    <dt>Created</dt>
                    <dd>{formatDateTime(selected.createdAt || null)}</dd>
                    {selected.updatedAt ? (
                      <>
                        <dt>Updated</dt>
                        <dd>{formatDateTime(selected.updatedAt)}</dd>
                      </>
                    ) : null}
                  </dl>
                  <h3 style={{ marginTop: 16 }}>Condition</h3>
                  <ConditionView raw={selected.condition} />
                  <h3 style={{ marginTop: 16 }}>Actions</h3>
                  {selected.actions.length === 0 ? (
                    <p className="form-note">
                      This rule has no actions — it matches but does nothing.
                    </p>
                  ) : (
                    <ul>
                      {selected.actions.map((action, i) => (
                        <li key={i}>
                          <span className="mono">{action.type}</span>
                          {Object.keys(action.params).length > 0 ? (
                            <pre
                              className="mono"
                              style={{
                                background:
                                  "var(--color-surface-muted, #f0f2f5)",
                                border:
                                  "1px solid var(--color-border, #ccc)",
                                borderRadius: 6,
                                padding: 8,
                                maxHeight: 200,
                                overflow: "auto",
                                fontSize: 12,
                                whiteSpace: "pre-wrap",
                                wordBreak: "break-word",
                              }}
                            >
                              {prettyJson(action.params)}
                            </pre>
                          ) : null}
                        </li>
                      ))}
                    </ul>
                  )}
                  <h3 style={{ marginTop: 16 }}>Recent runs</h3>
                  {selected.recentRuns.length === 0 ? (
                    <p className="form-note">
                      No recent runs were returned for this rule. Runs are
                      recorded by the engine when the rule&apos;s trigger
                      event arrives; the rule detail does not include them
                      yet, so an empty list here does not prove the rule
                      has never run.
                    </p>
                  ) : (
                    <DataTable
                      columns={[
                        {
                          key: "event",
                          header: "Triggering event",
                          render: (run) => (
                            <span className="mono">
                              {run.triggeringEventId
                                ? `${run.triggeringEventId.slice(0, 13)}…`
                                : "—"}
                            </span>
                          ),
                        },
                        {
                          key: "matched",
                          header: "Condition",
                          render: (run) => (
                            <Badge
                              tone={
                                run.matched === true
                                  ? "ok"
                                  : run.matched === false
                                    ? "muted"
                                    : "warning"
                              }
                            >
                              {run.matched === true
                                ? "Matched"
                                : run.matched === false
                                  ? "Did not match"
                                  : "Unknown"}
                            </Badge>
                          ),
                        },
                        {
                          key: "outcomes",
                          header: "Action outcomes",
                          render: (run) =>
                            run.actionOutcomes.length === 0
                              ? "—"
                              : run.actionOutcomes
                                  .map((o) => `${o.action}: ${o.outcome}`)
                                  .join("; "),
                        },
                        {
                          key: "duration",
                          header: "Duration",
                          render: (run) =>
                            run.durationMs !== null
                              ? `${run.durationMs} ms`
                              : "—",
                        },
                        {
                          key: "at",
                          header: "Ran",
                          render: (run) => formatDateTime(run.occurredAt),
                        },
                      ]}
                      rows={selected.recentRuns}
                      rowKey={(run) =>
                        run.id ??
                        `${run.triggeringEventId ?? "run"}-${run.occurredAt ?? ""}-${run.eventType ?? ""}`
                      }
                      searchPlaceholder="Search runs"
                      searchText={(run) =>
                        `${run.triggeringEventId ?? ""} ${run.eventType ?? ""}`
                      }
                      emptyTitle="No runs"
                      emptyDescription="No runs recorded for this rule yet."
                    />
                  )}
                  <div
                    style={{
                      display: "flex",
                      gap: 8,
                      marginTop: 16,
                      flexWrap: "wrap",
                    }}
                  >
                    <Button
                      disabled={!canManage}
                      title={
                        canManage
                          ? "Edit this rule."
                          : "Requires the events:manage permission."
                      }
                      onClick={() => setFormRule(selected)}
                    >
                      Edit
                    </Button>
                    <Button
                      disabled={!canManage || togglingId === selected.id}
                      title={
                        canManage
                          ? selected.enabled
                            ? "Disable this rule."
                            : "Enable this rule."
                          : "Requires the events:manage permission."
                      }
                      loading={togglingId === selected.id}
                      onClick={() => void toggleRule(selected)}
                    >
                      {selected.enabled ? "Disable" : "Enable"}
                    </Button>
                    <Button
                      disabled={!canManage}
                      title={
                        canManage
                          ? "Test this rule against an event without executing any action."
                          : "Requires the events:manage permission."
                      }
                      onClick={() => {
                        setTestRule(selected);
                        setTestResult(null);
                      }}
                    >
                      Test
                    </Button>
                  </div>
                  {!canManage ? (
                    <p className="form-note">
                      Rule changes require the events:manage permission.
                    </p>
                  ) : null}
                </Card>
              ) : (
                <ErrorState
                  title="Could not load rule"
                  description="The selected rule could not be loaded."
                  details="Try selecting the rule again."
                  onRetry={() => void loadDetail(selectedId)}
                />
              )}
            </div>
          ) : null}
        </>
      )}
      {formRule !== undefined ? (
        <Dialog
          title={formRule ? `Edit rule: ${formRule.name}` : "New automation rule"}
          size="large"
          onClose={() => setFormRule(undefined)}
        >
          <RuleForm
            initial={formRule}
            onClose={() => setFormRule(undefined)}
            onSubmit={(values) => void submitForm(values)}
          />
          {saving ? <LoadingState label="Saving rule…" /> : null}
        </Dialog>
      ) : null}
      {testRule ? (
        <Dialog
          title={`Test rule: ${testRule.name}`}
          onClose={() => {
            setTestRule(null);
            setTestResult(null);
          }}
          actions={
            <>
              <Button
                onClick={() => {
                  setTestRule(null);
                  setTestResult(null);
                }}
              >
                Close
              </Button>
              <Button
                variant="primary"
                disabled={testing || !testEventId.trim()}
                loading={testing}
                onClick={() => void runTest()}
              >
                {testing ? "Testing…" : "Run test"}
              </Button>
            </>
          }
        >
          <p className="form-note">
            Testing only evaluates the rule against the event — it shows
            whether the condition matches and which actions <em>would</em>{" "}
            fire. No action is executed.
          </p>
          <TextField
            id="rule-test-event"
            label="Event ID"
            hint="The ID of an event from the Event Stream."
            value={testEventId}
            onChange={(e) => setTestEventId(e.target.value)}
            autoComplete="off"
          />
          <p className="form-note">
            Trigger: <span className="mono">{testRule.triggerEventType}</span>
            {" — "}Condition:{" "}
            <span className="mono">{describeCondition(testRule.condition)}</span>
          </p>
          {testResult ? (
            <div style={{ marginTop: 12 }}>
              <p>
                Condition:{" "}
                <Badge
                  tone={
                    testResult.matched === true
                      ? "ok"
                      : testResult.matched === false
                        ? "muted"
                        : "warning"
                  }
                >
                  {testResult.matched === true
                    ? "Matched"
                    : testResult.matched === false
                      ? "Did not match"
                      : "Unknown"}
                </Badge>
              </p>
              {testResult.conditionResult ? (
                <p className="form-note">{testResult.conditionResult}</p>
              ) : null}
              {testResult.note ? (
                <p className="form-note">{testResult.note}</p>
              ) : null}
              <h3>Actions that would fire</h3>
              {testResult.actionsWouldFire.length === 0 ? (
                <p className="form-note">
                  No actions would fire for this event.
                </p>
              ) : (
                <ul>
                  {testResult.actionsWouldFire.map((action, i) => (
                    <li key={i} className="mono">
                      {action}
                    </li>
                  ))}
                </ul>
              )}
            </div>
          ) : null}
        </Dialog>
      ) : null}
    </div>
  );
}
