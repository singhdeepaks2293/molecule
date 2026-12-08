import { useCallback, useEffect, useState } from "react";
import {
  Badge,
  Button,
  Card,
  PageHeader,
  Select,
  TextField,
  Textarea,
} from "../components/primitives";
import {
  Dialog,
  EmptyState,
  ErrorState,
  LoadingState,
} from "../components/feedback";
import { DataTable, type Column } from "../components/Table";
import { getApi, hasPermission, isDesignPreview } from "../lib/api";
import { useToast } from "../lib/toast";
import { navigate } from "../lib/router";
import { formatDateTime } from "../lib/itsm";
import {
  PERM_WORKFLOW_MANAGE,
  PERM_WORKFLOW_READ,
  actionCapabilityNote,
  actionTypeLabel,
  catalogueActionTypes,
  instanceStatusLabel,
  isNeverActionType,
  isSupportedActionType,
} from "../lib/step14";
import type {
  ApiError,
  WorkflowCatalog,
  WorkflowDefinition,
  WorkflowDefinitionStep,
  WorkflowInstance,
} from "../../shared/ipc";
import type { EventSchemaEntry } from "../lib/step5";

/**
 * Workflows (ITSM Step 14) — definitions list + detail.
 *
 * What this page shows, honestly:
 * - Definitions come from the engine (`workflow.definition.list`);
 *   the 9 seed workflows are engine-seeded (migration v16), never
 *   hardcoded here. An empty list means the engine returned none.
 * - Enable/disable, create, and edit (which always mints a new
 *   version — instances pin the version they started with) need
 *   `workflow:manage` (Admin only). Read-Only sees the lists and
 *   detail; Approver holds no workflow permission at all, so the
 *   page shows the honest "no permission" state for that role, not
 *   an empty list.
 * - The step editor offers only the engine's supported action
 *   types, read from the Rust-owned catalogue
 *   (`workflow.catalog.get`, migration v24) — never a hardcoded
 *   list here. NEVER-list types (`itsm.change.approve`,
 *   `itsm.change.verify`, secrets read/rotate, AAA writes, …) are
 *   refused in the UI with the rule named (`workflow.never-list`);
 *   the engine enforces the same list at save time AND at dispatch
 *   time, so a hand-edited definition row cannot bypass it. When
 *   the catalogue has not loaded, the action type falls back to
 *   free text and the engine remains authoritative at save time.
 * - `relay.job.submit` steps run for real against the Relay
 *   (Step 16) under a human delegation; `automation.render` shows
 *   "not supported — no template renderer exists"; `human.task`
 *   shows "deferred". Nothing here renders execution evidence for
 *   a step that cannot execute.
 */

interface StepDraft {
  key: string;
  type: string;
  paramsText: string;
  maxAttempts: string;
}

function emptyStepDraft(): StepDraft {
  return { key: "", type: "notification.send", paramsText: "{}", maxAttempts: "3" };
}

function stepToDraft(step: WorkflowDefinitionStep): StepDraft {
  return {
    key: step.key,
    type: step.type,
    paramsText: JSON.stringify(step.params ?? {}, null, 2),
    maxAttempts: String(step.maxAttempts ?? 3),
  };
}

function parseJsonObject(text: string): { ok: true; value: Record<string, unknown> } | { ok: false; error: string } {
  const trimmed = text.trim();
  if (trimmed === "") return { ok: true, value: {} };
  try {
    const parsed: unknown = JSON.parse(trimmed);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      return { ok: false, error: "must be a JSON object (not an array or a bare value)" };
    }
    return { ok: true, value: parsed as Record<string, unknown> };
  } catch (e) {
    return { ok: false, error: e instanceof Error ? e.message : "invalid JSON" };
  }
}

