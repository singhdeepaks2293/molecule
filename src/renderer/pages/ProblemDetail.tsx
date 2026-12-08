import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Badge,
  Button,
  Card,
  PageHeader,
  Select,
  Tabs,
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
import { getApi, hasPermission, isDesignPreview } from "../lib/api";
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
  PERM_PROBLEM_READ,
  PERM_PROBLEM_WRITE,
  PERM_RECORD_DELETE,
  PROBLEM_ALLOWED_NEXT,
  PROBLEM_CAUSE_CATEGORIES,
  PROBLEM_RESOLUTION_CODES,
  problemActivityKindLabel,
  problemCauseLabel,
  problemEvidenceKindLabel,
  problemResolutionCodeLabel,
  problemStateLabel,
  problemTransitionGate,
  type Problem,
  type ProblemActionItem,
  type ProblemActivity,
  type ProblemCauseCategory,
  type ProblemEvidence,
  type ProblemEvidenceKind,
  type ProblemLifecycleState,
  type ProblemResolutionCode,
} from "../lib/itsmStep4";
import { step4Problems } from "../lib/step4Api";
import { PERM_CHANGE_WRITE, setPendingChangePrefill } from "../lib/itsm";
import {
  ProblemsSecondary,
  ProblemsStaleBanner,
  ProblemsWorkspace,
  safeProblemError,
  useProblemsLoad,
} from "./ProblemsWorkspace";

function stateTone(s: string): "info" | "warning" | "ok" | "muted" | "danger" {
  switch (s) {
    case "new":
    case "investigating":
      return "info";
    case "root-cause-identified":
    case "fix-in-progress":
      return "warning";
    case "known-error":
      return "danger";
    case "resolved":
      return "ok";
    case "closed":
    case "cancelled":
      return "muted";
    default:
      return "warning"; // unknown state stays visibly unknown
  }
}

