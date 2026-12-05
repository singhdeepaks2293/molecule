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
import { formatDateTime } from "../lib/itsm";
import {
  CHECK_PLATFORMS,
  PERM_CHECKS_MANAGE,
  PERM_CHECKS_PUBLISH,
  PERM_CHECKS_READ,
  SECRET_VALUE_DENYLIST,
  TEMPLATE_SCOPE_ORDER,
  packStatusLabel,
  templateScopeLabel,
} from "../lib/step17";
import type {
  TextFsmParseResult,
  TextFsmTemplate,
  TextFsmTemplateScope,
  TextFsmValidateResult,
} from "../../shared/ipc";

/**
 * TextFSM templates (ITSM Step 17, design §7) — list, author,
 * validate, test-parse, publish, retire, overrides, staleness.
 *
 * Workflow (mirrors VireoNet's TextFsm page, draft → validate
 * → preview/test-parse → publish) with one deliberate
 * difference: Molecule's publish is in-app versioned records,
 * NOT a Git file — there is no commit / merge-request
 * activation step anywhere here.
 *
 * Overrides (§7.6): the usual starting point is a failure —
 * a check comes back `unevaluated` (`parse_failed`, 0 rows) or
 * the coverage view lists the command. The editor opens with
 * three panes: the built-in template (readable, duplicated —
 * never edited in place), the actual output that failed, and a
 * live test pane. The regression rule is enforced at publish
 * time by the engine: the override must still parse the
 * built-in's passing samples, or the author explicitly marks
 * those samples out of scope.
 *
 * Staleness (§7.8): each override records the built-in version
 * it was written against. A built-in update flags overrides
 * "built-in updated — re-test" with both versions shown, but
 * they keep working; the author confirms or retires.
 *
 * What this page shows, honestly:
 * - Everything comes from the engine (`textfsm.template.*`).
 *   Until the engine implements those methods, every call
 *   returns the engine's honest refusal and the page shows
 *   that error — never invented templates or parse rows.
 * - TextFSM runs in the Python Relay worker only; the Rust
 *   engine never parses CLI text. This page never executes a
 *   template body — it only sends it to the engine for
 *   validation / test-parse and renders the returned rows.
 * - Secret-capture validation (§7.4) is publish-time in the
 *   engine: the denylisted Value names are shown here so the
 *   author sees the rule early, and a publish refusal names
 *   the offending line. The page never renders raw
 *   `show running-config` output as evidence.
 * - Templates exist only for commands on the platform's
 *   allow-list (§7.9) — a template for an arbitrary command is
 *   refused at publish time, not a way to smuggle a command
 *   past the Relay contract.
 */

function scopeBadge(scope: string) {
  const tone =
    scope === "builtin" ? "muted" : scope === "device" ? "info" : scope === "group" ? "warning" : "ok";
  return <Badge tone={tone}>{templateScopeLabel(scope)}</Badge>;
}

function statusBadge(status: string | undefined) {
  const tone =
    status === "published" ? "ok" : status === "retired" ? "muted" : "info";
  return <Badge tone={tone}>{packStatusLabel(status ?? "draft")}</Badge>;
}