function validateSteps(
  drafts: StepDraft[],
  label: string,
  catalogue: WorkflowCatalog | null,
): string[] {
  const errors: string[] = [];
  const seen = new Set<string>();
  drafts.forEach((draft, i) => {
    const n = i + 1;
    if (!draft.key.trim()) {
      errors.push(`${label} step ${n}: a key is required.`);
    } else if (seen.has(draft.key.trim())) {
      errors.push(`${label} step ${n}: key "${draft.key.trim()}" is used twice — step keys must be unique.`);
    } else {
      seen.add(draft.key.trim());
    }
    if (isNeverActionType(draft.type, catalogue)) {
      errors.push(
        `${label} step ${n} ("${draft.key || "?"}"): action type "${draft.type}" is on the workflow NEVER list (rule workflow.never-list) — system:workflow must never approve, verify its own execution, read secrets, or write AAA objects.`,
      );
    } else if (catalogue && !isSupportedActionType(draft.type, catalogue)) {
      // Only when the catalogue has loaded: without it the engine
      // is authoritative at save time and the UI must not refuse a
      // type it has not seen yet.
      errors.push(`${label} step ${n}: unknown action type "${draft.type}".`);
    }
    const params = parseJsonObject(draft.paramsText);
    if (!params.ok) {
      errors.push(`${label} step ${n} ("${draft.key || "?"}"): params ${params.error}.`);
    }
    const attempts = Number(draft.maxAttempts);
    if (!Number.isInteger(attempts) || attempts < 1 || attempts > 10) {
      errors.push(`${label} step ${n}: max attempts must be a whole number from 1 to 10.`);
    }
  });
  return errors;
}