function ReasonForm({
  label,
  onClose,
  onSubmit,
  submitLabel,
}: {
  label: string;
  onClose: () => void;
  onSubmit: (reason: string) => void;
  submitLabel: string;
}) {
  const form = useForm<{ reason: string }>({
    initialValues: { reason: "" },
    fields: { reason: { label, id: "problem-reason" } },
    validators: { reason: required("A reason is required.") },
    onSubmit: (v) => onSubmit(v.reason),
  });
  const unsaved = useUnsavedChanges(form.dirty);
  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <Textarea label={label} required rows={3} {...form.fieldProps("reason")} />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={() => unsaved.requestLeave(onClose)}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            {submitLabel}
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

function RootCauseForm({
  problem,
  onClose,
  onSubmit,
}: {
  problem: Problem;
  onClose: () => void;
  onSubmit: (
    rootCause: string,
    causeCategory: ProblemCauseCategory,
    unknownExplanation: string,
  ) => void;
}) {
  const [localError, setLocalError] = useState<string | null>(null);
  const form = useForm<{
    rootCause: string;
    causeCategory: string;
    unknownExplanation: string;
  }>({
    initialValues: {
      rootCause: problem.rootCause ?? "",
      causeCategory: problem.causeCategory ?? "unknown",
      unknownExplanation: "",
    },
    fields: {
      rootCause: { label: "Root cause", id: "problem-root-cause" },
      causeCategory: { label: "Cause category", id: "problem-cause-category" },
      unknownExplanation: { label: "Why unknown", id: "problem-unknown-explanation" },
    },
    validators: {
      rootCause: combineValidators(
        required("A root-cause statement is required."),
        maxLength(4000, "Root cause must be at most 4000 characters."),
      ),
      causeCategory: required("A cause category is required."),
    },
    onSubmit: (v) => {
      /* Conditional validation: useForm validators see one field
       *  only, so the unknown-explanation rule is checked here. */
      if (v.causeCategory === "unknown" && !v.unknownExplanation.trim()) {
        setLocalError(
          "Cause category 'unknown' requires an explanation — what was ruled out, and what is still being checked.",
        );
        return;
      }
      setLocalError(null);
      onSubmit(
        v.rootCause,
        v.causeCategory as ProblemCauseCategory,
        v.unknownExplanation,
      );
    },
  });
  const unsaved = useUnsavedChanges(form.dirty);
  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        {localError ? (
          <p className="field-error" role="alert">
            {localError}
          </p>
        ) : null}
        <Textarea
          label="Root cause"
          required
          hint="The underlying cause, stated plainly. 'Unknown' is allowed as a category only with an explanation — never as a shrug."
          rows={4}
          {...form.fieldProps("rootCause")}
        />
        <Select
          label="Cause category"
          required
          options={PROBLEM_CAUSE_CATEGORIES.map((c) => ({
            value: c,
            label: problemCauseLabel(c),
          }))}
          {...form.fieldProps("causeCategory")}
        />
        {form.values.causeCategory === "unknown" ? (
          <Textarea
            label="Why unknown"
            required
            hint="The engine refuses causeCategory 'unknown' without an explanation — what was ruled out, and what is still being checked."
            rows={3}
            {...form.fieldProps("unknownExplanation")}
          />
        ) : null}
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={() => unsaved.requestLeave(onClose)}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Save root cause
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

function ActionItemForm({
  onClose,
  onSubmit,
}: {
  onClose: () => void;
  onSubmit: (title: string, ownerId: string, dueDate: string) => void;
}) {
  const form = useForm<{ title: string; ownerId: string; dueDate: string }>({
    initialValues: { title: "", ownerId: "", dueDate: "" },
    fields: {
      title: { label: "Title", id: "problem-action-title" },
      ownerId: { label: "Owner", id: "problem-action-owner" },
      dueDate: { label: "Due date", id: "problem-action-due" },
    },
    validators: { title: required("A title is required.") },
    onSubmit: (v) => onSubmit(v.title, v.ownerId, v.dueDate),
  });
  const unsaved = useUnsavedChanges(form.dirty);
  return (
    <form onSubmit={form.handleSubmit} noValidate>
      <ValidationSummary errors={form.errorList} />
      <TextField label="Title" required {...form.fieldProps("title")} />
      <TextField label="Owner" hint="User id of the owner." {...form.fieldProps("ownerId")} />
      <TextField label="Due date" hint="ISO date, e.g. 2026-12-03T17:00:00Z." {...form.fieldProps("dueDate")} />
      <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
        <Button type="button" onClick={() => unsaved.requestLeave(onClose)}>Cancel</Button>
        <Button variant="primary" type="submit" loading={form.isSubmitting}>Add action item</Button>
      </div>
    </form>
  );
}

function EvidenceForm({
  onClose,
  onSubmit,
}: {
  onClose: () => void;
  onSubmit: (kind: ProblemEvidenceKind, reference: string, note: string) => void;
}) {
  const form = useForm<{ kind: string; reference: string; note: string }>({
    initialValues: { kind: "log", reference: "", note: "" },
    fields: {
      kind: { label: "Kind", id: "problem-evidence-kind" },
      reference: { label: "Reference", id: "problem-evidence-reference" },
      note: { label: "Note", id: "problem-evidence-note" },
    },
    validators: {
      kind: required("A kind is required."),
      reference: required("A reference is required."),
    },
    onSubmit: (v) => onSubmit(v.kind as ProblemEvidenceKind, v.reference, v.note),
  });
  const unsaved = useUnsavedChanges(form.dirty);
  return (
    <form onSubmit={form.handleSubmit} noValidate>
      <ValidationSummary errors={form.errorList} />
      <Select
        label="Kind"
        required
        options={(
          ["log", "config", "ticket", "capture", "other"] as ProblemEvidenceKind[]
        ).map((k) => ({ value: k, label: problemEvidenceKindLabel(k) }))}
        {...form.fieldProps("kind")}
      />
      <TextField label="Reference" required {...form.fieldProps("reference")} />
      <Textarea label="Note" rows={2} {...form.fieldProps("note")} />
      <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
        <Button type="button" onClick={() => unsaved.requestLeave(onClose)}>Cancel</Button>
        <Button variant="primary" type="submit" loading={form.isSubmitting}>Add evidence</Button>
      </div>
    </form>
  );
}

/** Resolving needs a code, notes, and a verifier distinct from
 *  the resolver (SoD) — the generic transition refuses without
 *  them. */
function ResolveForm({
  onClose,
  onSubmit,
}: {
  onClose: () => void;
  onSubmit: (
    resolutionCode: ProblemResolutionCode,
    resolutionNotes: string,
    verifiedBy: string,
  ) => void;
}) {
  const form = useForm<{
    resolutionCode: string;
    resolutionNotes: string;
    verifiedBy: string;
  }>({
    initialValues: { resolutionCode: "fixed", resolutionNotes: "", verifiedBy: "" },
    fields: {
      resolutionCode: { label: "Resolution code", id: "problem-resolution-code" },
      resolutionNotes: { label: "Resolution notes", id: "problem-resolution-notes" },
      verifiedBy: { label: "Verified by (username)", id: "problem-verified-by" },
    },
    validators: {
      resolutionCode: required("A resolution code is required."),
      resolutionNotes: required("Resolution notes are required."),
      verifiedBy: required("A verifier is required — and must differ from the resolver."),
    },
    onSubmit: (v) =>
      onSubmit(
        v.resolutionCode as ProblemResolutionCode,
        v.resolutionNotes,
        v.verifiedBy,
      ),
  });
  const unsaved = useUnsavedChanges(form.dirty);
  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <Select
          label="Resolution code"
          required
          options={PROBLEM_RESOLUTION_CODES.map((c) => ({
            value: c,
            label: problemResolutionCodeLabel(c),
          }))}
          {...form.fieldProps("resolutionCode")}
        />
        <Textarea label="Resolution notes" required rows={3} {...form.fieldProps("resolutionNotes")} />
        <TextField
          label="Verified by (username)"
          required
          hint="Who verified the fix — must differ from the person resolving it."
          placeholder="deepak"
          {...form.fieldProps("verifiedBy")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={() => unsaved.requestLeave(onClose)}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Resolve problem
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

/** markKnownError moves the state to Known Error itself and
 *  requires a workaround; the fix change is optional. */
function MarkKnownErrorForm({
  onClose,
  onSubmit,
}: {
  onClose: () => void;
  onSubmit: (workaround: string, fixChangeNumber: string) => void;
}) {
  const form = useForm<{ workaround: string; fixChangeNumber: string }>({
    initialValues: { workaround: "", fixChangeNumber: "" },
    fields: {
      workaround: { label: "Workaround", id: "problem-known-error-workaround" },
      fixChangeNumber: { label: "Fix change number (optional)", id: "problem-known-error-change" },
    },
    validators: {
      workaround: required("A known error must carry a workaround."),
    },
    onSubmit: (v) => onSubmit(v.workaround, v.fixChangeNumber),
  });
  const unsaved = useUnsavedChanges(form.dirty);
  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <Textarea
          label="Workaround"
          required
          hint="What to do when the incident recurs."
          rows={3}
          {...form.fieldProps("workaround")}
        />
        <TextField
          label="Fix change number (optional)"
          hint="e.g. CHG-000001 — the change that will fix this permanently."
          placeholder="CHG-000001"
          {...form.fieldProps("fixChangeNumber")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={() => unsaved.requestLeave(onClose)}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Mark as known error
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

function LinkForm({
  label,
  hint,
  onClose,
  onSubmit,
}: {
  label: string;
  hint: string;
  onClose: () => void;
  onSubmit: (number: string) => void;
}) {
  const form = useForm<{ targetNumber: string }>({
    initialValues: { targetNumber: "" },
    fields: { targetNumber: { label, id: "problem-link-target" } },
    validators: {
      targetNumber: combineValidators(
        required("A record number is required."),
        maxLength(50, "Record number must be at most 50 characters."),
      ),
    },
    onSubmit: (v) => onSubmit(v.targetNumber.trim()),
  });
  const unsaved = useUnsavedChanges(form.dirty);
  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <TextField label={label} required hint={hint} {...form.fieldProps("targetNumber")} />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={() => unsaved.requestLeave(onClose)}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Link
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

function DeleteProblemForm({
  problem,
  onClose,
  onSubmit,
}: {
  problem: Problem;
  onClose: () => void;
  onSubmit: (reason: string) => void;
}) {
  const form = useForm<{ reason: string; typed: string }>({
    initialValues: { reason: "", typed: "" },
    fields: {
      reason: { label: "Reason for deletion", id: "problem-delete-reason" },
      typed: { label: `Type “${problem.number}” to confirm`, id: "problem-delete-typed" },
    },
    validators: {
      reason: required("A reason is required."),
      typed: (v) =>
        v.trim() === problem.number ? undefined : `Type ${problem.number} exactly to confirm deletion.`,
    },
    onSubmit: (v) => onSubmit(v.reason),
  });
  const unsaved = useUnsavedChanges(form.dirty);
  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <p className="form-note" role="note">
          This soft-deletes the problem record (it is excluded from lists
          and search). The number is never reused. Links and audit
          history are kept.
        </p>
        <Textarea label="Reason for deletion" required rows={3} {...form.fieldProps("reason")} />
        <TextField
          label={`Type “${problem.number}” to confirm`}
          required
          placeholder={problem.number}
          {...form.fieldProps("typed")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={() => unsaved.requestLeave(onClose)}>
            Cancel
          </Button>
          <Button variant="danger" type="submit" loading={form.isSubmitting}>
            Delete problem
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

export function ProblemDetailPage({ number }: { number: string }) {
  const { notify } = useToast();
  const [problem, setProblem] = useState<Problem | null>(null);
  const [activities, setActivities] = useState<ProblemActivity[]>([]);
  const [actionItems, setActionItems] = useState<ProblemActionItem[]>([]);
  const [evidence, setEvidence] = useState<ProblemEvidence[]>([]);
  const [changeNumbers, setChangeNumbers] = useState<Record<string, string>>({});
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [action, setAction] = useState<string | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [busy, setBusy] = useState(false);
  const [tab, setTab] = useState("overview");
  const loadGuard = useProblemsLoad();
  const [unavailable, setUnavailable] = useState<string[]>([]);

  const canRead = isDesignPreview || hasPermission(PERM_PROBLEM_READ);
  const canWrite = isDesignPreview || hasPermission(PERM_PROBLEM_WRITE);
  const canCreateChange = isDesignPreview || hasPermission(PERM_CHANGE_WRITE);
  const canDelete = isDesignPreview || hasPermission(PERM_RECORD_DELETE);

  const load = useCallback(async () => {
    const ticket = loadGuard.begin();
    setLoading(true);
    const res = await step4Problems.get(number);
    if (!res.ok) {
      // Refresh failure keeps the last-good problem labelled stale;
      // first-load failure is unavailable, never an empty record.
      if (!loadGuard.fail(ticket)) setError(res.error);
      setLoading(false);
      return;
    }
    if (!loadGuard.succeed(ticket)) return;
    setError(null);
    const missing: string[] = [];
    setProblem(res.data);
    /* Action items, evidence and linked incidents are EMBEDDED in
     *  the problem record — no separate list calls exist. */
    setActionItems(res.data.actionItems);
    setEvidence(res.data.evidence);
    const actRes = await step4Problems.listActivities({ number });
    if (actRes.ok) setActivities(actRes.data);
    else missing.push("activity timeline");
    /* Only the fix change id needs a number lookup (the linked
     *  incidents already carry their numbers). */
    if (res.data.fixChangeId) {
      const r = await getApi().getChange(res.data.fixChangeId);
      if (r.ok) setChangeNumbers({ [res.data.fixChangeId]: r.data.number });
      else missing.push("fix change");
    }
    setUnavailable(missing);
    setLoading(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [number]);

  useEffect(() => {
    void load();
  }, [load]);

  /** Runs a mutation, surfaces engine errors honestly, reloads on success. */
  const runMutation = async (
    label: string,
    call: () => Promise<{ ok: boolean; error?: ApiError }>,
  ): Promise<boolean> => {
    if (isDesignPreview) {
      notify("success", "Preview only — no backend change was made");
      setAction(null);
      return true;
    }
    setBusy(true);
    const res = await call();
    setBusy(false);
    if (!res.ok) {
      if (res.error?.code === "CONFLICT") {
        notify(
          "error",
          "This problem was modified since it was loaded. Reloading with the latest version — please retry.",
        );
        await load();
      } else {
        notify("error", safeProblemError(res.error));
      }
      return false;
    }
    notify("success", label);
    setAction(null);
    await load();
    return true;
  };

  /* Lifecycle moves go through the dedicated engine methods:
   *  recordRootCause / markKnownError move the state themselves
   *  (the generic transition refuses without the stored
   *  prerequisite); resolve needs code + notes + a distinct
   *  verifier; close / cancel / reopen need a reason. */
  const doLifecycle = async (to: ProblemLifecycleState, reason?: string) => {
    if (!problem) return;
    const base = { number: problem.number, version: problem.version };
    const label = `Problem moved to ${problemStateLabel(to)}.`;
    switch (to) {
      case "closed":
        await runMutation(label, () =>
          step4Problems.close({ ...base, reason: reason ?? "" }),
        );
        return;
      case "cancelled":
        await runMutation(label, () =>
          step4Problems.cancel({ ...base, reason: reason ?? "" }),
        );
        return;
      case "investigating":
        if (problem.lifecycleState === "resolved" || problem.lifecycleState === "closed") {
          await runMutation(label, () =>
            step4Problems.reopen({ ...base, reason: reason ?? "" }),
          );
          return;
        }
        await runMutation(label, () =>
          step4Problems.transition({ ...base, toState: to, reason }),
        );
        return;
      default:
        await runMutation(label, () =>
          step4Problems.transition({ ...base, toState: to, reason }),
        );
    }
  };

  const nextStates = useMemo(
    () => (problem ? PROBLEM_ALLOWED_NEXT[problem.lifecycleState] : []),
    [problem],
  );
  const isTerminal = problem?.lifecycleState === "closed" || problem?.lifecycleState === "cancelled";

  if (!canRead && !isDesignPreview) {
    return (
      <ProblemsWorkspace view="detail">
        <PageHeader drawingNo={number} title={`Problem ${number}`} description="Problem detail." />
        <ErrorState
          title="You don't have permission to view problems"
          description="Your account does not have the itsm.problem:read permission."
          details="Missing permission: itsm.problem:read"
        />
      </ProblemsWorkspace>
    );
  }

  if ((loading && !problem) || !problem) {
    return (
      <ProblemsWorkspace view="detail">
        <PageHeader drawingNo={number} title={`Problem ${number}`} description="Loading problem detail…" />
        {loading ? (
          <>
            <LoadingState label="Loading problem…" />
            <Skeleton lines={6} label="Loading problem" />
          </>
        ) : (
          <ErrorState
            title={
              error?.code === "PERMISSION_DENIED"
                ? "You don't have permission to view problems"
                : "Could not load problem"
            }
            description={safeProblemError(error)}
            onRetry={() => void load()}
          />
        )}
      </ProblemsWorkspace>
    );
  }

  const state = problem.lifecycleState;

  return (
    <ProblemsWorkspace view="detail">
      <PageHeader drawingNo={number}
        title={`Problem ${number}`}
        description={problem.title}
        actions={
          <Button variant="secondary" onClick={() => navigate("/app/problems")}>
            Back to problems
          </Button>
        }
      />
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}

      <ProblemsStaleBanner staleSince={loadGuard.staleSince} />
      {unavailable.length > 0 ? (
        <p className="form-note" role="alert">
          Unavailable from the engine: {unavailable.join(", ")}. Those
          sections are not empty — they could not be loaded.
        </p>
      ) : null}
      <Card title="Lifecycle actions">
        {!canWrite ? (
          <p className="form-note">
            You have read-only access to this problem (missing permission:
            itsm.problem:write). Actions below are disabled.
          </p>
        ) : null}
        {isTerminal ? (
          <p className="form-note">
            This problem is {problemStateLabel(state)} (terminal). No further
            lifecycle actions are available.
          </p>
        ) : null}
        <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
          {nextStates.map((to) => {
            const gate = problemTransitionGate(problem, to);
            return (
              <Button
                key={to}
                variant={to === "cancelled" ? "danger" : "secondary"}
                disabled={!canWrite || busy || gate !== null}
                title={
                  !canWrite
                    ? "Requires the itsm.problem:write permission."
                    : gate ?? undefined
                }
                onClick={() => {
                  /* recordRootCause / markKnownError / resolve move
                   *  the state themselves — the generic transition
                   *  would refuse without the stored prerequisite. */
                  if (to === "root-cause-identified") {
                    setAction("root-cause");
                    return;
                  }
                  if (to === "known-error") {
                    setAction("mark-known-error");
                    return;
                  }
                  if (to === "resolved") {
                    setAction("resolve");
                    return;
                  }
                  setAction(`transition:${to}`);
                }}
              >
                {to === "investigating" && state === "resolved" ? "Reopen…" : `${problemStateLabel(to)}…`}
              </Button>
            );
          })}
          <Button
            disabled={!canWrite || busy || state !== "investigating"}
            title={
              !canWrite
                ? "Requires the itsm.problem:write permission."
                : state !== "investigating"
                  ? "The root cause is recorded while the problem is Investigating — recording it moves the problem to Root Cause Identified."
                  : undefined
            }
            onClick={() => setAction("root-cause")}
          >
            Record root cause…
          </Button>
          <Button
            disabled={!canWrite || busy}
            title={!canWrite ? "Requires the itsm.problem:write permission." : undefined}
            onClick={() => setAction("comment")}
          >
            Add comment…
          </Button>
          <Button
            disabled={!canWrite || busy}
            title={
              !canWrite
                ? "Requires the itsm.problem:write permission."
                : "Record what to do when the incident recurs. A known error must carry a workaround."
            }
            onClick={() => setAction("add-workaround")}
          >
            Add workaround…
          </Button>
          <Button
            disabled={!canWrite || busy}
            title={
              !canWrite
                ? "Requires the itsm.problem:write permission."
                : "Link an incident as evidence — investigating requires at least one linked incident."
            }
            onClick={() => setAction("link-incident")}
          >
            Link incident…
          </Button>
          <Button
            disabled={!canWrite || busy}
            title={
              !canWrite
                ? "Requires the itsm.problem:write permission."
                : "Link the fix change — this also sets the problem's fix change, which Fix in Progress requires."
            }
            onClick={() => setAction("link-change")}
          >
            Link change…
          </Button>
          <Button
            disabled={!canWrite || busy || !problem.rootCause}
            title={
              !canWrite
                ? "Requires the itsm.problem:write permission."
                : !problem.rootCause
                  ? "Record the root cause first — the draft is built from it and the workaround."
                  : "Create a knowledge draft from this problem (title 'Known error: …', category known-error, linked back here)."
            }
            onClick={() => {
              void (async () => {
                const res = await step4Problems.createKnowledgeDraft({
                  number: problem.number,
                  version: problem.version,
                });
                if (!res.ok) {
                  notify("error", safeProblemError(res.error));
                  return;
                }
                notify("success", `Knowledge draft ${res.data.number} created.`);
                navigate(`/app/knowledge/${res.data.number}`);
              })();
            }}
          >
            Create knowledge draft…
          </Button>
          <Button
            variant="primary"
            disabled={!canCreateChange || busy}
            title={
              !canCreateChange
                ? "Requires the itsm.change:write permission."
                : "Open the change form pre-filled from this problem. The fix is a change — it still needs its own approval."
            }
            onClick={() => {
              setPendingChangePrefill({
                origin: "problem",
                problemNumber: problem.number,
                problemId: problem.id,
                title: `Fix: ${problem.title}`,
                description: problem.description,
                configurationItemIds: problem.configurationItemIds,
              });
              navigate("/app/changes");
            }}
          >
            Create fix change…
          </Button>
          <Button
            variant="danger"
            disabled={!canDelete || busy}
            title={!canDelete ? "Requires the itsm.record:delete permission (Admin only)." : undefined}
            onClick={() => setConfirmDelete(true)}
          >
            Delete…
          </Button>
        </div>
        <p className="form-note" style={{ marginBottom: 0 }}>
          Only the legal next states from {problemStateLabel(state)} are
          offered as actions
          {nextStates.length > 0
            ? `: ${nextStates.map((s) => problemStateLabel(s)).join(", ")}.`
            : "."}{" "}
          A problem is never &ldquo;fixed&rdquo; by an unrecorded action —
          the fix is a change, linked from the problem.
        </p>
      </Card>

      <div style={{ marginTop: 20 }}>
        <Tabs
          ariaLabel="Problem sections"
          active={tab}
          onChange={setTab}
          tabs={[
            { id: "overview", label: "Overview" },
            { id: "root-cause", label: "Root cause & known error" },
            { id: "actions", label: `Action items & evidence (${actionItems.length + evidence.length})` },
            { id: "links", label: `Linked records (${problem.linkedIncidents.length + (problem.fixChangeId ? 1 : 0) + problem.configurationItemIds.length})` },
            { id: "timeline", label: `Timeline (${activities.length})` },
          ]}
        />
      </div>

      {tab === "overview" ? (
        <div className="card-grid" style={{ marginTop: 20 }}>
          <Card title="Details">
            <dl className="kv-list">
              <div><dt>Number</dt><dd className="mono">{problem.number}</dd></div>
              <div><dt>Title</dt><dd>{problem.title}</dd></div>
              <div><dt>Description</dt><dd>{problem.description || "—"}</dd></div>
              <div><dt>State</dt><dd><Badge tone={stateTone(state)}>{problemStateLabel(state)}</Badge></dd></div>
              <div><dt>Known error</dt><dd>{problem.knownError ? "Yes" : "No"}</dd></div>
              <div><dt>Reopen count</dt><dd>{problem.reopenCount}</dd></div>
            </dl>
          </Card>
          <Card title="People & timing">
            <dl className="kv-list">
              <div><dt>Owner</dt><dd>{problem.ownerId ?? "Unassigned"}</dd></div>
              <div><dt>Assignment group</dt><dd>{problem.assignmentGroup ?? "—"}</dd></div>
              <div><dt>Investigation team</dt><dd>{problem.investigationTeam.length > 0 ? problem.investigationTeam.join(", ") : "—"}</dd></div>
              <div><dt>Review cadence</dt><dd>Every {problem.reviewCadenceDays} days while open — a review cadence, not an incident-style SLA (domain model §2.3).</dd></div>
              <div><dt>Next review</dt><dd>{problem.nextReviewAt ? formatDateTime(problem.nextReviewAt) : "—"}</dd></div>
              <div><dt>Created</dt><dd>{formatDateTime(problem.createdAt)} by {problem.createdBy}</dd></div>
              <div><dt>Updated</dt><dd>{formatDateTime(problem.updatedAt)} by {problem.updatedBy}</dd></div>
              <div><dt>Resolved</dt><dd>{problem.resolvedAt ? formatDateTime(problem.resolvedAt) : "—"}</dd></div>
              <div><dt>Closed</dt><dd>{problem.closedAt ? formatDateTime(problem.closedAt) : "—"}</dd></div>
              {problem.cancelledReason ? (<div><dt>Cancellation reason</dt><dd>{problem.cancelledReason}</dd></div>) : null}
            </dl>
          </Card>
          <Card title="Impact assessment">
            <p>{problem.impactAssessment ?? "No impact assessment recorded."}</p>
            <p><strong>Affected services:</strong> {problem.affectedServices.length > 0 ? problem.affectedServices.join(", ") : "None recorded."}</p>
            {problem.trendNotes ? (
              <>
                <h3>Trend notes</h3>
                <p>{problem.trendNotes}</p>
              </>
            ) : null}
          </Card>
        </div>
      ) : null}

      {tab === "root-cause" ? (
        <div className="card-grid" style={{ marginTop: 20 }}>
          <Card title="Root cause">
            <dl className="kv-list">
              <div><dt>Root cause</dt><dd>{problem.rootCause ?? "Not recorded yet — required before Root Cause Identified."}</dd></div>
              <div><dt>Cause category</dt><dd>{problemCauseLabel(problem.causeCategory)}</dd></div>
              <div><dt>Verification</dt><dd>{problem.verificationState}</dd></div>
            </dl>
          </Card>
          <Card title="Known error">
            {problem.knownError ? (
              <dl className="kv-list">
                <div><dt>Status</dt><dd><Badge tone="danger">Known error</Badge></dd></div>
                <div><dt>Workaround</dt><dd>{problem.workaround ?? "No workaround recorded — a known error must carry one."}</dd></div>
                <div>
                  <dt>Fix change</dt>
                  <dd>
                    {problem.fixChangeId ? (
                      <button type="button" className="link-button mono" onClick={() => navigate(`/app/changes/${changeNumbers[problem.fixChangeId!] ?? problem.fixChangeId}`)}>
                        {changeNumbers[problem.fixChangeId] ?? problem.fixChangeId}
                      </button>
                    ) : (
                      "No fix change linked yet."
                    )}
                  </dd>
                </div>
              </dl>
            ) : (
              <p className="form-note">
                Not a known error. A known error is declared when the cause
                is known but the fix is not yet applied — it must carry a
                workaround and a link to the fix change when one exists, so
                incidents can link to it at triage time.
              </p>
            )}
          </Card>
        </div>
      ) : null}

      {tab === "actions" ? (
        <div className="card-grid" style={{ marginTop: 20 }}>
          <Card
            title="Action items"
            actions={
              canWrite ? (
                <Button variant="secondary" onClick={() => setAction("add-action-item")}>
                  Add action item…
                </Button>
              ) : undefined
            }
          >
            {actionItems.length === 0 ? (
              <p className="form-note">No action items. Action items track the work that resolves the problem — each has an owner, a due date, and evidence when it is done.</p>
            ) : (
              <ul>
                {actionItems.map((item) => (
                  <li key={item.id}>
                    <strong>{item.title}</strong>{" "}
                    <Badge tone={item.state === "done" ? "ok" : item.state === "cancelled" ? "muted" : "info"}>
                      {item.state}
                    </Badge>
                    {item.ownerId ? <span className="form-note"> · owner {item.ownerId}</span> : null}
                    {item.dueDate ? <span className="form-note"> · due {formatDateTime(item.dueDate)}</span> : null}
                    {item.evidence ? <p>{item.evidence}</p> : null}
                    {canWrite && item.state !== "done" && item.state !== "cancelled" ? (
                      <div style={{ marginTop: 4 }}>
                        <Button
                          variant="secondary"
                          disabled={busy}
                          onClick={() => {
                            if (isDesignPreview) {
                              setActionItems((prev) =>
                                prev.map((a) => (a.id === item.id ? { ...a, state: "done" as const, updatedAt: new Date().toISOString() } : a)),
                              );
                              notify("success", "Preview only — no backend change was made");
                              return;
                            }
                            void runMutation("Action item marked done.", () =>
                              step4Problems.updateActionItem({
                                number: problem.number,
                                version: problem.version,
                                actionItemId: item.id,
                                state: "done",
                              }),
                            );
                          }}
                        >
                          Mark done
                        </Button>
                      </div>
                    ) : null}
                  </li>
                ))}
              </ul>
            )}
          </Card>
          <Card
            title="Evidence"
            actions={
              canWrite ? (
                <Button variant="secondary" onClick={() => setAction("add-evidence")}>
                  Add evidence…
                </Button>
              ) : undefined
            }
          >
            <p className="form-note">The linked incidents are the primary evidence. Anything else — a log excerpt, a capture, a vendor ticket — is recorded here.</p>
            {evidence.length === 0 ? (
              <p className="form-note">No additional evidence recorded.</p>
            ) : (
              <ul>
                {evidence.map((e) => (
                  <li key={e.id}>
                    <strong>{problemEvidenceKindLabel(e.kind)}</strong> — {e.reference}
                    {e.note ? <p>{e.note}</p> : null}
                    <span className="form-note"> by {e.createdBy}, {formatDateTime(e.createdAt)}</span>
                  </li>
                ))}
              </ul>
            )}
          </Card>
        </div>
      ) : null}

      {tab === "links" ? (
        <div className="card-grid" style={{ marginTop: 20 }}>
          <Card title="Linked incidents (evidence)">
            {problem.linkedIncidents.length === 0 ? (
              <p className="form-note">No incidents linked. The linked incidents are the evidence for this problem.</p>
            ) : (
              <ul>
                {problem.linkedIncidents.map((inc) => (
                  <li key={inc.id}>
                    <button type="button" className="link-button mono" onClick={() => navigate(`/app/incidents/${inc.number}`)}>
                      {inc.number}
                    </button>{" "}
                    {inc.title} — <Badge tone={inc.lifecycleState === "resolved" || inc.lifecycleState === "closed" ? "ok" : "info"}>{inc.lifecycleState}</Badge>
                  </li>
                ))}
              </ul>
            )}
          </Card>
          <Card title="Linked changes (fix)">
            {!problem.fixChangeId ? (
              <p className="form-note">No fix change linked. The fix is a change — link it here when one exists; Fix in Progress requires it.</p>
            ) : (
              <ul>
                <li key={problem.fixChangeId}>
                  <button type="button" className="link-button mono" onClick={() => navigate(`/app/changes/${changeNumbers[problem.fixChangeId!] ?? problem.fixChangeId}`)}>
                    {changeNumbers[problem.fixChangeId] ?? problem.fixChangeId}
                  </button>{" "}
                  (fix change)
                </li>
              </ul>
            )}
          </Card>
          <ProblemsSecondary title="Configuration items">
            {problem.configurationItemIds.length === 0 ? (
              <p className="form-note">No CIs linked to this problem.</p>
            ) : (
              <ul>
                {problem.configurationItemIds.map((id) => (
                  <li key={id}>
                    <button type="button" className="link-button mono" onClick={() => navigate(`/app/cmdb/${id}`)}>
                      {id}
                    </button>
                  </li>
                ))}
              </ul>
            )}
          </ProblemsSecondary>
        </div>
      ) : null}

      {tab === "timeline" ? (
        <div style={{ marginTop: 20 }}>
          <Card title="Activity timeline">
            {activities.length === 0 ? (
              <p className="form-note">
                No timeline entries loaded. {isDesignPreview ? "Preview problems carry no activity history." : "Timeline entries appear here once the engine records activity for this problem."}
              </p>
            ) : (
              <ul>
                {activities.map((a) => (
                  <li key={a.id}>
                    <strong>{problemActivityKindLabel(a.kind)}</strong> — {a.actor},{" "}
                    {formatDateTime(a.createdAt)}
                    {a.body ? <p>{a.body}</p> : null}
                  </li>
                ))}
              </ul>
            )}
          </Card>
        </div>
      ) : null}

      {action?.startsWith("transition:") ? (
        <Dialog
          title={`Move to ${problemStateLabel(action.slice("transition:".length) as ProblemLifecycleState)}`}
          onClose={() => setAction(null)}
        >
          <ReasonForm
            label="Reason"
            submitLabel={`Move to ${problemStateLabel(action.slice("transition:".length) as ProblemLifecycleState)}`}
            onClose={() => setAction(null)}
            onSubmit={(reason) => void doLifecycle(action.slice("transition:".length) as ProblemLifecycleState, reason)}
          />
        </Dialog>
      ) : null}

      {action === "root-cause" ? (
        <Dialog title="Record root cause" onClose={() => setAction(null)} size="large">
          <RootCauseForm
            problem={problem}
            onClose={() => setAction(null)}
            onSubmit={async (rootCause, causeCategory, unknownExplanation) => {
              /* recordRootCause moves the state to Root Cause
               *  Identified itself; update() rejects rootCause. */
              await runMutation("Root cause recorded.", () =>
                step4Problems.recordRootCause({
                  number: problem.number,
                  version: problem.version,
                  rootCause,
                  causeCategory,
                  unknownExplanation: unknownExplanation || undefined,
                }),
              );
            }}
          />
        </Dialog>
      ) : null}

      {action === "resolve" ? (
        <Dialog title="Resolve problem" onClose={() => setAction(null)} size="large">
          <ResolveForm
            onClose={() => setAction(null)}
            onSubmit={async (resolutionCode, resolutionNotes, verifiedBy) => {
              await runMutation("Problem resolved.", () =>
                step4Problems.resolve({
                  number: problem.number,
                  version: problem.version,
                  resolutionCode,
                  resolutionNotes,
                  verifiedBy,
                }),
              );
            }}
          />
        </Dialog>
      ) : null}

      {action === "mark-known-error" ? (
        <Dialog title="Mark as known error" onClose={() => setAction(null)}>
          <MarkKnownErrorForm
            onClose={() => setAction(null)}
            onSubmit={async (workaround, fixChangeNumber) => {
              await runMutation("Problem marked as a known error.", () =>
                step4Problems.markKnownError({
                  number: problem.number,
                  version: problem.version,
                  workaround,
                  fixChangeId: fixChangeNumber || undefined,
                }),
              );
            }}
          />
        </Dialog>
      ) : null}

      {action === "add-workaround" ? (
        <Dialog title="Add workaround" onClose={() => setAction(null)}>
          <ReasonForm
            label="Workaround"
            submitLabel="Add workaround"
            onClose={() => setAction(null)}
            onSubmit={async (workaround) => {
              await runMutation("Workaround added.", () =>
                step4Problems.addWorkaround({
                  number: problem.number,
                  version: problem.version,
                  workaround,
                }),
              );
            }}
          />
        </Dialog>
      ) : null}

      {action === "link-incident" ? (
        <Dialog title="Link incident" onClose={() => setAction(null)}>
          <LinkForm
            label="Incident number"
            hint="e.g. INC-000001. Linking also sets the incident's linked problem."
            onClose={() => setAction(null)}
            onSubmit={async (incidentNumber) => {
              await runMutation("Incident linked.", () =>
                step4Problems.linkIncident({
                  number: problem.number,
                  version: problem.version,
                  incidentId: incidentNumber,
                }),
              );
            }}
          />
        </Dialog>
      ) : null}

      {action === "link-change" ? (
        <Dialog title="Link change" onClose={() => setAction(null)}>
          <LinkForm
            label="Change number"
            hint="e.g. CHG-000001. Linking a change also sets it as the problem's fix change."
            onClose={() => setAction(null)}
            onSubmit={async (changeNumber) => {
              await runMutation("Change linked.", () =>
                step4Problems.linkChange({
                  number: problem.number,
                  version: problem.version,
                  changeId: changeNumber,
                }),
              );
            }}
          />
        </Dialog>
      ) : null}

      {action === "comment" ? (
        <Dialog title="Add comment" onClose={() => setAction(null)}>
          <ReasonForm
            label="Comment"
            submitLabel="Add comment"
            onClose={() => setAction(null)}
            onSubmit={async (body) => {
              /* addComment needs the current version and returns the
               *  full problem; there is no work-note method for
               *  problems — visibility is internal or
               *  requester-visible only. */
              await runMutation("Comment added.", () =>
                step4Problems.addComment({
                  number: problem.number,
                  version: problem.version,
                  body,
                  visibility: "internal",
                }),
              );
            }}
          />
        </Dialog>
      ) : null}

      {action === "add-action-item" ? (
        <Dialog title="Add action item" onClose={() => setAction(null)}>
          <ActionItemForm
            onClose={() => setAction(null)}
            onSubmit={async (title, ownerId, dueDate) => {
              if (isDesignPreview) {
                setActionItems((prev) => [
                  ...prev,
                  {
                    id: `preview-prb-action-${prev.length + 1}`,
                    title,
                    ownerId: ownerId || null,
                    state: "pending",
                    dueDate: dueDate || null,
                    evidence: null,
                    createdBy: "preview-admin",
                    createdAt: new Date().toISOString(),
                    updatedAt: new Date().toISOString(),
                  },
                ]);
                notify("success", "Preview only — no backend change was made");
                setAction(null);
                return;
              }
              await runMutation("Action item added.", () =>
                step4Problems.addActionItem({
                  number: problem.number,
                  version: problem.version,
                  title,
                  ownerId: ownerId || undefined,
                  dueDate: dueDate || undefined,
                }),
              );
            }}
          />
        </Dialog>
      ) : null}

      {action === "add-evidence" ? (
        <Dialog title="Add evidence" onClose={() => setAction(null)}>
          <EvidenceForm
            onClose={() => setAction(null)}
            onSubmit={async (kind, reference, note) => {
              if (isDesignPreview) {
                setEvidence((prev) => [
                  ...prev,
                  {
                    id: `preview-prb-ev-${prev.length + 1}`,
                    kind,
                    reference,
                    note: note || null,
                    createdBy: "preview-admin",
                    createdAt: new Date().toISOString(),
                  },
                ]);
                notify("success", "Preview only — no backend change was made");
                setAction(null);
                return;
              }
              await runMutation("Evidence added.", () =>
                step4Problems.addEvidence({
                  number: problem.number,
                  version: problem.version,
                  kind,
                  reference,
                  note: note || undefined,
                }),
              );
            }}
          />
        </Dialog>
      ) : null}

      {confirmDelete ? (
        <Dialog title={`Delete problem ${problem.number}?`} onClose={() => setConfirmDelete(false)}>
          <DeleteProblemForm
            problem={problem}
            onClose={() => setConfirmDelete(false)}
            onSubmit={(reason) => {
              setConfirmDelete(false);
              void runMutation(`Problem ${problem.number} deleted.`, () =>
                step4Problems.delete({ number: problem.number, reason }),
              ).then((okResult) => {
                if (okResult) navigate("/app/problems");
              });
            }}
          />
        </Dialog>
      ) : null}
    </ProblemsWorkspace>
  );
}
