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
import type { ApiError, CmdbClass } from "../../shared/ipc";
import {
  CI_CLASS_CHILDREN,
  CI_CLASSES,
  CI_CREATE_STATUSES,
  CI_CRITICALITIES,
  CI_LIFECYCLE_STATES,
  CI_STATUSES,
  ciClassLabel,
  ciConfidenceLabel,
  ciCriticalityLabel,
  ciLifecycleLabel,
  ciStatusLabel,
  formatDateTime,
  PERM_CMDB_READ,
  PERM_CMDB_WRITE,
  PREVIEW_CIS,
  type CiClass,
  type CiCriticality,
  type CiLifecycleState,
  type CiStatus,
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

function statusTone(s: CiStatus): "ok" | "warning" | "danger" | "info" | "muted" {
  switch (s) {
    case "operational":
      return "ok";
    case "degraded":
      return "warning";
    case "down":
      return "danger";
    case "maintenance":
      return "info";
    case "decommissioned":
    case "unknown":
      return "muted";
    default:
      return "warning";
  }
}

function criticalityTone(c: CiCriticality): "danger" | "warning" | "info" | "muted" {
  switch (c) {
    case "critical":
      return "danger";
    case "high":
      return "warning";
    case "medium":
      return "info";
    case "low":
      return "muted";
    default:
      return "warning";
  }
}

type CreateFormValues = {
  ciClass: string;
  ciSubclass: string;
  name: string;
  displayName: string;
  description: string;
  site: string;
  status: string;
  criticality: string;
  ownerId: string;
  ownerGroup: string;
  serialNumber: string;
  assetTag: string;
  attributesText: string;
};

/** Parse `key: value` lines into an attributes object. Lines that
 *  do not contain a colon are ignored and reported back. */
function parseAttributes(text: string): { attributes: Record<string, unknown>; badLines: string[] } {
  const attributes: Record<string, unknown> = {};
  const badLines: string[] = [];
  for (const line of text.split("\n")) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    const colon = trimmed.indexOf(":");
    if (colon <= 0) {
      badLines.push(trimmed);
      continue;
    }
    const key = trimmed.slice(0, colon).trim();
    const raw = trimmed.slice(colon + 1).trim();
    const num = Number(raw);
    attributes[key] =
      raw === "true" ? true : raw === "false" ? false : raw !== "" && !Number.isNaN(num) ? num : raw;
  }
  return { attributes, badLines };
}