function DefinitionDialog({
  mode,
  initial,
  schemas,
  catalogue,
  onClose,
  onSaved,
}: {
  mode: "create" | "edit";
  initial?: WorkflowDefinition;
  schemas: EventSchemaEntry[];
  catalogue: WorkflowCatalog | null;
  onClose: () => void;
  onSaved: (def: WorkflowDefinition) => void;
}) {
  const { notify } = useToast();
  const [id, setId] = useState(initial?.id ?? "");
  const [name, setName] = useState(initial?.name ?? "");
  const [triggerEventType, setTriggerEventType] = useState(initial?.triggerEventType ?? "");
  const [conditionText, setConditionText] = useState(
    initial?.condition ? JSON.stringify(initial.condition, null, 2) : "",
  );
  const [steps, setSteps] = useState<StepDraft[]>(
    initial ? initial.steps.map(stepToDraft) : [emptyStepDraft()],
  );
  const [compensation, setCompensation] = useState<StepDraft[]>(
    initial ? initial.compensation.map(stepToDraft) : [],
  );
  const [errors, setErrors] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);

  const triggerOptions = schemas.map((s) => s.eventType);

  const submit = async () => {
    const nextErrors: string[] = [];
    if (mode === "create") {
      if (!id.trim() || id.trim().length > 128) {
        nextErrors.push("Definition id is required (1–128 characters).");
      }
    }
    if (!name.trim() || name.trim().length > 256) {
      nextErrors.push("Name is required (1–256 characters).");
    }
    if (!triggerEventType.trim()) {
      nextErrors.push("Trigger event type is required — it must be a registered event type.");
    }
    const condition = parseJsonObject(conditionText);
    if (!condition.ok) {
      nextErrors.push(`Trigger condition: ${condition.error}.`);
    }
    const conditionValue = condition.ok ? condition.value : null;
    nextErrors.push(...validateSteps(steps, "Step", catalogue));
    nextErrors.push(...validateSteps(compensation, "Compensation", catalogue));
    setErrors(nextErrors);
    if (nextErrors.length > 0) return;

    const toWire = (d: StepDraft) => {
      const parsed = parseJsonObject(d.paramsText);
      return {
        key: d.key.trim(),
        type: d.type,
        params: parsed.ok ? parsed.value : {},
        maxAttempts: Number(d.maxAttempts),
      };
    };
    const wireSteps = steps.map(toWire);
    const wireComp = compensation.map(toWire);
    setBusy(true);
    const res =
      mode === "create"
        ? await getApi().createWorkflowDefinition({
            id: id.trim(),
            name: name.trim(),
            trigger: {
              eventType: triggerEventType.trim(),
              condition: conditionText.trim() === "" ? null : conditionValue,
            },
            steps: wireSteps,
            compensation: wireComp,
          })
        : await getApi().updateWorkflowDefinition({
            id: initial!.id,
            expectedVersion: initial!.version,
            name: name.trim(),
            trigger: {
              eventType: triggerEventType.trim(),
              condition: conditionText.trim() === "" ? null : conditionValue,
            },
            steps: wireSteps,
            compensation: wireComp,
          });
    setBusy(false);
    if (!res.ok) {
      notify("error", res.error.message);
      setErrors([res.error.message]);
      return;
    }
    notify(
      "success",
      mode === "create"
        ? `Workflow definition "${res.data.id}" created (version ${res.data.version}).`
        : `Workflow definition "${res.data.id}" saved as version ${res.data.version} — existing instances keep the version they started with.`,
    );
    onSaved(res.data);
  };

  return (
    <Dialog
      title={mode === "create" ? "New workflow definition" : `Edit ${initial?.id} (new version)`}
      onClose={onClose}
      size="large"
      actions={
        <>
          <Button variant="ghost" onClick={onClose} disabled={busy}>
            Cancel
          </Button>
          <Button onClick={() => void submit()} disabled={busy}>
            {busy ? "Saving…" : mode === "create" ? "Create definition" : "Save as new version"}
          </Button>
        </>
      }
    >
      {mode === "edit" ? (
        <p className="form-note">
          An update always mints a new version; the current version is never
          mutated, so instances already running keep the version they started
          with. New instances start on the new version.
        </p>
      ) : null}
      {mode === "create" ? (
        <TextField
          id="wf-def-id"
          label="Definition id"
          hint="1–128 characters, e.g. wf-notify-on-breach. The engine does not mint definition ids."
          value={id}
          onChange={(e) => setId(e.target.value)}
          autoComplete="off"
          required
        />
      ) : null}
      <TextField
        id="wf-def-name"
        label="Name"
        value={name}
        onChange={(e) => setName(e.target.value)}
        autoComplete="off"
        required
      />
      {triggerOptions.length > 0 ? (
        <Select
          id="wf-def-trigger"
          label="Trigger event type"
          hint="The definition fires when an event of this registered type is delivered."
          value={triggerEventType}
          options={triggerOptions}
          onChange={(e) => setTriggerEventType(e.target.value)}
          required
        />
      ) : (
        <TextField
          id="wf-def-trigger"
          label="Trigger event type"
          hint="Must be a registered event type (e.g. itsm.sla.breached). The event-type list could not be loaded, so type it exactly."
          value={triggerEventType}
          onChange={(e) => setTriggerEventType(e.target.value)}
          autoComplete="off"
          required
        />
      )}
      <Textarea
        id="wf-def-condition"
        label="Trigger condition (JSON, optional)"
        hint="ECA-style condition over the triggering event, e.g. {&quot;all&quot;: [{&quot;field&quot;: &quot;payload.priority&quot;, &quot;op&quot;: &quot;==&quot;, &quot;value&quot;: &quot;P1&quot;}]}. Leave empty for no condition."
        rows={3}
        value={conditionText}
        onChange={(e) => setConditionText(e.target.value)}
      />
      <StepsEditor label="Steps" drafts={steps} onChange={setSteps} catalogue={catalogue} />
      <StepsEditor
        label="Compensation steps (optional)"
        hint="Run when the instance fails, via the same executor. Keep it to notifications and human tasks — itsm.change.rollback is not a Step 14 action."
        drafts={compensation}
        onChange={setCompensation}
        catalogue={catalogue}
      />
      <p className="form-note">
        {catalogue
          ? `Action catalogue v${catalogue.catalogueVersion} — ${catalogue.actions.length} actions, ${catalogue.neverList.length} NEVER-listed types. Action types, labels and capability notes come from the Rust-owned catalogue (workflow.catalog.get), never a hardcoded list here.`
          : "Action catalogue is loading — action types are free text until it arrives; the engine remains authoritative at save time."}
      </p>
      <p className="form-note">
        NEVER list (rule <code>workflow.never-list</code>): system:workflow
        must never approve, decide an approval, verify a change it executed,
        record execution, read or rotate secrets, or write AAA objects. Those
        action types are not offered here, and the engine refuses them at save
        time and again at dispatch time.
      </p>
      {errors.length > 0 ? (
        <ul className="form-errors">
          {errors.map((e, i) => (
            <li key={i}>{e}</li>
          ))}
        </ul>
      ) : null}
    </Dialog>
  );
}