const TEMPLATE_COLUMNS: Column<TextFsmTemplate>[] = [
  {
    key: "name",
    header: "Template",
    render: (t) => <code>{t.name}</code>,
    sortable: true,
    sortValue: (t) => t.name,
  },
  {
    key: "platform",
    header: "Platform",
    render: (t) => t.platform,
    sortable: true,
    sortValue: (t) => t.platform,
  },
  {
    key: "command",
    header: "Command",
    render: (t) => <code>{t.command}</code>,
    sortable: true,
    sortValue: (t) => t.command,
  },
  {
    key: "scope",
    header: "Scope",
    render: (t) => scopeBadge(t.scope),
    sortable: true,
    sortValue: (t) => t.scope,
  },
  {
    key: "currentVersion",
    header: "Version",
    render: (t) => `v${t.currentVersion}`,
    sortable: true,
    sortValue: (t) => t.currentVersion,
  },
  {
    key: "status",
    header: "Status",
    render: (t) => statusBadge(t.status),
    sortable: true,
    sortValue: (t) => t.status ?? "",
  },
  {
    key: "stale",
    header: "Stale",
    render: (t) =>
      t.staleFlag ? (
        <Badge tone="warning">
          Built-in updated — re-test
          {t.baseBuiltinVersion !== undefined && t.baseBuiltinVersion !== null ? ` (base v${t.baseBuiltinVersion}` : ""}
          {t.builtinVersion !== undefined && t.builtinVersion !== null ? ` → v${t.builtinVersion})` : t.baseBuiltinVersion !== undefined && t.baseBuiltinVersion !== null ? ")" : ""}
        </Badge>
      ) : (
        "—"
      ),
  },
  {
    key: "createdAt",
    header: "Created",
    render: (t) => formatDateTime(t.createdAt),
    sortable: true,
    sortValue: (t) => t.createdAt ?? "",
  },
];

function cellValue(v: unknown): string {
  if (v === undefined || v === null) return "—";
  if (Array.isArray(v)) return v.join(", ");
  return String(v);
}