function CreateCiForm({
  classes,
  onClose,
  onSubmit,
}: {
  /** Class definitions from the engine (`listClasses` — attributes
   *  include inherited ones). Empty when the engine could not be
   *  reached; the engine still validates on submit. */
  classes: CmdbClass[];
  onClose: () => void;
  onSubmit: (values: CreateFormValues, attributes: Record<string, unknown>) => void;
}) {
  const [attrError, setAttrError] = useState<string | null>(null);
  const form = useForm<CreateFormValues>({
    initialValues: {
      ciClass: "device",
      ciSubclass: "switch",
      name: "",
      displayName: "",
      description: "",
      site: "",
      status: "unknown",
      criticality: "medium",
      ownerId: "",
      ownerGroup: "",
      serialNumber: "",
      assetTag: "",
      attributesText: "",
    },
    fields: {
      ciClass: { label: "Class", id: "ci-class" },
      ciSubclass: { label: "Subclass", id: "ci-subclass" },
      name: { label: "Name", id: "ci-name" },
      displayName: { label: "Display name", id: "ci-display-name" },
      description: { label: "Description", id: "ci-description" },
      site: { label: "Site", id: "ci-site" },
      status: { label: "Status", id: "ci-status" },
      criticality: { label: "Criticality", id: "ci-criticality" },
      ownerId: { label: "Owner", id: "ci-owner" },
      ownerGroup: { label: "Owner group", id: "ci-owner-group" },
      serialNumber: { label: "Serial number", id: "ci-serial" },
      assetTag: { label: "Asset tag", id: "ci-asset-tag" },
      attributesText: { label: "Attributes", id: "ci-attributes" },
    },
    validators: {
      name: combineValidators(
        required("A name is required."),
        maxLength(200, "Name must be at most 200 characters."),
      ),
      ciClass: required("A class is required."),
    },
    onSubmit: (values) => {
      const { attributes, badLines } = parseAttributes(values.attributesText);
      if (badLines.length > 0) {
        setAttrError(
          `These attribute lines have no “key: value” form and were not saved: ${badLines.join(", ")}.`,
        );
        return;
      }
      // The concrete class is always a child of the selected parent
      // (abstract classes — network, hardware, … — never take CIs).
      // A stale subclass from a previous parent falls back to the
      // first child of the current parent.
      const children = CI_CLASS_CHILDREN[values.ciClass as CiClass] ?? [];
      const concrete = children.includes(values.ciSubclass)
        ? values.ciSubclass
        : (children[0] ?? values.ciClass);
      // Validate attribute keys against the engine's class schema
      // (inherited attributes included) when it loaded; the engine
      // re-validates on submit either way.
      const def = classes.find((c) => c.className === concrete);
      if (def) {
        const known = new Set(def.attributes.map((a) => a.key));
        const unknownKeys = Object.keys(attributes).filter((k) => !known.has(k));
        if (unknownKeys.length > 0) {
          setAttrError(
            `Unknown attribute key(s) for class ${concrete}: ${unknownKeys.join(", ")}. ` +
              `Allowed: ${def.attributes.map((a) => a.key).join(", ") || "none"}.`,
          );
          return;
        }
        const missing = def.attributes
          .filter((a) => a.required && attributes[a.key] === undefined)
          .map((a) => a.key);
        if (missing.length > 0) {
          setAttrError(
            `Missing required attribute(s) for class ${concrete}: ${missing.join(", ")}.`,
          );
          return;
        }
      }
      setAttrError(null);
      onSubmit({ ...values, ciSubclass: concrete }, attributes);
    },
  });
  const unsaved = useUnsavedChanges(form.dirty);
  const requestClose = () => unsaved.requestLeave(onClose);
  const subclasses = CI_CLASS_CHILDREN[form.values.ciClass as CiClass] ?? [];

  return (
    <>
      <form onSubmit={form.handleSubmit} noValidate>
        <ValidationSummary errors={form.errorList} />
        {attrError ? (
          <p className="field-error" role="alert">
            {attrError}
          </p>
        ) : null}
        <p className="form-note" role="note">
          Phase-1 classes are device, server, service, network and
          application (D-04). A CI whose state has never been confirmed
          is <strong>unknown</strong>, never operational — operational
          requires a confirmation event.
        </p>
        <Select
          label="Class"
          required
          options={CI_CLASSES.map((c) => ({ value: c, label: ciClassLabel(c) }))}
          {...form.fieldProps("ciClass")}
        />
        <Select
          label="Subclass"
          options={subclasses.map((s) => ({ value: s, label: s }))}
          hint="The concrete class from the CMDB class tree. The engine's class definitions are authoritative."
          {...form.fieldProps("ciSubclass")}
        />
        <TextField
          label="Name"
          required
          hint="Unique within class and site where the class defines a uniqueness scope (at most 200 characters)."
          {...form.fieldProps("name")}
        />
        <TextField
          label="Display name"
          hint="Defaults to the name."
          {...form.fieldProps("displayName")}
        />
        <Textarea
          label="Description"
          rows={3}
          {...form.fieldProps("description")}
        />
        <TextField
          label="Site"
          hint="Plain-text site in phase 1 (Location classes are deferred — see the CMDB scope note)."
          {...form.fieldProps("site")}
        />
        <Select
          label="Status"
          required
          options={CI_CREATE_STATUSES.map((s) => ({ value: s, label: ciStatusLabel(s) }))}
          hint="A CI whose state has never been confirmed is unknown, never operational — operational requires a confirmation event."
          {...form.fieldProps("status")}
        />
        <Select
          label="Criticality"
          required
          options={CI_CRITICALITIES.map((c) => ({ value: c, label: ciCriticalityLabel(c) }))}
          hint="Drives incident impact defaults and change risk review."
          {...form.fieldProps("criticality")}
        />
        <TextField
          label="Owner"
          hint="Username of the CI owner. Required before a CI leaves Proposed."
          {...form.fieldProps("ownerId")}
        />
        <TextField
          label="Owner group"
          hint="Optional owning group."
          {...form.fieldProps("ownerGroup")}
        />
        <TextField
          label="Serial number"
          hint="Unique among CIs of the same class where the class declares it."
          {...form.fieldProps("serialNumber")}
        />
        <TextField
          label="Asset tag"
          hint="Unique across all CIs when set."
          {...form.fieldProps("assetTag")}
        />
        <Textarea
          label="Attributes"
          hint="One “key: value” per line, e.g. managementIp: 10.0.1.1. Keys must match the class's attribute schema; unknown keys are refused at creation."
          rows={4}
          {...form.fieldProps("attributesText")}
        />
        <p className="form-note">
          {isDesignPreview
            ? "Design preview: creating adds a preview row only. No backend change is made."
            : "Creating a CI writes a real record to the CMDB and emits an outbox event."}
        </p>
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button type="button" onClick={requestClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" loading={form.isSubmitting}>
            Create CI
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

export function CmdbPage() {
  const { notify } = useToast();
  const [realRows, setRealRows] = useState<ConfigurationItem[]>([]);
  const [previewRows, setPreviewRows] = useState<ConfigurationItem[]>(
    isDesignPreview ? PREVIEW_CIS : [],
  );
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<ApiError | null>(null);
  const [dialogOpen, setDialogOpen] = useState(false);
  const [selectedKeys, setSelectedKeys] = useState<string[]>([]);
  const [classes, setClasses] = useState<CmdbClass[]>([]);
  const [loaded, setLoaded] = useState(isDesignPreview);
  const loadGuard = useCmdbLoad();

  const canRead = isDesignPreview || hasPermission(PERM_CMDB_READ);
  const canWrite = isDesignPreview || hasPermission(PERM_CMDB_WRITE);
  const rows = isDesignPreview ? previewRows : realRows;

  const load = useCallback(async () => {
    const ticket = loadGuard.begin();
    setLoading(true);
    const [res, cls] = await Promise.all([
      step4Cmdb.list(),
      step4Cmdb.listClasses(),
    ]);
    if (cls.ok) setClasses(cls.data);
    if (!res.ok) {
      // Failed refresh keeps last-good rows labelled stale;
      // first-load failure is unavailable, never empty/zero.
      if (!loadGuard.fail(ticket)) setError(res.error);
      setLoading(false);
      return;
    }
    if (!loadGuard.succeed(ticket)) return;
    setError(null);
    setRealRows(res.data.rows);
    setLoaded(true);
    setLoading(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const submitCreate = async (
    values: CreateFormValues,
    attributes: Record<string, unknown>,
  ) => {
    if (isDesignPreview) {
      const now = new Date().toISOString();
      const number = `CI-${String(previewRows.length + 1).padStart(6, "0")}`;
      setPreviewRows((prev) => [
        {
          ...PREVIEW_CIS[0],
          id: `preview-ci-${prev.length + 1}`,
          number,
          name: values.name,
          displayName: values.displayName || values.name,
          description: values.description || null,
          ciClass: values.ciSubclass || values.ciClass,
          attributes,
          status: values.status as CiStatus,
          criticality: values.criticality as CiCriticality,
          ownerId: values.ownerId || null,
          ownerGroup: values.ownerGroup || null,
          site: values.site || null,
          serialNumber: values.serialNumber || null,
          assetTag: values.assetTag || null,
          lifecycleState: "proposed",
          createdAt: now,
          updatedAt: now,
        },
        ...prev,
      ]);
      notify("success", "Preview only — no backend change was made");
      setDialogOpen(false);
      navigate(`/app/cmdb/${number}`);
      return;
    }
    const res = await step4Cmdb.create({
      ciClass: values.ciSubclass || values.ciClass,
      name: values.name.trim(),
      displayName: values.displayName.trim() || undefined,
      description: values.description.trim() || undefined,
      site: values.site.trim() || undefined,
      status: values.status,
      criticality: values.criticality,
      ownerId: values.ownerId.trim() || undefined,
      ownerGroup: values.ownerGroup.trim() || undefined,
      serialNumber: values.serialNumber.trim() || undefined,
      assetTag: values.assetTag.trim() || undefined,
      attributes,
    });
    if (!res.ok) {
      notify("error", safeCmdbError(res.error));
      return;
    }
    notify("success", `CI ${res.data.number} created.`);
    setDialogOpen(false);
    navigate(`/app/cmdb/${res.data.number}`);
  };

  const ownerOptions = useMemo(() => {
    const values = new Set<string>();
    rows.forEach((r) => {
      if (r.ownerId) values.add(r.ownerId);
    });
    return [...values].sort();
  }, [rows]);

  const columns: Column<ConfigurationItem>[] = [
    {
      key: "number",
      header: "Number",
      sortable: true,
      sortValue: (r) => r.number,
      render: (r) => (
        <button
          type="button"
          className="link-button mono"
          onClick={() => navigate(`/app/cmdb/${r.number}`)}
        >
          {r.number}
        </button>
      ),
    },
    {
      key: "name",
      header: "Name",
      sortable: true,
      sortValue: (r) => r.name,
      render: (r) => r.displayName ?? r.name,
    },
    {
      key: "class",
      header: "Class",
      sortable: true,
      sortValue: (r) => r.ciClass,
      render: (r) => <span className="mono">{r.ciClass}</span>,
    },
    {
      key: "lifecycle",
      header: "Lifecycle",
      sortable: true,
      sortValue: (r) => r.lifecycleState,
      render: (r) => <Badge tone="info">{ciLifecycleLabel(r.lifecycleState)}</Badge>,
    },
    {
      key: "status",
      header: "Status",
      sortable: true,
      sortValue: (r) => r.status,
      render: (r) => <Badge tone={statusTone(r.status)}>{ciStatusLabel(r.status)}</Badge>,
    },
    {
      key: "criticality",
      header: "Criticality",
      sortable: true,
      sortValue: (r) => r.criticality,
      render: (r) => (
        <Badge tone={criticalityTone(r.criticality)}>
          {ciCriticalityLabel(r.criticality)}
        </Badge>
      ),
    },
    {
      key: "owner",
      header: "Owner",
      sortable: true,
      sortValue: (r) => r.ownerId ?? "",
      hideable: true,
      render: (r) => r.ownerId ?? r.ownerGroup ?? "Unassigned",
    },
    {
      key: "confidence",
      header: "Confidence",
      sortable: true,
      sortValue: (r) => r.confidence,
      hideable: true,
      render: (r) => ciConfidenceLabel(r.confidence),
    },
    {
      key: "updated",
      header: "Updated",
      sortable: true,
      sortValue: (r) => r.updatedAt,
      hideable: true,
      render: (r) => formatDateTime(r.updatedAt),
    },
  ];


  return (
    <CmdbWorkspace view="ledger">
      <PageHeader drawingNo="MOL-CM-001"
        title="CMDB"
        description="The inventory of what exists, what it depends on, and what state it is in. List-first browser (D-04) — the visual relationship graph is deferred until list UX is proven. No discovery, no live probing: recorded state only."
        actions={
          <>
          <Button onClick={() => void load()} disabled={loading}>
            Refresh
          </Button>
          <Button
            variant="primary"
            disabled={!canWrite}
            title={canWrite ? undefined : "Requires the itsm.cmdb:write permission."}
            onClick={() => setDialogOpen(true)}
          >
            New CI
          </Button>
          </>
        }
      />
      <CmdbStaleBanner staleSince={loadGuard.staleSince} />
      <CmdbSecondary title="Ledger scope — at most 200 CIs, total unknown">
        <p className="form-note" style={{ margin: 0 }}>
          {loaded
            ? `${rows.length} CI${rows.length === 1 ? "" : "s"} loaded — the engine returns at most 200 and reports no global total, so the total is unknown; search, filters and sorting cover loaded rows only.`
            : "CMDB total unknown until the ledger loads."}
        </p>
      </CmdbSecondary>
      {isDesignPreview ? (
        <p className="form-note" role="note">
          <Badge tone="info">Design preview data — not real operational data</Badge>
        </p>
      ) : null}
      {!canRead && !isDesignPreview ? (
        <ErrorState
          title="You don't have permission to view the CMDB"
          description="Your account does not have the itsm.cmdb:read permission."
          details="Missing permission: itsm.cmdb:read"
        />
      ) : loading && !loaded ? (
        <>
          <LoadingState label="Loading CIs…" />
          <Skeleton lines={4} label="Loading CIs" />
        </>
      ) : error ? (
        <ErrorState
          title={
            error.code === "PERMISSION_DENIED"
              ? "You don't have permission to view the CMDB"
              : "Could not load CIs"
          }
          description={safeCmdbError(error)}
          onRetry={() => void load()}
        />
      ) : (
        <DataTable<ConfigurationItem>
          columns={columns}
          rows={rows}
          rowKey={(r) => r.number}
          searchPlaceholder="Search CIs by name or attributes"
          searchText={(r) =>
            `${r.number} ${r.name} ${r.displayName ?? ""} ${r.ciClass} ${r.site ?? ""} ${r.serialNumber ?? ""} ${r.assetTag ?? ""} ${Object.entries(r.attributes).map(([k, v]) => `${k}:${String(v)}`).join(" ")}`
          }
          emptyTitle="No CIs yet"
          emptyDescription="No configuration items exist yet. Create the first one — by operator entry, import, or ITSM fulfilment — never by silent auto-discovery."
          emptyAction={
            canWrite ? (
              <Button variant="primary" onClick={() => setDialogOpen(true)}>
                New CI
              </Button>
            ) : undefined
          }
          filters={[
            {
              key: "class",
              label: "Class",
              options: CI_CLASSES.map((c) => ({ value: c, label: ciClassLabel(c) })),
              getValue: (r) => {
                // Subclass (e.g. Switch) maps to its phase-1 parent class.
                for (const [parent, children] of Object.entries(CI_CLASS_CHILDREN)) {
                  if (children.includes(r.ciClass)) return parent;
                }
                return r.ciClass;
              },
            },
            {
              key: "lifecycle",
              label: "Lifecycle",
              options: CI_LIFECYCLE_STATES.map((s) => ({
                value: s,
                label: ciLifecycleLabel(s as CiLifecycleState),
              })),
              getValue: (r) => r.lifecycleState,
            },
            {
              key: "status",
              label: "Status",
              options: CI_STATUSES.map((s) => ({ value: s, label: ciStatusLabel(s) })),
              getValue: (r) => r.status,
            },
            {
              key: "criticality",
              label: "Criticality",
              options: CI_CRITICALITIES.map((c) => ({
                value: c,
                label: ciCriticalityLabel(c),
              })),
              getValue: (r) => r.criticality,
            },
            {
              key: "owner",
              label: "Owner",
              options: ownerOptions,
              getValue: (r) => r.ownerId ?? "",
            },
          ]}
          selectable
          selectedKeys={selectedKeys}
          onSelectionChange={setSelectedKeys}
        />
      )}
      {dialogOpen ? (
        <Dialog title="New CI" onClose={() => setDialogOpen(false)} size="large">
          <CreateCiForm classes={classes} onClose={() => setDialogOpen(false)} onSubmit={submitCreate} />
        </Dialog>
      ) : null}
    </CmdbWorkspace>
  );
}