function StepsEditor({
  label,
  hint,
  drafts,
  onChange,
  catalogue,
}: {
  label: string;
  hint?: string;
  drafts: StepDraft[];
  onChange: (next: StepDraft[]) => void;
  catalogue: WorkflowCatalog | null;
}) {
  const update = (i: number, patch: Partial<StepDraft>) => {
    onChange(drafts.map((d, j) => (j === i ? { ...d, ...patch } : d)));
  };
  const remove = (i: number) => onChange(drafts.filter((_, j) => j !== i));
  return (
    <div style={{ marginTop: 16 }}>
      <div style={{ display: "flex", alignItems: "baseline", gap: 12 }}>
        <strong>{label}</strong>
        <span className="form-note">{drafts.length} step{drafts.length === 1 ? "" : "s"}</span>
        <span style={{ flex: 1 }} />
        <Button variant="ghost" onClick={() => onChange([...drafts, emptyStepDraft()])}>
          Add step
        </Button>
      </div>
      {hint ? <p className="form-note">{hint}</p> : null}
      {drafts.map((draft, i) => (
        <div
          key={i}
          style={{
            border: "1px solid var(--surface-border)",
            borderRadius: 6,
            padding: 8,
            marginTop: 8,
          }}
        >
          <div style={{ display: "flex", gap: 8, flexWrap: "wrap", alignItems: "flex-end" }}>
            <div style={{ minWidth: 160, flex: "2 1 160px" }}>
              <TextField
                id={`wf-step-key-${label}-${i}`}
                label="Step key"
                value={draft.key}
                onChange={(e) => update(i, { key: e.target.value })}
                autoComplete="off"
                required
              />
            </div>
            <div style={{ minWidth: 220, flex: "3 1 220px" }}>
              {catalogue ? (
                <Select
                  id={`wf-step-type-${label}-${i}`}
                  label="Action type"
                  value={draft.type}
                  options={catalogueActionTypes(catalogue)}
                  onChange={(e) => update(i, { type: e.target.value })}
                  required
                />
              ) : (
                <TextField
                  id={`wf-step-type-${label}-${i}`}
                  label="Action type"
                  hint="Catalogue loading — free text until it arrives; the engine validates at save time."
                  value={draft.type}
                  onChange={(e) => update(i, { type: e.target.value })}
                  autoComplete="off"
                  required
                />
              )}
            </div>
            <div style={{ minWidth: 90, flex: "0 1 90px" }}>
              <TextField
                id={`wf-step-attempts-${label}-${i}`}
                label="Max attempts"
                hint="1–10"
                value={draft.maxAttempts}
                onChange={(e) => update(i, { maxAttempts: e.target.value })}
                autoComplete="off"
                inputMode="numeric"
              />
            </div>
            <Button variant="ghost" onClick={() => remove(i)}>
              Remove
            </Button>
          </div>
          <p className="form-note" style={{ marginTop: 4 }}>
            {actionTypeLabel(draft.type, catalogue)}
            {actionCapabilityNote(draft.type, catalogue) ? ` — ${actionCapabilityNote(draft.type, catalogue)}` : ""}
          </p>
          <Textarea
            id={`wf-step-params-${label}-${i}`}
            label="Step params (JSON object)"
            hint="Params resolve $input.&lt;path&gt;, {{entity.id}}, {{trigger.event_id}}, {{correlation_id}}, {{aggregate.id}} and {{instance.id}} at run time. For completePrecheck, results come from input — a static &quot;passed&quot; would be faked verification."
            rows={2}
            value={draft.paramsText}
            onChange={(e) => update(i, { paramsText: e.target.value })}
          />
        </div>
      ))}
      {drafts.length === 0 ? (
        <p className="form-note">No steps yet — add one above. A definition with no steps completes immediately when started.</p>
      ) : null}
    </div>
  );
}