export function TextFsmTemplatesPage() {
  const { notify } = useToast();
  const canRead = isDesignPreview || hasPermission(PERM_CHECKS_READ);
  const canManage = isDesignPreview || hasPermission(PERM_CHECKS_MANAGE);
  const canPublish = isDesignPreview || hasPermission(PERM_CHECKS_PUBLISH);

  const [templates, setTemplates] = useState<TextFsmTemplate[]>([]);
  const [templatesError, setTemplatesError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [platformFilter, setPlatformFilter] = useState("");
  const [scopeFilter, setScopeFilter] = useState("");
  const [selected, setSelected] = useState<TextFsmTemplate | null>(null);
  const [detail, setDetail] = useState<TextFsmTemplate | null>(null);
  const [detailError, setDetailError] = useState<string | null>(null);
  const [builtin, setBuiltin] = useState<TextFsmTemplate | null>(null);
  const [body, setBody] = useState("");
  const [failingOutput, setFailingOutput] = useState("");
  const [testCommand, setTestCommand] = useState("");
  const [validation, setValidation] = useState<TextFsmValidateResult | null>(null);
  const [validationBusy, setValidationBusy] = useState(false);
  const [parseResult, setParseResult] = useState<TextFsmParseResult | null>(null);
  const [parseError, setParseError] = useState<string | null>(null);
  const [parseBusy, setParseBusy] = useState(false);
  const [saveBusy, setSaveBusy] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [publishBusy, setPublishBusy] = useState(false);
  const [publishError, setPublishError] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const [newName, setNewName] = useState("");
  const [newPlatform, setNewPlatform] = useState("ios-xe");
  const [newCommand, setNewCommand] = useState("");
  const [newScope, setNewScope] = useState<TextFsmTemplateScope>("global");
  const [newScopeId, setNewScopeId] = useState("");
  const [newBody, setNewBody] = useState("");
  const [overrideSource, setOverrideSource] = useState<TextFsmTemplate | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    const res = await getApi().listTextFsmTemplates({
      ...(platformFilter ? { platform: platformFilter } : {}),
      ...(scopeFilter ? { scope: scopeFilter } : {}),
    });
    setLoading(false);
    if (res.ok) {
      setTemplates(res.data);
      setTemplatesError(null);
    } else {
      setTemplates([]);
      setTemplatesError(res.error.message);
    }
  }, [platformFilter, scopeFilter]);

  useEffect(() => {
    if (!canRead) return;
    void load();
  }, [canRead, load]);

  const openTemplate = useCallback(async (tpl: TextFsmTemplate) => {
    setSelected(tpl);
    setDetail(null);
    setDetailError(null);
    setBuiltin(null);
    setBody("");
    setValidation(null);
    setParseResult(null);
    setParseError(null);
    setFailingOutput("");
    setTestCommand(tpl.command);
    const res = await getApi().getTextFsmTemplate(tpl.id);
    if (!res.ok) {
      setDetailError(res.error.message);
      return;
    }
    setDetail(res.data);
    setBody(res.data.body ?? res.data.current?.body ?? "");
    setTestCommand(res.data.command);
    // The built-in for this (platform, command), for the
    // override panes: readable, duplicated, never edited.
    if (res.data.scope !== "builtin") {
      const list = await getApi().listTextFsmTemplates({
        platform: res.data.platform,
        command: res.data.command,
        scope: "builtin",
      });
      if (list.ok && list.data.length > 0) {
        const b = await getApi().getTextFsmTemplate(list.data[0].id);
        if (b.ok) setBuiltin(b.data);
      }
    }
  }, []);

  const runValidate = async () => {
    if (!body.trim()) return;
    setValidationBusy(true);
    const res = await getApi().validateTextFsmTemplate({
      body,
      ...(detail ? { platform: detail.platform, command: detail.command } : {}),
    });
    setValidationBusy(false);
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    setValidation(res.data);
  };

  const runTestParse = async () => {
    if (!detail && !creating) return;
    const platform = detail?.platform ?? newPlatform;
    const command = (testCommand || detail?.command || newCommand).trim();
    if (!command) {
      setParseError("A command is required for test-parse.");
      return;
    }
    if (!failingOutput.trim()) {
      setParseError("Paste the device output to parse — the failing output is the test material.");
      return;
    }
    setParseError(null);
    setParseResult(null);
    setParseBusy(true);
    const res = await getApi().testParseTextFsmTemplate({
      platform,
      command,
      output: failingOutput,
      ...(body.trim() ? { body } : {}),
    });
    setParseBusy(false);
    if (!res.ok) {
      notify("error", res.error.message);
      setParseError(res.error.message);
      return;
    }
    setParseResult(res.data);
  };

  const saveDraft = async () => {
    if (!detail) return;
    if (!body.trim()) {
      setSaveError("The template body is empty.");
      return;
    }
    setSaveError(null);
    setSaveBusy(true);
    const res = await getApi().updateTextFsmTemplate({
      templateId: detail.id,
      version: detail.currentVersion,
      body,
    });
    setSaveBusy(false);
    if (!res.ok) {
      notify("error", res.error.message);
      setSaveError(res.error.message);
      return;
    }
    notify("success", `Template ${res.data.name} draft v${res.data.currentVersion} saved.`);
    setDetail(res.data);
    setSelected(res.data);
    await load();
  };

  const publish = async () => {
    if (!detail) return;
    if (validation && !validation.valid) {
      setPublishError("The template does not validate — fix the errors above before publishing.");
      return;
    }
    setPublishError(null);
    setPublishBusy(true);
    const res = await getApi().publishTextFsmTemplate({
      templateId: detail.id,
      version: detail.currentVersion,
    });
    setPublishBusy(false);
    if (!res.ok) {
      notify("error", res.error.message);
      setPublishError(res.error.message);
      return;
    }
    notify("success", `Template ${res.data.name} published as version ${res.data.currentVersion}. The version is now frozen.`);
    setDetail(res.data);
    setSelected(res.data);
    await load();
  };

  const retire = async () => {
    if (!detail) return;
    const res = await getApi().retireTextFsmTemplate({
      templateId: detail.id,
      version: detail.currentVersion,
    });
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    notify("success", `Template ${res.data.name} v${res.data.currentVersion} retired.`);
    setSelected(null);
    setDetail(null);
    await load();
  };

  const createTemplate = async () => {
    if (!newName.trim() || !newCommand.trim() || !newBody.trim()) {
      notify("error", "Name, command and body are all required for a new template.");
      return;
    }
    const res = await getApi().createTextFsmTemplate({
      name: newName.trim(),
      platform: newPlatform,
      command: newCommand.trim(),
      scope: newScope,
      ...(newScopeId.trim() ? { scopeId: newScopeId.trim() } : {}),
      body: newBody,
      ...(overrideSource ? { baseBuiltinVersion: overrideSource.currentVersion } : {}),
    });
    if (!res.ok) {
      notify("error", res.error.message);
      return;
    }
    notify(
      "success",
      overrideSource
        ? `Override of ${overrideSource.name} created as a draft (based on built-in v${overrideSource.currentVersion}).`
        : `Template ${res.data.name} created as a draft.`,
    );
    setCreating(false);
    setNewName("");
    setNewCommand("");
    setNewBody("");
    setNewScopeId("");
    setOverrideSource(null);
    await load();
    await openTemplate(res.data);
  };

  const startOverride = (tpl: TextFsmTemplate) => {
    setOverrideSource(tpl);
    setNewName(`${tpl.name}-override`);
    setNewPlatform(tpl.platform);
    setNewCommand(tpl.command);
    setNewScope("global");
    setNewScopeId("");
    setNewBody("");
    setCreating(true);
  };

  if (!canRead) {
    return (
      <>
        <PageHeader drawingNo="MOL-TF-001"
          title="TextFSM templates"
          description="Turn show-command output into rows. Templates are versioned records in the engine."
        />
        <EmptyState
          title="No checks permission"
          description="Your role holds no checks permission. Reading templates needs checks:read (Admin, Operator, Read-Only). The Approver role has no checks permissions, so there is nothing to show here — this is a permission state, not an empty list."
        />
      </>
    );
  }

  if (loading) return <LoadingState label="Loading TextFSM templates…" />;

  const templateColumns: Column<TextFsmTemplate>[] = TEMPLATE_COLUMNS.map((col) =>
    col.key === "name"
      ? {
          ...col,
          render: (t: TextFsmTemplate) => (
            <button type="button" className="link-button" onClick={() => void openTemplate(t)}>
              <code>{t.name}</code>
            </button>
          ),
        }
      : col,
  );

  const builtinBody = builtin?.body ?? builtin?.current?.body ?? "";

  return (
    <>
      <PageHeader drawingNo="MOL-TF-001"
        title="TextFSM templates"
        description="Turn show-command output into fields. Resolution at job time: device override > group override > global override > built-in. Publish is in-app versioned records — no Git file, no merge request."
        actions={
          <>
            <Button onClick={() => void load()}>Refresh</Button>
            <Button
              disabled={!canManage}
              title={canManage ? "Author a new template draft" : "Authoring template drafts needs checks:manage."}
              onClick={() => {
                setOverrideSource(null);
                setCreating(true);
              }}
            >
              New template
            </Button>
          </>
        }
      />

      <Card title="Templates">
        <div style={{ display: "flex", gap: 12, marginBottom: 12, alignItems: "flex-end" }}>
          <div style={{ minWidth: 180 }}>
            <Select
              id="tf-platform-filter"
              label="Platform"
              value={platformFilter}
              placeholder="All platforms"
              options={[...CHECK_PLATFORMS]}
              onChange={(e) => setPlatformFilter(e.target.value)}
            />
          </div>
          <div style={{ minWidth: 180 }}>
            <Select
              id="tf-scope-filter"
              label="Scope"
              value={scopeFilter}
              placeholder="All scopes"
              options={TEMPLATE_SCOPE_ORDER.map((s) => ({ value: s, label: templateScopeLabel(s) }))}
              onChange={(e) => setScopeFilter(e.target.value)}
            />
          </div>
        </div>
        {templatesError ? (
          <ErrorState title="Could not load templates" description={templatesError} onRetry={() => void load()} />
        ) : (
          <DataTable
            columns={templateColumns}
            rows={templates}
            rowKey={(t) => t.id}
            searchPlaceholder="Search templates"
            searchText={(t) => `${t.id} ${t.name} ${t.platform} ${t.command} ${t.scope} ${t.status ?? ""}`}
            emptyTitle="No TextFSM templates"
            emptyDescription="The engine returned no templates. Built-in templates are seeded by the engine (curated ntc-templates subset); author an override from a built-in, or a new template, to start."
          />
        )}
        <p className="form-note" style={{ marginTop: 12 }}>
          A template captures no secret values: Value names {SECRET_VALUE_DENYLIST.join(", ")} are refused at publish time, and a free capture after a <code>secret</code> / <code>password</code> keyword is refused unless the pattern is narrow (a digit or a known enum). The password template passes because it captures only the type digit.
        </p>
      </Card>

      {creating ? (
        <Dialog
          title={overrideSource ? `New override — from built-in ${overrideSource.name}` : "New TextFSM template"}
          size="large"
          onClose={() => {
            setCreating(false);
            setOverrideSource(null);
          }}
          actions={
            <>
              <Button
                variant="ghost"
                onClick={() => {
                  setCreating(false);
                  setOverrideSource(null);
                }}
              >
                Cancel
              </Button>
              <Button onClick={() => void createTemplate()}>Create draft</Button>
            </>
          }
        >
          {overrideSource ? (
            <p className="form-note">
              Duplicating built-in <code>{overrideSource.name}</code> v{overrideSource.currentVersion} for{" "}
              <code>{overrideSource.command}</code> on {overrideSource.platform}. The built-in is readable and duplicated — never edited in place. The override records base built-in version v{overrideSource.currentVersion}; the regression rule applies at publish (it must still parse the built-in’s passing samples, or mark them out of scope).
            </p>
          ) : null}
          <div style={{ display: "flex", gap: 12, flexWrap: "wrap" }}>
            <div style={{ minWidth: 220, flex: "1 1 220px" }}>
              <TextField id="tf-new-name" label="Template name" value={newName} onChange={(e) => setNewName(e.target.value)} autoComplete="off" required />
            </div>
            <div style={{ minWidth: 180, flex: "1 1 180px" }}>
              <Select id="tf-new-platform" label="Platform" value={newPlatform} options={[...CHECK_PLATFORMS]} onChange={(e) => setNewPlatform(e.target.value)} required />
            </div>
            <div style={{ minWidth: 220, flex: "1 1 220px" }}>
              <TextField id="tf-new-command" label="Command" hint="Must be on the platform allow-list." value={newCommand} onChange={(e) => setNewCommand(e.target.value)} autoComplete="off" required />
            </div>
            <div style={{ minWidth: 180, flex: "1 1 180px" }}>
              <Select
                id="tf-new-scope"
                label="Scope"
                value={newScope}
                options={TEMPLATE_SCOPE_ORDER.filter((s) => s !== "builtin").map((s) => ({ value: s, label: templateScopeLabel(s) }))}
                onChange={(e) => setNewScope(e.target.value as TextFsmTemplateScope)}
                required
              />
            </div>
            <div style={{ minWidth: 220, flex: "1 1 220px" }}>
              <TextField
                id="tf-new-scope-id"
                label="Scope id (optional)"
                hint="CI id for a device override, relay group id for a group override."
                value={newScopeId}
                onChange={(e) => setNewScopeId(e.target.value)}
                autoComplete="off"
              />
            </div>
          </div>
          <div style={{ marginTop: 12 }}>
            <Textarea id="tf-new-body" label="Template body" hint="TextFSM: Value lines, then states and rules. Value names password, secret, key, community, hash, token, credential and private are refused at publish." rows={14} value={newBody} onChange={(e) => setNewBody(e.target.value)} />
          </div>
        </Dialog>
      ) : null}

      {selected ? (
        <Dialog
          title={`Template — ${selected.name}`}
          size="large"
          onClose={() => {
            setSelected(null);
            setDetail(null);
            setDetailError(null);
            setBuiltin(null);
            setValidation(null);
            setParseResult(null);
            setParseError(null);
          }}
          actions={
            <>
              <Button
                variant="ghost"
                onClick={() => {
                  setSelected(null);
                  setDetail(null);
                  setDetailError(null);
                  setBuiltin(null);
                  setValidation(null);
                  setParseResult(null);
                  setParseError(null);
                }}
              >
                Close
              </Button>
              {detail?.scope === "builtin" ? (
                <Button
                  disabled={!canManage}
                  title={canManage ? "Duplicate this built-in as an override draft" : "Creating overrides needs checks:manage."}
                  onClick={() => {
                    const tpl = detail;
                    setSelected(null);
                    setDetail(null);
                    startOverride(tpl);
                  }}
                >
                  Create override from this built-in
                </Button>
              ) : null}
              <Button
                disabled={!canManage || saveBusy || !detail || detail.status !== "draft"}
                title={
                  !canManage
                    ? "Editing template drafts needs checks:manage."
                    : !detail || detail.status !== "draft"
                      ? "Only a draft version can be edited — publish creates a new immutable version."
                      : "Save the draft body"
                }
                onClick={() => void saveDraft()}
              >
                {saveBusy ? "Saving…" : "Save draft"}
              </Button>
              <Button
                disabled={!canPublish || publishBusy || !detail || detail.status !== "draft"}
                title={
                  !canPublish
                    ? "Publishing needs checks:publish (Admin only)."
                    : !detail || detail.status !== "draft"
                      ? "Only a draft version can be published."
                      : "Publish this version — it becomes immutable and frozen."
                }
                onClick={() => void publish()}
              >
                {publishBusy ? "Publishing…" : "Publish version"}
              </Button>
              <Button
                variant="danger"
                disabled={!canPublish || !detail || detail.status === "retired"}
                title={!canPublish ? "Retiring needs checks:publish (Admin only)." : "Retire this version."}
                onClick={() => void retire()}
              >
                Retire version
              </Button>
            </>
          }
        >
          {detailError ? (
            <ErrorState title="Could not load template" description={detailError} onRetry={() => void openTemplate(selected)} />
          ) : !detail ? (
            <LoadingState label="Loading template…" />
          ) : (
            <>
              <dl className="kv-list">
                <dt>Platform / command</dt>
                <dd>
                  {detail.platform} — <code>{detail.command}</code>
                </dd>
                <dt>Scope</dt>
                <dd>
                  {scopeBadge(detail.scope)}
                  {detail.scopeId ? (
                    <>
                      {" "}
                      <code>{detail.scopeId}</code>
                    </>
                  ) : null}
                </dd>
                <dt>Version</dt>
                <dd>
                  v{detail.currentVersion} {statusBadge(detail.status)}
                </dd>
                <dt>Staleness</dt>
                <dd>
                  {detail.staleFlag ? (
                    <span>
                      <Badge tone="warning">Built-in updated — re-test</Badge> This override was
                      written against built-in v{detail.baseBuiltinVersion ?? "?"}, and the built-in
                      is now v{detail.builtinVersion ?? "?"}. It keeps working — re-test against the
                      new built-in’s samples and either confirm (flag cleared, base version updated)
                      or retire the override.
                    </span>
                  ) : detail.scope === "builtin" ? (
                    "Built-in template — overrides written against it record its version."
                  ) : detail.baseBuiltinVersion !== undefined && detail.baseBuiltinVersion !== null ? (
                    `Written against built-in v${detail.baseBuiltinVersion} — up to date.`
                  ) : (
                    "—"
                  )}
                </dd>
              </dl>
              {saveError ? <p className="form-error">{saveError}</p> : null}
              {publishError ? <p className="form-error">{publishError}</p> : null}

              {detail.scope !== "builtin" && builtin ? (
                <div style={{ marginTop: 16 }}>
                  <h3>Built-in template (read-only — duplicated, never edited in place)</h3>
                  <pre
                    style={{
                      whiteSpace: "pre-wrap",
                      wordBreak: "break-word",
                      maxHeight: 220,
                      overflow: "auto",
                      background: "var(--sheet-2)",
                      padding: 12,
                      borderRadius: 6,
                    }}
                  >
                    {builtinBody || "(the built-in body was not returned by the engine)"}
                  </pre>
                  <p className="form-note">
                    Built-in: <code>{builtin.name}</code> v{builtin.currentVersion} ({builtin.scope}).
                  </p>
                </div>
              ) : null}

              <div style={{ marginTop: 16 }}>
                <h3>{detail.scope === "builtin" ? "Template body (read-only — create an override to edit)" : "Template body (draft)"}</h3>
                <Textarea
                  id="tf-body"
                  label="Template body"
                  rows={14}
                  value={body}
                  onChange={(e) => {
                    setBody(e.target.value);
                    setValidation(null);
                  }}
                  disabled={detail.scope === "builtin" || detail.status !== "draft"}
                />
                <p style={{ marginTop: 8, display: "flex", gap: 12, flexWrap: "wrap" }}>
                  <Button disabled={validationBusy || !body.trim()} onClick={() => void runValidate()}>
                    {validationBusy ? "Validating…" : "Validate"}
                  </Button>
                </p>
                {validation ? (
                  validation.valid ? (
                    <p className="form-note" role="status">
                      Compiles. Values:{" "}
                      {validation.values.length > 0 ? (
                        <code>{validation.values.join(", ")}</code>
                      ) : (
                        "(none)"
                      )}{" "}
                      — these are the row keys a check pack can assert on.
                    </p>
                  ) : (
                    <ul role="alert" aria-label="Validation errors">
                      {validation.errors.map((e) => (
                        <li key={e} className="form-error">
                          {e}
                        </li>
                      ))}
                    </ul>
                  )
                ) : null}
              </div>

              <div style={{ marginTop: 16 }}>
                <h3>Failing output</h3>
                <p className="form-note">
                  Paste the actual output that failed to parse (or any sample output). It is the test material for the live test pane — it is sent to the engine for test-parse and never stored as evidence here.
                </p>
                <Textarea
                  id="tf-failing-output"
                  label="Device output"
                  rows={8}
                  value={failingOutput}
                  onChange={(e) => setFailingOutput(e.target.value)}
                />
              </div>

              <div style={{ marginTop: 16 }}>
                <h3>Live test pane</h3>
                <div style={{ display: "flex", gap: 12, flexWrap: "wrap", alignItems: "flex-end" }}>
                  <div style={{ minWidth: 260, flex: "1 1 260px" }}>
                    <TextField
                      id="tf-test-command"
                      label="Command"
                      value={testCommand}
                      onChange={(e) => setTestCommand(e.target.value)}
                      autoComplete="off"
                      required
                    />
                  </div>
                  <Button disabled={parseBusy || !failingOutput.trim()} onClick={() => void runTestParse()}>
                    {parseBusy ? "Parsing…" : "Test-parse"}
                  </Button>
                </div>
                {parseError ? <p className="form-error">{parseError}</p> : null}
                {parseResult ? (
                  parseResult.ok ? (
                    <>
                      <p className="form-note" style={{ marginTop: 8 }}>
                        {parseResult.rows.length} rows · template <code>{parseResult.template}</code> (
                        {parseResult.source}){parseResult.platform ? ` · platform ${parseResult.platform}` : ""}.
                      </p>
                      {parseResult.rows.length === 0 ? (
                        <p className="form-note">The template parsed the output but returned zero rows — a pack requiring rows would report this check `unevaluated` (`parse_failed`).</p>
                      ) : (
                        <DataTable
                          columns={parseResult.headers.map((h) => ({
                            key: h,
                            header: h,
                            render: (row: Record<string, unknown>) => <code>{cellValue(row[h])}</code>,
                          }))}
                          rows={parseResult.rows}
                          rowKey={(row) => JSON.stringify(row)}
                          searchPlaceholder="Search parsed rows"
                          searchText={(row) => parseResult.headers.map((h) => cellValue(row[h])).join(" ")}
                          emptyTitle="No rows"
                          emptyDescription="The template returned no rows for this output."
                        />
                      )}
                    </>
                  ) : (
                    <p className="form-error" role="alert">
                      Parse failed: {parseResult.error ?? "the template did not parse this output."}
                    </p>
                  )
                ) : null}
              </div>
            </>
          )}
        </Dialog>
      ) : null}
    </>
  );
}
