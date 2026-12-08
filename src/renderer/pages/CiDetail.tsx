import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Badge,
  Button,
  Card,
  PageHeader,
  Select,
  Textarea,
  TextField,
  ValidationSummary,
} from "../components/primitives";
import {
  ConfirmDialog,
  Dialog,
  ErrorState,
  LoadingState,
  Skeleton,
} from "../components/feedback";
import { hasPermission, isDesignPreview } from "../lib/api";
import { useToast } from "../lib/toast";
import { setPendingVerifyContext } from "../lib/step17";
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
  CI_ALLOWED_NEXT,
  CI_RELATIONSHIP_TYPES,
  CI_STATUSES,
  ciConfidenceLabel,
  ciCriticalityLabel,
  ciLifecycleLabel,
  ciRelationshipLabel,
  ciStatusLabel,
  formatDateTime,
  PERM_CMDB_READ,
  PERM_CMDB_WRITE,
  PERM_RECORD_DELETE,
  PREVIEW_CIS,
  PREVIEW_CI_RELATIONSHIPS,
  relationshipDirectionLabel,
  type CiDuplicateCandidate,
  type CiLifecycleState,
  type CiRelationship,
  type CiRelationshipType,
  type ConfigurationItem,
} from "../lib/itsmStep4";
import { step4Cmdb } from "../lib/step4Api";
import {
  CmdbSecondary,
  CmdbStaleBanner,
  CmdbWorkspace,
  safeCmdbError,
  useCmdbLoad,
} from "./CmdbWorkspace";