function StartDialog({
  definition,
  onClose,
  onStarted,
}: {
  definition: WorkflowDefinition;
  onClose: () => void;
  onStarted: (instance: WorkflowInstance) => void;
}) {
  const { notify } = useToast();
  const [triggerEventId, setTriggerEventId] = useState("");
  const [inputText, setInputText] = useState("");
  const [executor, setExecutor] = useState("");
  const [changeId, setChangeId] = useState("");
  const [expiresAt, setExpiresAt] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const submit = async () => {
    const delegationFilled = executor.trim() !== "" || changeId.trim() !== "" || expiresAt.trim() !== "";
    if (delegationFilled) {
      if (!executor.trim() || !changeId.trim() || !expiresAt.trim()) {
        setError("A delegation needs all three fields: executor, changeId and expiresAt.");
        return;
      }
      if (Number.isNaN(new Date(expiresAt.trim()).getTime())) {
        setError("Delegation expiresAt must be an RFC 3339 timestamp, e.g. 2026-12-02T10:00:00Z.");
        return;
      }
    }
    const input = parseJsonObject(inputText);
    if (!input.ok) {
      setError(`Input: ${input.error}.`);
      return;
    }
    setBusy(true);
    const res = await getApi().startWorkflow({
      definitionId: definition.id,
      ...(triggerEventId.trim() ? { triggerEventId: triggerEventId.trim() } : {}),
      ...(inputText.trim() ? { input: input.value } : {}),
      ...(delegationFilled
        ? {
            delegation: {
              executor: executor.trim(),
              changeId: changeId.trim(),
              expiresAt: expiresAt.trim(),
            },
          }
        : {}),
    });
    setBusy(false);
    if (!res.ok) {
      notify("error", res.error.message);
      setError(res.error.message);
      return;
    }
    notify(
      "success",
      res.data.duplicate
        ? `Trigger already started this definition — returned the existing instance ${res.data.id} (duplicate).`
        : `Workflow instance ${res.data.id} started (${res.data.status}).`,
    );
    onStarted(res.data);
  };

  return (
    <Dialog
      title={`Start instance — ${definition.id}`}
      onClose={onClose}
      actions={
        <>
          <Button variant="ghost" onClick={onClose} disabled={busy}>
            Cancel
          </Button>
          <Button onClick={() => void submit()} disabled={busy}>
            {busy ? "Starting…" : "Start instance"}
          </Button>
        </>
      }
    >
      <p className="form-note">
        Starting is idempotent: the same trigger event id never creates a
        second instance — a re-start returns the existing instance with{" "}
        <code>duplicate: true</code>. Leave the trigger event id empty to
        mint a manual trigger id.
      </p>
      <TextField
        id="wf-start-trigger"
        label="Trigger event id (optional)"
        value={triggerEventId}
        onChange={(e) => setTriggerEventId(e.target.value)}
        autoComplete="off"
      />
      <Textarea
        id="wf-start-input"
        label="Input (JSON object, optional)"
        hint="Instance input — step params resolve $input.&lt;path&gt; from it. For completePrecheck steps, pass the real precheck results here."
        rows={3}
        value={inputText}
        onChange={(e) => setInputText(e.target.value)}
      />
      <p className="form-note" style={{ marginTop: 12 }}>
        <strong>Delegated execution (optional).</strong> Device execution is
        not granted to system:workflow. A relay step runs only under a
        delegation from an eligible human executor (holds{" "}
        <code>itsm.change:execute</code> + <code>aaa.apply:request</code>) for
        one specific change, until expiry. The relay step re-validates the
        delegation at dispatch and fails closed — refuses the step and audits{" "}
        <code>workflow.delegation.refused</code> — if it is absent,
        mismatched, expired, or the executor is suspended, revoked, or lacks
        either permission. There is no delegate/rotate method yet (OPEN-14-2):
        delegation is supplied at start time only.
      </p>
      <TextField
        id="wf-start-executor"
        label="Delegation executor (username, optional)"
        value={executor}
        onChange={(e) => setExecutor(e.target.value)}
        autoComplete="off"
      />
      <TextField
        id="wf-start-change"
        label="Delegation change id (optional)"
        hint="The change this delegation authorises execution for."
        value={changeId}
        onChange={(e) => setChangeId(e.target.value)}
        autoComplete="off"
      />
      <TextField
        id="wf-start-expires"
        label="Delegation expiresAt (optional)"
        hint="RFC 3339, e.g. 2026-12-02T10:00:00Z."
        value={expiresAt}
        onChange={(e) => setExpiresAt(e.target.value)}
        autoComplete="off"
      />
      {error ? <p className="form-error">{error}</p> : null}
    </Dialog>
  );
}