function lifecycleTone(s: CiLifecycleState): "info" | "warning" | "ok" | "muted" | "danger" {
  switch (s) {
    case "proposed":
      return "info";
    case "active":
      return "ok";
    case "maintenance":
      return "warning";
    case "decommissioned":
    case "superseded":
    case "cancelled":
      return "muted";
    default:
      return "warning";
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
    fields: { reason: { label, id: "ci-reason-simple" } },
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

function TransitionForm({
  to,
  ci,
  onClose,
  onSubmit,
}: {
  to: CiLifecycleState;
  ci: ConfigurationItem;
  onClose: () => void;
  onSubmit: (reason: string, extra: { ownerId?: string; status?: string }) => void;
}) {
  /* Engine rules (transition_ci): activating requires a stored owner;
   *  returning from maintenance requires a re-confirmed status. Both
   *  are collected here, before the transition is attempted, so the
   *  engine never refuses a half-filled dialog. */
  const needsOwner = to === "active" && !ci.ownerId && !ci.ownerGroup;
  const needsStatus = to === "active" && ci.lifecycleState === "maintenance";
  const form = useForm<{ reason: string; ownerId: string; status: string }>({
    initialValues: { reason: "", ownerId: "", status: "operational" },
    fields: {
      reason: { label: "Reason", id: "ci-reason" },
      ownerId: { label: "Owner (username)", id: "ci-owner" },
      status: { label: "Re-confirmed status", id: "ci-status" },
    },
    validators: {
      reason: required("A reason is required."),
      ownerId: needsOwner ? required("Activation requires an owner — enter a username.") : undefined,
      status: undefined,
    },
    onSubmit: (v) =>
      onSubmit(v.reason, {
        ownerId: needsOwner ? v.ownerId.trim() : undefined,
        status: needsStatus ? v.status : undefined,
      }),
  });
  const unsaved = useUnsavedChanges(form.dirty);
  const label = `Move to ${ciLifecycleLabel(to)}`;
  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        {needsOwner ? (
          <p className="form-note" role="note">
            This CI has no owner yet. Activation requires an owner (username
            or owner group) — the owner is saved on the CI first, then the
            transition runs.
          </p>
        ) : null}
        {needsOwner ? (
          <TextField
            label="Owner (username)"
            required
            hint="The username of the person who owns this CI."
            placeholder="deepak"
            {...form.fieldProps("ownerId")}
          />
        ) : null}
        {needsStatus ? (
          <>
            <p className="form-note" role="note">
              Returning from maintenance requires a re-confirmed observed
              status — the engine will not assume the CI is healthy again.
            </p>
            <Select
              label="Re-confirmed status"
              required
              options={CI_STATUSES.filter((st) => st !== "unknown" && st !== "decommissioned").map((st) => ({
                value: st,
                label: ciStatusLabel(st),
              }))}
              {...form.fieldProps("status")}
            />
          </>
        ) : null}
        <Textarea label="Reason" required rows={3} {...form.fieldProps("reason")} />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={() => unsaved.requestLeave(onClose)}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            {label}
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

function DeleteCiForm({
  ci,
  onClose,
  onSubmit,
}: {
  ci: ConfigurationItem;
  onClose: () => void;
  onSubmit: (reason: string) => void;
}) {
  const form = useForm<{ reason: string; typed: string }>({
    initialValues: { reason: "", typed: "" },
    fields: {
      reason: { label: "Reason for deletion", id: "ci-delete-reason" },
      typed: { label: `Type “${ci.number}” to confirm`, id: "ci-delete-typed" },
    },
    validators: {
      reason: required("A reason is required."),
      typed: (v) =>
        v.trim() === ci.number ? undefined : `Type ${ci.number} exactly to confirm deletion.`,
    },
    onSubmit: (v) => onSubmit(v.reason),
  });
  const unsaved = useUnsavedChanges(form.dirty);
  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <p className="form-note" role="note">
          This soft-deletes the CI record (it is excluded from lists and
          topology queries). The number is never reused. Relationships are
          marked with the CI&apos;s deleted state, not deleted. Deletion is
          refused while a depends-on relationship with dependents exists,
          unless the impact is confirmed.
        </p>
        <Textarea label="Reason for deletion" required rows={3} {...form.fieldProps("reason")} />
        <TextField
          label={`Type “${ci.number}” to confirm`}
          required
          placeholder={ci.number}
          {...form.fieldProps("typed")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={() => unsaved.requestLeave(onClose)}>
            Cancel
          </Button>
          <Button variant="danger" type="submit" loading={form.isSubmitting}>
            Delete CI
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

function AddRelationshipForm({
  onClose,
  onSubmit,
}: {
  onClose: () => void;
  onSubmit: (type: CiRelationshipType, targetNumber: string) => void;
}) {
  const form = useForm<{ type: string; targetNumber: string }>({
    initialValues: { type: "depends-on", targetNumber: "" },
    fields: {
      type: { label: "Relationship type", id: "rel-type" },
      targetNumber: { label: "Target CI number", id: "rel-target" },
    },
    validators: {
      type: required("A relationship type is required."),
      targetNumber: combineValidators(
        required("A target CI number is required."),
        maxLength(50, "CI number must be at most 50 characters."),
      ),
    },
    onSubmit: (v) => onSubmit(v.type as CiRelationshipType, v.targetNumber),
  });
  const unsaved = useUnsavedChanges(form.dirty);
  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <p className="form-note" role="note">
          Relationships are first-class records, not attributes.{" "}
          <strong>depends-on</strong>, <strong>hosted-on</strong> and{" "}
          <strong>member-of</strong> are directional;{" "}
          <strong>connected-to</strong> is symmetric (stored once, readable
          from either end). Cycles in depends-on / hosted-on are refused by
          the engine, and typed endpoints are enforced.
        </p>
        <Select
          label="Relationship type"
          required
          options={CI_RELATIONSHIP_TYPES.map((t) => ({
            value: t,
            label: `${ciRelationshipLabel(t)} — ${t === "depends-on" ? "this CI depends on the target" : t === "hosted-on" ? "this CI runs on the target" : t === "connected-to" ? "symmetric connection" : "this CI is a member of the target"}`,
          }))}
          {...form.fieldProps("type")}
        />
        <TextField
          label="Target CI number"
          required
          hint="The other CI, e.g. CI-000002."
          placeholder="CI-000002"
          {...form.fieldProps("targetNumber")}
        />
        <p className="form-note" role="note">
          The engine stores no attributes on a relationship — only its
          type, endpoints, and who created it.
        </p>
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={() => unsaved.requestLeave(onClose)}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Add relationship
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

/** A node from the engine's topology / blast-radius results,
 *  normalised for the list rendering below. */
interface TraversalNode {
  id: string;
  number?: string | null;
  name?: string | null;
  ciClass?: string | null;
  depth?: number | null;
}

export function CiDetailPage({ number }: { number: string }) {
  const { notify } = useToast();
  const [ci, setCi] = useState<ConfigurationItem | null>(null);
  const [relationships, setRelationships] = useState<CiRelationship[]>([]);
  const [duplicates, setDuplicates] = useState<CiDuplicateCandidate[]>([]);
  const [duplicatesLoaded, setDuplicatesLoaded] = useState(false);
  const [mergeTarget, setMergeTarget] = useState<CiDuplicateCandidate | null>(null);
  const [traversal, setTraversal] = useState<TraversalNode[] | null>(null);
  const [traversalLabel, setTraversalLabel] = useState<string | null>(null);
  const [traversalError, setTraversalError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [action, setAction] = useState<string | null>(null);
  const [relToRemove, setRelToRemove] = useState<CiRelationship | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [busy, setBusy] = useState(false);
  const [unavailable, setUnavailable] = useState<string[]>([]);
  const loadGuard = useCmdbLoad();

  const canRead = isDesignPreview || hasPermission(PERM_CMDB_READ);
  const canWrite = isDesignPreview || hasPermission(PERM_CMDB_WRITE);
  const canDelete = isDesignPreview || hasPermission(PERM_RECORD_DELETE);

  const load = useCallback(async () => {
    const ticket = loadGuard.begin();
    setLoading(true);
    const res = await step4Cmdb.get(number);
    if (!res.ok) {
      // Failed refresh keeps the last-good CI labelled stale;
      // first-load failure is unavailable, never empty.
      if (!loadGuard.fail(ticket)) setError(res.error);
      setLoading(false);
      return;
    }
    if (!loadGuard.succeed(ticket)) return;
    setError(null);
    setCi(res.data);
    const missing: string[] = [];
    const relRes = await step4Cmdb.listRelationships({ ciId: res.data.id });
    if (relRes.ok) setRelationships(relRes.data);
    else missing.push("relationships");
    const dupRes = await step4Cmdb.findDuplicates({ ciId: res.data.id });
    if (dupRes.ok) {
      setDuplicates(dupRes.data.candidates);
      setDuplicatesLoaded(true);
    } else missing.push("duplicate candidates");
    setUnavailable(missing);
    setLoading(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [number]);

  useEffect(() => {
    void load();
  }, [load]);

  const runMutation = async (
    label: string,
    call: () => Promise<{ ok: boolean; error?: ApiError }>,
  ): Promise<boolean> => {
    if (isDesignPreview) {
      notify("success", "Preview only — no backend change was made");
      setAction(null);
      setRelToRemove(null);
      return true;
    }
    setBusy(true);
    const res = await call();
    setBusy(false);
    if (!res.ok) {
      if (res.error?.code === "CONFLICT") {
        notify(
          "error",
          "This CI was modified since it was loaded. Reloading with the latest version — please retry.",
        );
        await load();
      } else {
        notify("error", safeCmdbError(res.error));
      }
      return false;
    }
    notify("success", label);
    setAction(null);
    setRelToRemove(null);
    await load();
    return true;
  };

  const doTransition = async (
    to: CiLifecycleState,
    reason?: string,
    extra?: Record<string, unknown>,
    versionOverride?: number,
  ) => {
    if (!ci) return;
    await runMutation(`CI moved to ${ciLifecycleLabel(to)}.`, () =>
      step4Cmdb.transition({
        number: ci.number,
        version: versionOverride ?? ci.version,
        toState: to,
        reason,
        ...extra,
      }),
    );
  };

  const runTraversal = async (direction: "depends-on" | "depended-on-by") => {
    if (!ci) return;
    setTraversal(null);
    setTraversalLabel(null);
    setTraversalError(null);
    if (isDesignPreview) {
      // Preview traversal: derive from the preview relationship rows
      // (real data in preview, not invented — the same rows the
      // relationships list shows).
      const rels = PREVIEW_CI_RELATIONSHIPS.filter(
        (r) => r.type === "depends-on" && (direction === "depends-on" ? r.fromCiId === ci.id : r.toCiId === ci.id),
      );
      const nodes: TraversalNode[] = rels.map((r) => {
        const other = PREVIEW_CIS.find(
          (c) => c.id === (direction === "depends-on" ? r.toCiId : r.fromCiId),
        );
        return {
          id: other?.id ?? "",
          number: other?.number ?? null,
          name: other?.name ?? null,
          ciClass: other?.ciClass ?? null,
          depth: 1,
        };
      });
      setTraversal(nodes);
      setTraversalLabel(
        direction === "depends-on"
          ? "What this CI depends on (transitive depends-on, depth ≤ 10)"
          : "What depends on this CI — blast radius (transitive depends-on, depth ≤ 10)",
      );
      return;
    }
    if (direction === "depends-on") {
      const res = await step4Cmdb.topology({
        ciId: ci.id,
        direction: "upstream",
        depth: 10,
        types: ["depends-on"],
      });
      if (!res.ok) {
        setTraversalError(safeCmdbError(res.error));
        return;
      }
      setTraversal(
        res.data.nodes
          .filter((n) => n.id !== ci.id)
          .map((n) => ({
            id: n.id,
            number: n.number,
            name: n.name,
            ciClass: n.ciClass,
            depth: null,
          })),
      );
      setTraversalLabel("What this CI depends on (transitive depends-on, depth ≤ 10)");
      return;
    }
    const res = await step4Cmdb.blastRadius({ ciId: ci.id, depth: 10 });
    if (!res.ok) {
      setTraversalError(safeCmdbError(res.error));
      return;
    }
    setTraversal(
      res.data.affected.map((n) => ({
        id: n.id,
        number: n.number,
        name: n.name,
        ciClass: n.ciClass,
        depth: null,
      })),
    );
    setTraversalLabel(
      "What depends on this CI — blast radius (transitive depends-on/hosted-on downstream only, depth ≤ 10)",
    );
  };

  const nextStates = useMemo(
    () => (ci ? CI_ALLOWED_NEXT[ci.lifecycleState] : []),
    [ci],
  );
  const isTerminal =
    ci?.lifecycleState === "decommissioned" ||
    ci?.lifecycleState === "superseded" ||
    ci?.lifecycleState === "cancelled";

  const groupedRelationships = useMemo(() => {
    if (!ci) return [] as Array<{ label: string; rels: CiRelationship[] }>;
    const groups = new Map<string, CiRelationship[]>();
    for (const rel of relationships) {
      const label = relationshipDirectionLabel(rel, ci.id);
      const list = groups.get(label) ?? [];
      list.push(rel);
      groups.set(label, list);
    }
    return [...groups.entries()].map(([label, rels]) => ({ label, rels }));
  }, [relationships, ci]);

  if (!canRead && !isDesignPreview) {
    return (
      <CmdbWorkspace view="detail">
        <PageHeader drawingNo={number} title={`CI ${number}`} description="CI detail." />
        <ErrorState
          title="You don't have permission to view the CMDB"
          description="Your account does not have the itsm.cmdb:read permission."
          details="Missing permission: itsm.cmdb:read"
        />
      </CmdbWorkspace>
    );
  }

  if (!ci) {
    return (
      <CmdbWorkspace view="detail">
        <PageHeader drawingNo={number} title={`CI ${number}`} description="Loading CI detail…" />
        {loading ? (
          <>
            <LoadingState label="Loading CI…" />
            <Skeleton lines={6} label="Loading CI" />
          </>
        ) : (
          <ErrorState
            title={
              error?.code === "PERMISSION_DENIED"
                ? "You don't have permission to view the CMDB"
                : "Could not load CI"
            }
            description={error ? safeCmdbError(error) : "The CI could not be loaded."}
            onRetry={() => void load()}
          />
        )}
      </CmdbWorkspace>
    );
  }

  const state = ci.lifecycleState;

  return (
    <CmdbWorkspace view="detail">
      <header className="detail-header">
        <div className="detail-header-main">
          <button type="button" className="detail-back" onClick={() => navigate("/app/cmdb")}>
            Back to CMDB
          </button>
          <p className="detail-eyebrow">{number}</p>
          <div className="detail-title-row">
            <h1 className="detail-title">{`CI ${number}`}</h1>
            <span className="detail-state">
              <Badge tone={lifecycleTone(state)}>{ciLifecycleLabel(state)}</Badge>
            </span>
          </div>
          {(ci.displayName ?? ci.name) ? (
            <p className="detail-description">{ci.displayName ?? ci.name}</p>
          ) : null}
        </div>
        <div className="detail-meta">
          <span className="mono">{ci.ciClass}</span>
          <div className="detail-actions">
            <Button onClick={() => { setPendingVerifyContext({ mode: "device-health", ciId: ci.id }); navigate("/app/checks"); }}>
              Verify device (device-health)
            </Button>
          </div>
        </div>
      </header>
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      <CmdbStaleBanner staleSince={loadGuard.staleSince} />
      {unavailable.length > 0 ? (
        <p className="form-note" role="alert">
          Unavailable from the engine: {unavailable.join(", ")}. Those
          sections are not empty — they could not be loaded.
        </p>
      ) : null}

      <Card title="Lifecycle actions">
        {!canWrite ? (
          <p className="form-note">
            You have read-only access to this CI (missing permission:
            itsm.cmdb:write). Actions below are disabled.
          </p>
        ) : null}
        {isTerminal ? (
          <p className="form-note">
            This CI is {ciLifecycleLabel(state)} (terminal). A decommissioned
            CI is retained for history, not deleted.
          </p>
        ) : null}
        <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
          {nextStates.map((to) => (
            <Button
              key={to}
              variant={to === "decommissioned" || to === "cancelled" ? "danger" : "secondary"}
              disabled={!canWrite || busy}
              title={
                !canWrite
                  ? "Requires the itsm.cmdb:write permission."
                  : to === "decommissioned"
                    ? "Decommissioning is refused while open incidents/problems/changes reference this CI, unless the impact is confirmed (dependents named)."
                    : to === "active" && state === "proposed"
                      ? "Activation requires an owner, complete class-required attributes, and a recorded unique identity where the class declares one."
                      : undefined
              }
              onClick={() => setAction(`transition:${to}`)}
            >
              {`${ciLifecycleLabel(to)}…`}
            </Button>
          ))}
          <Button
            disabled={!canWrite || busy}
            title={!canWrite ? "Requires the itsm.cmdb:write permission." : undefined}
            onClick={() => setAction("add-relationship")}
          >
            Add relationship…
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
          Only the legal next states from {ciLifecycleLabel(state)} are
          offered as actions. Lifecycle (administrative state) and status
          (observed condition) are separate: a CI can be Active and Down —
          that is precisely what an incident means.
        </p>
      </Card>

      <div className="detail-grid" style={{ marginTop: 20 }}>
        <div className="detail-main">
        <Card className="detail-panel" title="Details">
          <dl className="kv-list">
            <div><dt>Number</dt><dd className="mono">{ci.number}</dd></div>
            <div><dt>Name</dt><dd className="mono">{ci.name}</dd></div>
            <div><dt>Class</dt><dd className="mono">{ci.ciClass} (class version {ci.ciClassVersion})</dd></div>
            <div><dt>Description</dt><dd>{ci.description ?? "—"}</dd></div>
            <div><dt>Lifecycle</dt><dd><Badge tone={lifecycleTone(state)}>{ciLifecycleLabel(state)}</Badge></dd></div>
            <div><dt>Status</dt><dd>{ciStatusLabel(ci.status)}</dd></div>
            <div><dt>Operational state</dt><dd>{ci.operationalState}</dd></div>
            <div><dt>Criticality</dt><dd>{ciCriticalityLabel(ci.criticality)}</dd></div>
            <div><dt>Site</dt><dd>{ci.site ?? "—"}</dd></div>
            <div><dt>Serial number</dt><dd className="mono">{ci.serialNumber ?? "—"}</dd></div>
            <div><dt>Asset tag</dt><dd className="mono">{ci.assetTag ?? "—"}</dd></div>
          </dl>
        </Card>
        <CmdbSecondary title="Ownership & provenance">
          <dl className="kv-list">
            <div><dt>Owner</dt><dd>{ci.ownerId ?? "Unassigned"}</dd></div>
            <div><dt>Owner group</dt><dd>{ci.ownerGroup ?? "—"}</dd></div>
            <div><dt>Confidence</dt><dd>{ciConfidenceLabel(ci.confidence)}</dd></div>
            <div><dt>Discovery source</dt><dd>{ci.discoverySource ?? "—"}</dd></div>
            <div><dt>Last verified</dt><dd>{ci.lastVerifiedAt ? formatDateTime(ci.lastVerifiedAt) : "Never verified"}</dd></div>
            <div><dt>Created</dt><dd>{formatDateTime(ci.createdAt)} by {ci.createdBy}</dd></div>
            <div><dt>Updated</dt><dd>{formatDateTime(ci.updatedAt)} by {ci.updatedBy}</dd></div>
            {ci.supersededById ? (
              <div>
                <dt>Superseded by</dt>
                <dd>
                  <button type="button" className="link-button mono" onClick={() => navigate(`/app/cmdb/${ci.supersededById}`)}>
                    {ci.supersededById}
                  </button>
                </dd>
              </div>
            ) : null}
          </dl>
        </CmdbSecondary>
        </div>
        <aside className="detail-aside">
        <CmdbSecondary title="Typed attributes">
          {Object.keys(ci.attributes).length === 0 ? (
            <p className="form-note">No attributes recorded for this CI.</p>
          ) : (
            <dl className="meta-list">
              {Object.entries(ci.attributes).map(([key, value]) => (
                <div key={key}>
                  <dt className="mono">{key}</dt>
                  <dd>{typeof value === "object" ? JSON.stringify(value) : String(value)}</dd>
                </div>
              ))}
            </dl>
          )}
          <p className="form-note">
            Attribute keys match the class&apos;s attribute schema for class
            version {ci.ciClassVersion}. A value the system does not know is
            absent — never inferred.
          </p>
        </CmdbSecondary>
        </aside>
      </div>

      <div style={{ marginTop: 20 }}>
        <Card title="Relationships (list-first — no graph)">
          {relationships.length === 0 ? (
            <p className="form-note">
              No relationships recorded. The visual relationship graph is
              deferred by design (D-04); these lists answer the same two
              questions: what does this depend on, and what breaks if this
              fails?
            </p>
          ) : (
            groupedRelationships.map((group) => (
              <div key={group.label} style={{ marginBottom: 12 }}>
                <h3>{group.label}</h3>
                <ul>
                  {group.rels.map((rel) => {
                    const otherId = rel.fromCiId === ci.id ? rel.toCiId : rel.fromCiId;
                    const otherName = rel.fromCiId === ci.id ? rel.toCiName : rel.fromCiName;
                    const otherNumber = rel.fromCiId === ci.id ? rel.toCiNumber : rel.fromCiNumber;
                    return (
                      <li key={rel.id}>
                        <button
                          type="button"
                          className="link-button mono"
                          onClick={() => navigate(`/app/cmdb/${otherNumber ?? otherId}`)}
                        >
                          {otherNumber ?? otherName ?? otherId}
                        </button>
                        {otherName && otherNumber ? ` (${otherName})` : ""}{" "}
                        <span className="mono">{rel.type}</span>{" "}
                        <span className="form-note">
                          by {rel.createdBy}, {formatDateTime(rel.createdAt)}
                        </span>{" "}
                        <Button
                          disabled={!canWrite || busy}
                          title={!canWrite ? "Requires the itsm.cmdb:write permission." : "Remove this relationship"}
                          onClick={() => setRelToRemove(rel)}
                        >
                          Remove
                        </Button>
                      </li>
                    );
                  })}
                </ul>
              </div>
            ))
          )}
          <div style={{ display: "flex", gap: 8, flexWrap: "wrap", marginTop: 12 }}>
            <Button
              disabled={busy}
              onClick={() => void runTraversal("depended-on-by")}
            >
              What depends on this CI?
            </Button>
            <Button
              disabled={busy}
              onClick={() => void runTraversal("depends-on")}
            >
              What does this CI depend on?
            </Button>
          </div>
          {traversalLabel ? (
            <div style={{ marginTop: 12 }}>
              <h3>{traversalLabel}</h3>
              {traversalError ? (
                <p className="field-error" role="alert">{traversalError}</p>
              ) : traversal === null ? (
                <p className="form-note">Traversing…</p>
              ) : traversal.length === 0 ? (
                <p className="form-note">Nothing found within depth 10.</p>
              ) : (
                <ul>
                  {traversal.map((n) => (
                    <li key={n.id}>
                      <button
                        type="button"
                        className="link-button mono"
                        onClick={() => navigate(`/app/cmdb/${n.number ?? n.id}`)}
                      >
                        {n.number ?? n.name ?? n.id}
                      </button>
                      {n.name && n.number ? ` (${n.name})` : ""}{" "}
                      {n.ciClass ? <span className="mono">{n.ciClass}</span> : null}
                      {n.depth != null ? <span className="form-note"> — depth {n.depth}</span> : null}
                    </li>
                  ))}
                </ul>
              )}
              <p className="form-note">
                Blast radius is a query with a stated depth (10) and a stated
                rule (transitive depends-on/hosted-on downstream only), never
                an unlabeled number.
              </p>
            </div>
          ) : null}
        </Card>
      </div>

      <div style={{ marginTop: 20 }}>
        <Card title="Duplicate candidates">
          {!duplicatesLoaded ? (
            <p className="form-note">
              Duplicate detection has not reported for this CI yet.
            </p>
          ) : duplicates.length === 0 ? (
            <p className="form-note">
              No duplicate candidates reported for this CI. Duplicate
              detection is a proposal to the operator, never an automatic
              merge — reconciliation never silently overwrites a local value.
            </p>
          ) : (
            <ul>
              {duplicates.map((d) => (
                <li key={d.ciId}>
                  <button type="button" className="link-button mono" onClick={() => navigate(`/app/cmdb/${d.number}`)}>
                    {d.number}
                  </button>{" "}
                  <span className="mono">{d.matchRule}</span>{" "}
                  <Button
                    disabled={!canWrite || busy}
                    title={!canWrite ? "Requires the itsm.cmdb:write permission." : "Merge the duplicate into this CI (this CI wins)"}
                    onClick={() => setMergeTarget(d)}
                  >
                    Merge into this CI…
                  </Button>
                </li>
              ))}
            </ul>
          )}
        </Card>
      </div>

      {action?.startsWith("transition:") ? (
        <Dialog
          title={`Move to ${ciLifecycleLabel(action.slice("transition:".length) as CiLifecycleState)}`}
          onClose={() => setAction(null)}
        >
          <TransitionForm
            to={action.slice("transition:".length) as CiLifecycleState}
            ci={ci}
            onClose={() => setAction(null)}
            onSubmit={async (reason, extra) => {
              const to = action.slice("transition:".length) as CiLifecycleState;
              if (to === "superseded") {
                setAction("supersede");
                return;
              }
              /* Owner first (activation requires a stored owner), then
               *  the transition with the fresh version + re-confirmed
               *  status where the engine demands one. */
              let version = ci.version;
              if (extra.ownerId) {
                const upd = await step4Cmdb.update({
                  number: ci.number,
                  version,
                  ownerId: extra.ownerId,
                });
                if (!upd.ok) {
                  notify("error", safeCmdbError(upd.error));
                  return;
                }
                version = upd.data.version;
                setCi(upd.data);
              }
              await doTransition(
                to,
                reason,
                extra.status ? { status: extra.status } : undefined,
                version,
              );
            }}
          />
        </Dialog>
      ) : null}

      {action === "supersede" ? (
        <Dialog title="Supersede this CI" onClose={() => setAction(null)}>
          <SupersedeForm
            onClose={() => setAction(null)}
            onSubmit={async (targetNumber, reason) => {
              await runMutation("CI superseded.", () =>
                step4Cmdb.transition({
                  number: ci.number,
                  version: ci.version,
                  toState: "superseded",
                  reason,
                  supersededById: targetNumber,
                }),
              );
            }}
          />
        </Dialog>
      ) : null}

      {mergeTarget ? (
        <Dialog
          title={`Merge ${mergeTarget.number} into ${ci.number}?`}
          onClose={() => setMergeTarget(null)}
        >
          <ReasonForm
            label="Reason for merging"
            submitLabel="Merge duplicate"
            onClose={() => setMergeTarget(null)}
            onSubmit={(reason) => {
              const loser = mergeTarget;
              setMergeTarget(null);
              void runMutation(`CI ${loser.number} merged into ${ci.number}.`, () =>
                step4Cmdb.merge({
                  winnerCiId: ci.id,
                  loserCiId: loser.ciId,
                  reason,
                }),
              );
            }}
          />
        </Dialog>
      ) : null}

      {action === "add-relationship" ? (
        <Dialog title="Add relationship" onClose={() => setAction(null)}>
          <AddRelationshipForm
            onClose={() => setAction(null)}
            onSubmit={async (type, targetNumber) => {
              await runMutation("Relationship added.", () =>
                step4Cmdb.addRelationship({
                  fromCiId: ci.id,
                  toCiId: targetNumber,
                  type,
                }),
              );
            }}
          />
        </Dialog>
      ) : null}

      <ConfirmDialog
        open={relToRemove !== null}
        title="Remove this relationship?"
        description={
          relToRemove
            ? `Remove the ${relToRemove.type} relationship between this CI and the other CI? The relationship history is kept in audit; the link itself is removed.`
            : ""
        }
        confirmLabel="Remove relationship"
        onConfirm={() => {
          if (!relToRemove) return;
          const rel = relToRemove;
          void runMutation("Relationship removed.", () =>
            step4Cmdb.removeRelationship({ id: rel.id }),
          );
        }}
        onCancel={() => setRelToRemove(null)}
      />

      {confirmDelete ? (
        <Dialog title={`Delete CI ${ci.number}?`} onClose={() => setConfirmDelete(false)}>
          <DeleteCiForm
            ci={ci}
            onClose={() => setConfirmDelete(false)}
            onSubmit={(reason) => {
              setConfirmDelete(false);
              void runMutation(`CI ${ci.number} deleted.`, () =>
                step4Cmdb.delete({ number: ci.number, reason }),
              ).then((okResult) => {
                if (okResult) navigate("/app/cmdb");
              });
            }}
          />
        </Dialog>
      ) : null}
    </CmdbWorkspace>
  );
}

function SupersedeForm({
  onClose,
  onSubmit,
}: {
  onClose: () => void;
  onSubmit: (targetNumber: string, reason: string) => void;
}) {
  const form = useForm<{ targetNumber: string; reason: string }>({
    initialValues: { targetNumber: "", reason: "" },
    fields: {
      targetNumber: { label: "Replacement CI number", id: "ci-supersede-target" },
      reason: { label: "Reason", id: "ci-supersede-reason" },
    },
    validators: {
      targetNumber: combineValidators(
        required("The replacement CI number is required."),
        maxLength(50, "CI number must be at most 50 characters."),
      ),
      reason: required("A reason is required."),
    },
    onSubmit: (v) => onSubmit(v.targetNumber, v.reason),
  });
  const unsaved = useUnsavedChanges(form.dirty);
  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        <p className="form-note" role="note">
          Superseding requires the replacement CI, which must itself be
          Active or Proposed. The old CI&apos;s relationships are offered
          for migration to the new CI (operator-confirmed, audited) — never
          auto-rewired silently.
        </p>
        <TextField
          label="Replacement CI number"
          required
          hint="The CI that replaces this one, e.g. CI-000004."
          placeholder="CI-000004"
          {...form.fieldProps("targetNumber")}
        />
        <Textarea
          label="Reason"
          required
          rows={3}
          {...form.fieldProps("reason")}
        />
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={() => unsaved.requestLeave(onClose)}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Supersede CI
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