export function WorkflowsPage() {
  const { notify } = useToast();
  const canRead = isDesignPreview || hasPermission(PERM_WORKFLOW_READ);
  const canManage = isDesignPreview || hasPermission(PERM_WORKFLOW_MANAGE);
  const [definitions, setDefinitions] = useState<WorkflowDefinition[]>([]);
  const [schemas, setSchemas] = useState<EventSchemaEntry[]>([]);
  const [catalogue, setCatalogue] = useState<WorkflowCatalog | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [selected, setSelected] = useState<WorkflowDefinition | null>(null);
  const [detail, setDetail] = useState<WorkflowDefinition | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);
  const [instances, setInstances] = useState<WorkflowInstance[]>([]);
  const [instancesError, setInstancesError] = useState<string | null>(null);
  const [showCreate, setShowCreate] = useState(false);
  const [showEdit, setShowEdit] = useState(false);
  const [showStart, setShowStart] = useState(false);
  const [actionBusy, setActionBusy] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    const res = await getApi().listWorkflowDefinitions();
    setLoading(false);
    if (!res.ok) {
      setError(res.error);
      return;
    }
    setDefinitions(res.data);
  }, []);

  useEffect(() => {
    if (!canRead) return;
    void load();
    void getApi()
      .listEventSchemas()
      .then((res) => {
        if (res.ok) setSchemas(res.data);
      })
      .catch(() => {
        // Trigger select falls back to free text.
      });
    void getApi()
      .getWorkflowCatalog()
      .then((res) => {
        if (res.ok) setCatalogue(res.data);
      })
      .catch(() => {
        // Action-type picker falls back to free text; the engine
        // remains authoritative at save time.
      });
  }, [canRead, load]);

  const loadDetail = useCallback(async (def: WorkflowDefinition) => {
    setSelected(def);
    setDetail(null);
    setDetailError(null);
    setInstances([]);
    setInstancesError(null);
    setDetailLoading(true);
    const res = await getApi().getWorkflowDefinition(def.id);
    setDetailLoading(false);
    if (!res.ok) {
      setDetailError(res.error.message);
      return;
    }
    setDetail(res.data);
    const inst = await getApi().listWorkflowInstances({ definitionId: def.id, limit: 50 });
    if (!inst.ok) {
      setInstancesError(inst.error.message);
      return;
    }
    setInstances(inst.data);
  }, []);

  const toggleEnabled = async (def: WorkflowDefinition) => {
    setActionBusy(true);
    const res = def.enabled
      ? await getApi().disableWorkflowDefinition(def.id, def.version)
      : await getApi().enableWorkflowDefinition(def.id, def.version);
    setActionBusy(false);
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    notify("success", `Definition "${def.id}" ${res.data.enabled ? "enabled" : "disabled"}.`);
    setDefinitions((prev) => prev.map((d) => (d.id === def.id ? res.data : d)));
    if (selected?.id === def.id) {
      setSelected(res.data);
      setDetail((prev) => (prev ? { ...prev, enabled: res.data.enabled } : prev));
    }
  };

  if (!canRead) {
    return (
      <>
        <PageHeader
          drawingNo="MOL-WF-001"
          title="Workflows"
          description="Versioned, event-triggered multi-step workflows that drive the existing engine operations."
        />
        <EmptyState
          title="No workflow permission"
          description="Your role holds no workflow permission. Reading workflows needs workflow:read (Admin, Operator, Read-Only). The Approver role has no workflow permissions, so there is nothing to show here — this is a permission state, not an empty list."
        />
      </>
    );
  }

  if (loading) return <LoadingState label="Loading workflow definitions…" />;
  if (error) {
    return (
      <ErrorState
        title="Could not load workflow definitions"
        description={error.message}
        onRetry={() => void load()}
      />
    );
  }

  const columns: Column<WorkflowDefinition>[] = [
    {
      key: "id",
      header: "Id",
      className: "col-id",
      render: (d) => (
        <button type="button" className="link-button" onClick={() => void loadDetail(d)}>
          <code>{d.id}</code>
        </button>
      ),
      sortable: true,
      sortValue: (d) => d.id,
    },
    { key: "name", header: "Name", render: (d) => d.name, sortable: true, sortValue: (d) => d.name },
    { key: "version", header: "Version", render: (d) => `v${d.version}`, sortable: true, sortValue: (d) => d.version },
    {
      key: "enabled",
      header: "Enabled",
      render: (d) => <Badge tone={d.enabled ? "ok" : "muted"}>{d.enabled ? "Enabled" : "Disabled"}</Badge>,
    },
    {
      key: "trigger",
      header: "Trigger event type",
      className: "col-id",
      render: (d) => <code>{d.triggerEventType}</code>,
      sortable: true,
      sortValue: (d) => d.triggerEventType,
    },
    { key: "steps", header: "Steps", render: (d) => String(d.steps.length), sortable: true, sortValue: (d) => d.steps.length },
    { key: "createdBy", header: "Created by", render: (d) => d.createdBy },
    { key: "createdAt", header: "Created", render: (d) => formatDateTime(d.createdAt) },
  ];

  return (
    <>
      <PageHeader
        drawingNo="MOL-WF-001"
        title="Workflows"
        description="Versioned, event-triggered multi-step workflows that drive the existing engine operations. Definitions are immutable once instances exist — an update always mints a new version."
        meta={
          <span>
            {definitions.length} definition{definitions.length === 1 ? "" : "s"}
            {catalogue ? ` · catalogue v${catalogue.catalogueVersion}` : ""}
          </span>
        }
        actions={
          canManage ? (
            <Button variant="primary" onClick={() => setShowCreate(true)}>New definition</Button>
          ) : null
        }
      />
      <DataTable
        columns={columns}
        rows={definitions}
        rowKey={(d) => d.id}
        searchPlaceholder="Search definitions"
        searchText={(d) => `${d.id} ${d.name} ${d.triggerEventType} ${d.createdBy}`}
        emptyTitle="No workflow definitions"
        emptyDescription="The engine returned no definitions. The 9 seed workflows are normally seeded by migration v16 — if this list is empty, the engine did not seed them or the database predates Step 14."
      />
      {selected ? (
        <div style={{ marginTop: 24 }}>
        <Card title={`Definition — ${selected.id}`}>
          {detailLoading ? (
            <LoadingState label="Loading definition…" />
          ) : detailError ? (
            <ErrorState title="Could not load definition" description={detailError} onRetry={() => void loadDetail(selected)} />
          ) : detail ? (
            <>
              <dl className="kv-list">
                <dt>Name</dt>
                <dd>{detail.name}</dd>
                <dt>Version</dt>
                <dd>v{detail.version}</dd>
                <dt>Format</dt>
                <dd>
                  {detail.schemaVersion === 1
                    ? `${detail.format ?? "molecule-flow/1"} (canonical) — catalogue v${detail.catalogueVersion ?? "?"}${detail.authoredBy ? ` — authored by ${detail.authoredBy}` : ""}${detail.description ? ` — ${detail.description}` : ""}`
                    : "Legacy definition (schema v0) — grandfathered keys, validated at dispatch time."}
                </dd>
                <dt>Enabled</dt>
                <dd>{detail.enabled ? "Enabled" : "Disabled — a disabled definition never starts"}</dd>
                <dt>Trigger</dt>
                <dd>
                  <code>{detail.triggerEventType}</code>
                  {detail.condition ? (
                    <>
                      {" "}
                      with condition <code>{JSON.stringify(detail.condition)}</code>
                    </>
                  ) : (
                    " (no condition)"
                  )}
                </dd>
                <dt>Created by</dt>
                <dd>
                  {detail.createdBy} · {formatDateTime(detail.createdAt)}
                </dd>
                {detail.versions && detail.versions.length > 1 ? (
                  <>
                    <dt>Versions</dt>
                    <dd>
                      {detail.versions
                        .map((v) => `v${v.version} (schema v${v.schemaVersion})${v.enabled ? "" : " (disabled)"} — ${v.createdBy}, ${formatDateTime(v.createdAt)}`)
                        .join(" · ")}
                    </dd>
                  </>
                ) : null}
              </dl>
              <div style={{ display: "flex", gap: 8, flexWrap: "wrap", marginTop: 12 }}>
                {canManage ? (
                  <>
                    <Button onClick={() => toggleEnabled(detail)} disabled={actionBusy}>
                      {detail.enabled ? "Disable" : "Enable"}
                    </Button>
                    <Button variant="ghost" onClick={() => setShowEdit(true)}>
                      Edit (new version)
                    </Button>
                    <Button variant="ghost" onClick={() => setShowStart(true)} disabled={!detail.enabled}>
                      Start instance
                    </Button>
                  </>
                ) : (
                  <p className="form-note">
                    Definition administration needs <code>workflow:manage</code> (Admin only).
                  </p>
                )}
                <Button variant="ghost" onClick={() => navigate(`/app/workflow-instances?definitionId=${encodeURIComponent(detail.id)}`)}>
                  View instances
                </Button>
              </div>
              <h3 style={{ marginTop: 20 }}>Steps</h3>
              {detail.steps.length === 0 ? (
                <p className="form-note">No steps — an instance of this definition completes immediately when started.</p>
              ) : (
                <ol>
                  {detail.steps.map((step) => (
                    <li key={step.key} style={{ marginBottom: 8 }}>
                      <code>{step.key}</code> — {actionTypeLabel(step.type, catalogue)}{" "}
                      <code>{step.type}</code> (max {step.maxAttempts} attempt{step.maxAttempts === 1 ? "" : "s"})
                      {actionCapabilityNote(step.type, catalogue) ? (
                        <p className="form-note" style={{ margin: "2px 0 0" }}>
                          {actionCapabilityNote(step.type, catalogue)}
                        </p>
                      ) : null}
                      <details>
                        <summary>Params</summary>
                        <pre>{JSON.stringify(step.params, null, 2)}</pre>
                      </details>
                    </li>
                  ))}
                </ol>
              )}
              {detail.compensation.length > 0 ? (
                <>
                  <h3>Compensation steps</h3>
                  <p className="form-note">
                    Run when the instance fails, via the same executor.
                  </p>
                  <ol>
                    {detail.compensation.map((step) => (
                      <li key={step.key} style={{ marginBottom: 8 }}>
                        <code>{step.key}</code> — {actionTypeLabel(step.type, catalogue)}{" "}
                        <code>{step.type}</code>
                        {actionCapabilityNote(step.type, catalogue) ? (
                          <p className="form-note" style={{ margin: "2px 0 0" }}>
                            {actionCapabilityNote(step.type, catalogue)}
                          </p>
                        ) : null}
                      </li>
                    ))}
                  </ol>
                </>
              ) : null}
              <h3 style={{ marginTop: 20 }}>Instances of this definition</h3>
              {instancesError ? (
                <p className="form-error">{instancesError}</p>
              ) : instances.length === 0 ? (
                <p className="form-note">No instances yet for this definition.</p>
              ) : (
                <ul>
                  {instances.map((inst) => (
                    <li key={inst.id}>
                      <button
                        type="button"
                        className="link-button"
                        onClick={() => navigate(`/app/workflow-instances?instanceId=${encodeURIComponent(inst.id)}`)}
                      >
                        <code>{inst.id.slice(0, 8)}…</code>
                      </button>{" "}
                      — {instanceStatusLabel(inst.status)} · current step{" "}
                      {inst.currentStep ?? "—"} · started by {inst.startedBy} ·{" "}
                      {formatDateTime(inst.createdAt)}
                    </li>
                  ))}
                </ul>
              )}
            </>
          ) : null}
          <div style={{ marginTop: 12 }}>
            <Button variant="ghost" onClick={() => { setSelected(null); setDetail(null); }}>
              Close detail
            </Button>
          </div>
        </Card>
        </div>
      ) : null}
      {showCreate ? (
        <DefinitionDialog
          mode="create"
          schemas={schemas}
          catalogue={catalogue}
          onClose={() => setShowCreate(false)}
          onSaved={(def) => {
            setShowCreate(false);
            setDefinitions((prev) => [...prev, def].sort((a, b) => a.id.localeCompare(b.id)));
            void loadDetail(def);
          }}
        />
      ) : null}
      {showEdit && detail ? (
        <DefinitionDialog
          mode="edit"
          initial={detail}
          schemas={schemas}
          catalogue={catalogue}
          onClose={() => setShowEdit(false)}
          onSaved={(def) => {
            setShowEdit(false);
            setDefinitions((prev) => prev.map((d) => (d.id === def.id ? def : d)));
            void loadDetail(def);
          }}
        />
      ) : null}
      {showStart && detail ? (
        <StartDialog
          definition={detail}
          onClose={() => setShowStart(false)}
          onStarted={(instance) => {
            setShowStart(false);
            navigate(`/app/workflow-instances?instanceId=${encodeURIComponent(instance.id)}`);
          }}
        />
      ) : null}
    </>
  );
}
